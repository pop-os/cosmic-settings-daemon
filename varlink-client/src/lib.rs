pub mod power;

pub use zlink;

use std::path::PathBuf;
use zlink::Connection;

pub async fn connect() -> zlink::Result<Connection<zlink::tokio::unix::Stream>> {
    zlink::tokio::unix::connect(socket_path()).await
}

fn socket_path() -> PathBuf {
    dirs::runtime_dir()
        .expect("runtime dir required by varlink service")
        .join("com.system76.CosmicSettings")
}
