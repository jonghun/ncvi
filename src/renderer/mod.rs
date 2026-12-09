// Layer 5 (renderer): depends only on crate::storage and crate::vim_state.

pub mod colormap;
pub mod geo_overlay;
pub mod gpu;
pub mod hud;
pub mod layout;
pub mod points;
pub mod text;
pub mod ui;

use thiserror::Error;

pub use colormap::{LUT_WIDTH, build_lut_rgba8};
pub use geo_overlay::{GeoOverlayCache, domain_has_valid_geography};
pub use gpu::{ShaderUniforms, WgpuRenderer};
pub use hud::{HudSnapshot, MapTransectOverlay, XSecHudInfo, format_compact_value};
pub use layout::{Rect, WindowLayout};
pub use points::{PointCloudRenderer, PointInstance};
pub use text::GlyphAtlas;
pub use ui::UiOverlayRenderer;

#[derive(Debug, Error)]
pub enum RendererError {
    #[error("failed to create native window surface: {0}")]
    SurfaceCreate(String),

    #[error("no compatible Metal/GPU adapter found: {0}")]
    AdapterNotFound(String),

    #[error("failed to create logical GPU device: {0}")]
    DeviceCreate(String),

    #[error("surface configuration is unsupported by the chosen GPU adapter")]
    SurfaceUnsupported,

    #[error("failed to acquire swapchain frame: {0}")]
    SurfaceAcquire(String),
}
