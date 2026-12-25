// SPDX-License-Identifier: MPL-2.0

use cosmic_config::CosmicConfigEntry;
use cosmic_config::cosmic_config_derive::CosmicConfigEntry;

pub const ID: &str = "com.system76.CosmicSettings.Power";

pub fn context() -> Result<cosmic_config::Config, cosmic_config::Error> {
    Config::context()
}

#[derive(Clone, Debug, Default, PartialEq, CosmicConfigEntry)]
#[version = 1]
pub struct Config {
    pub power_button_behavior: PowerButtonBehavior
}

impl Config {
    pub fn context() -> Result<cosmic_config::Config, cosmic_config::Error> {
        cosmic_config::Config::new(ID, Self::VERSION)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum PowerButtonBehavior {
    #[default]
    Suspend,
    PowerOff,
    Nothing,
}
