//! Updates, plugins, the network and diagnostics.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct UpdateSettings {
    pub mode: UpdateMode,
    pub channel: UpdateChannel,
    /// The signed update manifest to read instead of the official one, e.g. on an internal
    /// mirror; it must still be signed with a key Birchpad trusts.
    pub url: Option<String>,
    /// The proxy updates go through (Help > Set Updater Proxy...): `http://host:port`,
    /// `socks5://host:port` or `host:port`; empty for the one of `HTTPS_PROXY` or
    /// `ALL_PROXY`, or the system's on Windows.
    pub proxy: String,
    /// Whether update checks through Birchpad's Update API say which copy of Birchpad asks, its
    /// version, channel, platform and PlantUML (ADR 0064); without, they send nothing about it.
    /// Updates from `url` never do.
    pub statistics: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            mode: UpdateMode::default(),
            channel: UpdateChannel::default(),
            url: None,
            proxy: String::new(),
            statistics: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateMode {
    /// Never check for updates and never touch the network for them.
    Off,
    /// Check and tell the user, but do not download.
    Notify,
    /// Download in the background and install on restart.
    #[default]
    Auto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
    Nightly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PluginSettings {
    pub install: PluginInstall,
    /// Plugin ids that may be installed when `install` is `allowlist`.
    pub allowed: Vec<String>,
    /// Whether the scripts in the `scripts` folder may run.
    pub scripts: bool,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            install: PluginInstall::default(),
            allowed: Vec::new(),
            scripts: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginInstall {
    #[default]
    Allow,
    Allowlist,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct NetworkSettings {
    /// Whether to fetch standalone Birchpad announcements.
    pub announcements: bool,
    /// Whether to send anonymous notification events, separately from install statistics.
    pub announcement_metrics: bool,
    /// Features that talk to the network on their own (AI assistance, downloading language
    /// servers, the plugin catalog). Updates are controlled separately.
    pub online_features: bool,
    /// The online catalog of plugins and dictionaries; empty for Birchpad's own.
    pub catalog: String,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            online_features: true,
            announcements: true,
            announcement_metrics: true,
            catalog: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct DiagnosticsSettings {
    /// Send crash reports. Off unless the user opts in.
    pub crash_reports: bool,
}
