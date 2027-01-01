//! Settings, stored as a small JSON file on this computer.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::ColorBy;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub city: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Classic,
    NightVision,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub home: Option<Home>,
    /// The question about the location database was answered with "no".
    pub database_declined: bool,
    pub colors: ColorBy,
    /// Connections inside this PC and the home network.
    pub list_local: bool,
    pub show_unknown_peers: bool,
    /// `None`: only with a graphics card.
    pub animate: Option<bool>,
    /// Measure travel times with pings. `None`: not asked yet.
    pub ping: Option<bool>,
    /// Turnable globe instead of the flat map.
    pub globe: bool,
    pub theme: Theme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            home: None,
            database_declined: false,
            colors: ColorBy::Side,
            list_local: true,
            show_unknown_peers: true,
            animate: None,
            ping: None,
            globe: false,
            theme: Theme::default(),
        }
    }
}

fn folder(windows: &str, xdg: &str, fallback: &str) -> Option<PathBuf> {
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if cfg!(windows) {
        Some(absolute("LOCALAPPDATA")?.join("netglobe").join(windows))
    } else {
        Some(absolute(xdg).or_else(|| Some(absolute("HOME")?.join(fallback)))?.join("netglobe"))
    }
}

/// Folder of the location databases.
pub fn data_dir() -> Option<PathBuf> {
    folder("data", "XDG_DATA_HOME", ".local/share")
}

fn path() -> Option<PathBuf> {
    Some(folder("config", "XDG_CONFIG_HOME", ".config")?.join("settings.json"))
}

impl Settings {
    /// Missing or damaged settings are replaced by the defaults.
    pub fn load() -> Self {
        path().and_then(|p| fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("No home folder found")?;
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(path.parent().expect("has a parent"))?;
            let new = path.with_extension("new");
            fs::write(&new, serde_json::to_vec_pretty(self)?)?;
            fs::rename(new, &path)
        };
        write().map_err(|e| format!("Cannot save {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_missing_fields_are_fine() {
        let s: Settings = serde_json::from_str(r#"{"list_local": false, "from_the_future": 1}"#).unwrap();
        assert_eq!(s, Settings { list_local: false, ..Settings::default() });
    }
}
