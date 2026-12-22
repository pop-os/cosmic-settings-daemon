use serde::{Deserialize, Serialize};
use zlink::futures_util::Stream;

/// State of the UPS (uninterruptible power supply) powering the computer.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, zlink::introspect::Type)]
pub struct Ups {
    pub on_battery: bool,
    pub percentage: f64,
    pub time_to_empty: i64,
}

/// Reply of `RecvUpsState`: `None` when there is no UPS.
#[derive(Debug, Deserialize, Serialize, zlink::introspect::Type)]
pub struct UpsReply {
    pub ups: Option<Ups>,
}

#[zlink::proxy("com.system76.CosmicSettings.Power")]
pub trait CosmicPowerProxy {
    #[zlink(more)]
    async fn recv_ups_state(
        &mut self,
    ) -> zlink::Result<impl Stream<Item = zlink::Result<UpsReply>>>;
}
