//! Rendering primitives shared by the application. The final compositor is
//! intentionally kept behind this crate so the player state never depends on
//! GPU details.

pub mod gdi_window;
pub mod glass;
pub mod layout;
pub mod player_window;

pub use gdi_window::{GdiPopupSurface, GdiRenderer};
pub use glass::{GlassRuntime, QualityHysteresis};
pub use masuzu_core::glass::{GlassParams, GlassQuality};
pub use player_window::{PlayerWindow, PopupSurface};

pub const GLASS_SHADER: &str = include_str!("shaders/glass.wgsl");
