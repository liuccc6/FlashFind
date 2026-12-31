//! User configuration stored locally in `%APPDATA%\FlashFind\config.toml`.
//! Strictly offline — zero telemetry, zero web search prefixes.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Auto,
    Dark,
    Light,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomAction {
    pub name: String,
    pub shortcut: String,
    pub command: String,
    pub args: String,
    #[serde(default)]
    pub only_dirs: bool,
    #[serde(default)]
    pub only_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Enable double-tap Ctrl to summon FlashFind anywhere.
    #[serde(default = "default_true")]
    pub double_ctrl_hotkey: bool,
    /// Double-tap Ctrl max interval in milliseconds.
    #[serde(default = "default_double_ctrl_ms")]
    pub double_ctrl_interval_ms: u32,
    /// Also register Alt+Space as fallback summon hotkey.
    #[serde(default = "default_true")]
    pub alt_space_hotkey: bool,
    /// Enable Quick Switch bar attached to Windows Open/Save file dialogs.
    #[serde(default = "default_true")]
    pub enable_quick_switch: bool,
    /// Enable Explorer & Desktop Find-As-You-Type mini search popup.
    #[serde(default = "default_true")]
    pub enable_explorer_fayt: bool,
    /// Hide system/cache noise files in default recent-files view.
    #[serde(default = "default_true")]
    pub hide_noise_in_recent: bool,
    /// Show preview pane by default.
    #[serde(default)]
    pub show_preview_pane: bool,
    /// Enable advanced search syntax (|, "...", * / ?, regex:, dm:, size:, path:, exact:, ext:, !).
    #[serde(default = "default_true")]
    pub enable_advanced_syntax: bool,
    /// Color theme.
    #[serde(default)]
    pub theme: ThemeMode,
    /// Max results returned per search query.
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    /// User-pinned favorite folders shown in Quick Switch and empty view.
    #[serde(default)]
    pub favorite_folders: Vec<String>,
    /// Extra directory substrings excluded from indexing / marked as noise.
    #[serde(default = "default_excluded_dirs")]
    pub excluded_dirs: Vec<String>,
    /// User-defined actions for the Action Menu (use `{path}`, `{dir}`, `{name}`).
    #[serde(default = "default_custom_actions")]
    pub custom_actions: Vec<CustomAction>,
}

fn default_true() -> bool {
    true
}

fn default_double_ctrl_ms() -> u32 {
    380
}

fn default_max_results() -> usize {
    80
}

fn default_excluded_dirs() -> Vec<String> {
    vec![
        "$Recycle.Bin".to_string(),
        "System Volume Information".to_string(),
        "Windows\\WinSxS".to_string(),
        "Windows\\Installer".to_string(),
        "Windows\\SoftwareDistribution".to_string(),
        "node_modules".to_string(),
        ".git\\objects".to_string(),
        "__pycache__".to_string(),
    ]
}

fn default_custom_actions() -> Vec<CustomAction> {
    vec![CustomAction {
        name: "用记事本打开".to_string(),
        shortcut: "n".to_string(),
        command: "notepad.exe".to_string(),
        args: "\"{path}\"".to_string(),
        only_dirs: false,
        only_files: true,
    }]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            double_ctrl_hotkey: true,
            double_ctrl_interval_ms: default_double_ctrl_ms(),
            alt_space_hotkey: true,
            enable_quick_switch: true,
            enable_explorer_fayt: true,
            hide_noise_in_recent: true,
            show_preview_pane: false,
            enable_advanced_syntax: true,
            theme: ThemeMode::Auto,
            max_results: default_max_results(),
            favorite_folders: Vec::new(),
            excluded_dirs: default_excluded_dirs(),
            custom_actions: default_custom_actions(),
        }
    }
}

impl AppConfig {
    pub fn default_data_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("FlashFind")
        } else {
            PathBuf::from(".")
        }
    }

    pub fn config_path() -> PathBuf {
        Self::default_data_dir().join("config.toml")
    }

    pub fn load_or_create(path: &Path) -> Self {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(cfg) = toml::from_str::<AppConfig>(&text) {
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save(path);
        cfg
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self).unwrap_or_default();
        std::fs::write(path, text)
    }
}
