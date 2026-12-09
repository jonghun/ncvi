use crate::descriptor::LogicalAxis;
use crate::storage::{DatasetMetadata, Slice2D, SliceStats, SpatialDomain};
use crate::vim_state::{
    AspectMode, CoastlineMode, FocusedPane, GeoBox, GridBox, InfoPanel, PendingKey,
    PointSelection, ProbeInfo, StatusMessage, TimeSeriesData, ViewerState, VimMode, XSecXAxisKind,
};

#[derive(Debug, Clone, Copy)]
pub struct MapTransectOverlay {
    pub a_uv: (f32, f32),
    pub b_uv: (f32, f32),
    pub active_uv: Option<(f32, f32)>,
    pub is_live_drag: bool,
}

#[derive(Debug, Clone)]
pub struct XSecHudInfo {
    pub title: String,
    pub subtitle: String,
    pub units: Option<String>,
    pub vertical_axis: LogicalAxis,
    pub width: usize,
    pub height: usize,
    pub x_coords: Vec<f64>,
    pub x_axis_kind: XSecXAxisKind,
    pub x_axis_label: String,
    pub x_labels: Option<Vec<String>>,
    pub z_coords: Vec<f64>,
    pub z_units: Option<String>,
    pub y_labels: Option<Vec<String>>,
    pub flip_z: bool,
    pub active_x_index: Option<usize>,
    pub active_geo_coord: Option<(f64, f64)>,
    pub z_index: usize,
    pub probe_value: Option<f32>,
    pub vmin: f32,
    pub vmax: f32,
}

#[derive(Debug, Clone)]
pub struct HudSnapshot {
    pub dataset_label: String,
    pub mode: VimMode,
    pub field_label: String,
    pub units: Option<String>,
    pub t_index: usize,
    pub t_len: usize,
    pub t_coord: Option<f64>,
    pub t_label: Option<String>,
    pub z_index: usize,
    pub z_len: usize,
    pub z_coord: Option<f64>,
    pub z_units: Option<String>,
    pub e_index: usize,
    pub e_len: usize,
    pub e_label: Option<String>,
    pub buffer_tag: Option<String>,
    pub probe: ProbeInfo,
    pub stats: SliceStats,
    pub vmin: f32,
    pub vmax: f32,
    pub scale_locked: bool,
    pub aspect_mode: AspectMode,
    pub coastline_mode: CoastlineMode,
    pub show_graticule: bool,
    pub viewport: GridBox,
    pub geo_viewport: Option<GeoBox>,
    pub full_geo_bounds: Option<GeoBox>,
    pub y_descending: bool,
    pub is_unstructured: bool,
    pub step_diff_mode: bool,
    pub colormap_name: &'static str,
    pub playing: bool,
    pub count_prefix: Option<usize>,
    pub pending_key: Option<PendingKey>,
    pub cmdline_raw: String,
    pub search_query: String,
    pub search_matches: Vec<String>,
    pub selection_summary: Option<String>,
    pub visual_geo_overlay: Option<(GeoBox, GeoBox)>,
    pub map_transect: Option<MapTransectOverlay>,
    pub has_split: bool,
    pub focused_pane: FocusedPane,
    pub split_ratio: f32,
    pub time_series: Option<TimeSeriesData>,
    pub ts_viewport: Option<(usize, usize)>,
    pub ts_selection: Option<(usize, usize)>,
    pub ts_range_summary: Option<String>,
    pub xsec_info: Option<XSecHudInfo>,
    pub info_panel: Option<InfoPanel>,
    pub text_scroll_row: usize,
    pub text_scroll_col: usize,
    pub status: Option<StatusMessage>,
}

impl HudSnapshot {
    pub fn capture(
        state: &ViewerState,
        meta: &DatasetMetadata,
        slice: &Slice2D,
        probe: ProbeInfo,
    ) -> Self {
        let stats = slice.stats;
        let units = match &state.active_field {
            crate::vim_state::ActiveField::Variable(name) => {
                meta.variable(name).and_then(|v| v.units.clone())
            }
            crate::vim_state::ActiveField::Expression { .. } => None,
        };

        let dataset_label = meta
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| meta.path.display().to_string());

        let selection_summary = if let Some(sel) = state.active_selection() {
            let st = sel.compute_stats(slice);
            Some(format!(
                "SEL {}pts μ={}",
                sel.count(),
                format_compact_value(st.mean)
            ))
        } else if !state.is_unstructured
            && state.mode == VimMode::VisualBox
            && let Some(b) = state.visual_box()
        {
            let tmp = PointSelection::from_grid_box(b, "visual");
            let st = tmp.compute_stats(slice);
            Some(format!(
                "SEL {}pts μ={}",
                tmp.count(),
                format_compact_value(st.mean)
            ))
        } else {
            None
        };

        let visual_geo_overlay = if state.is_unstructured && state.mode == VimMode::VisualBox {
            state.visual_geo_box.and_then(|vb| {
                let vp = state.geo_viewport.or(state.full_geo_bounds)?;
                Some((vb, vp))
            })
        } else {
            None
        };

        let has_split = state.layout.is_split()
            && (state.time_series.is_some()
                || state.xsec.is_some()
                || state.info_panel.is_some());
        let xsec_info = state.xsec.as_ref().map(|x| {
            let (xv_min, xv_max) = if state.scale.locked || x.slice.stats.valid_count == 0 {
                (state.scale.vmin, state.scale.vmax)
            } else {
                let mut lo = x.slice.stats.min;
                let mut hi = x.slice.stats.max;
                if (hi - lo).abs() < 1e-12 {
                    lo -= 0.5;
                    hi += 0.5;
                }
                (lo, hi)
            };
            let active_y = match x.vertical_axis {
                LogicalAxis::T => state.t_index.min(x.slice.height.saturating_sub(1)),
                LogicalAxis::E => state.e_index.min(x.slice.height.saturating_sub(1)),
                _ => state.z_index.min(x.slice.height.saturating_sub(1)),
            };
            let probe_value = x.active_x_index.and_then(|xi| x.slice.get(xi, active_y));
            let active_geo_coord = x
                .active_x_index
                .and_then(|xi| x.transect_geo_coords.as_ref().and_then(|v| v.get(xi).copied()));
            XSecHudInfo {
                title: x.title.clone(),
                subtitle: x.subtitle.clone(),
                units: x.units.clone(),
                vertical_axis: x.vertical_axis,
                width: x.slice.width,
                height: x.slice.height,
                x_coords: x.x_coords.clone(),
                x_axis_kind: x.x_axis_kind,
                x_axis_label: x.x_axis_label.clone(),
                x_labels: x.x_labels.clone(),
                z_coords: x.z_coords.clone(),
                z_units: x.z_units.clone(),
                y_labels: x.y_labels.clone(),
                flip_z: x.flip_z,
                active_x_index: x.active_x_index,
                active_geo_coord,
                z_index: active_y,
                probe_value,
                vmin: xv_min,
                vmax: xv_max,
            }
        });
        let map_transect = compute_map_transect_overlay(state, meta);
        let ts_selection = state.active_ts_selection();
        let ts_range_summary =
            ts_selection.and_then(|(t0, t1)| state.format_ts_range_summary(t0, t1));

        Self {
            dataset_label,
            mode: state.mode,
            field_label: state.active_field.display_label(),
            units,
            t_index: state.t_index,
            t_len: state.t_len,
            t_coord: meta.t_axis.as_ref().and_then(|a| a.value_at(state.t_index)),
            t_label: meta.t_axis.as_ref().and_then(|a| {
                match (a.format_time_at(state.t_index), a.label_at(state.t_index)) {
                    (Some(dt), Some(lbl)) => Some(format!("{dt} [{lbl}]")),
                    (Some(dt), None) => Some(dt),
                    (None, Some(lbl)) => Some(lbl.to_string()),
                    (None, None) => None,
                }
            }),
            z_index: state.z_index,
            z_len: state.z_len,
            z_coord: meta.z_axis.as_ref().and_then(|a| a.value_at(state.z_index)),
            z_units: meta.z_axis.as_ref().and_then(|a| a.units.clone()),
            e_index: state.e_index,
            e_len: state.e_len,
            e_label: meta
                .e_axis
                .as_ref()
                .and_then(|a| a.label_at(state.e_index).map(ToString::to_string)),
            buffer_tag: if state.buffers.len() > 1 {
                let lbl = state
                    .buffers
                    .get(state.active_buffer)
                    .map(|b| b.label.as_str())
                    .unwrap_or("buf");
                Some(format!(
                    "buf {}/{} ({lbl})",
                    state.active_buffer + 1,
                    state.buffers.len()
                ))
            } else {
                None
            },
            probe,
            stats,
            vmin: state.scale.vmin,
            vmax: state.scale.vmax,
            scale_locked: state.scale.locked,
            aspect_mode: state.aspect_mode,
            coastline_mode: state.coastline_mode,
            show_graticule: state.show_graticule,
            viewport: state.viewport,
            geo_viewport: state.geo_viewport,
            full_geo_bounds: state.full_geo_bounds,
            y_descending: state.y_descending,
            is_unstructured: state.is_unstructured,
            step_diff_mode: state.step_diff_mode,
            colormap_name: state.scale.colormap.name(),
            playing: state.playing,
            count_prefix: state.count_prefix,
            pending_key: state.pending_key,
            cmdline_raw: state.cmdline_buffer.clone(),
            search_query: state.search_query.clone(),
            search_matches: state.search_matches.clone(),
            selection_summary,
            visual_geo_overlay,
            map_transect,
            has_split,
            focused_pane: state.focused_pane,
            split_ratio: state.split_ratio,
            time_series: state.time_series.clone(),
            ts_viewport: state.ts_viewport,
            ts_selection,
            ts_range_summary,
            xsec_info,
            info_panel: state.info_panel.clone(),
            text_scroll_row: state.text_scroll_row,
            text_scroll_col: state.text_scroll_col,
            status: state.status_message.clone(),
        }
    }

    pub fn format_window_title(&self) -> String {
        let z_str = self.format_z_label();
        let t_str = self.format_t_label();
        let e_part = self
            .format_e_label()
            .map(|e| format!(" {e}"))
            .unwrap_or_default();
        let buf_part = self
            .buffer_tag
            .as_deref()
            .map(|b| format!("{b} — "))
            .unwrap_or_default();
        format!(
            "ncvi — {buf_part}{} — {} [{} z={}{}]",
            self.dataset_label, self.field_label, t_str, z_str, e_part,
        )
    }

    pub fn format_e_label(&self) -> Option<String> {
        if self.e_len <= 1 {
            return None;
        }
        Some(match &self.e_label {
            Some(lbl) => format!("e={}/{} ({lbl})", self.e_index, self.e_len.saturating_sub(1)),
            None => format!("e={}/{}", self.e_index, self.e_len.saturating_sub(1)),
        })
    }

    pub fn format_t_label(&self) -> String {
        match &self.t_label {
            Some(dt) => format!("t={}/{} ({dt})", self.t_index, self.t_len.saturating_sub(1)),
            None => format!("t={}/{}", self.t_index, self.t_len.saturating_sub(1)),
        }
    }

    pub fn format_z_label(&self) -> String {
        match (self.z_coord, &self.z_units) {
            (Some(v), Some(u)) => format!("{v:.0}{u}"),
            (Some(v), None) => format!("{v:.1}"),
            _ => format!("#{}", self.z_index),
        }
    }

    pub fn format_probe_summary(&self) -> String {
        let val_str = if self.probe.value.is_finite() {
            format_compact_value(self.probe.value)
        } else {
            "NaN".to_string()
        };
        let units = self
            .units
            .as_deref()
            .map(|u| format!(" {u}"))
            .unwrap_or_default();
        let idx_str = if self.probe.is_unstructured {
            match &self.probe.point_id {
                Some(id) => format!("p={}[{id}]", self.probe.i),
                None => format!("p={}", self.probe.i),
            }
        } else {
            format!("({},{})", self.probe.i, self.probe.j)
        };
        match (self.probe.lon, self.probe.lat) {
            (Some(lon), Some(lat)) => {
                let lon_dir = if lon >= 0.0 { "E" } else { "W" };
                let lat_dir = if lat >= 0.0 { "N" } else { "S" };
                format!(
                    "{idx_str} {:.2}°{},{:.2}°{} = {}{}",
                    lon.abs(),
                    lon_dir,
                    lat.abs(),
                    lat_dir,
                    val_str,
                    units
                )
            }
            _ => format!("{idx_str} = {val_str}{units}"),
        }
    }

    pub fn format_console_line(&self) -> String {
        let lock = if self.scale_locked { " [LOCK]" } else { "" };
        let diff = if self.step_diff_mode { " [DIFF]" } else { "" };
        let play = if self.playing { " [PLAY]" } else { "" };
        let e_part = self
            .format_e_label()
            .map(|e| format!(" {e}"))
            .unwrap_or_default();
        let buf_part = self
            .buffer_tag
            .as_deref()
            .map(|b| format!(" [{b}]"))
            .unwrap_or_default();
        let mut line = format!(
            "ncvi [{}] {}{buf_part}{diff}{play} | {} z={}{e_part} | {} | [{}..{}]{lock} {} | stats[min={}, max={}, mean={}, nan={:.1}%]",
            self.mode.badge(),
            self.field_label,
            self.format_t_label(),
            self.format_z_label(),
            self.format_probe_summary(),
            format_compact_value(self.vmin),
            format_compact_value(self.vmax),
            self.colormap_name,
            format_compact_value(self.stats.min),
            format_compact_value(self.stats.max),
            format_compact_value(self.stats.mean),
            self.stats.nan_percent(),
        );
        if let Some(ref st) = self.status {
            line.push_str(&format!(" | {:?}: {}", st.level, st.text));
        }
        line
    }
}

pub fn format_compact_value(v: f32) -> String {
    if !v.is_finite() {
        return "NaN".to_string();
    }
    let abs = v.abs();
    if abs == 0.0 {
        "0".to_string()
    } else if abs >= 10_000.0 || abs < 0.01 {
        format!("{v:.2e}")
    } else if abs >= 100.0 {
        format!("{v:.1}")
    } else if abs >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.3}")
    }
}

fn compute_map_transect_overlay(
    state: &ViewerState,
    meta: &DatasetMetadata,
) -> Option<MapTransectOverlay> {
    if state.mode == VimMode::VisualLine {
        let anchor = state.visual_anchor?;
        let (a_uv, b_uv) = if state.is_unstructured {
            let ((la, aa), (lb, ab)) = state.visual_line_geo?;
            (
                project_coord_to_map_uv(la, aa, state, &meta.grid)?,
                project_coord_to_map_uv(lb, ab, state, &meta.grid)?,
            )
        } else {
            (
                project_grid_to_map_uv(anchor.i as f64, anchor.j as f64, state),
                project_grid_to_map_uv(state.cursor.i as f64, state.cursor.j as f64, state),
            )
        };
        return Some(MapTransectOverlay {
            a_uv,
            b_uv,
            active_uv: Some(b_uv),
            is_live_drag: true,
        });
    }

    let xsec = state.xsec.as_ref()?;
    let ((lo_a, la_a), (lo_b, la_b)) = xsec.transect_geo_line?;
    let a_uv = project_coord_to_map_uv(lo_a, la_a, state, &meta.grid)?;
    let b_uv = project_coord_to_map_uv(lo_b, la_b, state, &meta.grid)?;
    let active_uv = xsec.active_x_index.and_then(|xi| {
        if let Some(ref coords) = xsec.transect_geo_coords
            && let Some(&(lo, la)) = coords.get(xi)
        {
            return project_coord_to_map_uv(lo, la, state, &meta.grid);
        }
        let n = xsec.slice.width.max(1);
        let frac = if n <= 1 {
            0.5
        } else {
            (xi as f32) / ((n - 1) as f32)
        };
        Some((
            a_uv.0 + frac * (b_uv.0 - a_uv.0),
            a_uv.1 + frac * (b_uv.1 - a_uv.1),
        ))
    });
    Some(MapTransectOverlay {
        a_uv,
        b_uv,
        active_uv,
        is_live_drag: false,
    })
}

fn project_grid_to_map_uv(fi: f64, fj: f64, state: &ViewerState) -> (f32, f32) {
    let vp = state.viewport;
    let vp_w = (vp.i_max.saturating_sub(vp.i_min) + 1).max(1) as f64;
    let vp_h = (vp.j_max.saturating_sub(vp.j_min) + 1).max(1) as f64;
    let u = ((fi + 0.5) - vp.i_min as f64) / vp_w;
    let uv_y = ((fj + 0.5) - vp.j_min as f64) / vp_h;
    let v = if state.y_descending { uv_y } else { 1.0 - uv_y };
    (u as f32, v as f32)
}

fn project_coord_to_map_uv(
    lon: f64,
    lat: f64,
    state: &ViewerState,
    domain: &SpatialDomain,
) -> Option<(f32, f32)> {
    if !lon.is_finite() || !lat.is_finite() {
        return None;
    }
    match domain {
        SpatialDomain::Unstructured1D { .. } => {
            let view = state.geo_viewport.or(state.full_geo_bounds)?;
            let lon_span = (view.lon_max - view.lon_min).max(1e-6);
            let lat_span = (view.lat_max - view.lat_min).max(1e-6);
            let u = ((lon - view.lon_min) / lon_span) as f32;
            let v = 1.0 - ((lat - view.lat_min) / lat_span) as f32;
            Some((u, v))
        }
        SpatialDomain::Regular2D {
            lon: lons,
            lat: lats,
        } => {
            let fi = fractional_coord_index(lons, lon, true)?;
            let fj = fractional_coord_index(lats, lat, false)?;
            Some(project_grid_to_map_uv(fi, fj, state))
        }
        SpatialDomain::Curvilinear2D { .. } => {
            let (i, j) = domain.nearest_cell(lon, lat)?;
            Some(project_grid_to_map_uv(i as f64, j as f64, state))
        }
        SpatialDomain::IndexOnly2D { .. } => Some(project_grid_to_map_uv(lon, lat, state)),
    }
}

fn fractional_coord_index(coords: &[f64], raw_target: f64, is_lon: bool) -> Option<f64> {
    let n = coords.len();
    if n == 0 {
        return None;
    }
    if n == 1 {
        return Some(0.0);
    }
    let first = coords[0];
    let last = coords[n - 1];
    let descending = first > last;
    let c_min = first.min(last);
    let c_max = first.max(last);
    let mut target = raw_target;
    if is_lon {
        let mut best = (raw_target, f64::INFINITY);
        for c in [raw_target, raw_target + 360.0, raw_target - 360.0] {
            let out = if c < c_min {
                c_min - c
            } else if c > c_max {
                c - c_max
            } else {
                0.0
            };
            if out < best.1 {
                best = (c, out);
            }
        }
        target = best.0;
    }
    if target <= c_min {
        return Some(if descending { (n - 1) as f64 } else { 0.0 });
    }
    if target >= c_max {
        return Some(if descending { 0.0 } else { (n - 1) as f64 });
    }
    let mut lo = 0_usize;
    let mut hi = n - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        let go_right = if descending {
            coords[mid] > target
        } else {
            coords[mid] < target
        };
        if go_right {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let denom = coords[hi] - coords[lo];
    let frac = if denom.abs() < 1e-12 {
        0.0
    } else {
        ((target - coords[lo]) / denom).clamp(0.0, 1.0)
    };
    Some(lo as f64 + frac)
}
