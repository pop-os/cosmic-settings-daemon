// SPDX-License-Identifier: GPL-3.0-only

use zbus::proxy::CacheProperties;

#[zbus::proxy(
    interface = "org.mpris.MediaPlayer2.Player",
    default_path = "/org/mpris/MediaPlayer2"
)]
trait Player {
    fn play_pause(&self) -> zbus::Result<()>;

    fn next(&self) -> zbus::Result<()>;

    fn previous(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> zbus::Result<String>;
}

pub enum Command {
    PlayPause,
    Next,
    Previous,
}

pub async fn control(connection: &zbus::Connection, command: Command) {
    let Some(player) = player(connection).await else {
        return;
    };

    let result = match command {
        Command::PlayPause => player.play_pause().await,
        Command::Next => player.next().await,
        Command::Previous => player.previous().await,
    };

    if let Err(why) = result {
        tracing::error!("failed to control {}: {why}", player.inner().destination());
    }
}

async fn player(connection: &zbus::Connection) -> Option<PlayerProxy<'static>> {
    let names = zbus::fdo::DBusProxy::new(connection)
        .await
        .ok()?
        .list_names()
        .await
        .ok()?;

    let mut chosen: Option<(u8, PlayerProxy<'static>)> = None;

    for name in names {
        if !name.as_str().starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }

        let Ok(player) = PlayerProxy::builder(connection)
            .destination(name)
            .cache_properties(CacheProperties::No)
            .build()
            .await
        else {
            continue;
        };

        let rank = match player.playback_status().await.as_deref() {
            Ok("Playing") => 0,
            Ok("Paused") => 1,
            _ => 2,
        };

        if chosen.as_ref().is_none_or(|(chosen, _)| rank < *chosen) {
            chosen = Some((rank, player));
        }

        if rank == 0 {
            break;
        }
    }

    chosen.map(|(_, player)| player)
}
