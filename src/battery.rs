use crate::fl;
use futures::FutureExt;
use notify_rust::Notification;
use std::pin::Pin;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::error::TryRecvError;
use tokio_stream::{Stream, StreamExt};
use upower_zbus::{BatteryLevel, BatteryType, DeviceProxy, UPowerProxy};

pub type OnBatteryFn = Box<dyn Fn(bool) -> Pin<Box<dyn Future<Output = bool>>>>;

// TODO: Add config parameter for changing the preferred sound theme.

/// If a battery is detected, begin watching for on_battery events from upower.
async fn watch_battery_plug_events(
    conn: &zbus::Connection,
    upower: &UPowerProxy<'static>,
) -> (bool, OnBatteryFn) {
    let line_power_paths = match upower.enumerate_devices().await {
        Ok(devices) => devices
            .into_iter()
            .filter(|device_path| {
                device_path
                    .rsplit_once('/')
                    .is_some_and(|(_, name)| name.starts_with("line_power"))
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };

    let mut line_power_devices = Vec::new();
    for path in line_power_paths {
        if let Ok(device) = DeviceProxy::new(conn, path).await {
            line_power_devices.push(device);
        }
    }

    if line_power_devices.is_empty() {
        return (
            false,
            Box::new(|_on_battery: bool| futures::future::pending::<bool>().boxed()),
        );
    }

    let is_on_battery = !any_line_power_online(&line_power_devices).await;

    let mut online_changes = futures::stream::SelectAll::new();
    for device in &line_power_devices {
        online_changes.push(device.receive_online_changed().await);
    }

    let (battery_plugged_tx, battery_plugged_rx) = tokio::sync::watch::channel(is_on_battery);
    tokio::task::spawn_local(async move {
        let mut debounce_task: Option<tokio::task::JoinHandle<bool>> = None;
        loop {
            if online_changes.next().await.is_none() {
                continue;
            }

            let on_battery = !any_line_power_online(&line_power_devices).await;

            // Cancel pending message-sending task if it is still waiting.
            if let Some(task) = debounce_task.take() {
                task.abort();

                // Break from this task if there was an error sending a message.
                if let Ok(true) = task.await {
                    break;
                }
            }

            // Delay message-sending with a task that waits 500ms before sending.
            let battery_plugged_tx = battery_plugged_tx.clone();
            debounce_task = Some(tokio::task::spawn_local(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                battery_plugged_tx.send(on_battery).is_err()
            }));
        }
    });

    let watch_fn: OnBatteryFn = Box::new(move |on_battery: bool| {
        let mut battery_plugged_rx = battery_plugged_rx.clone();
        Box::pin(async move {
            _ = battery_plugged_rx.wait_for(|&v| v != on_battery).await;
            *battery_plugged_rx.borrow_and_update()
        })
    });

    (is_on_battery, watch_fn)
}

/// Whether any line power device reports being online.
async fn any_line_power_online(devices: &[DeviceProxy<'static>]) -> bool {
    for device in devices {
        if let Ok(true) = device.online().await {
            return true;
        }
    }

    false
}

pub async fn low_power_monitor() {
    let Some(conn) = crate::utils::zbus_system_connection().await else {
        return;
    };

    let Ok(upower) = UPowerProxy::new(&conn).await else {
        return;
    };

    let Ok(device) = upower.get_display_device().await else {
        return;
    };

    let mut type_changes = device.receive_type__changed().await;
    loop {
        let device_type = device.type_().await.ok();
        let type_changed = async {
            while let Some(change) = type_changes.next().await {
                if change.get().await.ok() != device_type {
                    return true;
                }
            }
            false
        };

        tokio::select! {
            () = monitor_battery(&conn, &upower, &device, device_type) => return,
            changed = type_changed => {
                if !changed {
                    return;
                }
            }
        }
    }
}

async fn monitor_battery(
    conn: &zbus::Connection,
    upower: &UPowerProxy<'static>,
    device: &DeviceProxy<'static>,
    device_type: Option<BatteryType>,
) {
    let battery = match device_type {
        Some(BatteryType::Battery) => device.clone(),
        Some(BatteryType::Ups) => match laptop_battery(conn, upower).await {
            Some(battery) => battery,
            None => return futures::future::pending().await,
        },
        _ => return futures::future::pending().await,
    };

    let plug_events = watch_battery_plug_events(conn, upower).await;
    let percentages = battery
        .receive_percentage_changed()
        .await
        .then(|change| async move { change.get().await.ok() });
    let low = fl!("battery-low");
    let critical = fl!("battery-critical");
    monitor(percentages, plug_events, &low, &critical).await;
}

async fn laptop_battery(
    conn: &zbus::Connection,
    upower: &UPowerProxy<'static>,
) -> Option<DeviceProxy<'static>> {
    for path in upower.enumerate_devices().await.ok()? {
        if let Ok(device) = DeviceProxy::new(conn, path).await
            && device.type_().await == Ok(BatteryType::Battery)
            && device.power_supply().await.unwrap_or_default()
        {
            return Some(device);
        }
    }

    None
}

pub async fn monitor(
    percentages: impl Stream<Item = Option<f64>>,
    (mut is_on_battery, battery_plug_watch): (bool, OnBatteryFn),
    low: &str,
    critical: &str,
) {
    let mut current_battery = BatteryLevel::Full;
    let mut last_critical_notification = Instant::now();
    let mut last_low_notification = last_critical_notification;
    let mut percentages = std::pin::pin!(percentages);

    let (nag_tx, nag_rx) = tokio::sync::mpsc::channel(1);
    tokio::task::spawn_local(critical_battery_nag(nag_rx));

    loop {
        tokio::select! {
            _ = battery_plug_watch(is_on_battery) => {
                is_on_battery = !is_on_battery;
                on_ac_plug(!is_on_battery, current_battery);

                if BatteryLevel::Critical == current_battery {
                    let _res = nag_tx.send(is_on_battery).await;
                }
            },

            result = percentages.next() => {
                let Some(reading) = result else {
                    break
                };

                if let Some(new_percent) = reading {
                    match new_percent {
                        percent if percent < 10.0 => {
                            if current_battery == BatteryLevel::Critical {
                                continue
                            }

                            current_battery = BatteryLevel::Critical;
                            let _res = nag_tx.send(is_on_battery).await;

                            let now = Instant::now();
                            if now.duration_since(last_critical_notification) > Duration::from_secs(30) {
                                last_critical_notification = now;
                                let _res = Notification::new()
                                    .appname("")
                                    .summary(critical)
                                    .icon("dialog-warning-symbolic")
                                    .urgency(notify_rust::Urgency::Critical)
                                    .timeout(Duration::from_secs(30))
                                    .show_async()
                                    .await;
                            }
                        }

                        percent if percent < 20.0 => {
                            if matches!(current_battery, BatteryLevel::Low | BatteryLevel::Critical) {
                                let _res = nag_tx.send(false).await;
                                current_battery = BatteryLevel::Low;
                                continue;
                            }

                            current_battery = BatteryLevel::Low;
                            tokio::task::spawn(async {
                                cosmic_sound_theme::select(&["battery-caution"])
                                    .notification_role()
                                    .play()
                                    .await;
                            });

                            let now = Instant::now();
                            if now.duration_since(last_low_notification) > Duration::from_secs(5) {
                                last_low_notification = now;
                                let _res = Notification::new()
                                    .appname("")
                                    .summary(low)
                                    .icon("dialog-warning-symbolic")
                                    .urgency(notify_rust::Urgency::Normal)
                                    .timeout(Duration::from_secs(5))
                                    .show_async()
                                    .await;
                            }
                        }

                        100.0 => {
                            if matches!(current_battery, BatteryLevel::Critical) {
                                let _res = nag_tx.send(false).await;
                            }

                            current_battery = BatteryLevel::Full;
                            tokio::task::spawn(async {
                                cosmic_sound_theme::select(&["battery-full"])
                                    .notification_role()
                                    .play()
                                    .await;
                            });
                        }

                        _ => {
                            if matches!(current_battery, BatteryLevel::Critical) {
                                let _res = nag_tx.send(false).await;
                            }

                            current_battery = BatteryLevel::Normal
                        },
                    }
                }
            }
        }
    }
}

/// Repeatedly emit critical battery alert until the system begins charging.
async fn critical_battery_nag(mut watch: Receiver<bool>) {
    loop {
        match watch.recv().await {
            Some(true) => loop {
                tokio::time::sleep(Duration::from_secs(3)).await;

                match watch.try_recv() {
                    Err(TryRecvError::Empty) | Ok(true) => (),
                    _ => break,
                }

                tokio::task::spawn(async {
                    cosmic_sound_theme::select(&["battery-low"])
                        .notification_role()
                        .play()
                        .await
                });
            },
            Some(false) => (),
            None => break,
        }
    }
}

/// Play a power plug sound on an AC plug event.
fn on_ac_plug(is_plugged: bool, battery_level: BatteryLevel) {
    tokio::task::spawn(async move {
        let sounds = if is_plugged {
            &["power-plug"][..]
        } else if matches!(battery_level, BatteryLevel::Low | BatteryLevel::Critical) {
            &["power-unplug-battery-low", "battery-low", "power-unplug"][..]
        } else {
            &["power-unplug"][..]
        };

        cosmic_sound_theme::select(sounds)
            .notification_role()
            .play()
            .await;
    });
}
