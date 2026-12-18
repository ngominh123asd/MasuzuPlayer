use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub window_radius: f32,
    pub title_bar_height: f32,
    pub hud_height: f32,
    pub hud_radius: f32,
    pub hud_side_margin: f32,
    pub hud_bottom_margin: f32,
    pub hud_width_min: f32,
    pub hud_width_max: f32,
    pub hud_width_ratio: f32,
    pub hud_tint: [f32; 4],
    pub timeline_track: [f32; 4],
    pub volume_track: [f32; 4],
    pub tl_diameter: f32,
    pub tl_spacing: f32,
    pub tl_left: f32,
    pub volume_slider_width: f32,
    pub volume_thumb_size: f32,
    pub scrubber_height: f32,
    pub scrubber_hover_height: f32,
    pub scrubber_thumb_size: f32,
    pub scrubber_thumb_hover_size: f32,
    pub hud_hide_delay: f32,
    pub hud_enter: f32,
    pub hud_exit: f32,
    pub reduced_motion: f32,
    pub icon_primary: f32,
    pub icon_secondary: f32,
    pub time_font_size: f32,
    pub glass_edge_alpha: f32,
    pub glass: GlassTokens,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct GlassTokens {
    pub tint: [f32; 2],
    pub diffusion: [f32; 2],
    pub blur: [f32; 2],
    pub refraction: [f32; 2],
    pub edge: [f32; 2],
    pub specular: [f32; 2],
    pub saturation: [f32; 2],
    pub chroma: [f32; 2],
}

impl Default for Tokens {
    fn default() -> Self {
        Self {
            window_radius: 10.0,
            title_bar_height: 28.0,
            hud_height: 76.0,
            hud_radius: 18.0,
            hud_side_margin: 16.0,
            hud_bottom_margin: 24.0,
            hud_width_min: 340.0,
            hud_width_max: 480.0,
            hud_width_ratio: 0.78,
            hud_tint: [0.11, 0.11, 0.125, 0.74],
            timeline_track: [0.55, 0.55, 0.58, 0.24],
            volume_track: [0.55, 0.55, 0.58, 0.24],
            tl_diameter: 12.0,
            tl_spacing: 20.0,
            tl_left: 12.0,
            volume_slider_width: 84.0,
            volume_thumb_size: 12.2,
            scrubber_height: 4.0,
            scrubber_hover_height: 5.0,
            scrubber_thumb_size: 12.2,
            scrubber_thumb_hover_size: 13.6,
            hud_hide_delay: 3.0,
            hud_enter: 0.15,
            hud_exit: 0.4,
            reduced_motion: 0.1,
            icon_primary: 20.0,
            icon_secondary: 16.0,
            time_font_size: 11.0,
            glass_edge_alpha: 0.16,
            glass: GlassTokens::default(),
        }
    }
}

impl Default for GlassTokens {
    fn default() -> Self {
        Self {
            tint: [0.06, 0.55],
            diffusion: [0.25, 0.85],
            blur: [10.0, 28.0],
            refraction: [10.0, 3.0],
            edge: [14.0, 8.0],
            specular: [1.0, 0.6],
            saturation: [1.5, 1.15],
            chroma: [0.45, 0.25],
        }
    }
}

impl Tokens {
    pub fn from_toml(source: &str) -> Self {
        toml::from_str(source).unwrap_or_default()
    }

    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|source| toml::from_str(&source).ok())
            .unwrap_or_default()
    }

    pub fn hud_width(&self, window_width: f32) -> f32 {
        (window_width * self.hud_width_ratio).clamp(
            self.hud_width_min.min(window_width),
            self.hud_width_max.min(window_width),
        )
    }
}
