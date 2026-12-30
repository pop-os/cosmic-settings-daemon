// Copyright 2026 System76 <info@system76.com>
// SPDX-License-Identifier: GPL-3.0-only

//! Varlink frontend for cosmic-settings-daemon

// TODO:
// - com.system76.CosmicConfig config, set_config, watch_config, state, set_state, watch_state,
// - com.system76.CosmicSettings.Display increase_brightness, decrease_brightness, set_brightness, recv_brightness,
// - com.system76.CosmicSettings.Keyboard increase_brightness, decrease_brightness, set_brightness, recv_brightness,

use cosmic_settings_audio_core as audio;
use cosmic_settings_audio_server as audio_server;
use cosmic_settings_varlink_client::power;
use futures_util::Stream;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, watch};
use zlink::Reply;

mod media;

pub async fn init(
    ups: watch::Receiver<Option<power::Ups>>,
    session: zbus::Connection,
) -> (Daemon, impl Future<Output = ()> + 'static + Send) {
    let (audio_ctx, audio_ctx_rx) = audio_server::Context::new().await;

    let daemon = Daemon(Arc::new(Mutex::new(DaemonInner {
        audio_server: audio_server::Server::new(audio_ctx.clone()).await,
        ups,
        session,
    })));

    (daemon, audio_ctx.run(audio_ctx_rx))
}

fn socket_path() -> PathBuf {
    dirs::runtime_dir()
        .expect("runtime dir required by varlink service")
        .join("com.system76.CosmicSettings")
}

pub struct Daemon(pub Arc<Mutex<DaemonInner>>);

async fn media_control(daemon: &Mutex<DaemonInner>, command: media::Command) {
    let session = daemon.lock().await.session.clone();
    media::control(&session, command).await;
}

impl Daemon {
    pub async fn run(self) {
        let socket_path = socket_path();
        let _ = tokio::fs::remove_file(&socket_path).await;
        let listener = zlink::tokio::unix::bind(&socket_path)
            .expect("zlink service failed to bind unix socket");

        if let Err(why) = zlink::Server::new(listener, self).run().await {
            tracing::error!("zlink service failed: {}", why);
        }
    }
}

#[zlink::service(interface = "com.system76.CosmicSettings")]
impl<Sock> Daemon
where
    Sock::ReadHalf: zlink::connection::socket::FetchPeerCredentials,
{
    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "RecvEvents",
        return_fds
    )]
    pub async fn audio_recv_events(&mut self) -> (Result<(), audio::Error>, Vec<OwnedFd>) {
        let mut fds = Vec::new();
        let mut this = self.0.lock().await;
        let reply = match this.audio_server.recv_events().await {
            Ok(fd) => {
                fds.push(fd);
                Ok(())
            }
            Err(why) => Err(why),
        };

        (reply, fds)
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "RecvEventsV2",
        return_fds
    )]
    pub async fn audio_recv_events_v2(&mut self) -> (Result<(), audio::Error>, Vec<OwnedFd>) {
        let mut fds = Vec::new();
        let mut this = self.0.lock().await;
        let reply = match this.audio_server.recv_events_v2().await {
            Ok(fd) => {
                fds.push(fd);
                Ok(())
            }
            Err(why) => Err(why),
        };

        (reply, fds)
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "DefaultSink"
    )]
    pub async fn audio_default_sink(&mut self) -> Result<audio::Node, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .default_sink()
            .await
            .ok_or(audio::Error::NoActiveSink)
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "DefaultSource"
    )]
    pub async fn audio_default_source(&mut self) -> Result<audio::Node, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .default_sink()
            .await
            .ok_or(audio::Error::NoActiveSource)
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SelectHeadphoneProfile"
    )]
    pub async fn audio_select_headphone_profile(
        &mut self,
        device_id: u32,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .select_headphone_profile(device_id)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SelectHeadsetProfile"
    )]
    pub async fn audio_select_headset_profile(
        &mut self,
        device_id: u32,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .select_headset_profile(device_id)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SinkMuteToggle"
    )]
    pub async fn audio_sink_mute_toggle(&mut self) -> Result<audio::Mute, audio::Error> {
        self.0.lock().await.audio_server.sink_mute_toggle().await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SinkVolumeLower"
    )]
    pub async fn audio_sink_volume_lower(&mut self) -> Result<audio::Volume, audio::Error> {
        self.0.lock().await.audio_server.sink_volume_lower().await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SinkVolumeRaise"
    )]
    pub async fn audio_sink_volume_raise(&mut self) -> Result<audio::Volume, audio::Error> {
        self.0.lock().await.audio_server.sink_volume_raise().await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SourceMuteToggle"
    )]
    pub async fn audio_source_mute_toggle(&mut self) -> Result<audio::Mute, audio::Error> {
        self.0.lock().await.audio_server.source_mute_toggle().await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SourceVolumeLower"
    )]
    pub async fn audio_source_volume_lower(&mut self) -> Result<audio::Volume, audio::Error> {
        self.0.lock().await.audio_server.source_volume_lower().await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SourceVolumeRaise"
    )]
    pub async fn audio_source_volume_raise(&mut self) -> Result<audio::Volume, audio::Error> {
        self.0.lock().await.audio_server.source_volume_raise().await
    }

    #[zlink(interface = "com.system76.CosmicSettings.Audio", rename = "SetDefault")]
    pub async fn audio_set_default(
        &mut self,
        node_id: u32,
        save: bool,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_default(node_id, save)
            .await
    }

    #[zlink(interface = "com.system76.CosmicSettings.Audio", rename = "SetProfile")]
    pub async fn audio_set_profile(
        &mut self,
        device_id: u32,
        profile_index: u32,
        save: bool,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_profile(device_id, profile_index, save)
            .await
    }

    #[zlink(interface = "com.system76.CosmicSettings.Audio", rename = "SetRoute")]
    pub async fn audio_set_route(
        &mut self,
        device_id: u32,
        card_profile_device: u32,
        route_index: u32,
        save: bool,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_route(device_id, card_profile_device, route_index, save)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetSinkVolume"
    )]
    pub async fn audio_set_sink_volume(
        &mut self,
        volume: u32,
    ) -> Result<audio::Volume, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_sink_volume(volume)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetSourceVolume"
    )]
    pub async fn audio_set_source_volume(
        &mut self,
        volume: u32,
    ) -> Result<audio::Volume, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_source_volume(volume)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetNodeMute"
    )]
    pub async fn audio_set_node_mute(
        &mut self,
        node_id: u32,
        mute: bool,
    ) -> Result<audio::Mute, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_node_mute(node_id, mute)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetNodeVolume"
    )]
    pub async fn audio_set_node_volume(
        &mut self,
        node_id: u32,
        volume: u32,
    ) -> Result<audio::Volume, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_node_volume(node_id, volume)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetNodeVolumeBalance"
    )]
    pub async fn audio_set_node_volume_balance(
        &mut self,
        node_id: u32,
        balance: Option<f32>,
    ) -> Result<audio::Volume, audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_node_volume_balance(node_id, balance)
            .await
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Audio",
        rename = "SetPlaybackSink"
    )]
    pub async fn audio_set_playback_sink(
        &mut self,
        playback_id: u32,
        sink_id: u32,
    ) -> Result<(), audio::Error> {
        self.0
            .lock()
            .await
            .audio_server
            .set_playback_sink(playback_id, sink_id)
            .await
    }

    #[zlink(interface = "com.system76.CosmicSettings.Media", rename = "PlayPause")]
    pub async fn media_play_pause(&mut self) {
        media_control(&self.0, media::Command::PlayPause).await;
    }

    #[zlink(interface = "com.system76.CosmicSettings.Media", rename = "Next")]
    pub async fn media_next(&mut self) {
        media_control(&self.0, media::Command::Next).await;
    }

    #[zlink(interface = "com.system76.CosmicSettings.Media", rename = "Previous")]
    pub async fn media_previous(&mut self) {
        media_control(&self.0, media::Command::Previous).await;
    }

    #[zlink(
        interface = "com.system76.CosmicSettings.Power",
        rename = "RecvUpsState",
        more
    )]
    pub async fn power_recv_ups_state(
        &mut self,
        more: bool,
    ) -> impl Stream<Item = Reply<power::UpsReply>> + Unpin + use<> {
        let ups = self.0.lock().await.ups.clone();
        Box::pin(futures_util::stream::unfold(
            (ups, true),
            move |(mut ups, first)| async move {
                if !first && (!more || ups.changed().await.is_err()) {
                    return None;
                }
                let reply = power::UpsReply {
                    ups: *ups.borrow_and_update(),
                };
                Some((
                    Reply::new(Some(reply)).set_continues(Some(more)),
                    (ups, false),
                ))
            },
        ))
    }
}

pub struct DaemonInner {
    pub audio_server: audio_server::Server,
    pub ups: watch::Receiver<Option<power::Ups>>,
    session: zbus::Connection,
}
