use crate::descriptor::LogicalAxis;
use crate::storage::{PointRef, Slice2D};

use super::{FocusedPane, GridCursor, StateAction, ViewerState, VimMode, XSecSpec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoPanel {
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimeSeriesData {
    pub axis: LogicalAxis,
    pub title: String,
    pub subtitle: String,
    pub units: Option<String>,
    pub point_count: usize,
    pub t_coords: Vec<f64>,
    pub t_labels: Vec<String>,
    pub mean: Vec<f32>,
    pub band_min: Option<Vec<f32>>,
    pub band_max: Option<Vec<f32>>,
    pub y_min: f32,
    pub y_max: f32,
    pub overall_mean: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XSecXAxisKind {
    Lon,
    Lat,
    DistanceKm,
    Time,
    Ensemble,
    Index,
}

#[derive(Debug, Clone)]
pub struct XSecData {
    pub title: String,
    pub subtitle: String,
    pub units: Option<String>,
    pub vertical_axis: LogicalAxis,
    pub fixed_axis: LogicalAxis,
    pub interp_label: String,
    pub slice: Slice2D,
    pub x_coords: Vec<f64>,
    pub x_axis_kind: XSecXAxisKind,
    pub x_axis_label: String,
    pub x_labels: Option<Vec<String>>,
    pub z_coords: Vec<f64>,
    pub z_units: Option<String>,
    pub y_labels: Option<Vec<String>>,
    pub flip_z: bool,
    pub active_x_index: Option<usize>,
    pub transect_geo_line: Option<((f64, f64), (f64, f64))>,
    pub transect_geo_coords: Option<Vec<(f64, f64)>>,
    pub transect_refs: Option<Vec<Option<PointRef>>>,
    pub time_indices: Option<Vec<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecondaryPane {
    TimeSeries,
    VerticalXSec { spec: XSecSpec },
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SplitLayout {
    #[default]
    SingleMap,
    HorizontalSplit {
        secondary: SecondaryPane,
    },
    VerticalSplit {
        secondary: SecondaryPane,
    },
}

impl SplitLayout {
    pub fn is_split(&self) -> bool {
        !matches!(self, Self::SingleMap)
    }

    pub fn secondary(&self) -> Option<&SecondaryPane> {
        match self {
            Self::SingleMap => None,
            Self::HorizontalSplit { secondary } | Self::VerticalSplit { secondary } => {
                Some(secondary)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub level: StatusLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferEntry {
    pub index: usize,
    pub label: String,
    pub path: std::path::PathBuf,
    pub dims_summary: Option<String>,
}

impl ViewerState {
    pub fn set_buffers(
        &mut self,
        buffers: Vec<BufferEntry>,
        active_buffer: usize,
        alt_buffer: Option<usize>,
    ) {
        self.buffers = buffers;
        self.active_buffer = active_buffer;
        self.alt_buffer = alt_buffer;
    }

    pub fn next_buffer_index(&self, delta: isize) -> Option<usize> {
        let len = self.buffers.len();
        if len <= 1 {
            return None;
        }
        let next = (self.active_buffer as isize + delta).rem_euclid(len as isize) as usize;
        (next != self.active_buffer).then_some(next)
    }

    pub fn resolve_buffer_target(&self, raw: &str) -> Result<usize, String> {
        if self.buffers.is_empty() {
            return Err(
                "no dataset buffers loaded (open multiple files to use :b / :ls)".to_string(),
            );
        }
        let q = raw.trim();
        if q == "#" {
            return self
                .alt_buffer
                .filter(|&i| i < self.buffers.len())
                .ok_or_else(|| "no alternate buffer yet".to_string());
        }
        if let Ok(num) = q.parse::<usize>() {
            if num >= 1 && num <= self.buffers.len() {
                return Ok(num - 1);
            }
            return Err(format!(
                "buffer #{num} out of range (valid: 1..={})",
                self.buffers.len()
            ));
        }
        let q_lower = q.to_ascii_lowercase();
        if let Some(idx) = self
            .buffers
            .iter()
            .position(|b| b.label.to_ascii_lowercase() == q_lower)
        {
            return Ok(idx);
        }
        if let Some(idx) = self
            .buffers
            .iter()
            .position(|b| b.label.to_ascii_lowercase().starts_with(&q_lower))
        {
            return Ok(idx);
        }
        if let Some(idx) = self.buffers.iter().position(|b| {
            b.label.to_ascii_lowercase().contains(&q_lower)
                || b.path
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(&q_lower)
        }) {
            return Ok(idx);
        }
        Err(format!(
            "no buffer matching '{q}' (use ':ls' to list buffers)"
        ))
    }

    pub fn build_buffer_list_panel(&self) -> InfoPanel {
        if self.buffers.is_empty() {
            return InfoPanel {
                title: "BUFFERS (:ls)".to_string(),
                lines: vec![
                    "Single dataset session (no buffer list).".to_string(),
                    "Open multiple heterogeneous files or pass `--concat-axis buffers` to enable :ls / :bn / :bp / :b.".to_string(),
                ],
            };
        }
        let mut lines = Vec::with_capacity(self.buffers.len() + 1);
        for b in &self.buffers {
            let marker = if b.index == self.active_buffer {
                "%a"
            } else if self.alt_buffer == Some(b.index) {
                "# "
            } else {
                "  "
            };
            let dims = b
                .dims_summary
                .as_deref()
                .map(|d| format!(" [{d}]"))
                .unwrap_or_default();
            let fname = b.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            lines.push(format!(
                "{:>3} {}  {:<18}{}  {}",
                b.index + 1,
                marker,
                b.label,
                dims,
                fname
            ));
        }
        lines.push(
            "Use ':b <num|name|#>', ':bn' / ':bp', or ')' / '(' to switch buffers | :close (Ctrl-W c) to close"
                .to_string(),
        );
        InfoPanel {
            title: format!("BUFFERS (:ls — {} files)", self.buffers.len()),
            lines,
        }
    }

    pub fn ts_uses_ensemble(&self) -> bool {
        if let Some(ref ts) = self.time_series {
            ts.axis == LogicalAxis::E
        } else {
            self.t_len <= 1 && self.e_len > 1
        }
    }

    pub fn ts_active_index(&self) -> usize {
        if self.ts_uses_ensemble() {
            self.e_index
        } else {
            self.t_index
        }
    }

    pub fn advance_playback_frame(&mut self) -> bool {
        if !self.playing {
            return false;
        }
        if self.t_len > 1 {
            let (lo, hi) = self.effective_ts_range();
            if self.t_index < lo || self.t_index >= hi {
                self.t_index = lo;
            } else {
                self.t_index += 1;
            }
            return true;
        }
        if self.e_len > 1 {
            let (lo, hi) = self.effective_ts_range();
            if self.e_index < lo || self.e_index >= hi {
                self.e_index = lo;
            } else {
                self.e_index += 1;
            }
            return true;
        }
        false
    }

    pub fn effective_ts_range(&self) -> (usize, usize) {
        let len = if self.ts_uses_ensemble() {
            self.e_len
        } else {
            self.t_len
        };
        let last = len.saturating_sub(1);
        match self.ts_viewport {
            Some((a, b)) => {
                let lo = a.min(b).min(last);
                let hi = a.max(b).min(last);
                (lo, hi)
            }
            None => (0, last),
        }
    }

    pub fn active_ts_selection(&self) -> Option<(usize, usize)> {
        if self.mode == VimMode::VisualTime
            && let Some(anchor) = self.ts_visual_anchor
        {
            let cur = self.ts_active_index();
            return Some((anchor.min(cur), anchor.max(cur)));
        }
        self.ts_selection
    }

    pub fn step_time_in_view(&mut self, delta: isize) -> StateAction {
        if self.ts_uses_ensemble() {
            if self.e_len <= 1 {
                return StateAction::None;
            }
            let (lo, hi) = self.effective_ts_range();
            let next = (self.e_index as isize + delta).clamp(lo as isize, hi as isize) as usize;
            return if next != self.e_index {
                self.e_index = next;
                StateAction::ReloadSlice
            } else {
                StateAction::None
            };
        }
        if self.t_len <= 1 {
            return StateAction::None;
        }
        let (lo, hi) = self.effective_ts_range();
        let next = (self.t_index as isize + delta).clamp(lo as isize, hi as isize) as usize;
        if next != self.t_index {
            self.t_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn jump_time(&mut self, target: usize) -> StateAction {
        if self.ts_uses_ensemble() {
            return self.jump_ensemble(target);
        }
        if self.t_len <= 1 {
            return StateAction::None;
        }
        let next = target.min(self.t_len - 1);
        if next != self.t_index {
            self.t_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn step_level_visual(&mut self, dz_up: isize) -> StateAction {
        if let Some(ref xsec) = self.xsec {
            match xsec.vertical_axis {
                LogicalAxis::T => {
                    let delta = if xsec.flip_z { -dz_up } else { dz_up };
                    return self.step_time(delta);
                }
                LogicalAxis::E => {
                    let delta = if xsec.flip_z { -dz_up } else { dz_up };
                    return self.step_ensemble(delta);
                }
                _ => {}
            }
        }
        let flip = self.xsec.as_ref().map_or(self.z_flip_top, |x| x.flip_z);
        let delta = if flip { -dz_up } else { dz_up };
        self.step_level(delta)
    }

    pub fn jump_level_visual_top(&mut self) -> StateAction {
        if let Some(ref xsec) = self.xsec {
            match xsec.vertical_axis {
                LogicalAxis::T => {
                    let target = if xsec.flip_z {
                        0
                    } else {
                        self.t_len.saturating_sub(1)
                    };
                    return self.jump_time(target);
                }
                LogicalAxis::E => {
                    let target = if xsec.flip_z {
                        0
                    } else {
                        self.e_len.saturating_sub(1)
                    };
                    return self.jump_ensemble(target);
                }
                _ => {}
            }
        }
        if self.z_len <= 1 {
            return StateAction::None;
        }
        let flip = self.xsec.as_ref().map_or(self.z_flip_top, |x| x.flip_z);
        let target = if flip { 0 } else { self.z_len - 1 };
        if target != self.z_index {
            self.z_index = target;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn jump_level_visual_bottom(&mut self) -> StateAction {
        if let Some(ref xsec) = self.xsec {
            match xsec.vertical_axis {
                LogicalAxis::T => {
                    let target = if xsec.flip_z {
                        self.t_len.saturating_sub(1)
                    } else {
                        0
                    };
                    return self.jump_time(target);
                }
                LogicalAxis::E => {
                    let target = if xsec.flip_z {
                        self.e_len.saturating_sub(1)
                    } else {
                        0
                    };
                    return self.jump_ensemble(target);
                }
                _ => {}
            }
        }
        if self.z_len <= 1 {
            return StateAction::None;
        }
        let flip = self.xsec.as_ref().map_or(self.z_flip_top, |x| x.flip_z);
        let target = if flip { self.z_len - 1 } else { 0 };
        if target != self.z_index {
            self.z_index = target;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn step_xsec_horizontal(&mut self, dx: isize) -> StateAction {
        let Some(ref xsec) = self.xsec else {
            return StateAction::None;
        };
        if xsec.slice.width == 0 {
            return StateAction::None;
        }
        let max_x = xsec.slice.width - 1;
        let cur = xsec.active_x_index.unwrap_or(max_x / 2);
        let next = (cur as isize + dx).clamp(0, max_x as isize) as usize;
        self.apply_xsec_horizontal_index(next)
    }

    pub fn jump_xsec_horizontal(&mut self, target_x: usize) -> StateAction {
        let Some(ref xsec) = self.xsec else {
            return StateAction::None;
        };
        if xsec.slice.width == 0 {
            return StateAction::None;
        }
        let next = target_x.min(xsec.slice.width - 1);
        self.apply_xsec_horizontal_index(next)
    }

    fn apply_xsec_horizontal_index(&mut self, next: usize) -> StateAction {
        let Some(ref mut xsec) = self.xsec else {
            return StateAction::None;
        };
        xsec.active_x_index = Some(next);
        let mut t_changed = false;
        if let Some(ref ts) = xsec.time_indices
            && let Some(&t_new) = ts.get(next)
            && t_new < self.t_len
            && t_new != self.t_index
        {
            self.t_index = t_new;
            t_changed = true;
        }
        if let Some(ref refs) = xsec.transect_refs
            && let Some(Some(pt)) = refs.get(next)
        {
            match *pt {
                PointRef::Point(idx) => {
                    self.cursor = GridCursor { i: idx, j: 0 };
                }
                PointRef::Grid { i, j } => {
                    self.cursor = GridCursor {
                        i: i.min(self.grid_width.saturating_sub(1)),
                        j: j.min(self.grid_height.saturating_sub(1)),
                    };
                }
            }
        } else if !self.is_unstructured {
            match xsec.fixed_axis {
                LogicalAxis::Y => {
                    self.cursor.i = next.min(self.grid_width.saturating_sub(1));
                }
                LogicalAxis::X => {
                    let ny = self.grid_height.max(1);
                    let j = if self.y_descending {
                        ny.saturating_sub(1).saturating_sub(next)
                    } else {
                        next
                    };
                    self.cursor.j = j.min(ny - 1);
                }
                _ => {}
            }
        }
        if t_changed {
            StateAction::ReloadSlice
        } else {
            StateAction::Redraw
        }
    }

    pub fn format_ts_range_summary(&self, t0: usize, t1: usize) -> Option<String> {
        let ts = self.time_series.as_ref()?;
        let lo = t0.min(t1).min(ts.mean.len().saturating_sub(1));
        let hi = t0.max(t1).min(ts.mean.len().saturating_sub(1));
        let mut vmin = f32::INFINITY;
        let mut vmax = f32::NEG_INFINITY;
        let mut sum = 0.0_f64;
        let mut cnt = 0_usize;
        let mut first_valid = None;
        let mut last_valid = None;
        for &v in &ts.mean[lo..=hi] {
            if v.is_finite() {
                vmin = vmin.min(v);
                vmax = vmax.max(v);
                sum += v as f64;
                cnt += 1;
                first_valid.get_or_insert(v);
                last_valid = Some(v);
            }
        }
        let l0 = ts.t_labels.get(lo).map(String::as_str).unwrap_or("");
        let l1 = ts.t_labels.get(hi).map(String::as_str).unwrap_or("");
        let ax = if ts.axis == LogicalAxis::E { "e" } else { "t" };
        let unit = if ts.axis == LogicalAxis::E {
            "members"
        } else {
            "steps"
        };
        let steps = hi - lo + 1;
        if cnt == 0 {
            return Some(format!(
                "{ax}=[{lo}..{hi}] ({l0}..{l1}, {steps} {unit}): all NaN"
            ));
        }
        let mean = (sum / cnt as f64) as f32;
        let delta = match (first_valid, last_valid) {
            (Some(a), Some(b)) => b - a,
            _ => 0.0,
        };
        let sign = if delta >= 0.0 { "+" } else { "" };
        Some(format!(
            "{ax}=[{lo}..{hi}] ({l0}..{l1}, {steps} {unit}): min={vmin:.3} max={vmax:.3} mean={mean:.3} Δ={sign}{delta:.3}"
        ))
    }

    pub fn toggle_focus(&mut self) {
        if !self.layout.is_split() {
            self.focused_pane = FocusedPane::PrimaryMap;
            return;
        }
        self.clear_visual_state();
        self.ts_visual_anchor = None;
        if matches!(
            self.mode,
            VimMode::VisualBox | VimMode::VisualLine | VimMode::VisualTime
        ) {
            self.mode = VimMode::Normal;
        }
        self.focused_pane = match self.focused_pane {
            FocusedPane::PrimaryMap => FocusedPane::Secondary,
            FocusedPane::Secondary => FocusedPane::PrimaryMap,
        };
        let label = match (self.focused_pane, self.layout.secondary()) {
            (FocusedPane::PrimaryMap, _) => "Focus: MAP (Ctrl-W w / Tab to switch)",
            (FocusedPane::Secondary, Some(SecondaryPane::TimeSeries)) => {
                "Focus: TIME SERIES (h/l:time, 0/$/M, j/k:lev, v:range, Ctrl-W w/Tab:map)"
            }
            (FocusedPane::Secondary, Some(SecondaryPane::VerticalXSec { .. })) => {
                "Focus: XSEC (h/l:transect, j/k:lev, gg/G, 0/$/M, Ctrl-W w/Tab:map)"
            }
            (FocusedPane::Secondary, Some(SecondaryPane::Text)) => {
                "Focus: TEXT (j/k:scroll, C-d/u:page, gg/G, h/l/0/$:pan, Ctrl-W w/Tab:map, :close)"
            }
            _ => "Focus: MAP",
        };
        self.set_status(StatusLevel::Info, label);
    }

    pub fn focus_pane(&mut self, target: FocusedPane) {
        let eff = if self.layout.is_split() {
            target
        } else {
            FocusedPane::PrimaryMap
        };
        if eff != self.focused_pane {
            self.toggle_focus();
        }
    }

    pub fn adjust_split_ratio(&mut self, delta: f32) {
        if !self.layout.is_split() {
            return;
        }
        self.split_ratio = (self.split_ratio + delta).clamp(0.22, 0.78);
        self.set_status(
            StatusLevel::Info,
            format!(
                "Split ratio: map {:.0}% / pane {:.0}%",
                self.split_ratio * 100.0,
                (1.0 - self.split_ratio) * 100.0
            ),
        );
    }

    pub fn set_xsec_data(&mut self, data: Option<XSecData>) {
        self.xsec = data;
        self.xsec_revision = self.xsec_revision.wrapping_add(1);
    }

    pub fn open_time_series_pane(&mut self) {
        self.layout = SplitLayout::HorizontalSplit {
            secondary: SecondaryPane::TimeSeries,
        };
        self.focused_pane = FocusedPane::Secondary;
        self.ts_viewport = None;
        self.ts_visual_anchor = None;
        self.ts_selection = None;
        self.info_panel = None;
        self.text_scroll_row = 0;
        self.text_scroll_col = 0;
        self.set_xsec_data(None);
    }

    pub fn open_xsec_pane(&mut self, spec: XSecSpec) {
        self.layout = SplitLayout::HorizontalSplit {
            secondary: SecondaryPane::VerticalXSec { spec },
        };
        self.focused_pane = FocusedPane::Secondary;
        self.time_series = None;
        self.ts_viewport = None;
        self.ts_visual_anchor = None;
        self.ts_selection = None;
        self.info_panel = None;
        self.text_scroll_row = 0;
        self.text_scroll_col = 0;
    }

    pub fn open_text_pane(&mut self, panel: InfoPanel) {
        self.info_panel = Some(panel);
        self.text_scroll_row = 0;
        self.text_scroll_col = 0;
        self.layout = SplitLayout::HorizontalSplit {
            secondary: SecondaryPane::Text,
        };
        self.focused_pane = FocusedPane::Secondary;
        self.time_series = None;
        self.ts_viewport = None;
        self.ts_visual_anchor = None;
        self.ts_selection = None;
        if self.mode == VimMode::VisualTime {
            self.mode = VimMode::Normal;
        }
        self.set_xsec_data(None);
    }

    pub fn set_text_pane_viewport(&mut self, rows: usize, cols: usize) {
        self.text_page_rows = rows.max(1);
        self.text_page_cols = cols.max(20);
        let max_r = self.max_text_scroll_row();
        if self.text_scroll_row > max_r {
            self.text_scroll_row = max_r;
        }
        let max_c = self.max_text_scroll_col();
        if self.text_scroll_col > max_c {
            self.text_scroll_col = max_c;
        }
    }

    pub fn max_text_scroll_row(&self) -> usize {
        self.info_panel
            .as_ref()
            .map_or(0, |p| p.lines.len().saturating_sub(self.text_page_rows.max(1)))
    }

    pub fn max_text_scroll_col(&self) -> usize {
        let Some(ref p) = self.info_panel else {
            return 0;
        };
        let max_len = p.lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        max_len.saturating_sub(self.text_page_cols.max(20))
    }

    pub fn scroll_text_vertical(&mut self, delta: isize) -> StateAction {
        let max_r = self.max_text_scroll_row();
        let next = (self.text_scroll_row as isize + delta).clamp(0, max_r as isize) as usize;
        if next != self.text_scroll_row {
            self.text_scroll_row = next;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn jump_text_top(&mut self, line_1based: Option<usize>) -> StateAction {
        let max_r = self.max_text_scroll_row();
        let target = line_1based.map_or(0, |n| n.saturating_sub(1).min(max_r));
        if target != self.text_scroll_row {
            self.text_scroll_row = target;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn jump_text_bottom(&mut self, line_1based: Option<usize>) -> StateAction {
        let max_r = self.max_text_scroll_row();
        let target = line_1based.map_or(max_r, |n| n.saturating_sub(1).min(max_r));
        if target != self.text_scroll_row {
            self.text_scroll_row = target;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn jump_text_middle(&mut self) -> StateAction {
        let target = self.max_text_scroll_row() / 2;
        if target != self.text_scroll_row {
            self.text_scroll_row = target;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn scroll_text_horizontal(&mut self, delta_cols: isize) -> StateAction {
        let max_c = self.max_text_scroll_col();
        let next = (self.text_scroll_col as isize + delta_cols).clamp(0, max_c as isize) as usize;
        if next != self.text_scroll_col {
            self.text_scroll_col = next;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn jump_text_col_start(&mut self) -> StateAction {
        if self.text_scroll_col != 0 {
            self.text_scroll_col = 0;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn jump_text_col_end(&mut self) -> StateAction {
        let Some(ref p) = self.info_panel else {
            return StateAction::None;
        };
        let end_row = (self.text_scroll_row + self.text_page_rows.max(1)).min(p.lines.len());
        let vis_max = p.lines[self.text_scroll_row.min(end_row)..end_row]
            .iter()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0);
        let target = vis_max
            .saturating_sub(self.text_page_cols.max(20))
            .min(self.max_text_scroll_col());
        if target != self.text_scroll_col {
            self.text_scroll_col = target;
            StateAction::Redraw
        } else {
            StateAction::None
        }
    }

    pub fn close_split(&mut self) {
        self.layout = SplitLayout::SingleMap;
        self.focused_pane = FocusedPane::PrimaryMap;
        self.time_series = None;
        self.ts_viewport = None;
        self.ts_visual_anchor = None;
        self.ts_selection = None;
        self.info_panel = None;
        self.text_scroll_row = 0;
        self.text_scroll_col = 0;
        if self.mode == VimMode::VisualTime {
            self.mode = VimMode::Normal;
        }
        self.set_xsec_data(None);
    }
}
