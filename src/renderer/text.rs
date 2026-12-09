use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use fontdue::{Font, FontSettings};

const EMBEDDED_FALLBACK_FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSansMono.ttf");

pub const ATLAS_WIDTH: u32 = 1024;
pub const ATLAS_HEIGHT: u32 = 512;

#[derive(Debug, Clone, Copy)]
pub struct CachedGlyph {
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
    pub width: f32,
    pub height: f32,
    pub xmin: f32,
    pub ymin: f32,
    pub advance_width: f32,
}

pub struct GlyphAtlas {
    font: Option<Font>,
    font_name: String,
    font_px: f32,
    ascent: f32,
    descent: f32,
    line_height: f32,
    pixels: Vec<u8>,
    glyphs: HashMap<char, CachedGlyph>,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    dirty: bool,
}

impl GlyphAtlas {
    pub fn new(font_px: f32) -> Self {
        let (font, font_name) = load_system_monospace_font();
        let mut atlas = Self {
            font,
            font_name,
            font_px: font_px.max(8.0),
            ascent: font_px * 0.8,
            descent: -font_px * 0.2,
            line_height: font_px * 1.25,
            pixels: vec![0_u8; (ATLAS_WIDTH * ATLAS_HEIGHT) as usize],
            glyphs: HashMap::with_capacity(160),
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            dirty: true,
        };
        atlas.recompute_line_metrics();
        atlas.prewarm_common_chars();
        atlas
    }

    pub fn font_name(&self) -> &str {
        &self.font_name
    }

    pub fn font_px(&self) -> f32 {
        self.font_px
    }

    pub fn ascent(&self) -> f32 {
        self.ascent
    }

    pub fn descent(&self) -> f32 {
        self.descent
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    pub fn set_font_px(&mut self, font_px: f32) {
        let clamped = font_px.clamp(8.0, 64.0);
        if (clamped - self.font_px).abs() < 0.5 {
            return;
        }
        self.font_px = clamped;
        self.pixels.fill(0);
        self.glyphs.clear();
        self.cursor_x = 1;
        self.cursor_y = 1;
        self.row_height = 0;
        self.dirty = true;
        self.recompute_line_metrics();
        self.prewarm_common_chars();
    }

    pub fn take_dirty_pixels(&mut self) -> Option<&[u8]> {
        if self.dirty {
            self.dirty = false;
            Some(&self.pixels)
        } else {
            None
        }
    }

    pub fn glyph(&mut self, ch: char) -> CachedGlyph {
        if let Some(&g) = self.glyphs.get(&ch) {
            return g;
        }
        let g = self.rasterize_and_pack(ch);
        self.glyphs.insert(ch, g);
        g
    }

    pub fn measure_text(&mut self, text: &str) -> f32 {
        let mut width = 0.0;
        for ch in text.chars() {
            width += self.glyph(ch).advance_width;
        }
        width
    }

    pub fn centered_baseline_y(&self, rect_top: f32, rect_height: f32) -> f32 {
        (rect_top + (rect_height + self.ascent + self.descent) * 0.5).round()
    }

    fn recompute_line_metrics(&mut self) {
        if let Some(ref font) = self.font
            && let Some(lm) = font.horizontal_line_metrics(self.font_px)
        {
            self.ascent = lm.ascent;
            self.descent = lm.descent;
            self.line_height = lm.new_line_size.max(self.font_px);
            return;
        }
        self.ascent = self.font_px * 0.8;
        self.descent = -self.font_px * 0.2;
        self.line_height = self.font_px * 1.25;
    }

    fn prewarm_common_chars(&mut self) {
        for code in 32_u8..=126_u8 {
            self.glyph(code as char);
        }
        for ch in ['°', '±', '×', '·', '→', 'μ', '…', '█'] {
            self.glyph(ch);
        }
    }

    fn rasterize_and_pack(&mut self, ch: char) -> CachedGlyph {
        let Some(ref font) = self.font else {
            return CachedGlyph {
                uv_min: [0.0, 0.0],
                uv_max: [0.0, 0.0],
                width: 0.0,
                height: 0.0,
                xmin: 0.0,
                ymin: 0.0,
                advance_width: self.font_px * 0.6,
            };
        };

        let (metrics, bitmap) = font.rasterize(ch, self.font_px);
        let gw = metrics.width as u32;
        let gh = metrics.height as u32;

        if gw == 0 || gh == 0 {
            return CachedGlyph {
                uv_min: [0.0, 0.0],
                uv_max: [0.0, 0.0],
                width: 0.0,
                height: 0.0,
                xmin: metrics.xmin as f32,
                ymin: metrics.ymin as f32,
                advance_width: metrics.advance_width,
            };
        }

        if self.cursor_x + gw + 1 >= ATLAS_WIDTH {
            self.cursor_x = 1;
            self.cursor_y = self.cursor_y.saturating_add(self.row_height + 1);
            self.row_height = 0;
        }

        if self.cursor_y + gh + 1 >= ATLAS_HEIGHT {
            return CachedGlyph {
                uv_min: [0.0, 0.0],
                uv_max: [0.0, 0.0],
                width: 0.0,
                height: 0.0,
                xmin: metrics.xmin as f32,
                ymin: metrics.ymin as f32,
                advance_width: metrics.advance_width,
            };
        }

        let px = self.cursor_x;
        let py = self.cursor_y;
        for row in 0..gh {
            let src_start = (row * gw) as usize;
            let dst_start = ((py + row) * ATLAS_WIDTH + px) as usize;
            self.pixels[dst_start..dst_start + gw as usize]
                .copy_from_slice(&bitmap[src_start..src_start + gw as usize]);
        }

        self.cursor_x += gw + 1;
        self.row_height = self.row_height.max(gh);
        self.dirty = true;

        let inv_w = 1.0 / (ATLAS_WIDTH as f32);
        let inv_h = 1.0 / (ATLAS_HEIGHT as f32);
        CachedGlyph {
            uv_min: [(px as f32) * inv_w, (py as f32) * inv_h],
            uv_max: [((px + gw) as f32) * inv_w, ((py + gh) as f32) * inv_h],
            width: gw as f32,
            height: gh as f32,
            xmin: metrics.xmin as f32,
            ymin: metrics.ymin as f32,
            advance_width: metrics.advance_width,
        }
    }
}

/// Probe OS-specific system monospace fonts, falling back to the embedded DejaVu Sans Mono font.
fn load_system_monospace_font() -> (Option<Font>, String) {
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        candidates.extend([
            ("SF Mono", PathBuf::from("/System/Library/Fonts/SFNSMono.ttf")),
            ("Menlo", PathBuf::from("/System/Library/Fonts/Menlo.ttc")),
            ("Monaco", PathBuf::from("/System/Library/Fonts/Monaco.ttf")),
            (
                "Courier New",
                PathBuf::from("/System/Library/Fonts/Supplemental/Courier New.ttf"),
            ),
        ]);
    }

    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let fonts_dir = windir.join("Fonts");
        if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push((
                "Cascadia Mono (user)",
                local_appdata
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts")
                    .join("CascadiaMono.ttf"),
            ));
        }
        candidates.extend([
            ("Cascadia Mono", fonts_dir.join("CascadiaMono.ttf")),
            ("Consolas", fonts_dir.join("consola.ttf")),
            ("Lucida Console", fonts_dir.join("lucon.ttf")),
            ("Courier New", fonts_dir.join("cour.ttf")),
        ]);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        candidates.extend([
            (
                "DejaVu Sans Mono",
                PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
            ),
            (
                "Liberation Mono",
                PathBuf::from("/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf"),
            ),
            (
                "DejaVu Sans Mono",
                PathBuf::from("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf"),
            ),
            (
                "DejaVu Sans Mono",
                PathBuf::from("/usr/share/fonts/TTF/DejaVuSansMono.ttf"),
            ),
        ]);
    }

    let settings = FontSettings {
        collection_index: 0,
        scale: 40.0,
        load_substitutions: true,
    };

    for (label, path) in candidates {
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(font) = Font::from_bytes(bytes, settings) else {
            continue;
        };
        let (m, bmp) = font.rasterize('A', 24.0);
        if m.width > 0 && m.height > 0 && bmp.iter().any(|&v| v > 0) {
            tracing::info!("Loaded HUD monospace font: {label} ({})", path.display());
            return (Some(font), label.to_string());
        }
    }

    if let Ok(font) = Font::from_bytes(EMBEDDED_FALLBACK_FONT, settings) {
        let (m, bmp) = font.rasterize('A', 24.0);
        if m.width > 0 && m.height > 0 && bmp.iter().any(|&v| v > 0) {
            tracing::info!("Loaded embedded fallback HUD monospace font: DejaVu Sans Mono");
            return (Some(font), "DejaVu Sans Mono (embedded)".to_string());
        }
    }

    tracing::warn!("No system or embedded monospace font found; GPU HUD text will be blank");
    (None, "none".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_macos_monospace_font_and_rasterizes_ascii_and_degree() {
        let mut atlas = GlyphAtlas::new(26.0);
        assert_ne!(atlas.font_name(), "none");
        let a = atlas.glyph('A');
        assert!(a.width > 0.0 && a.height > 0.0);
        assert!(a.advance_width > 0.0);
        let deg = atlas.glyph('°');
        assert!(deg.advance_width > 0.0);
        assert!(atlas.take_dirty_pixels().is_some());
        assert!(atlas.take_dirty_pixels().is_none());
    }

    #[test]
    fn embedded_fallback_font_rasterizes_ascii_and_scientific_symbols() {
        let settings = FontSettings {
            collection_index: 0,
            scale: 40.0,
            load_substitutions: true,
        };
        let font = Font::from_bytes(EMBEDDED_FALLBACK_FONT, settings)
            .expect("embedded DejaVuSansMono.ttf must parse cleanly");
        for ch in ['A', '°', '±', '×', '·', '→', 'μ', '…', '█'] {
            let (metrics, bitmap) = font.rasterize(ch, 24.0);
            assert!(
                metrics.advance_width > 0.0,
                "embedded font missing advance width for '{ch}'"
            );
            assert!(
                metrics.width > 0 && metrics.height > 0 && bitmap.iter().any(|&v| v > 0),
                "embedded font failed to rasterize '{ch}'"
            );
        }
    }
}
