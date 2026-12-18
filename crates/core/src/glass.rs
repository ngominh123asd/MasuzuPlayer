#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassParams {
    pub transparency: f32,
    pub blur_radius_dp: f32,
    pub tint_strength: f32,
    pub diffusion: f32,
    pub refraction: f32,
    pub edge_width_dp: f32,
    pub dispersion: f32,
    pub specular: f32,
    pub saturation: f32,
    pub chroma_follow: f32,
}

impl GlassParams {
    pub fn golden_gate(transparency: f32) -> Self {
        let s = if transparency.is_finite() {
            transparency.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let blend = |clear: f32, tinted: f32| clear + (tinted - clear) * s;
        Self {
            transparency: s,
            tint_strength: blend(0.06, 0.55),
            diffusion: blend(0.25, 0.85),
            blur_radius_dp: blend(10.0, 28.0),
            refraction: blend(10.0, 3.0),
            edge_width_dp: blend(14.0, 8.0),
            dispersion: blend(0.018, 0.0),
            specular: blend(1.0, 0.6),
            saturation: blend(1.5, 1.15),
            chroma_follow: blend(0.45, 0.25),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassQuality {
    L0,
    L1,
    L2,
    L3,
}

impl GlassQuality {
    pub fn lower(self) -> Self {
        match self {
            Self::L0 => Self::L1,
            Self::L1 => Self::L2,
            Self::L2 | Self::L3 => Self::L3,
        }
    }

    pub fn higher(self) -> Self {
        match self {
            Self::L3 => Self::L2,
            Self::L2 => Self::L1,
            Self::L1 => Self::L0,
            Self::L0 => Self::L0,
        }
    }

    pub fn blur_enabled(self) -> bool {
        !matches!(self, Self::L3)
    }

    pub fn refraction_enabled(self) -> bool {
        matches!(self, Self::L0)
    }

    pub fn adaptive_tint_enabled(self) -> bool {
        matches!(self, Self::L0 | Self::L1)
    }

    pub fn for_budget(requested: Self, frame_ms: f32) -> Self {
        if frame_ms > 2.5 {
            requested.lower()
        } else {
            requested
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_gate_presets_interpolate_the_documented_endpoints() {
        let clear = GlassParams::golden_gate(0.0);
        let dark = GlassParams::golden_gate(1.0);
        let middle = GlassParams::golden_gate(0.5);
        assert_eq!(clear.tint_strength, 0.06);
        assert_eq!(dark.tint_strength, 0.55);
        assert!((middle.blur_radius_dp - 19.0).abs() < f32::EPSILON);
        assert_eq!(clear.refraction, 10.0);
        assert_eq!(dark.edge_width_dp, 8.0);
    }
}
