//! The few choices moment remembers.

use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Export for Discord, or with the original quality.
    pub discord: bool,
    /// Where to export. Without one, next to the original video.
    pub folder: Option<PathBuf>,
    pub large_preview: bool,
    /// How loud the preview is, from 0 to 1. Exporting ignores it.
    pub volume: f32,
    pub muted: bool,
    /// Which of the palettes of the window.
    pub color: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            discord: true,
            folder: None,
            large_preview: false,
            volume: 1.0,
            muted: false,
            color: 0,
        }
    }
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("moment/settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        file()
            .and_then(|path| fs::read(path).ok())
            .map_or_else(Self::default, |json| Self::parse(&json))
    }

    fn parse(json: &[u8]) -> Self {
        serde_json::from_slice(json).unwrap_or_default()
    }

    /// Losing a preference is not worth an error message.
    pub fn save(&self) {
        let Some(path) = file() else { return };
        if let (Some(folder), Ok(json)) = (path.parent(), serde_json::to_vec_pretty(self)) {
            let _ = fs::create_dir_all(folder);
            let _ = fs::write(path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_or_partial_files_fall_back() {
        assert_eq!(Settings::parse(b"not json"), Settings::default());
        // What older versions saved.
        let old = Settings::parse(
            br#"{"kind": "light", "discord_megabytes": 50, "large_preview": true}"#,
        );
        assert!(old.discord && old.large_preview);
        assert_eq!((old.volume, old.muted, old.color), (1.0, false, 0));
        assert!(!Settings::parse(br#"{"discord": false}"#).discord);
    }
}
