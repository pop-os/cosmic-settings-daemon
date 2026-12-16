use crate::battery::OnBatteryFn;
use crate::fl;
use cosmic_config::CosmicConfigEntry;
use cosmic_settings_daemon_config::{CosmicSettingsDaemonConfig, UpsAction};
use futures::{Stream, StreamExt};
use notify_rust::{Notification, NotificationHandle, Urgency};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::Instant;
use upower_zbus::{BatteryState, BatteryType, DeviceProxy, UPowerProxy};

const ACTION_DELAY: Duration = Duration::from_secs(20);
const NUT_PORT: u16 = 3493;
const NUT_POLL_INTERVAL: Duration = Duration::from_secs(2);
const NUT_RETRY_INTERVAL: Duration = Duration::from_secs(60);
const NUT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub on_battery: bool,
    pub percentage: f64,
    pub time_to_empty: i64,
}

#[zbus::proxy(
    default_service = "org.freedesktop.login1",
    interface = "org.freedesktop.login1.Manager",
    default_path = "/org/freedesktop/login1"
)]
trait LogindManager {
    fn power_off(&self, interactive: bool) -> zbus::Result<()>;
    fn hibernate(&self, interactive: bool) -> zbus::Result<()>;
}

struct Countdown {
    deadline: Instant,
    action: UpsAction,
    notification: Option<NotificationHandle>,
}

pub async fn monitor(conn: zbus::Connection, ups: watch::Receiver<Option<Status>>) {
    let low = fl!("ups-battery-low");
    let critical = fl!("ups-battery-critical");
    futures::join!(
        action_monitor(ups.clone()),
        crate::battery::monitor(
            percentages(ups.clone()),
            watch_power_events(ups.clone()),
            &low,
            &critical,
        ),
        publish(conn, ups),
    );
}

pub fn status() -> watch::Receiver<Option<Status>> {
    let (tx, rx) = watch::channel(None);
    tokio::task::spawn_local(follow(tx));
    rx
}

async fn follow(tx: watch::Sender<Option<Status>>) {
    let display = display_device().await;
    let mut changes = match &display {
        Some(device) => futures::stream::select_all([
            device.receive_type__changed().await.map(|_| ()).boxed(),
            device.receive_state_changed().await.map(|_| ()).boxed(),
            device
                .receive_percentage_changed()
                .await
                .map(|_| ())
                .boxed(),
            device
                .receive_time_to_empty_changed()
                .await
                .map(|_| ())
                .boxed(),
        ])
        .boxed(),
        None => futures::stream::pending().boxed(),
    };
    let mut nut = watch_nut().boxed();
    let mut nut_status = None;

    loop {
        let ups = match &display {
            Some(device) => upower_status(device).await,
            None => None,
        };
        let status = ups.or(nut_status);
        tx.send_if_modified(|current| std::mem::replace(current, status) != status);

        tokio::select! {
            Some(()) = changes.next() => {}
            Some(status) = nut.next() => nut_status = status,
            else => return,
        }
    }
}

async fn display_device() -> Option<DeviceProxy<'static>> {
    let conn = crate::utils::zbus_system_connection().await?;
    let upower = UPowerProxy::new(&conn).await.ok()?;
    upower.get_display_device().await.ok()
}

async fn upower_status(device: &DeviceProxy<'_>) -> Option<Status> {
    if device.type_().await != Ok(BatteryType::Ups) {
        return None;
    }

    Some(Status {
        on_battery: matches!(
            device.state().await,
            Ok(BatteryState::Discharging | BatteryState::Empty)
        ),
        percentage: device.percentage().await.unwrap_or_default(),
        time_to_empty: device.time_to_empty().await.unwrap_or_default(),
    })
}

fn watch_nut() -> impl Stream<Item = Option<Status>> {
    futures::stream::unfold(NutWatcher::default(), |mut watcher| async move {
        loop {
            if watcher.last.is_some() {
                tokio::time::sleep(if watcher.seen {
                    NUT_POLL_INTERVAL
                } else {
                    NUT_RETRY_INTERVAL
                })
                .await;
            }

            let status = tokio::time::timeout(NUT_TIMEOUT, watcher.query())
                .await
                .ok()
                .flatten();
            if status.is_none() {
                watcher.conn = None;
            }
            watcher.seen |= status.is_some();

            if watcher.last != Some(status) {
                watcher.last = Some(status);
                return Some((status, watcher));
            }
        }
    })
}

#[derive(Default)]
struct NutWatcher {
    conn: Option<BufReader<TcpStream>>,
    last: Option<Option<Status>>,
    seen: bool,
}

impl NutWatcher {
    async fn query(&mut self) -> Option<Status> {
        if self.conn.is_none() {
            let addrs = [
                SocketAddr::from((Ipv4Addr::LOCALHOST, NUT_PORT)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, NUT_PORT)),
            ];
            self.conn = Some(BufReader::new(TcpStream::connect(&addrs[..]).await.ok()?));
        }
        let conn = self.conn.as_mut()?;

        conn.write_all(b"LIST UPS\n").await.ok()?;
        let mut name = None;
        loop {
            let line = nut_read_line(conn).await?;
            if line.starts_with("ERR ") {
                return None;
            }
            if line.starts_with("END LIST UPS") {
                break;
            }
            if let Some(ups) = line.strip_prefix("UPS ") {
                name = name.or_else(|| ups.split(' ').next().map(str::to_owned));
            }
        }
        let name = name?;

        let status = nut_get(conn, &name, "ups.status").await?;
        let percentage = nut_get(conn, &name, "battery.charge").await?.parse().ok()?;
        let time_to_empty = nut_get(conn, &name, "battery.runtime")
            .await
            .and_then(|runtime| runtime.parse::<f64>().ok())
            .unwrap_or_default();

        Some(Status {
            on_battery: status.split(' ').any(|flag| flag == "OB"),
            percentage,
            time_to_empty: time_to_empty as i64,
        })
    }
}

async fn nut_get(conn: &mut BufReader<TcpStream>, ups: &str, var: &str) -> Option<String> {
    conn.write_all(format!("GET VAR {ups} {var}\n").as_bytes())
        .await
        .ok()?;
    let line = nut_read_line(conn).await?;
    let value = line
        .strip_prefix(&format!("VAR {ups} {var} \""))?
        .strip_suffix('"')?;
    Some(value.to_owned())
}

async fn nut_read_line(conn: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    match conn.read_line(&mut line).await {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end().to_owned()),
    }
}

async fn action_monitor(mut ups: watch::Receiver<Option<Status>>) {
    let Some(conn) = crate::utils::zbus_system_connection().await else {
        return;
    };
    let config = CosmicSettingsDaemonConfig::config().ok();

    let mut countdown: Option<Countdown> = None;
    let mut acted = false;

    loop {
        let status = ups.borrow_and_update().filter(|status| status.on_battery);
        match status {
            None => {
                acted = false;
                if let Some(Countdown {
                    notification: Some(notification),
                    ..
                }) = countdown.take()
                {
                    notification.close_async().await;
                }
            }
            Some(status) if countdown.is_none() && !acted => {
                let config = config
                    .as_ref()
                    .map(|config| {
                        CosmicSettingsDaemonConfig::get_entry(config)
                            .unwrap_or_else(|(_, config)| config)
                    })
                    .unwrap_or_default();
                if let Some(threshold) = config.ups_action_percentage
                    && status.percentage <= f64::from(threshold)
                {
                    countdown = Some(Countdown {
                        deadline: Instant::now() + ACTION_DELAY,
                        action: config.ups_action,
                        notification: notify(config.ups_action, status.percentage).await,
                    });
                }
            }
            Some(_) => {}
        }

        let deadline = countdown.as_ref().map(|countdown| countdown.deadline);

        tokio::select! {
            changed = ups.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                if on_battery(&ups.borrow())
                    && let Some(countdown) = countdown.take()
                {
                    acted = true;
                    take_action(&conn, countdown.action).await;
                }
            }
        }
    }
}

fn percentages(ups: watch::Receiver<Option<Status>>) -> impl Stream<Item = Option<f64>> {
    futures::stream::unfold((ups, None), |(mut ups, mut last)| async move {
        loop {
            let percentage = ups.borrow_and_update().map(|status| status.percentage);
            if std::mem::replace(&mut last, percentage) != percentage && percentage.is_some() {
                return Some((percentage, (ups, last)));
            }
            ups.changed().await.ok()?;
        }
    })
}

fn watch_power_events(ups: watch::Receiver<Option<Status>>) -> (bool, OnBatteryFn) {
    let is_on_battery = on_battery(&ups.borrow());

    let watch_fn: OnBatteryFn = Box::new(move |was_on_battery: bool| {
        let mut ups = ups.clone();
        Box::pin(async move {
            match ups
                .wait_for(|status| on_battery(status) != was_on_battery)
                .await
            {
                Ok(status) => on_battery(&status),
                Err(_) => futures::future::pending().await,
            }
        })
    });

    (is_on_battery, watch_fn)
}

async fn publish(conn: zbus::Connection, mut ups: watch::Receiver<Option<Status>>) {
    let Ok(daemon) = conn
        .object_server()
        .interface::<_, crate::SettingsDaemon>(crate::DBUS_PATH)
        .await
    else {
        return;
    };

    while ups.changed().await.is_ok() {
        _ = daemon
            .get()
            .await
            .ups_changed(daemon.signal_emitter())
            .await;
    }
}

fn on_battery(status: &Option<Status>) -> bool {
    status.is_some_and(|status| status.on_battery)
}

async fn notify(action: UpsAction, percentage: f64) -> Option<NotificationHandle> {
    let seconds = ACTION_DELAY.as_secs();
    let summary = match action {
        UpsAction::PowerOff => fl!("ups-power-off", seconds = seconds),
        UpsAction::Hibernate => fl!("ups-hibernate", seconds = seconds),
    };

    Notification::new()
        .appname("")
        .summary(&summary)
        .body(&fl!("ups-battery-level", percentage = percentage.round()))
        .icon("dialog-warning-symbolic")
        .urgency(Urgency::Critical)
        .timeout(ACTION_DELAY)
        .show_async()
        .await
        .inspect_err(|err| log::error!("Failed to show the UPS notification: {err}"))
        .ok()
}

async fn take_action(conn: &zbus::Connection, action: UpsAction) {
    let logind = match LogindManagerProxy::new(conn).await {
        Ok(logind) => logind,
        Err(err) => {
            log::error!("Failed to reach logind for the UPS action: {err}");
            return;
        }
    };

    if action == UpsAction::Hibernate {
        match logind.hibernate(false).await {
            Ok(()) => return,
            Err(err) => log::error!("Failed to hibernate, powering off instead: {err}"),
        }
    }

    if let Err(err) = logind.power_off(false).await {
        log::error!("Failed to power off: {err}");
    }
}
