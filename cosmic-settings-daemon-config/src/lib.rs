use cosmic_config::cosmic_config_derive::CosmicConfigEntry;
use cosmic_config::{Config, CosmicConfigEntry};
use serde::{Deserialize, Serialize};

#[cfg(feature = "greeter")]
pub mod greeter;

pub const NAME: &str = "com.system76.CosmicSettingsDaemon";

/// Config structure for settings managed by the daemon
#[derive(Debug, Deserialize, Serialize, Clone, CosmicConfigEntry)]
#[version = 1]
#[serde(deny_unknown_fields)]
pub struct CosmicSettingsDaemonConfig {
    pub mono_sound: bool,
    pub ups_action_percentage: Option<u8>,
    pub ups_action: UpsAction,
}

impl Default for CosmicSettingsDaemonConfig {
    fn default() -> Self {
        Self {
            mono_sound: false,
            ups_action_percentage: Some(20),
            ups_action: UpsAction::default(),
        }
    }
}

#[derive(Default, Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
pub enum UpsAction {
    #[default]
    PowerOff,
    Hibernate,
}

/// Config structure for settings managed by the daemon
#[derive(Default, Debug, Deserialize, Serialize, Clone, CosmicConfigEntry)]
#[version = 1]
#[serde(deny_unknown_fields)]
pub struct CosmicSettingsDaemonState {
    /// the sink that the virtual mono sink is attached to
    pub default_sink_name: String,
}

impl CosmicSettingsDaemonConfig {
    pub fn config() -> Result<Config, cosmic_config::Error> {
        Config::new(NAME, Self::VERSION)
    }
}

impl CosmicSettingsDaemonState {
    pub fn config() -> Result<Config, cosmic_config::Error> {
        Config::new_state(NAME, Self::VERSION)
    }
}
