// Layer 4 (vim_state): depends only on descriptor, storage, and expr (never winit/wgpu).

pub mod command;
pub mod inspect;
pub mod keymap;
pub mod selection;
pub mod split;

use crate::descriptor::{DisplayDefaults, LogicalAxis};
use crate::expr::Expr;
use crate::storage::{
    CompassDir, CoordAxis, DatasetMetadata, GeoJumpTarget, InterpMethod, PointRef, Slice2D,
    SpatialDomain,
};

pub use command::{
    Command, CommandError, IndexSelectionItem, IndexSpec, InspectTarget, ResolvedIndex, SetOp,
    SymbolNamespace, ValueSelectionItem, ValueSpec, WriteSource, WriteTarget, XSecPreset, XSecSpec,
    parse_command, parse_command_line,
};
pub use crate::storage::InterpMethod as XSecInterpMethod;
pub use inspect::{
    HELP_WRAP_COLS, build_help_panel, build_help_panel_with_width, build_info_panel,
    wrap_text_lines,
};
pub use keymap::{KeyInput, StateAction};
pub use selection::{GeoBox, GridBox, GridCursor, PointSelection};
pub use split::{
    BufferEntry, InfoPanel, SecondaryPane, SplitLayout, StatusLevel, StatusMessage, TimeSeriesData,
    XSecData, XSecXAxisKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMode {
    Normal,
    VisualBox,
    VisualLine,
    VisualTime,
    Command,
    Search,
}

impl VimMode {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::VisualBox => "VISUAL-BOX",
            Self::VisualLine => "VISUAL-XSEC",
            Self::VisualTime => "VISUAL-TIME",
            Self::Command => "COMMAND",
            Self::Search => "SEARCH",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusedPane {
    #[default]
    PrimaryMap,
    Secondary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingKey {
    G,
    CtrlW,
}

impl PendingKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::G => "g",
            Self::CtrlW => "C-w",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColormapId {
    Viridis,
    Turbo,
    RdBu,
    Plasma,
    Grayscale,
}

impl ColormapId {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "viridis" => Some(Self::Viridis),
            "turbo" => Some(Self::Turbo),
            "rdbu" | "rd_bu" | "diverging" => Some(Self::RdBu),
            "plasma" => Some(Self::Plasma),
            "gray" | "grey" | "grayscale" => Some(Self::Grayscale),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Viridis => "viridis",
            Self::Turbo => "turbo",
            Self::RdBu => "rdbu",
            Self::Plasma => "plasma",
            Self::Grayscale => "gray",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Viridis => Self::Turbo,
            Self::Turbo => Self::RdBu,
            Self::RdBu => Self::Plasma,
            Self::Plasma => Self::Grayscale,
            Self::Grayscale => Self::Viridis,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AspectMode {
    #[default]
    FitGrid,
    FillCanvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CoastlineMode {
    #[default]
    Auto,
    Low,
    Med,
    High,
    Off,
}

impl CoastlineMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "on" | "true" | "1" => Some(Self::Auto),
            "low" | "coarse" | "110m" => Some(Self::Low),
            "med" | "medium" | "50m" => Some(Self::Med),
            "high" | "fine" | "full" | "10m" => Some(Self::High),
            "off" | "none" | "false" | "0" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Off => Self::Auto,
            _ => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Low => "low",
            Self::Med => "med",
            Self::High => "high",
            Self::Off => "off",
        }
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

impl AspectMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fit" | "grid" | "keep" => Some(Self::FitGrid),
            "fill" | "stretch" => Some(Self::FillCanvas),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::FitGrid => Self::FillCanvas,
            Self::FillCanvas => Self::FitGrid,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FitGrid => "fit",
            Self::FillCanvas => "fill",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorScale {
    pub vmin: f32,
    pub vmax: f32,
    pub locked: bool,
    pub colormap: ColormapId,
}

impl Default for ColorScale {
    fn default() -> Self {
        Self {
            vmin: 0.0,
            vmax: 1.0,
            locked: false,
            colormap: ColormapId::Viridis,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActiveField {
    Variable(String),
    Expression { source: String, ast: Expr },
}

impl ActiveField {
    pub fn display_label(&self) -> String {
        match self {
            Self::Variable(name) => name.clone(),
            Self::Expression { source, .. } => format!(":d {source}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProbeInfo {
    pub i: usize,
    pub j: usize,
    pub is_unstructured: bool,
    pub point_id: Option<String>,
    pub lon: Option<f64>,
    pub lat: Option<f64>,
    pub value: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarSearchEntry {
    pub name: String,
    pub alias: Option<String>,
    pub long_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CommandOutcome {
    pub needs_reload: bool,
    pub split_refresh: bool,
    pub should_quit: bool,
    pub inspect_request: Option<InspectRequest>,
    pub switch_buffer: Option<usize>,
    pub io_request: Option<IoRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoRequest {
    Write {
        source: WriteSource,
        target: WriteTarget,
    },
    Shell(String),
    Edit {
        path: Option<String>,
        force: bool,
    },
    OpenLauncher,
    Diagnose,
    ExportToml {
        path: Option<String>,
        force: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectRequest {
    Info(InspectTarget),
    Help(InspectTarget),
}

#[derive(Debug, Clone)]
pub(crate) enum VisualCommandOrigin {
    Box {
        prev_selection: Option<PointSelection>,
    },
    Time {
        prev_ts_selection: Option<(usize, usize)>,
    },
    Line,
}

#[derive(Debug, Clone)]
pub struct ViewerState {
    pub mode: VimMode,
    pub count_prefix: Option<usize>,
    pub pending_key: Option<PendingKey>,

    pub active_field: ActiveField,
    pub var_names: Vec<String>,
    pub var_search_index: Vec<VarSearchEntry>,
    pub var_index: usize,

    pub t_index: usize,
    pub t_len: usize,
    pub z_index: usize,
    pub z_len: usize,
    pub z_flip_top: bool,
    pub e_index: usize,
    pub e_len: usize,

    pub grid_width: usize,
    pub grid_height: usize,
    pub is_unstructured: bool,
    pub y_descending: bool,
    pub cursor: GridCursor,
    pub viewport: GridBox,
    pub geo_viewport: Option<GeoBox>,
    pub full_geo_bounds: Option<GeoBox>,
    pub visual_anchor: Option<GridCursor>,
    pub visual_line_geo: Option<((f64, f64), (f64, f64))>,
    pub visual_geo_box: Option<GeoBox>,
    pub visual_selection: Option<PointSelection>,
    pub selection: Option<PointSelection>,
    pub selection_revision: u64,

    pub scale: ColorScale,
    pub aspect_mode: AspectMode,
    pub coastline_mode: CoastlineMode,
    pub show_graticule: bool,
    pub interp_method: InterpMethod,
    pub point_size: f32,
    pub step_diff_mode: bool,
    pub playing: bool,
    pub playback_fps: f32,
    pub layout: SplitLayout,
    pub focused_pane: FocusedPane,
    pub split_ratio: f32,
    pub time_series: Option<TimeSeriesData>,
    pub ts_viewport: Option<(usize, usize)>,
    pub ts_visual_anchor: Option<usize>,
    pub ts_selection: Option<(usize, usize)>,
    pub xsec: Option<XSecData>,
    pub xsec_revision: u64,

    pub cmdline_buffer: String,
    pub cmd_history: Vec<String>,
    pub history_cursor: Option<usize>,
    pub(crate) visual_cmd_origin: Option<VisualCommandOrigin>,

    pub search_query: String,
    pub search_matches: Vec<String>,
    pub status_message: Option<StatusMessage>,
    pub info_panel: Option<InfoPanel>,
    pub text_scroll_row: usize,
    pub text_scroll_col: usize,
    pub text_page_rows: usize,
    pub text_page_cols: usize,

    pub buffers: Vec<BufferEntry>,
    pub active_buffer: usize,
    pub alt_buffer: Option<usize>,
}

impl ViewerState {
    pub fn from_metadata(meta: &DatasetMetadata, defaults: Option<&DisplayDefaults>) -> Self {
        let var_names = meta.plottable_variable_names();
        let var_search_index: Vec<VarSearchEntry> = meta
            .variables
            .iter()
            .filter(|v| v.is_plottable())
            .map(|v| VarSearchEntry {
                name: v.name.clone(),
                alias: v.alias.clone(),
                long_name: v.long_name.clone(),
            })
            .collect();
        let initial_var_idx = defaults
            .and_then(|d| d.variable.as_deref())
            .and_then(|target| {
                meta.variable(target)
                    .and_then(|vm| var_names.iter().position(|n| n == &vm.name))
            })
            .unwrap_or(0);

        let initial_var = var_names
            .get(initial_var_idx)
            .cloned()
            .unwrap_or_else(|| "<none>".to_string());

        let (grid_width, grid_height) = meta
            .variable(&initial_var)
            .and_then(crate::storage::VariableMeta::horizontal_dims)
            .unwrap_or_else(|| meta.grid.dims());

        let mut scale = ColorScale::default();
        if let Some(d) = defaults {
            if let Some(ref cmap_name) = d.colormap
                && let Some(cmap) = ColormapId::parse(cmap_name)
            {
                scale.colormap = cmap;
            }
            if let (Some(vmin), Some(vmax)) = (d.vmin, d.vmax) {
                scale.vmin = vmin;
                scale.vmax = vmax;
                scale.locked = true;
            }
        }

        let is_unstructured = meta.grid.is_unstructured();
        let full_geo_bounds = meta
            .grid
            .coordinate_bounds()
            .map(|b| GeoBox::from_bounds(b).padded(0.03));
        let viewport = GridBox::full(grid_width, grid_height);
        let cursor = if is_unstructured {
            GridCursor { i: 0, j: 0 }
        } else {
            GridCursor {
                i: grid_width / 2,
                j: grid_height / 2,
            }
        };

        let z_flip_top = meta.z_axis.as_ref().is_some_and(|a| {
            if a.values.len() < 2 {
                return false;
            }
            let first = a.values[0];
            let last = *a.values.last().unwrap_or(&first);
            if !first.is_finite() || !last.is_finite() || (first - last).abs() < 1e-12 {
                return false;
            }
            let pos_down = match a.positive {
                Some(crate::descriptor::VerticalDirection::Down) => true,
                Some(crate::descriptor::VerticalDirection::Up) => false,
                None => a.units.as_deref().is_some_and(|u| {
                    let ul = u.to_ascii_lowercase();
                    ul.contains("pa") || ul.contains("mb") || ul.contains("bar")
                }),
            };
            if pos_down {
                first < last
            } else {
                first > last
            }
        });

        Self {
            mode: VimMode::Normal,
            count_prefix: None,
            pending_key: None,
            active_field: ActiveField::Variable(initial_var),
            var_names,
            var_search_index,
            var_index: initial_var_idx,
            t_index: 0,
            t_len: meta.t_axis.as_ref().map_or(1, |a| a.len.max(1)),
            z_index: 0,
            z_len: meta.z_axis.as_ref().map_or(1, |a| a.len.max(1)),
            z_flip_top,
            e_index: 0,
            e_len: meta.e_axis.as_ref().map_or(1, |a| a.len.max(1)),
            grid_width,
            grid_height,
            is_unstructured,
            y_descending: meta.grid.y_is_descending(),
            cursor,
            viewport,
            geo_viewport: full_geo_bounds,
            full_geo_bounds,
            visual_anchor: None,
            visual_line_geo: None,
            visual_geo_box: None,
            visual_selection: None,
            selection: None,
            selection_revision: 0,
            scale,
            aspect_mode: AspectMode::FitGrid,
            coastline_mode: CoastlineMode::Auto,
            show_graticule: true,
            interp_method: InterpMethod::Bilinear,
            point_size: 5.5,
            step_diff_mode: false,
            playing: false,
            playback_fps: 8.0,
            layout: SplitLayout::SingleMap,
            focused_pane: FocusedPane::PrimaryMap,
            split_ratio: 0.58,
            time_series: None,
            ts_viewport: None,
            ts_visual_anchor: None,
            ts_selection: None,
            xsec: None,
            xsec_revision: 0,
            cmdline_buffer: String::new(),
            cmd_history: Vec::new(),
            history_cursor: None,
            visual_cmd_origin: None,
            search_query: String::new(),
            search_matches: Vec::new(),
            status_message: None,
            info_panel: None,
            text_scroll_row: 0,
            text_scroll_col: 0,
            text_page_rows: 14,
            text_page_cols: 100,
            buffers: Vec::new(),
            active_buffer: 0,
            alt_buffer: None,
        }
    }

    pub fn set_status(&mut self, level: StatusLevel, text: impl Into<String>) {
        self.status_message = Some(StatusMessage {
            level,
            text: text.into(),
        });
    }

    pub fn move_cursor(&mut self, di: isize, dj: isize) {
        let next_i = (self.cursor.i as isize + di)
            .clamp(self.viewport.i_min as isize, self.viewport.i_max as isize)
            as usize;
        let next_j = (self.cursor.j as isize + dj)
            .clamp(self.viewport.j_min as isize, self.viewport.j_max as isize)
            as usize;
        self.cursor.i = next_i;
        self.cursor.j = next_j;
    }

    pub fn move_cursor_screen(&mut self, di: isize, dj_north: isize) {
        let dj = if self.y_descending {
            -dj_north
        } else {
            dj_north
        };
        self.move_cursor(di, dj);
    }

    pub fn north_edge_j(&self) -> usize {
        if self.y_descending {
            self.viewport.j_min
        } else {
            self.viewport.j_max
        }
    }

    pub fn south_edge_j(&self) -> usize {
        if self.y_descending {
            self.viewport.j_max
        } else {
            self.viewport.j_min
        }
    }

    pub fn move_directional(&mut self, dir: CompassDir, count: usize, domain: &SpatialDomain) {
        let bounds = self
            .geo_viewport
            .map(|b| ((b.lon_min, b.lon_max), (b.lat_min, b.lat_max)));
        let mut pt = PointRef::Point(self.cursor.i);
        for _ in 0..count.max(1) {
            let next = domain.step_directional_in_bounds(pt, dir, bounds);
            if next == pt {
                break;
            }
            pt = next;
        }
        if let PointRef::Point(idx) = pt {
            self.cursor = GridCursor { i: idx, j: 0 };
        }
        if self.mode == VimMode::VisualBox {
            self.sync_visual_geo_selection(domain);
        } else if self.mode == VimMode::VisualLine {
            self.sync_visual_line(domain);
        }
    }

    pub fn jump_geo_target(&mut self, target: GeoJumpTarget, domain: &SpatialDomain) {
        let bounds = self
            .geo_viewport
            .map(|b| ((b.lon_min, b.lon_max), (b.lat_min, b.lat_max)));
        let next = domain.jump_in_bounds(target, PointRef::Point(self.cursor.i), bounds);
        if let PointRef::Point(idx) = next {
            self.cursor = GridCursor { i: idx, j: 0 };
        }
        if self.mode == VimMode::VisualBox {
            self.sync_visual_geo_selection(domain);
        } else if self.mode == VimMode::VisualLine {
            self.sync_visual_line(domain);
        }
    }

    pub fn step_time(&mut self, delta: isize) -> StateAction {
        if self.t_len <= 1 {
            return StateAction::None;
        }
        let next = (self.t_index as isize + delta).clamp(0, (self.t_len - 1) as isize) as usize;
        if next != self.t_index {
            self.t_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn step_ensemble(&mut self, delta: isize) -> StateAction {
        if self.e_len <= 1 {
            return StateAction::None;
        }
        let next = (self.e_index as isize + delta).clamp(0, (self.e_len - 1) as isize) as usize;
        if next != self.e_index {
            self.e_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn jump_ensemble(&mut self, target_e: usize) -> StateAction {
        if self.e_len <= 1 {
            return StateAction::None;
        }
        let next = target_e.min(self.e_len - 1);
        if next != self.e_index {
            self.e_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn step_level(&mut self, delta: isize) -> StateAction {
        if self.z_len <= 1 {
            return StateAction::None;
        }
        let next = (self.z_index as isize + delta).clamp(0, (self.z_len - 1) as isize) as usize;
        if next != self.z_index {
            self.z_index = next;
            StateAction::ReloadSlice
        } else {
            StateAction::None
        }
    }

    pub fn cycle_variable(&mut self, delta: isize) -> StateAction {
        if self.var_names.is_empty() {
            return StateAction::None;
        }
        let len = self.var_names.len() as isize;
        let next = ((self.var_index as isize + delta).rem_euclid(len)) as usize;
        self.var_index = next;
        let name = self.var_names[next].clone();
        self.active_field = ActiveField::Variable(name.clone());
        self.set_status(StatusLevel::Info, format!("Variable: {name}"));
        StateAction::ReloadSlice
    }

    pub fn reset_view(&mut self) {
        self.viewport = GridBox::full(self.grid_width, self.grid_height);
        self.geo_viewport = self.full_geo_bounds;
        self.clear_visual_state();
        self.mode = VimMode::Normal;
        self.set_selection(None);
        self.info_panel = None;
        self.step_diff_mode = false;
        self.scale.locked = false;
        self.close_split();
        self.set_status(
            StatusLevel::Info,
            "Reset viewport, selection, split pane, diff mode, and scale lock",
        );
    }

    pub fn refresh_search_matches(&mut self) {
        let q = self.search_query.to_ascii_lowercase();
        self.search_matches = self
            .var_search_index
            .iter()
            .filter(|entry| {
                q.is_empty()
                    || entry.name.to_ascii_lowercase().contains(&q)
                    || entry
                        .alias
                        .as_deref()
                        .is_some_and(|a| a.to_ascii_lowercase().contains(&q))
                    || entry
                        .long_name
                        .as_deref()
                        .is_some_and(|l| l.to_ascii_lowercase().contains(&q))
            })
            .map(|entry| entry.name.clone())
            .collect();
    }

    pub fn sync_scale_from_slice(&mut self, slice: &Slice2D) {
        if slice.width != self.grid_width || slice.height != self.grid_height {
            self.grid_width = slice.width;
            self.grid_height = slice.height;
            self.viewport = GridBox::full(slice.width, slice.height);
            self.cursor.i = self.cursor.i.min(slice.width.saturating_sub(1));
            self.cursor.j = self.cursor.j.min(slice.height.saturating_sub(1));
            self.set_selection(None);
        }

        if !self.scale.locked && slice.stats.valid_count > 0 {
            let mut vmin = slice.stats.min;
            let mut vmax = slice.stats.max;
            if (vmax - vmin).abs() < 1e-12 {
                vmin -= 0.5;
                vmax += 0.5;
            }
            self.scale.vmin = vmin;
            self.scale.vmax = vmax;
        }
    }

    pub fn probe(&self, slice: &Slice2D, meta: &DatasetMetadata) -> ProbeInfo {
        let value = slice.get(self.cursor.i, self.cursor.j).unwrap_or(f32::NAN);
        let pt_ref = if self.is_unstructured {
            PointRef::Point(self.cursor.i)
        } else {
            PointRef::Grid {
                i: self.cursor.i,
                j: self.cursor.j,
            }
        };
        let lon_lat = meta.grid.lon_lat_of(pt_ref);
        let point_id = meta.grid.point_id_of(pt_ref).map(ToString::to_string);
        ProbeInfo {
            i: self.cursor.i,
            j: self.cursor.j,
            is_unstructured: self.is_unstructured,
            point_id,
            lon: lon_lat.map(|(lon, _)| lon),
            lat: lon_lat.map(|(_, lat)| lat),
            value,
        }
    }

    pub fn query_option(&self, key: &str) -> Option<String> {
        match key.to_ascii_lowercase().as_str() {
            "cmap" | "colormap" => Some(self.scale.colormap.name().to_string()),
            "scale" | "clim" => Some(if self.scale.locked {
                format!("{:.4}..{:.4} (locked)", self.scale.vmin, self.scale.vmax)
            } else {
                format!("auto ({:.4}..{:.4})", self.scale.vmin, self.scale.vmax)
            }),
            "aspect" => Some(self.aspect_mode.label().to_string()),
            "coast" | "coastline" => Some(self.coastline_mode.label().to_string()),
            "grid" | "graticule" => {
                Some(if self.show_graticule { "on" } else { "off" }.to_string())
            }
            "lock" => Some(if self.scale.locked { "lock" } else { "nolock" }.to_string()),
            "diff" => Some(if self.step_diff_mode { "diff" } else { "nodiff" }.to_string()),
            "fps" => Some(format!("{:.1}", self.playback_fps)),
            "psize" => Some(format!("{:.1}", self.point_size)),
            "interp" | "method" => Some(self.interp_method.name().to_string()),
            _ => None,
        }
    }

    pub fn insert_text_input(&mut self, text: &str) -> bool {
        let sanitized: String = text
            .chars()
            .map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        if sanitized.is_empty() {
            return false;
        }
        match self.mode {
            VimMode::Command => {
                self.cmdline_buffer.push_str(&sanitized);
                true
            }
            VimMode::Search => {
                self.search_query.push_str(&sanitized);
                self.refresh_search_matches();
                true
            }
            _ => false,
        }
    }

    pub fn apply_commands(
        &mut self,
        commands: Vec<Command>,
        meta: &DatasetMetadata,
    ) -> Result<CommandOutcome, String> {
        let mut combined = CommandOutcome::default();
        for cmd in commands {
            let step = self.apply_command(cmd, meta)?;
            combined.needs_reload |= step.needs_reload;
            combined.split_refresh |= step.split_refresh;
            combined.should_quit |= step.should_quit;
            if step.inspect_request.is_some() {
                combined.inspect_request = step.inspect_request;
            }
            if step.switch_buffer.is_some() {
                combined.switch_buffer = step.switch_buffer;
            }
            if step.io_request.is_some() {
                combined.io_request = step.io_request;
            }
            if combined.should_quit {
                break;
            }
        }
        Ok(combined)
    }

    pub fn apply_command(
        &mut self,
        cmd: Command,
        meta: &DatasetMetadata,
    ) -> Result<CommandOutcome, String> {
        let mut out = CommandOutcome::default();
        match cmd {
            Command::ISel(items) => {
                out.needs_reload = self.apply_isel(&items, meta)?;
                if self.layout.is_split() {
                    out.split_refresh = true;
                }
            }
            Command::Sel(items) => {
                out.needs_reload = self.apply_sel(&items, meta)?;
                if self.layout.is_split() {
                    out.split_refresh = true;
                }
            }
            Command::DisplayExpr { source, ast } => {
                if let Expr::Var(ref name) = ast
                    && let Some(vm) = meta.variable(name)
                {
                    if !vm.is_plottable() {
                        return Err(format!("variable '{}' is not a plottable field", vm.name));
                    }
                    if let Some(pos) = self.var_names.iter().position(|n| n == &vm.name) {
                        self.var_index = pos;
                    }
                    self.active_field = ActiveField::Variable(vm.name.clone());
                    self.set_status(StatusLevel::Info, format!("Display: {}", vm.name));
                } else {
                    self.set_status(StatusLevel::Info, format!("Display: {source}"));
                    self.active_field = ActiveField::Expression { source, ast };
                }
                out.needs_reload = true;
                if self.layout.is_split() {
                    out.split_refresh = true;
                }
            }
            Command::Set(ops) => {
                let prev_interp = self.interp_method;
                out.needs_reload = self.apply_set(&ops)?;
                if (out.needs_reload || self.interp_method != prev_interp) && self.layout.is_split()
                {
                    out.split_refresh = true;
                }
            }
            Command::Info(target) => {
                out.inspect_request = Some(InspectRequest::Info(target));
            }
            Command::Help(target) => {
                out.inspect_request = Some(InspectRequest::Help(target));
            }
            Command::TimeSeries => {
                self.open_time_series_pane();
                out.split_refresh = true;
            }
            Command::XSec(spec) => {
                self.open_xsec_pane(spec);
                out.split_refresh = true;
            }
            Command::Only => {
                if !self.layout.is_split() {
                    self.set_status(StatusLevel::Info, "Already in single-map view");
                } else if self.focused_pane == FocusedPane::PrimaryMap {
                    self.close_split();
                    self.set_status(StatusLevel::Info, "Closed split pane (:only)");
                } else {
                    return Err(
                        "cannot make secondary pane the only window (use ':close' to close this pane, or focus MAP for ':only')"
                            .to_string(),
                    );
                }
            }
            Command::Close => {
                if self.layout.is_split() && self.focused_pane == FocusedPane::Secondary {
                    self.close_split();
                    self.set_status(StatusLevel::Info, "Closed split pane (:close)");
                } else if self.layout.is_split() {
                    return Err(
                        "cannot close the primary map pane (use ':only' to close the lower pane, or focus it and run ':close')"
                            .to_string(),
                    );
                } else {
                    return Err("cannot close the primary map window (use ':q' to quit)".to_string());
                }
            }
            Command::BufferList => {
                let panel = self.build_buffer_list_panel();
                self.open_text_pane(panel);
            }
            Command::BufferStep(delta) => {
                if self.buffers.len() <= 1 {
                    return Err("only 1 buffer open (use multiple files for :bn / :bp)".to_string());
                }
                if let Some(target) = self.next_buffer_index(delta) {
                    out.switch_buffer = Some(target);
                }
            }
            Command::BufferSelect(query) => {
                let target = self.resolve_buffer_target(&query)?;
                out.switch_buffer = Some(target);
            }
            Command::Write { source, target } => {
                out.io_request = Some(IoRequest::Write { source, target });
            }
            Command::Shell(cmd) => {
                out.io_request = Some(IoRequest::Shell(cmd));
            }
            Command::Edit { path, force } => {
                out.io_request = Some(IoRequest::Edit { path, force });
            }
            Command::OpenLauncher => {
                out.io_request = Some(IoRequest::OpenLauncher);
            }
            Command::Diagnose => {
                out.io_request = Some(IoRequest::Diagnose);
            }
            Command::ExportToml { path, force } => {
                out.io_request = Some(IoRequest::ExportToml { path, force });
            }
            Command::Zoom => {
                if self.focused_pane == FocusedPane::Secondary
                    && matches!(self.layout.secondary(), Some(SecondaryPane::TimeSeries))
                    && let Some((t0, t1)) = self.active_ts_selection()
                {
                    self.ts_viewport = Some((t0, t1));
                    self.t_index = self.t_index.clamp(t0, t1);
                    self.set_status(StatusLevel::Info, format!("Zoomed time axis to t=[{t0}..{t1}]"));
                    out.needs_reload = true;
                } else {
                    self.zoom_to_selection(Some(&meta.grid))?;
                }
            }
            Command::Unzoom => {
                self.viewport = GridBox::full(self.grid_width, self.grid_height);
                self.geo_viewport = self.full_geo_bounds;
                self.ts_viewport = None;
                self.set_status(StatusLevel::Info, "Unzoomed to full domain and time range");
            }
            Command::Clear => {
                self.set_selection(None);
                self.ts_selection = None;
                self.ts_visual_anchor = None;
                if self.layout.is_split() {
                    out.split_refresh = true;
                }
                self.set_status(StatusLevel::Info, "Cleared active selection");
            }
            Command::ResetView => {
                self.reset_view();
                out.needs_reload = true;
            }
            Command::Quit => {
                out.should_quit = true;
            }
        }
        Ok(out)
    }

    fn apply_isel(
        &mut self,
        items: &[IndexSelectionItem],
        meta: &DatasetMetadata,
    ) -> Result<bool, String> {
        let mut needs_reload = false;
        let mut x_res: Option<ResolvedIndex> = None;
        let mut y_res: Option<ResolvedIndex> = None;
        let mut p_res: Option<ResolvedIndex> = None;
        let mut summary = Vec::new();

        for item in items {
            let axis = resolve_axis_name(&item.axis, meta)?;
            match axis {
                LogicalAxis::T => {
                    let r = item.spec.resolve(self.t_len, self.t_index)?;
                    let idx = match r {
                        ResolvedIndex::Single(i) => i,
                        ResolvedIndex::Range { start, .. } => start,
                    };
                    if idx != self.t_index {
                        self.t_index = idx;
                        needs_reload = true;
                    }
                    summary.push(format!("t={idx}"));
                }
                LogicalAxis::Z => {
                    let r = item.spec.resolve(self.z_len, self.z_index)?;
                    let idx = match r {
                        ResolvedIndex::Single(i) => i,
                        ResolvedIndex::Range { start, .. } => start,
                    };
                    if idx != self.z_index {
                        self.z_index = idx;
                        needs_reload = true;
                    }
                    summary.push(format!("z={idx}"));
                }
                LogicalAxis::E => {
                    let r = item.spec.resolve(self.e_len, self.e_index)?;
                    let idx = match r {
                        ResolvedIndex::Single(i) => i,
                        ResolvedIndex::Range { start, .. } => start,
                    };
                    if idx != self.e_index {
                        self.e_index = idx;
                        needs_reload = true;
                    }
                    summary.push(format!("e={idx}"));
                }
                LogicalAxis::X => {
                    x_res = Some(item.spec.resolve(self.grid_width, self.cursor.i)?);
                }
                LogicalAxis::Y => {
                    y_res = Some(item.spec.resolve(self.grid_height, self.cursor.j)?);
                }
                LogicalAxis::Point => {
                    let n = meta.grid.point_count();
                    let cur = self.cursor.j * self.grid_width + self.cursor.i;
                    p_res = Some(item.spec.resolve(n, cur)?);
                }
            }
        }

        if let Some(pr) = p_res {
            match pr {
                ResolvedIndex::Single(idx) => {
                    if self.grid_width > 0 {
                        self.cursor.i = idx % self.grid_width;
                        self.cursor.j = (idx / self.grid_width).min(self.grid_height.saturating_sub(1));
                    }
                    summary.push(format!("p={idx}"));
                }
                ResolvedIndex::Range { start, end_inc } => {
                    let indices: Vec<usize> = (start..=end_inc).collect();
                    let label = format!("isel p={start}:{}", end_inc + 1);
                    let sel = PointSelection::from_linear_indices(
                        indices,
                        self.grid_width,
                        !meta.grid.is_unstructured(),
                        label,
                    );
                    summary.push(format!("p={start}:{} ({} pts)", end_inc + 1, sel.count()));
                    self.set_selection(Some(sel));
                }
            }
        }

        if x_res.is_some() || y_res.is_some() {
            let has_range = matches!(x_res, Some(ResolvedIndex::Range { .. }))
                || matches!(y_res, Some(ResolvedIndex::Range { .. }));
            if !has_range {
                if let Some(ResolvedIndex::Single(i)) = x_res {
                    self.cursor.i = i;
                    summary.push(format!("x={i}"));
                }
                if let Some(ResolvedIndex::Single(j)) = y_res {
                    self.cursor.j = j;
                    summary.push(format!("y={j}"));
                }
            } else {
                let (i_min, i_max) = match x_res {
                    Some(ResolvedIndex::Range { start, end_inc }) => (start, end_inc),
                    Some(ResolvedIndex::Single(i)) => (i, i),
                    None => (0, self.grid_width.saturating_sub(1)),
                };
                let (j_min, j_max) = match y_res {
                    Some(ResolvedIndex::Range { start, end_inc }) => (start, end_inc),
                    Some(ResolvedIndex::Single(j)) => (j, j),
                    None => (0, self.grid_height.saturating_sub(1)),
                };
                let region = GridBox {
                    i_min,
                    i_max,
                    j_min,
                    j_max,
                };
                let full = GridBox::full(self.grid_width, self.grid_height);
                if region == full {
                    self.set_selection(None);
                    summary.push("selection cleared (full domain)".to_string());
                } else {
                    let label = format!("isel x={i_min}:{} y={j_min}:{}", i_max + 1, j_max + 1);
                    let sel = PointSelection::from_grid_box(region, label);
                    summary.push(format!(
                        "sel x=[{i_min}..{i_max}] y=[{j_min}..{j_max}] ({} pts)",
                        sel.count()
                    ));
                    self.set_selection(Some(sel));
                }
            }
        }

        if !summary.is_empty() {
            self.set_status(StatusLevel::Info, format!("isel: {}", summary.join(" ")));
        }
        Ok(needs_reload)
    }

    fn apply_sel(
        &mut self,
        items: &[ValueSelectionItem],
        meta: &DatasetMetadata,
    ) -> Result<bool, String> {
        let mut needs_reload = false;
        let mut lon_single: Option<f64> = None;
        let mut lat_single: Option<f64> = None;
        let mut lon_range: Option<(f64, f64)> = None;
        let mut lat_range: Option<(f64, f64)> = None;
        let mut clear_spatial = false;
        let mut label_parts = Vec::new();
        let mut summary = Vec::new();

        for item in items {
            let axis = resolve_axis_name(&item.axis, meta)?;
            match axis {
                LogicalAxis::T => {
                    let idx = resolve_coord_value_spec(&item.spec, meta.t_axis.as_ref(), "time")?;
                    if idx != self.t_index {
                        self.t_index = idx;
                        needs_reload = true;
                    }
                    let lbl = meta
                        .t_axis
                        .as_ref()
                        .and_then(|a| a.format_time_at(idx))
                        .unwrap_or_else(|| format!("#{idx}"));
                    summary.push(format!("t={lbl}"));
                }
                LogicalAxis::Z => {
                    let idx = resolve_coord_value_spec(&item.spec, meta.z_axis.as_ref(), "lev")?;
                    if idx != self.z_index {
                        self.z_index = idx;
                        needs_reload = true;
                    }
                    summary.push(format!("z=#{idx}"));
                }
                LogicalAxis::E => {
                    let idx = resolve_coord_value_spec(&item.spec, meta.e_axis.as_ref(), "ens")?;
                    if idx != self.e_index {
                        self.e_index = idx;
                        needs_reload = true;
                    }
                    if let Some(lbl) = meta.e_axis.as_ref().and_then(|a| a.label_at(idx)) {
                        summary.push(format!("e=#{idx} ({lbl})"));
                    } else {
                        summary.push(format!("e=#{idx}"));
                    }
                }
                LogicalAxis::X => match &item.spec {
                    ValueSpec::All => clear_spatial = true,
                    ValueSpec::Single(s) => {
                        let v = parse_f64_coord(s, &item.axis)?;
                        lon_single = Some(v);
                        label_parts.push(format!("{}={s}", item.axis));
                    }
                    ValueSpec::Range { start, end } => {
                        let bounds = meta.grid.coordinate_bounds().map(|(xb, _)| xb);
                        let lo = match start {
                            Some(s) => parse_f64_coord(s, &item.axis)?,
                            None => bounds.map_or(f64::NEG_INFINITY, |(a, _)| a),
                        };
                        let hi = match end {
                            Some(s) => parse_f64_coord(s, &item.axis)?,
                            None => bounds.map_or(f64::INFINITY, |(_, b)| b),
                        };
                        lon_range = Some((lo, hi));
                        label_parts.push(format!(
                            "{}={}..{}",
                            item.axis,
                            start.as_deref().unwrap_or(""),
                            end.as_deref().unwrap_or("")
                        ));
                    }
                },
                LogicalAxis::Y => match &item.spec {
                    ValueSpec::All => clear_spatial = true,
                    ValueSpec::Single(s) => {
                        let v = parse_f64_coord(s, &item.axis)?;
                        lat_single = Some(v);
                        label_parts.push(format!("{}={s}", item.axis));
                    }
                    ValueSpec::Range { start, end } => {
                        let bounds = meta.grid.coordinate_bounds().map(|(_, yb)| yb);
                        let lo = match start {
                            Some(s) => parse_f64_coord(s, &item.axis)?,
                            None => bounds.map_or(f64::NEG_INFINITY, |(a, _)| a),
                        };
                        let hi = match end {
                            Some(s) => parse_f64_coord(s, &item.axis)?,
                            None => bounds.map_or(f64::INFINITY, |(_, b)| b),
                        };
                        lat_range = Some((lo, hi));
                        label_parts.push(format!(
                            "{}={}..{}",
                            item.axis,
                            start.as_deref().unwrap_or(""),
                            end.as_deref().unwrap_or("")
                        ));
                    }
                },
                LogicalAxis::Point => {
                    return Err(
                        "point axis 'p' is index-addressed; use ':isel p=...' or ':sel lon=... lat=...'"
                            .to_string(),
                    );
                }
            }
        }

        if clear_spatial && lon_range.is_none() && lat_range.is_none() {
            self.set_selection(None);
            summary.push("spatial selection cleared".to_string());
        } else if lon_range.is_some() || lat_range.is_some() {
            let eff_lon = lon_range.or_else(|| lon_single.map(|v| (v, v)));
            let eff_lat = lat_range.or_else(|| lat_single.map(|v| (v, v)));
            let indices = meta.grid.select_points_in_lonlat(eff_lon, eff_lat);
            if indices.is_empty() {
                return Err(format!(
                    "no sample points match :sel {}",
                    label_parts.join(" ")
                ));
            }
            let label = format!("sel {}", label_parts.join(" "));
            let sel = PointSelection::from_linear_indices(
                indices,
                self.grid_width,
                !meta.grid.is_unstructured(),
                label,
            );
            summary.push(format!("{} ({} pts)", sel.summary_label(), sel.count()));
            self.set_selection(Some(sel));
        } else if lon_single.is_some() || lat_single.is_some() {
            let cur_ll = meta.grid.lon_lat_at(self.cursor.i, self.cursor.j);
            let target_lon = lon_single
                .or_else(|| cur_ll.map(|(lon, _)| lon))
                .ok_or_else(|| "dataset lacks horizontal coordinates for :sel".to_string())?;
            let target_lat = lat_single
                .or_else(|| cur_ll.map(|(_, lat)| lat))
                .ok_or_else(|| "dataset lacks horizontal coordinates for :sel".to_string())?;
            let pt = meta
                .grid
                .nearest_point(target_lon, target_lat)
                .ok_or_else(|| "dataset lacks horizontal coordinates for :sel".to_string())?;
            match pt {
                PointRef::Grid { i, j } => {
                    self.cursor = GridCursor { i, j };
                    summary.push(format!("point ({i},{j})"));
                }
                PointRef::Point(idx) => {
                    self.cursor = GridCursor { i: idx, j: 0 };
                    summary.push(format!("point #{idx}"));
                }
            }
        }

        if !summary.is_empty() {
            self.set_status(StatusLevel::Info, format!("sel: {}", summary.join(" | ")));
        }
        Ok(needs_reload)
    }

    fn apply_set(&mut self, ops: &[SetOp]) -> Result<bool, String> {
        let mut needs_reload = false;
        let mut msgs = Vec::new();

        for op in ops {
            match op {
                SetOp::ShowAll => {
                    msgs.push(format!(
                        "cmap={} scale={} aspect={} coast={} grid={} interp={} lock={} diff={} fps={:.1} psize={:.1}",
                        self.scale.colormap.name(),
                        if self.scale.locked {
                            format!("{:.3}..{:.3}", self.scale.vmin, self.scale.vmax)
                        } else {
                            "auto".to_string()
                        },
                        self.aspect_mode.label(),
                        self.coastline_mode.label(),
                        if self.show_graticule { "on" } else { "off" },
                        self.interp_method.name(),
                        self.scale.locked,
                        self.step_diff_mode,
                        self.playback_fps,
                        self.point_size
                    ));
                }
                SetOp::Query(key) => {
                    let val = self.query_option(key).ok_or_else(|| {
                        format!(
                            "unknown option '{key}' (options: cmap, scale, aspect, coast, grid, interp, lock, diff, fps, psize)"
                        )
                    })?;
                    msgs.push(format!("{key}={val}"));
                }
                SetOp::Toggle(key) => match key.as_str() {
                    "lock" => {
                        self.scale.locked = !self.scale.locked;
                        msgs.push(if self.scale.locked { "lock" } else { "nolock" }.to_string());
                    }
                    "diff" => {
                        self.step_diff_mode = !self.step_diff_mode;
                        needs_reload = true;
                        msgs.push(if self.step_diff_mode { "diff" } else { "nodiff" }.to_string());
                    }
                    "aspect" => {
                        self.aspect_mode = self.aspect_mode.toggle();
                        msgs.push(format!("aspect={}", self.aspect_mode.label()));
                    }
                    "coast" | "coastline" => {
                        self.coastline_mode = self.coastline_mode.toggle();
                        msgs.push(format!("coast={}", self.coastline_mode.label()));
                    }
                    "grid" | "graticule" => {
                        self.show_graticule = !self.show_graticule;
                        msgs.push(format!(
                            "grid={}",
                            if self.show_graticule { "on" } else { "off" }
                        ));
                    }
                    _ => return Err(format!("option '{key}' does not support '!' toggle")),
                },
                SetOp::Enable(key) => match key.as_str() {
                    "lock" => {
                        self.scale.locked = true;
                        msgs.push("lock".to_string());
                    }
                    "diff" => {
                        self.step_diff_mode = true;
                        needs_reload = true;
                        msgs.push("diff".to_string());
                    }
                    "coast" | "coastline" => {
                        if !self.coastline_mode.is_enabled() {
                            self.coastline_mode = CoastlineMode::Auto;
                        }
                        msgs.push(format!("coast={}", self.coastline_mode.label()));
                    }
                    "grid" | "graticule" => {
                        self.show_graticule = true;
                        msgs.push("grid=on".to_string());
                    }
                    _ => {
                        return Err(format!(
                            "unknown boolean option '{key}' (try ':set {key}=<val>' or ':h set')"
                        ));
                    }
                },
                SetOp::Disable(key) => match key.as_str() {
                    "lock" => {
                        self.scale.locked = false;
                        needs_reload = true;
                        msgs.push("nolock".to_string());
                    }
                    "diff" => {
                        self.step_diff_mode = false;
                        needs_reload = true;
                        msgs.push("nodiff".to_string());
                    }
                    "coast" | "coastline" => {
                        self.coastline_mode = CoastlineMode::Off;
                        msgs.push("coast=off".to_string());
                    }
                    "grid" | "graticule" => {
                        self.show_graticule = false;
                        msgs.push("grid=off".to_string());
                    }
                    _ => return Err(format!("unknown boolean option 'no{key}'")),
                },
                SetOp::Assign { key, value } => match key.as_str() {
                    "cmap" | "colormap" => {
                        let cmap = ColormapId::parse(value).ok_or_else(|| {
                            format!("unknown colormap '{value}' (viridis|turbo|rdbu|plasma|gray)")
                        })?;
                        self.scale.colormap = cmap;
                        msgs.push(format!("cmap={}", cmap.name()));
                    }
                    "scale" | "clim" => {
                        if value.eq_ignore_ascii_case("auto") {
                            self.scale.locked = false;
                            needs_reload = true;
                            msgs.push("scale=auto".to_string());
                        } else {
                            let Some((a, b)) = value.split_once("..") else {
                                return Err(format!(
                                    "invalid scale '{value}' (expected 'auto' or '<vmin>..<vmax>')"
                                ));
                            };
                            let vmin = a
                                .parse::<f32>()
                                .map_err(|_| format!("invalid vmin '{a}'"))?;
                            let vmax = b
                                .parse::<f32>()
                                .map_err(|_| format!("invalid vmax '{b}'"))?;
                            if !vmin.is_finite() || !vmax.is_finite() {
                                return Err("scale bounds must be finite floats".to_string());
                            }
                            self.scale.vmin = vmin;
                            self.scale.vmax = vmax;
                            self.scale.locked = true;
                            msgs.push(format!("scale={vmin:.3}..{vmax:.3}"));
                        }
                    }
                    "aspect" => {
                        let mode = AspectMode::parse(value)
                            .ok_or_else(|| format!("unknown aspect '{value}' (fit|fill)"))?;
                        self.aspect_mode = mode;
                        msgs.push(format!("aspect={}", mode.label()));
                    }
                    "fps" => {
                        let fps = value
                            .parse::<f32>()
                            .map_err(|_| format!("invalid fps '{value}'"))?;
                        if !(0.5..=120.0).contains(&fps) {
                            return Err("fps must be within 0.5..120".to_string());
                        }
                        self.playback_fps = fps;
                        msgs.push(format!("fps={fps:.1}"));
                    }
                    "psize" => {
                        let psize = value
                            .parse::<f32>()
                            .map_err(|_| format!("invalid psize '{value}'"))?;
                        if !(1.0..=32.0).contains(&psize) {
                            return Err("psize must be within 1.0..32.0".to_string());
                        }
                        self.point_size = psize;
                        msgs.push(format!("psize={psize:.1}"));
                    }
                    "interp" | "method" => {
                        let m = InterpMethod::parse(value).ok_or_else(|| {
                            format!("unknown interp '{value}' (bilinear|bicubic|nearest)")
                        })?;
                        self.interp_method = m;
                        msgs.push(format!("interp={}", m.name()));
                    }
                    "coast" | "coastline" => {
                        let mode = CoastlineMode::parse(value).ok_or_else(|| {
                            format!("unknown coast mode '{value}' (auto|low|med|high|on|off)")
                        })?;
                        self.coastline_mode = mode;
                        msgs.push(format!("coast={}", mode.label()));
                    }
                    "grid" | "graticule" => {
                        let enabled = match value.trim().to_ascii_lowercase().as_str() {
                            "on" | "true" | "1" | "auto" => true,
                            "off" | "false" | "0" | "none" => false,
                            _ => {
                                return Err(format!("unknown grid setting '{value}' (on|off)"));
                            }
                        };
                        self.show_graticule = enabled;
                        msgs.push(format!("grid={}", if enabled { "on" } else { "off" }));
                    }
                    _ => {
                        return Err(format!(
                            "unknown option '{key}' (options: cmap, scale, aspect, coast, grid, interp, lock, diff, fps, psize)"
                        ));
                    }
                },
            }
        }

        if !msgs.is_empty() {
            self.set_status(StatusLevel::Info, msgs.join("  "));
        }
        Ok(needs_reload)
    }
}

pub fn resolve_axis_name(raw: &str, meta: &DatasetMetadata) -> Result<LogicalAxis, String> {
    if let Some(ref ax) = meta.t_axis
        && ax.name.eq_ignore_ascii_case(raw)
    {
        return Ok(LogicalAxis::T);
    }
    if let Some(ref ax) = meta.z_axis
        && ax.name.eq_ignore_ascii_case(raw)
    {
        return Ok(LogicalAxis::Z);
    }
    if let Some(ref ax) = meta.e_axis
        && ax.name.eq_ignore_ascii_case(raw)
    {
        return Ok(LogicalAxis::E);
    }

    for var in &meta.variables {
        for ((dim_name, _), axis_opt) in var.dims.iter().zip(var.logical_axes.iter()) {
            if dim_name.eq_ignore_ascii_case(raw)
                && let Some(axis) = axis_opt
            {
                return Ok(*axis);
            }
        }
    }

    match raw.to_ascii_lowercase().as_str() {
        "t" | "time" | "valid_time" => Ok(LogicalAxis::T),
        "z" | "lev" | "level" | "plev" => Ok(LogicalAxis::Z),
        "y" | "lat" | "latitude" => Ok(LogicalAxis::Y),
        "x" | "lon" | "longitude" => Ok(LogicalAxis::X),
        "e" | "ens" | "member" => Ok(LogicalAxis::E),
        "p" | "point" | "points" | "ncol" | "ncells" | "station" => Ok(LogicalAxis::Point),
        _ => Err(format!(
            "unknown axis '{raw}' (use dataset dim names or x/y/z/t/e/p, lon/lat/lev/time)"
        )),
    }
}

fn resolve_coord_value_spec(
    spec: &ValueSpec,
    axis: Option<&CoordAxis>,
    label: &str,
) -> Result<usize, String> {
    let Some(coord_axis) = axis else {
        return Err(format!("axis '{label}' has no physical coordinates"));
    };
    match spec {
        ValueSpec::All => Ok(0),
        ValueSpec::Single(raw) => coord_axis.nearest_index_for_query(raw),
        ValueSpec::Range { start, end } => {
            if let Some(s) = start {
                coord_axis.nearest_index_for_query(s)
            } else if let Some(e) = end {
                coord_axis.nearest_index_for_query(e)
            } else {
                Ok(0)
            }
        }
    }
}

fn parse_f64_coord(raw: &str, axis: &str) -> Result<f64, String> {
    raw.parse::<f64>()
        .map_err(|_| format!("invalid numeric coordinate '{raw}' for axis '{axis}'"))
}
