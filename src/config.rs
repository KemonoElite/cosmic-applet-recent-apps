// SPDX-License-Identifier: GPL-3.0-only

use cosmic_config::{Config, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};
use serde::{Deserialize, Serialize};

pub const APP_ID: &str = "com.system76.CosmicAppletRecentApps";

/// ID of the COSMIC toolkit config.
pub const TOOLKIT_CONFIG_ID: &str = "com.system76.CosmicTk";

/// How many recent apps are shown in the panel.
pub const MAX_SHOWN: usize = 3;

/// How many app ids are remembered. Larger than [`MAX_SHOWN`] so that an app
/// that has since been uninstalled doesn't leave the applet short.
pub const HISTORY_LEN: usize = 12;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq, CosmicConfigEntry)]
#[version = 1]
pub struct RecentAppsConfig {
    /// Window `app_id`s, most recently used first.
    pub recent: Vec<String>,
}

impl RecentAppsConfig {
    /// Returns whether `app_id` is already the most recently used app.
    pub fn is_most_recent(&self, app_id: &str) -> bool {
        self.recent.first().is_some_and(|first| first == app_id)
    }

    /// Moves `app_id` to the front of the list.
    ///
    /// Returns `false`, and changes nothing, if it was already first.
    pub fn touch(&mut self, app_id: &str) -> bool {
        if self.is_most_recent(app_id) {
            return false;
        }
        self.recent.retain(|id| id != app_id);
        self.recent.insert(0, app_id.to_owned());
        self.recent.truncate(HISTORY_LEN);
        true
    }

    pub fn save(&self, helper: &Config) {
        if let Err(why) = self.write_entry(helper) {
            tracing::error!(?why, "failed to save recent apps");
        }
    }
}

/// The one key needed from the toolkit config. Released COSMIC Settings stores
/// the chosen icon theme here; newer development builds moved it into the
/// dark/light theme config.
#[derive(Debug, Clone, Default, PartialEq, Eq, CosmicConfigEntry)]
#[version = 1]
pub struct ToolkitIconTheme {
    pub icon_theme: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(recent: &[&str]) -> RecentAppsConfig {
        RecentAppsConfig {
            recent: recent.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn touch_should_move_existing_app_to_front() {
        let mut config = config(&["a", "b", "c"]);

        assert!(config.touch("c"));
        assert_eq!(config.recent, ["c", "a", "b"]);
    }

    #[test]
    fn touch_should_insert_new_app_at_front() {
        let mut config = config(&["a", "b"]);

        assert!(config.touch("z"));
        assert_eq!(config.recent, ["z", "a", "b"]);
    }

    #[test]
    fn touch_should_return_false_when_app_is_already_first() {
        let mut config = config(&["a", "b"]);

        assert!(!config.touch("a"));
        assert_eq!(config.recent, ["a", "b"]);
    }

    #[test]
    fn touch_should_cap_history_at_history_len() {
        let ids: Vec<String> = (0..HISTORY_LEN).map(|i| i.to_string()).collect();
        let mut config = RecentAppsConfig { recent: ids };

        config.touch("new");

        assert_eq!(config.recent.len(), HISTORY_LEN);
        assert_eq!(config.recent.first().map(String::as_str), Some("new"));
    }
}
