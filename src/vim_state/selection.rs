use crate::storage::{PointRef, Slice2D, SliceStats, SpatialDomain, haversine_km};

use super::{
    StatusLevel, ValueSelectionItem, ValueSpec, ViewerState, VimMode, VisualCommandOrigin, XSecSpec,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridCursor {
    pub i: usize,
    pub j: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridBox {
    pub i_min: usize,
    pub i_max: usize,
    pub j_min: usize,
    pub j_max: usize,
}

impl GridBox {
    pub fn full(width: usize, height: usize) -> Self {
        Self {
            i_min: 0,
            i_max: width.saturating_sub(1),
            j_min: 0,
            j_max: height.saturating_sub(1),
        }
    }

    pub fn single(c: GridCursor) -> Self {
        Self {
            i_min: c.i,
            i_max: c.i,
            j_min: c.j,
            j_max: c.j,
        }
    }

    pub fn from_corners(a: GridCursor, b: GridCursor) -> Self {
        Self {
            i_min: a.i.min(b.i),
            i_max: a.i.max(b.i),
            j_min: a.j.min(b.j),
            j_max: a.j.max(b.j),
        }
    }

    pub fn width(self) -> usize {
        self.i_max.saturating_sub(self.i_min) + 1
    }

    pub fn height(self) -> usize {
        self.j_max.saturating_sub(self.j_min) + 1
    }

    pub fn area(self) -> usize {
        self.width() * self.height()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoBox {
    pub lon_min: f64,
    pub lon_max: f64,
    pub lat_min: f64,
    pub lat_max: f64,
}

impl GeoBox {
    pub fn from_bounds(((lon_min, lon_max), (lat_min, lat_max)): ((f64, f64), (f64, f64))) -> Self {
        let mut b = Self {
            lon_min,
            lon_max,
            lat_min,
            lat_max,
        };
        b.ensure_non_degenerate();
        b
    }

    pub fn padded(mut self, frac: f64) -> Self {
        self.ensure_non_degenerate();
        let dx = (self.lon_max - self.lon_min) * frac;
        let dy = (self.lat_max - self.lat_min) * frac;
        Self {
            lon_min: self.lon_min - dx,
            lon_max: self.lon_max + dx,
            lat_min: self.lat_min - dy,
            lat_max: self.lat_max + dy,
        }
    }

    pub fn aspect_ratio(self) -> f32 {
        let w = (self.lon_max - self.lon_min).abs().max(1e-6);
        let h = (self.lat_max - self.lat_min).abs().max(1e-6);
        (w / h) as f32
    }

    fn ensure_non_degenerate(&mut self) {
        if (self.lon_max - self.lon_min).abs() < 1e-6 {
            self.lon_min -= 0.5;
            self.lon_max += 0.5;
        }
        if (self.lat_max - self.lat_min).abs() < 1e-6 {
            self.lat_min -= 0.5;
            self.lat_max += 0.5;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PointSelection {
    GridBox { region: GridBox, label: String },
    Points {
        indices: Vec<usize>,
        bounds_2d: Option<GridBox>,
        is_contiguous_rect: bool,
        label: String,
    },
}

impl PointSelection {
    pub fn from_grid_box(region: GridBox, label: impl Into<String>) -> Self {
        Self::GridBox {
            region,
            label: label.into(),
        }
    }

    pub fn from_linear_indices(
        indices: Vec<usize>,
        grid_width: usize,
        is_2d: bool,
        label: impl Into<String>,
    ) -> Self {
        let bounds_2d = if is_2d && grid_width > 0 && !indices.is_empty() {
            let mut i_min = usize::MAX;
            let mut i_max = 0;
            let mut j_min = usize::MAX;
            let mut j_max = 0;
            for &idx in &indices {
                let i = idx % grid_width;
                let j = idx / grid_width;
                i_min = i_min.min(i);
                i_max = i_max.max(i);
                j_min = j_min.min(j);
                j_max = j_max.max(j);
            }
            Some(GridBox {
                i_min,
                i_max,
                j_min,
                j_max,
            })
        } else {
            None
        };
        let is_contiguous_rect = bounds_2d.is_some_and(|b| b.area() == indices.len());
        Self::Points {
            indices,
            bounds_2d,
            is_contiguous_rect,
            label: label.into(),
        }
    }

    pub fn count(&self) -> usize {
        match self {
            Self::GridBox { region, .. } => region.area(),
            Self::Points { indices, .. } => indices.len(),
        }
    }

    pub fn summary_label(&self) -> &str {
        match self {
            Self::GridBox { label, .. } | Self::Points { label, .. } => label,
        }
    }

    pub fn bounding_box(&self) -> Option<GridBox> {
        match self {
            Self::GridBox { region, .. } => Some(*region),
            Self::Points { bounds_2d, .. } => *bounds_2d,
        }
    }

    pub fn as_contiguous_box(&self) -> Option<GridBox> {
        match self {
            Self::GridBox { region, .. } => Some(*region),
            Self::Points {
                bounds_2d,
                is_contiguous_rect: true,
                ..
            } => *bounds_2d,
            _ => None,
        }
    }

    pub fn build_mask_u8(&self, width: usize, height: usize) -> Option<Vec<u8>> {
        let Self::Points {
            indices,
            is_contiguous_rect: false,
            ..
        } = self
        else {
            return None;
        };
        let total = width.saturating_mul(height);
        if total == 0 {
            return None;
        }
        let mut mask = vec![0_u8; total];
        for &idx in indices {
            if idx < total {
                mask[idx] = 255;
            }
        }
        Some(mask)
    }

    pub fn compute_stats(&self, slice: &Slice2D) -> SliceStats {
        let mut sample_vals = Vec::with_capacity(self.count().min(slice.data.len()));
        match self {
            Self::GridBox { region, .. } => {
                let j_end = region.j_max.min(slice.height.saturating_sub(1));
                let i_end = region.i_max.min(slice.width.saturating_sub(1));
                for j in region.j_min..=j_end {
                    let row = j * slice.width;
                    for i in region.i_min..=i_end {
                        if let Some(&v) = slice.data.get(row + i) {
                            sample_vals.push(v);
                        }
                    }
                }
            }
            Self::Points { indices, .. } => {
                for &idx in indices {
                    if let Some(&v) = slice.data.get(idx) {
                        sample_vals.push(v);
                    }
                }
            }
        }
        SliceStats::from_slice(&sample_vals)
    }
}

impl ViewerState {
    pub fn set_selection(&mut self, sel: Option<PointSelection>) {
        self.selection = sel;
        self.selection_revision = self.selection_revision.wrapping_add(1);
    }

    pub fn active_selection(&self) -> Option<&PointSelection> {
        self.visual_selection.as_ref().or(self.selection.as_ref())
    }

    pub fn clear_visual_state(&mut self) {
        self.visual_anchor = None;
        self.visual_line_geo = None;
        self.visual_geo_box = None;
        if self.visual_selection.take().is_some() {
            self.selection_revision = self.selection_revision.wrapping_add(1);
        }
    }

    pub fn visual_box(&self) -> Option<GridBox> {
        self.visual_anchor
            .map(|anchor| GridBox::from_corners(anchor, self.cursor))
    }

    pub fn selection_box(&self) -> Option<GridBox> {
        if let Some(b) = self.visual_box() {
            return Some(b);
        }
        self.selection
            .as_ref()
            .and_then(PointSelection::as_contiguous_box)
    }

    pub fn sync_visual_line(&mut self, domain: &SpatialDomain) {
        if self.mode != VimMode::VisualLine {
            return;
        }
        let anchor = self.visual_anchor.unwrap_or(self.cursor);
        let pt_a = if self.is_unstructured {
            PointRef::Point(anchor.i)
        } else {
            PointRef::Grid {
                i: anchor.i,
                j: anchor.j,
            }
        };
        let pt_b = if self.is_unstructured {
            PointRef::Point(self.cursor.i)
        } else {
            PointRef::Grid {
                i: self.cursor.i,
                j: self.cursor.j,
            }
        };
        if let (Some((lo_a, la_a)), Some((lo_b, la_b))) =
            (domain.lon_lat_of(pt_a), domain.lon_lat_of(pt_b))
        {
            self.visual_line_geo = Some(((lo_a, la_a), (lo_b, la_b)));
            let dist_km = haversine_km(lo_a, la_a, lo_b, la_b);
            self.set_status(
                StatusLevel::Info,
                format!(
                    "VISUAL XSEC [{}]: ({:.2}°, {:.2}°) -> ({:.2}°, {:.2}°) [{:.0} km] (h/j/k/l, o=swap, Enter=slice, Esc=cancel)",
                    self.interp_method.name(),
                    lo_a,
                    la_a,
                    lo_b,
                    la_b,
                    dist_km
                ),
            );
        } else {
            self.visual_line_geo = Some((
                (anchor.i as f64, anchor.j as f64),
                (self.cursor.i as f64, self.cursor.j as f64),
            ));
            self.set_status(
                StatusLevel::Info,
                format!(
                    "VISUAL XSEC [{}]: ({},{}) -> ({},{}) (h/j/k/l, o=swap, Enter=slice)",
                    self.interp_method.name(),
                    anchor.i,
                    anchor.j,
                    self.cursor.i,
                    self.cursor.j
                ),
            );
        }
    }

    pub fn commit_visual_line(&mut self, domain: &SpatialDomain) -> XSecSpec {
        let anchor = self.visual_anchor.unwrap_or(self.cursor);
        let same_point = anchor == self.cursor;
        self.sync_visual_line(domain);
        let line_geo = self.visual_line_geo;
        self.mode = VimMode::Normal;
        self.clear_visual_state();
        self.count_prefix = None;
        self.pending_key = None;

        if same_point {
            return XSecSpec::zonal();
        }
        if let Some(((lo_a, la_a), (lo_b, la_b))) = line_geo {
            let has_geo = domain.coordinate_bounds().is_some();
            let (ax_x, ax_y) = if has_geo { ("lon", "lat") } else { ("x", "y") };
            XSecSpec {
                axes: vec![
                    ValueSelectionItem {
                        axis: ax_x.to_string(),
                        spec: ValueSpec::Range {
                            start: Some(format!("{lo_a:.4}")),
                            end: Some(format!("{lo_b:.4}")),
                        },
                    },
                    ValueSelectionItem {
                        axis: ax_y.to_string(),
                        spec: ValueSpec::Range {
                            start: Some(format!("{la_a:.4}")),
                            end: Some(format!("{la_b:.4}")),
                        },
                    },
                ],
                ..Default::default()
            }
        } else {
            XSecSpec::zonal()
        }
    }

    pub fn sync_visual_geo_selection(&mut self, domain: &SpatialDomain) {
        if !self.is_unstructured || self.mode != VimMode::VisualBox {
            return;
        }
        let anchor = self.visual_anchor.unwrap_or(self.cursor);
        let (Some((lon_a, lat_a)), Some((lon_c, lat_c))) = (
            domain.lon_lat_of(PointRef::Point(anchor.i)),
            domain.lon_lat_of(PointRef::Point(self.cursor.i)),
        ) else {
            return;
        };
        if !lon_a.is_finite() || !lat_a.is_finite() || !lon_c.is_finite() || !lat_c.is_finite() {
            return;
        }
        let gb = GeoBox {
            lon_min: lon_a.min(lon_c),
            lon_max: lon_a.max(lon_c),
            lat_min: lat_a.min(lat_c),
            lat_max: lat_a.max(lat_c),
        };
        let mut indices = domain
            .select_points_in_lonlat(Some((gb.lon_min, gb.lon_max)), Some((gb.lat_min, gb.lat_max)));
        if !indices.contains(&anchor.i) {
            indices.push(anchor.i);
        }
        if !indices.contains(&self.cursor.i) {
            indices.push(self.cursor.i);
        }
        let count = indices.len();
        let label = format!(
            "visual lon={:.2}..{:.2} lat={:.2}..{:.2}",
            gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max
        );
        self.visual_geo_box = Some(gb);
        self.visual_selection = Some(PointSelection::from_linear_indices(
            indices,
            self.grid_width,
            false,
            label,
        ));
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.set_status(
            StatusLevel::Info,
            format!(
                "VISUAL BOX: {count} pts | lon=[{:.2}..{:.2}] lat=[{:.2}..{:.2}] (h/j/k/l, o=swap, Enter=keep, :=cmd, z=zoom, s=ts, y=yank)",
                gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max
            ),
        );
    }

    pub fn commit_visual_box(&mut self, domain: Option<&SpatialDomain>, zoom: bool) {
        if self.is_unstructured {
            if let Some(dom) = domain {
                self.sync_visual_geo_selection(dom);
            }
            let raw_box = self.visual_geo_box.take();
            let preview_sel = self.visual_selection.take();
            self.visual_anchor = None;
            self.mode = VimMode::Normal;
            self.count_prefix = None;
            self.pending_key = None;

            if let Some(sel) = preview_sel {
                let count = sel.count();
                let committed = match sel {
                    PointSelection::Points {
                        indices,
                        bounds_2d,
                        is_contiguous_rect,
                        label,
                    } => PointSelection::Points {
                        indices,
                        bounds_2d,
                        is_contiguous_rect,
                        label: label.replacen("visual ", "sel ", 1),
                    },
                    other => other,
                };
                self.set_selection(Some(committed));
                if zoom {
                    if let Some(gb) = raw_box {
                        let span_lon = (gb.lon_max - gb.lon_min).abs();
                        let span_lat = (gb.lat_max - gb.lat_min).abs();
                        let zoomed = if span_lon < 1e-6 && span_lat < 1e-6 {
                            let cur_vp = self
                                .geo_viewport
                                .or(self.full_geo_bounds)
                                .unwrap_or(GeoBox {
                                    lon_min: gb.lon_min - 2.5,
                                    lon_max: gb.lon_max + 2.5,
                                    lat_min: gb.lat_min - 2.5,
                                    lat_max: gb.lat_max + 2.5,
                                });
                            let half_lon =
                                ((cur_vp.lon_max - cur_vp.lon_min) * 0.15).clamp(0.05, 1.0);
                            let half_lat =
                                ((cur_vp.lat_max - cur_vp.lat_min) * 0.15).clamp(0.05, 1.0);
                            GeoBox {
                                lon_min: gb.lon_min - half_lon,
                                lon_max: gb.lon_max + half_lon,
                                lat_min: gb.lat_min - half_lat,
                                lat_max: gb.lat_max + half_lat,
                            }
                        } else {
                            GeoBox::from_bounds((
                                (gb.lon_min, gb.lon_max),
                                (gb.lat_min, gb.lat_max),
                            ))
                            .padded(0.06)
                        };
                        self.geo_viewport = Some(zoomed);
                        self.set_status(
                            StatusLevel::Info,
                            format!(
                                "Zoomed to {count} pts (lon=[{:.2}..{:.2}] lat=[{:.2}..{:.2}]; Esc clears sel)",
                                zoomed.lon_min, zoomed.lon_max, zoomed.lat_min, zoomed.lat_max
                            ),
                        );
                    }
                } else if let Some(gb) = raw_box {
                    self.set_status(
                        StatusLevel::Info,
                        format!(
                            "Selected {count} pts in lon=[{:.2}..{:.2}] lat=[{:.2}..{:.2}] (z=zoom, :i @sel, Esc=clear)",
                            gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max
                        ),
                    );
                } else {
                    self.set_status(
                        StatusLevel::Info,
                        format!(
                            "Selected {count} pts (press 'z' to zoom, ':i @sel' for stats, Esc to clear)"
                        ),
                    );
                }
            } else {
                self.selection_revision = self.selection_revision.wrapping_add(1);
            }
            return;
        }

        if let Some(b) = self.visual_box() {
            let label = format!(
                "visual x={}:{} y={}:{}",
                b.i_min,
                b.i_max + 1,
                b.j_min,
                b.j_max + 1
            );
            let sel = PointSelection::from_grid_box(b, label);
            let count = sel.count();
            self.set_selection(Some(sel));
            if zoom {
                self.viewport = b;
                self.cursor.i = self.cursor.i.clamp(b.i_min, b.i_max);
                self.cursor.j = self.cursor.j.clamp(b.j_min, b.j_max);
                self.set_status(
                    StatusLevel::Info,
                    format!(
                        "Zoomed to {count} pts i=[{}..{}] j=[{}..{}] (Esc clears sel)",
                        b.i_min, b.i_max, b.j_min, b.j_max
                    ),
                );
            } else {
                self.set_status(
                    StatusLevel::Info,
                    format!(
                        "Selected {count} pts (z=zoom, :i @sel, :ts, :w out.csv, Esc=clear)"
                    ),
                );
            }
        }
        self.mode = VimMode::Normal;
        self.visual_anchor = None;
        self.count_prefix = None;
        self.pending_key = None;
    }

    pub fn enter_command_from_visual(&mut self, domain: Option<&SpatialDomain>) {
        match self.mode {
            VimMode::VisualBox => {
                let prev_selection = self.selection.clone();
                self.commit_visual_box(domain, false);
                let count = self.selection.as_ref().map_or(0, PointSelection::count);
                self.visual_cmd_origin = Some(VisualCommandOrigin::Box { prev_selection });
                self.mode = VimMode::Command;
                self.cmdline_buffer.clear();
                self.history_cursor = None;
                self.set_status(
                    StatusLevel::Info,
                    format!(
                        "VISUAL -> : ({count} pts selected — try zoom, ts, i @sel, w out.csv, w !cmd; Esc restores)"
                    ),
                );
            }
            VimMode::VisualTime => {
                let prev_ts_selection = self.ts_selection;
                if let Some((t0, t1)) = self.active_ts_selection() {
                    self.ts_selection = Some((t0, t1));
                }
                self.ts_visual_anchor = None;
                self.count_prefix = None;
                self.pending_key = None;
                self.visual_cmd_origin = Some(VisualCommandOrigin::Time { prev_ts_selection });
                self.mode = VimMode::Command;
                self.cmdline_buffer.clear();
                self.history_cursor = None;
                self.set_status(
                    StatusLevel::Info,
                    "VISUAL TIME -> : (try zoom, w ts.csv, w !cmd; Esc restores)",
                );
            }
            VimMode::VisualLine => {
                if let Some(dom) = domain {
                    self.sync_visual_line(dom);
                }
                let anchor = self.visual_anchor.unwrap_or(self.cursor);
                let line_geo = self.visual_line_geo;
                let has_geo = domain.and_then(SpatialDomain::coordinate_bounds).is_some();
                self.clear_visual_state();
                self.count_prefix = None;
                self.pending_key = None;
                self.visual_cmd_origin = Some(VisualCommandOrigin::Line);
                self.mode = VimMode::Command;
                self.history_cursor = None;
                if anchor != self.cursor
                    && let Some(((lo_a, la_a), (lo_b, la_b))) = line_geo
                {
                    if has_geo {
                        self.cmdline_buffer = format!(
                            "xsec lon={lo_a:.3}..{lo_b:.3} lat={la_a:.3}..{la_b:.3} "
                        );
                    } else {
                        self.cmdline_buffer = format!(
                            "xsec x={}..{} y={}..{} ",
                            anchor.i, self.cursor.i, anchor.j, self.cursor.j
                        );
                    }
                } else {
                    self.cmdline_buffer = "xsec ".to_string();
                }
                self.set_status(
                    StatusLevel::Info,
                    "VISUAL LINE -> :xsec (append v=t, n=256, interp=bicubic, or | w xsec.csv; Enter runs)",
                );
            }
            _ => {
                self.mode = VimMode::Command;
                self.cmdline_buffer.clear();
                self.history_cursor = None;
            }
        }
    }

    pub(crate) fn restore_visual_cmd_origin(&mut self) {
        if let Some(origin) = self.visual_cmd_origin.take() {
            match origin {
                VisualCommandOrigin::Box { prev_selection } => {
                    self.set_selection(prev_selection);
                    self.set_status(
                        StatusLevel::Info,
                        "Command cancelled (prior selection restored)",
                    );
                }
                VisualCommandOrigin::Time { prev_ts_selection } => {
                    self.ts_selection = prev_ts_selection;
                    self.set_status(
                        StatusLevel::Info,
                        "Command cancelled (prior time range restored)",
                    );
                }
                VisualCommandOrigin::Line => {
                    self.set_status(StatusLevel::Info, "Command cancelled");
                }
            }
        }
    }

    pub fn zoom_to_selection(&mut self, domain: Option<&SpatialDomain>) -> Result<(), String> {
        if self.is_unstructured {
            let Some(sel) = self.active_selection() else {
                return Err(
                    "no active PointSelection to zoom (use :sel, :isel, or 'v')".to_string()
                );
            };
            let Some(dom) = domain else {
                return Err("spatial domain unavailable for unstructured zoom".to_string());
            };
            let indices: Vec<usize> = match sel {
                PointSelection::Points { indices, .. } => indices.clone(),
                PointSelection::GridBox { region, .. } => (region.i_min..=region.i_max).collect(),
            };
            let mut lon_min = f64::INFINITY;
            let mut lon_max = f64::NEG_INFINITY;
            let mut lat_min = f64::INFINITY;
            let mut lat_max = f64::NEG_INFINITY;
            let mut first_pt = None;
            for idx in indices {
                if let Some((lo, la)) = dom.lon_lat_of(PointRef::Point(idx))
                    && lo.is_finite()
                    && la.is_finite()
                {
                    lon_min = lon_min.min(lo);
                    lon_max = lon_max.max(lo);
                    lat_min = lat_min.min(la);
                    lat_max = lat_max.max(la);
                    first_pt.get_or_insert(idx);
                }
            }
            if !lon_min.is_finite() || !lat_min.is_finite() {
                return Err("selected points have no finite coordinates to zoom".to_string());
            }
            let gb = GeoBox::from_bounds(((lon_min, lon_max), (lat_min, lat_max))).padded(0.06);
            self.geo_viewport = Some(gb);
            if let Some(idx) = first_pt {
                self.cursor = GridCursor { i: idx, j: 0 };
            }
            self.set_status(
                StatusLevel::Info,
                format!(
                    "Zoomed to lon=[{:.2}..{:.2}] lat=[{:.2}..{:.2}]",
                    gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max
                ),
            );
            return Ok(());
        }

        let Some(b) = self
            .visual_box()
            .or_else(|| self.selection.as_ref().and_then(PointSelection::bounding_box))
        else {
            return Err("no active PointSelection to zoom (use :sel, :isel, or 'v')".to_string());
        };
        self.viewport = b;
        self.cursor.i = self.cursor.i.clamp(b.i_min, b.i_max);
        self.cursor.j = self.cursor.j.clamp(b.j_min, b.j_max);
        self.set_status(
            StatusLevel::Info,
            format!(
                "Zoomed to i=[{}..{}] j=[{}..{}]",
                b.i_min, b.i_max, b.j_min, b.j_max
            ),
        );
        Ok(())
    }
}
