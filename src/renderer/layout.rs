use crate::vim_state::AspectMode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn is_valid(self) -> bool {
        self.w >= 1.0 && self.h >= 1.0
    }

    pub fn inset(self, pad: f32) -> Self {
        let w = (self.w - 2.0 * pad).max(1.0);
        let h = (self.h - 2.0 * pad).max(1.0);
        Self {
            x: self.x + (self.w - w) * 0.5,
            y: self.y + (self.h - h) * 0.5,
            w,
            h,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowLayout {
    pub surface_w: u32,
    pub surface_h: u32,
    pub scale_factor: f32,
    pub canvas_bounds: Rect,
    pub map_rect: Rect,
    pub split_divider: Option<Rect>,
    pub secondary_panel: Option<Rect>,
    pub secondary_header: Option<Rect>,
    pub secondary_plot_rect: Option<Rect>,
    pub colorbar_panel: Rect,
    pub colorbar_bar: Rect,
    pub nan_chip: Rect,
    pub status_bar: Rect,
    pub cmdline_bar: Rect,
}

impl WindowLayout {
    pub fn compute(
        surface_w: u32,
        surface_h: u32,
        scale_factor: f32,
        vp_grid_w: usize,
        vp_grid_h: usize,
        aspect_mode: AspectMode,
    ) -> Self {
        Self::compute_with_split(
            surface_w,
            surface_h,
            scale_factor,
            vp_grid_w,
            vp_grid_h,
            aspect_mode,
            false,
            1.0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_with_split(
        surface_w: u32,
        surface_h: u32,
        scale_factor: f32,
        vp_grid_w: usize,
        vp_grid_h: usize,
        aspect_mode: AspectMode,
        has_split: bool,
        split_ratio: f32,
    ) -> Self {
        let sw = (surface_w.max(1)) as f32;
        let sh = (surface_h.max(1)) as f32;
        let s = scale_factor.clamp(0.75, 4.0);

        let status_h = (26.0 * s).min(sh * 0.14).round();
        let cmdline_h = (24.0 * s).min(sh * 0.14).round();
        let bottom_h = status_h + cmdline_h;
        let content_h = (sh - bottom_h).max(1.0);

        let colorbar_panel_w = (112.0 * s).min(sw * 0.28).round();
        let canvas_w = (sw - colorbar_panel_w).max(1.0);

        let (canvas_bounds, split_divider, secondary_panel, secondary_header, secondary_plot_rect) =
            if has_split && content_h >= 120.0 * s {
                let ratio = split_ratio.clamp(0.22, 0.78);
                let div_h = (2.0 * s).round().max(2.0);
                let primary_h = ((content_h - div_h) * ratio).round().max(48.0 * s);
                let sec_y = primary_h + div_h;
                let sec_h = (content_h - sec_y).max(48.0 * s);

                let header_h = (22.0 * s).min(sec_h * 0.24).round();
                let left_gutter = (96.0 * s).min(canvas_w * 0.22).round();
                let right_gutter = (16.0 * s).min(canvas_w * 0.08).round();
                let top_pad = (10.0 * s).round();
                let bottom_gutter = (24.0 * s).min(sec_h * 0.22).round();

                let plot_x = left_gutter;
                let plot_y = sec_y + header_h + top_pad;
                let plot_w = (canvas_w - left_gutter - right_gutter).max(16.0).round();
                let plot_h = (sec_h - header_h - top_pad - bottom_gutter)
                    .max(16.0)
                    .round();

                (
                    Rect::new(0.0, 0.0, canvas_w, primary_h),
                    Some(Rect::new(0.0, primary_h, canvas_w, div_h)),
                    Some(Rect::new(0.0, sec_y, canvas_w, sec_h)),
                    Some(Rect::new(0.0, sec_y, canvas_w, header_h)),
                    Some(Rect::new(plot_x, plot_y, plot_w, plot_h)),
                )
            } else {
                (
                    Rect::new(0.0, 0.0, canvas_w, content_h),
                    None,
                    None,
                    None,
                    None,
                )
            };

        let colorbar_panel = Rect::new(canvas_w, 0.0, colorbar_panel_w, content_h);
        let status_bar = Rect::new(0.0, content_h, sw, status_h);
        let cmdline_bar = Rect::new(
            0.0,
            content_h + status_h,
            sw,
            (sh - content_h - status_h).max(1.0),
        );

        let margin = (10.0 * s)
            .min(canvas_bounds.w * 0.05)
            .min(canvas_bounds.h * 0.05)
            .round();
        let inner = canvas_bounds.inset(margin);

        let map_rect = match aspect_mode {
            AspectMode::FillCanvas => Rect::new(
                inner.x.round(),
                inner.y.round(),
                inner.w.round().max(1.0),
                inner.h.round().max(1.0),
            ),
            AspectMode::FitGrid => {
                let grid_aspect = (vp_grid_w.max(1) as f32) / (vp_grid_h.max(1) as f32);
                let box_aspect = inner.w / inner.h.max(1.0);
                let (mw, mh) = if box_aspect > grid_aspect {
                    let h = inner.h;
                    let w = (h * grid_aspect).min(inner.w);
                    (w, h)
                } else {
                    let w = inner.w;
                    let h = (w / grid_aspect).min(inner.h);
                    (w, h)
                };
                let mx = inner.x + (inner.w - mw) * 0.5;
                let my = inner.y + (inner.h - mh) * 0.5;
                Rect::new(mx.round(), my.round(), mw.round().max(1.0), mh.round().max(1.0))
            }
        };

        let cb_top_pad = (44.0 * s).min(content_h * 0.22).round();
        let cb_bot_pad = (38.0 * s).min(content_h * 0.20).round();
        let cb_x = (colorbar_panel.x + 12.0 * s).round();
        let cb_w = (16.0 * s).min(colorbar_panel.w * 0.25).round().max(4.0);
        let cb_h = (content_h - cb_top_pad - cb_bot_pad).max(16.0).round();
        let colorbar_bar = Rect::new(cb_x, cb_top_pad, cb_w, cb_h);

        let chip_y = (colorbar_bar.bottom() + 14.0 * s)
            .min(colorbar_panel.bottom() - 16.0 * s)
            .max(colorbar_bar.bottom() + 4.0)
            .round();
        let nan_chip = Rect::new(cb_x, chip_y, cb_w, (12.0 * s).round().max(6.0));

        Self {
            surface_w,
            surface_h,
            scale_factor: s,
            canvas_bounds,
            map_rect,
            split_divider,
            secondary_panel,
            secondary_header,
            secondary_plot_rect,
            colorbar_panel,
            colorbar_bar,
            nan_chip,
            status_bar,
            cmdline_bar,
        }
    }

    pub fn compute_text_pane_capacity(
        surface_w: u32,
        surface_h: u32,
        scale_factor: f32,
        split_ratio: f32,
    ) -> (usize, usize) {
        let sw = (surface_w.max(1)) as f32;
        let sh = (surface_h.max(1)) as f32;
        let s = scale_factor.clamp(0.75, 4.0);
        let status_h = (26.0 * s).min(sh * 0.14).round();
        let cmdline_h = (24.0 * s).min(sh * 0.14).round();
        let content_h = (sh - status_h - cmdline_h).max(1.0);
        let colorbar_panel_w = (112.0 * s).min(sw * 0.28).round();
        let canvas_w = (sw - colorbar_panel_w).max(1.0);

        if content_h < 120.0 * s {
            return (12, 80);
        }
        let ratio = split_ratio.clamp(0.22, 0.78);
        let div_h = (2.0 * s).round().max(2.0);
        let primary_h = ((content_h - div_h) * ratio).round().max(48.0 * s);
        let sec_h = (content_h - (primary_h + div_h)).max(48.0 * s);
        let header_h = (22.0 * s).min(sec_h * 0.24).round();
        let body_h = (sec_h - header_h).max(16.0);

        let font_px = (12.5 * s).round();
        let line_h = (font_px * 1.24).max(16.0 * s).round();
        let pad_y = (6.0 * s).round();
        let pad_x = (12.0 * s).round();
        let sb_gutter = (12.0 * s).round();

        let rows = ((body_h - 2.0 * pad_y) / line_h).floor().max(1.0) as usize;
        let approx_char_w = (font_px * 0.63).max(4.0);
        let cols = (((canvas_w - 2.0 * pad_x - sb_gutter).max(40.0)) / approx_char_w)
            .floor()
            .max(20.0) as usize;
        (rows, cols)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_grid_preserves_aspect_ratio_and_non_overlapping_bars() {
        let layout = WindowLayout::compute(2240, 1560, 2.0, 128, 96, AspectMode::FitGrid);

        assert!((layout.canvas_bounds.right() - layout.colorbar_panel.x).abs() < 1e-3);
        assert!((layout.canvas_bounds.bottom() - layout.status_bar.y).abs() < 1e-3);
        assert!((layout.status_bar.bottom() - layout.cmdline_bar.y).abs() < 1e-3);
        assert!((layout.cmdline_bar.bottom() - 1560.0).abs() < 1e-3);

        assert!(layout.map_rect.x >= layout.canvas_bounds.x);
        assert!(layout.map_rect.right() <= layout.canvas_bounds.right());
        assert!(layout.map_rect.y >= layout.canvas_bounds.y);
        assert!(layout.map_rect.bottom() <= layout.canvas_bounds.bottom());
        let ratio = layout.map_rect.w / layout.map_rect.h;
        assert!((ratio - (128.0 / 96.0)).abs() < 0.02);
    }

    #[test]
    fn fill_canvas_stretches_to_padded_canvas_bounds() {
        let fit = WindowLayout::compute(2000, 1000, 2.0, 64, 96, AspectMode::FitGrid);
        let fill = WindowLayout::compute(2000, 1000, 2.0, 64, 96, AspectMode::FillCanvas);
        assert!(fill.map_rect.w > fit.map_rect.w);
    }

    #[test]
    fn split_layout_allocates_non_overlapping_primary_and_secondary_panes() {
        let layout = WindowLayout::compute_with_split(
            2240,
            1560,
            2.0,
            128,
            96,
            AspectMode::FitGrid,
            true,
            0.58,
        );
        let div = layout.split_divider.expect("split divider");
        let sec = layout.secondary_panel.expect("secondary panel");
        let hdr = layout.secondary_header.expect("secondary header");
        let plot = layout.secondary_plot_rect.expect("secondary plot");

        assert!((layout.canvas_bounds.bottom() - div.y).abs() < 1e-3);
        assert!((div.bottom() - sec.y).abs() < 1e-3);
        assert!((sec.bottom() - layout.status_bar.y).abs() < 1e-3);
        assert!(hdr.y >= sec.y && hdr.bottom() <= plot.y);
        assert!(plot.x > sec.x && plot.right() < sec.right());
        assert!(plot.bottom() < sec.bottom());
        assert!(layout.map_rect.bottom() <= layout.canvas_bounds.bottom());
    }
}
