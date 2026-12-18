use std::time::{Duration, Instant};

use masuzu_core::glass::GlassQuality;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassRuntime {
    pub quality: GlassQuality,
    pub transparency: f32,
    pub paused_cache_valid: bool,
}

impl Default for GlassRuntime {
    fn default() -> Self {
        Self {
            quality: GlassQuality::L2,
            transparency: 0.5,
            paused_cache_valid: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct QualityHysteresis {
    current: GlassQuality,
    slow_since: Option<Instant>,
    fast_since: Option<Instant>,
}

impl QualityHysteresis {
    pub fn new(initial: GlassQuality) -> Self {
        Self {
            current: initial,
            slow_since: None,
            fast_since: None,
        }
    }
    pub fn current(&self) -> GlassQuality {
        self.current
    }

    pub fn update(&mut self, now: Instant, gpu_ms: f32, automatic: bool) -> GlassQuality {
        if !automatic {
            return self.current;
        }
        if gpu_ms > 2.5 {
            self.fast_since = None;
            let start = *self.slow_since.get_or_insert(now);
            if now.duration_since(start) >= Duration::from_secs(2) {
                self.current = self.current.lower();
                self.slow_since = Some(now);
            }
        } else {
            self.slow_since = None;
            let start = *self.fast_since.get_or_insert(now);
            if now.duration_since(start) >= Duration::from_secs(10) {
                self.current = self.current.higher();
                self.fast_since = Some(now);
            }
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_drops_after_two_seconds_and_recovers_after_ten() {
        let start = Instant::now();
        let mut quality = QualityHysteresis::new(GlassQuality::L0);
        assert_eq!(
            quality.update(start + Duration::from_secs(1), 3.0, true),
            GlassQuality::L0
        );
        assert_eq!(
            quality.update(start + Duration::from_secs(2), 3.0, true),
            GlassQuality::L0
        );
        assert_eq!(
            quality.update(start + Duration::from_secs(3), 3.0, true),
            GlassQuality::L1
        );
        assert_eq!(
            quality.update(start + Duration::from_secs(4), 1.0, true),
            GlassQuality::L1
        );
        assert_eq!(
            quality.update(start + Duration::from_secs(13), 1.0, true),
            GlassQuality::L1
        );
        assert_eq!(
            quality.update(start + Duration::from_secs(14), 1.0, true),
            GlassQuality::L0
        );
    }

    #[test]
    fn l3_is_the_opaque_fallback() {
        assert!(!GlassQuality::L3.blur_enabled());
        assert!(!GlassQuality::L3.refraction_enabled());
        assert!(GlassQuality::L2.blur_enabled());
    }
}
