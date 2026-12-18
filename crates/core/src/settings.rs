use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub general: GeneralSettings,
    pub playback: PlaybackSettings,
    pub appearance: AppearanceSettings,
    pub subtitles: SubtitleSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub language: String,
    pub resume_playback: bool,
    pub remember_window: bool,
}
impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            language: "vi".into(),
            resume_playback: true,
            remember_window: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    pub skip_seconds: u32,
    pub default_speed: f64,
    pub hwdec: String,
    pub pause_on_headphone_unplug: bool,
    pub volume: f64,
    pub muted: bool,
    pub loop_playback: bool,
    pub time_right_mode: String,
    pub keep_screen_awake: bool,
}
impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            skip_seconds: 10,
            default_speed: 1.0,
            hwdec: "auto".into(),
            pause_on_headphone_unplug: true,
            volume: 0.8,
            muted: false,
            loop_playback: false,
            time_right_mode: "total".into(),
            keep_screen_awake: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub glass_transparency: f32,
    pub follow_windows_effects: bool,
    pub window_buttons: String,
    pub glass_quality: String,
    pub reduce_motion: bool,
}
impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            glass_transparency: 0.5,
            follow_windows_effects: true,
            window_buttons: "mac_left".into(),
            glass_quality: "auto".into(),
            reduce_motion: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleSettings {
    pub font: String,
    pub size: u32,
    pub auto_encoding: bool,
}
impl Default for SubtitleSettings {
    fn default() -> Self {
        Self {
            font: "Inter".into(),
            size: 28,
            auto_encoding: true,
        }
    }
}

impl AppSettings {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str::<Self>(&text).ok())
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating settings directory {}", parent.display()))?;
        }
        let temporary = path.with_extension("toml.tmp");
        fs::write(
            &temporary,
            toml::to_string_pretty(&self.clone().sanitized())?,
        )?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        fs::rename(temporary, path)
            .with_context(|| format!("saving settings to {}", path.display()))
    }

    pub fn sanitized(mut self) -> Self {
        self.general.language = (if self.general.language == "en" {
            "en"
        } else {
            "vi"
        })
        .into();
        self.playback.skip_seconds = [5_u32, 10, 15, 30]
            .into_iter()
            .min_by_key(|value| (*value).abs_diff(self.playback.skip_seconds))
            .unwrap_or(10);
        if ![0.5, 0.75, 1.0, 1.25, 1.5, 2.0].contains(&self.playback.default_speed) {
            self.playback.default_speed = 1.0;
        }
        self.playback.volume = if self.playback.volume.is_finite() {
            self.playback.volume.clamp(0.0, 1.0)
        } else {
            0.8
        };
        self.playback.hwdec = (if self.playback.hwdec == "off" {
            "off"
        } else {
            "auto"
        })
        .into();
        self.playback.time_right_mode = (if self.playback.time_right_mode == "remaining" {
            "remaining"
        } else {
            "total"
        })
        .into();
        self.appearance.glass_transparency = if self.appearance.glass_transparency.is_finite() {
            self.appearance.glass_transparency.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.appearance.window_buttons = (if self.appearance.window_buttons == "windows_right" {
            "windows_right"
        } else {
            "mac_left"
        })
        .into();
        if !["auto", "L0", "L1", "L2", "L3"].contains(&self.appearance.glass_quality.as_str()) {
            self.appearance.glass_quality = "auto".into();
        }
        self.subtitles.size = self.subtitles.size.clamp(8, 96);
        self
    }

    pub fn config_path(app_data: Option<PathBuf>) -> Option<PathBuf> {
        let root = app_data.or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))?;
        Some(root.join("MasuzuPlayer").join("config.toml"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_published_configuration() {
        let value = AppSettings::default();
        assert_eq!(value.general.language, "vi");
        assert_eq!(value.playback.volume, 0.8);
        assert!(!value.playback.loop_playback);
        assert_eq!(value.appearance.window_buttons, "mac_left");
        assert_eq!(value.subtitles.font, "Inter");
    }

    #[test]
    fn invalid_values_are_clamped_to_supported_options() {
        let value = AppSettings {
            playback: PlaybackSettings {
                skip_seconds: 12,
                volume: f64::NAN,
                ..Default::default()
            },
            appearance: AppearanceSettings {
                glass_transparency: 4.0,
                glass_quality: "fast".into(),
                ..Default::default()
            },
            subtitles: SubtitleSettings {
                size: 200,
                ..Default::default()
            },
            ..Default::default()
        }
        .sanitized();
        assert_eq!(value.playback.skip_seconds, 10);
        assert_eq!(value.playback.volume, 0.8);
        assert_eq!(value.appearance.glass_transparency, 1.0);
        assert_eq!(value.appearance.glass_quality, "auto");
        assert_eq!(value.subtitles.size, 96);
    }
}
