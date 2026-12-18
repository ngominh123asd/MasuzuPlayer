pub mod audio;
pub mod glass;
pub mod mpv;
pub mod resume;
pub mod settings;

use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeMode {
    #[default]
    Total,
    Remaining,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Playback {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

impl Dimensions {
    pub fn aspect(self) -> Option<f64> {
        (self.width > 0 && self.height > 0).then(|| self.width as f64 / self.height as f64)
    }

    pub fn fitted(self, max_width: f64, max_height: f64) -> (f64, f64) {
        let Some(aspect) = self.aspect() else {
            return (max_width, max_height);
        };
        let width = max_width.min(max_height * aspect);
        (width, width / aspect)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Chapter {
    pub time: f64,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Track {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub lang: String,
    #[serde(rename = "albumart", default)]
    pub artwork: bool,
    #[serde(default)]
    pub selected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub playback: Playback,
    pub position: f64,
    pub duration: Option<f64>,
    pub dimensions: Dimensions,
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub buffering: bool,
    pub seeking: bool,
}

impl State {
    pub fn audio_only(&self) -> bool {
        self.tracks.iter().any(|track| track.kind == "audio")
            && !self
                .tracks
                .iter()
                .any(|track| track.kind == "video" && !track.artwork)
    }

    pub fn has_artwork(&self) -> bool {
        self.tracks
            .iter()
            .any(|track| track.kind == "video" && track.artwork)
    }
}

pub fn time_label(seconds: f64, whole: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if whole >= 3600.0 || seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

pub const SCAN_DELAY: Duration = Duration::from_millis(300);

pub fn scan_speed(held: Duration) -> Option<f64> {
    held.checked_sub(SCAN_DELAY)
        .map(|after_threshold| (2u32 << after_threshold.as_secs().min(3)) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time_with_stable_hour_column() {
        assert_eq!(time_label(2.9, 8.0), "00:02");
        assert_eq!(time_label(2.9, 3600.0), "0:00:02");
        assert_eq!(time_label(7263.0, 7263.0), "2:01:03");
    }

    #[test]
    fn scaled_video_fits_both_constraints() {
        assert_eq!(
            Dimensions {
                width: 1920,
                height: 1080
            }
            .fitted(640.0, 400.0),
            (640.0, 360.0)
        );
        assert_eq!(
            Dimensions {
                width: 1080,
                height: 1920
            }
            .fitted(600.0, 640.0),
            (360.0, 640.0)
        );
    }

    #[test]
    fn scan_escalates_once_per_second_after_threshold() {
        let speed = |ms| scan_speed(Duration::from_millis(ms));
        assert_eq!(speed(299), None);
        assert_eq!(speed(300), Some(2.0));
        assert_eq!(speed(1299), Some(2.0));
        assert_eq!(speed(1300), Some(4.0));
        assert_eq!(speed(2300), Some(8.0));
        assert_eq!(speed(3300), Some(16.0));
        assert_eq!(speed(30000), Some(16.0));
    }
}
