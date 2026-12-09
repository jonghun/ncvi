pub mod buffers;
pub mod compute;
pub mod launcher_history;
pub mod launcher_parser;
#[cfg(target_os = "macos")]
mod macos_open;
pub mod external_io;
pub mod session;
#[cfg(target_os = "windows")]
pub mod windows_launcher;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::descriptor::{LogicalAxis, ResolvedDescriptor};
use crate::renderer::{HudSnapshot, WgpuRenderer, WindowLayout, format_compact_value};
use crate::storage::{CachedStorage, Slice2D, SliceKey, SlicePrefetcher};
use crate::vim_state::{
    ActiveField, FocusedPane, HELP_WRAP_COLS, InspectRequest, InspectTarget, IoRequest, KeyInput,
    SecondaryPane, StateAction, StatusLevel, ViewerState, VimMode, XSecPreset,
    build_help_panel_with_width, build_info_panel,
};

pub use buffers::{BufferManager, edit_dataset_session, open_resolved_paths, switch_buffer_session};
pub use compute::{compute_active_slice, compute_time_series, compute_xsec};
pub use launcher_history::LauncherHistory;
pub use launcher_parser::{
    ParsedLauncherInput, PostOpenPanel, merge_launcher_overrides, parse_launcher_input,
    parse_launcher_input_with_options,
};
pub use session::{
    BuiltSession, SessionRequest, build_session, diagnose_and_emit_toml_for_paths,
    quick_probe_dataset_summary,
};
pub use external_io::{
    ShellOutcome, WriteOutcome, active_geo_bbox, copy_to_clipboard, execute_write, expand_path_arg,
    expand_shell_placeholders, read_from_clipboard, run_export_toml, run_live_diagnose,
    run_shell_command, write_stdout_bytes,
};

#[derive(Debug, Clone)]
pub enum AppUserEvent {
    OpenPaths(Vec<PathBuf>),
}

#[derive(Debug, Clone, Default)]
pub struct IoDispatchOutcome {
    pub session_replaced: bool,
    pub cli_notice: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_io_request(
    io_req: IoRequest,
    active_slice: Option<&Slice2D>,
    buffer_manager: &mut Option<BufferManager>,
    storage: &mut Arc<CachedStorage>,
    state: &mut ViewerState,
    resolved: &ResolvedDescriptor,
    cache_slices: usize,
) -> Result<IoDispatchOutcome, String> {
    let mut outcome = IoDispatchOutcome::default();
    match io_req {
        IoRequest::Write { source, target } => {
            let owned_slice = if active_slice.is_none() {
                let s = compute_active_slice(storage, state)?;
                state.sync_scale_from_slice(&s);
                Some(s)
            } else {
                None
            };
            let slice_ref = active_slice.or(owned_slice.as_deref());
            let wout = execute_write(source, &target, storage, state, slice_ref)?;
            if !wout.wrote_stdout {
                outcome.cli_notice = Some(format!("[WRITE] {}", wout.status));
            }
            state.set_status(StatusLevel::Info, wout.status);
            if let Some(panel) = wout.panel {
                state.open_text_pane(panel);
            }
        }
        IoRequest::Shell(raw_cmd) => {
            let sout = run_shell_command(&raw_cmd, storage, state)?;
            let level = if sout.exit_code == 0 {
                StatusLevel::Info
            } else {
                StatusLevel::Warning
            };
            state.set_status(level, sout.status);
            state.open_text_pane(sout.panel);
        }
        IoRequest::Edit { path, force } => {
            edit_dataset_session(
                path.as_deref(),
                force,
                buffer_manager,
                storage,
                state,
                resolved,
                cache_slices,
            )?;
            outcome.session_replaced = true;
        }
        IoRequest::OpenLauncher => {
            return Err("session launcher dialog is only available in interactive GUI mode".to_string());
        }
        IoRequest::Diagnose => {
            let (level, status, panel) = run_live_diagnose(storage, state, resolved);
            state.set_status(level, status);
            state.open_text_pane(panel);
        }
        IoRequest::ExportToml { path, force } => {
            let wout = run_export_toml(path.as_deref(), force, storage, state, resolved)?;
            if !wout.wrote_stdout {
                outcome.cli_notice = Some(format!("[TOML] {}", wout.status));
            }
            state.set_status(StatusLevel::Info, wout.status);
            if let Some(panel) = wout.panel {
                state.open_text_pane(panel);
            }
        }
    }
    Ok(outcome)
}

pub struct NcviApp {
    storage: Arc<CachedStorage>,
    buffer_manager: Option<BufferManager>,
    resolved: ResolvedDescriptor,
    prefetcher: SlicePrefetcher,
    state: ViewerState,
    last_t_index: usize,
    last_z_index: usize,
    last_e_index: usize,
    last_diff_mode: bool,
    last_field_label: String,
    current_slice: Option<Arc<Slice2D>>,
    current_hud: Option<HudSnapshot>,
    window: Option<Arc<Window>>,
    renderer: Option<WgpuRenderer>,
    modifiers: ModifiersState,
    next_playback_tick: Option<Instant>,
    active_help_target: Option<InspectTarget>,
    active_help_wrap_cols: usize,
}

impl NcviApp {
    pub fn new(storage: Arc<CachedStorage>, state: ViewerState) -> Self {
        Self::with_buffers(storage, state, None, ResolvedDescriptor::default())
    }

    pub fn with_buffers(
        storage: Arc<CachedStorage>,
        state: ViewerState,
        buffer_manager: Option<BufferManager>,
        resolved: ResolvedDescriptor,
    ) -> Self {
        let prefetcher = SlicePrefetcher::spawn(Arc::clone(&storage));
        let last_t_index = state.t_index;
        let last_z_index = state.z_index;
        let last_e_index = state.e_index;
        let last_diff_mode = state.step_diff_mode;
        let last_field_label = state.active_field.display_label();
        let initial_help_target = state
            .info_panel
            .as_ref()
            .filter(|p| p.title == "HELP — ncvi Ex Commands & Modes")
            .map(|_| InspectTarget::Overview);
        Self {
            storage,
            buffer_manager,
            resolved,
            prefetcher,
            state,
            last_t_index,
            last_z_index,
            last_e_index,
            last_diff_mode,
            last_field_label,
            current_slice: None,
            current_hud: None,
            window: None,
            renderer: None,
            modifiers: ModifiersState::empty(),
            next_playback_tick: None,
            active_help_target: initial_help_target,
            active_help_wrap_cols: HELP_WRAP_COLS,
        }
    }

    pub fn from_built_session(built: BuiltSession) -> Self {
        Self::with_buffers(
            built.storage,
            built.state,
            built.buffer_manager,
            built.resolved,
        )
    }

    pub fn replace_entire_session(&mut self, built: BuiltSession) {
        self.storage = built.storage;
        self.buffer_manager = built.buffer_manager;
        self.resolved = built.resolved;
        self.state = built.state;
        self.current_slice = None;
        self.current_hud = None;
        self.next_playback_tick = None;
        self.active_help_target = self
            .state
            .info_panel
            .as_ref()
            .filter(|p| p.title == "HELP — ncvi Ex Commands & Modes")
            .map(|_| InspectTarget::Overview);
        self.active_help_wrap_cols = HELP_WRAP_COLS;
        self.sync_session_after_storage_replace();
        self.update_hud();
        if let Some(ref win) = self.window {
            win.request_redraw();
        }
    }

    fn open_launcher_modal(&mut self) {
        #[cfg(target_os = "windows")]
        {
            let parent_hwnd = self.window.as_ref().and_then(window_hwnd_isize);
            let cache_cap = self.storage.metrics().capacity.max(1);
            if let Some(built) =
                windows_launcher::run_launcher_and_build_session(parent_hwnd, &[], None, cache_cap)
            {
                self.replace_entire_session(built);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.state.set_status(
                StatusLevel::Info,
                "Use ':e <path>' or drag-and-drop a file onto the window",
            );
            self.update_hud();
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    fn sync_session_after_storage_replace(&mut self) {
        self.prefetcher = SlicePrefetcher::spawn(Arc::clone(&self.storage));
        self.last_t_index = self.state.t_index;
        self.last_z_index = self.state.z_index;
        self.last_e_index = self.state.e_index;
        self.last_diff_mode = self.state.step_diff_mode;
        self.last_field_label = self.state.active_field.display_label();
        self.reload_slice();
        if self.state.layout.is_split() {
            self.refresh_split_pane();
        }
    }

    fn switch_to_buffer(&mut self, target_idx: usize) -> Result<(), String> {
        let Some(ref mut mgr) = self.buffer_manager else {
            return Err("no multi-buffer session active".to_string());
        };
        switch_buffer_session(
            mgr,
            target_idx,
            &mut self.storage,
            &mut self.state,
            &self.resolved,
        )?;
        self.sync_session_after_storage_replace();
        Ok(())
    }

    fn open_external_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let cache_cap = self.storage.metrics().capacity.max(1);
        match open_resolved_paths(
            paths,
            true,
            &mut self.buffer_manager,
            &mut self.storage,
            &mut self.state,
            &self.resolved,
            cache_cap,
        ) {
            Ok(()) => {
                self.sync_session_after_storage_replace();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            Err(msg) => {
                self.state.set_status(StatusLevel::Error, msg);
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
        }
    }

    pub fn run(mut self) -> anyhow::Result<()> {
        self.reload_slice();
        if self.state.layout.is_split() {
            self.refresh_split_pane();
        }
        let event_loop = EventLoop::<AppUserEvent>::with_user_event().build()?;
        #[cfg(target_os = "macos")]
        macos_open::install_open_urls_handler(event_loop.create_proxy());
        event_loop.set_control_flow(ControlFlow::Wait);
        event_loop.run_app(&mut self)?;
        Ok(())
    }

    fn referenced_vars(&self) -> Vec<String> {
        match &self.state.active_field {
            ActiveField::Variable(name) => vec![name.clone()],
            ActiveField::Expression { ast, .. } => ast.referenced_vars(),
        }
    }

    fn all_t_slices_cached(&self) -> bool {
        if self.state.t_len == 0 || self.state.t_len > 64 {
            return false;
        }
        let vars = self.referenced_vars();
        for t in 0..self.state.t_len {
            for v in &vars {
                if !self.storage.contains(&SliceKey::new(
                    v.clone(),
                    t,
                    self.state.z_index,
                    self.state.e_index,
                )) {
                    return false;
                }
            }
        }
        true
    }

    fn all_z_slices_cached(&self) -> bool {
        if self.state.z_len < 2 || self.state.z_len > 64 {
            return false;
        }
        let vars = self.referenced_vars();
        for z in 0..self.state.z_len {
            for v in &vars {
                if !self.storage.contains(&SliceKey::new(
                    v.clone(),
                    self.state.t_index,
                    z,
                    self.state.e_index,
                )) {
                    return false;
                }
            }
        }
        true
    }

    fn reload_slice(&mut self) {
        let t_changed = self.state.t_index != self.last_t_index;
        let z_changed = self.state.z_index != self.last_z_index;
        let e_changed = self.state.e_index != self.last_e_index;
        let diff_changed = self.state.step_diff_mode != self.last_diff_mode;
        let field_label = self.state.active_field.display_label();
        let field_changed = field_label != self.last_field_label;

        let direction = if self.state.t_index < self.last_t_index {
            -1
        } else {
            1
        };
        self.last_t_index = self.state.t_index;
        self.last_z_index = self.state.z_index;
        self.last_e_index = self.state.e_index;
        self.last_diff_mode = self.state.step_diff_mode;
        self.last_field_label = field_label;

        match compute_active_slice(&self.storage, &self.state) {
            Ok(slice) => {
                self.state.sync_scale_from_slice(&slice);
                if let Some(ref mut renderer) = self.renderer {
                    renderer.upload_slice(&slice, &self.storage.metadata().grid);
                }
                self.current_slice = Some(slice);
                self.schedule_prefetch(direction);

                match self.state.layout.secondary().cloned() {
                    Some(SecondaryPane::TimeSeries) => {
                        let is_ens_series = self
                            .state
                            .time_series
                            .as_ref()
                            .is_some_and(|ts| ts.axis == LogicalAxis::E);
                        let needs_ts_refresh = if is_ens_series {
                            t_changed || z_changed || field_changed || diff_changed
                        } else {
                            z_changed || e_changed || field_changed || diff_changed
                        };
                        if needs_ts_refresh {
                            self.refresh_split_pane();
                        }
                    }
                    Some(SecondaryPane::VerticalXSec { .. }) => {
                        let v_axis = self
                            .state
                            .xsec
                            .as_ref()
                            .map(|x| x.vertical_axis)
                            .unwrap_or(LogicalAxis::Z);
                        let is_time_curtain = self
                            .state
                            .xsec
                            .as_ref()
                            .is_some_and(|x| x.time_indices.is_some());
                        let needs_xsec_refresh = match v_axis {
                            LogicalAxis::T => {
                                z_changed || e_changed || field_changed || diff_changed
                            }
                            LogicalAxis::E => {
                                t_changed || z_changed || field_changed || diff_changed
                            }
                            _ if is_time_curtain => e_changed || field_changed || diff_changed,
                            _ => t_changed || e_changed || field_changed || diff_changed,
                        };
                        if needs_xsec_refresh {
                            self.refresh_split_pane();
                        } else if is_time_curtain
                            && t_changed
                            && let Some(ref mut xsec) = self.state.xsec
                            && let Some(ref ts) = xsec.time_indices
                        {
                            xsec.active_x_index = ts.iter().position(|&ti| ti == self.state.t_index);
                        }
                    }
                    Some(SecondaryPane::Text) | None => {}
                }
            }
            Err(err) => {
                self.state.set_status(StatusLevel::Error, err);
            }
        }
    }

    fn refresh_split_pane(&mut self) {
        let Some(pane) = self.state.layout.secondary().cloned() else {
            self.state.time_series = None;
            self.state.set_xsec_data(None);
            return;
        };
        match pane {
            SecondaryPane::TimeSeries => {
                self.state.set_xsec_data(None);
                match compute_time_series(&self.storage, &self.state) {
                    Ok(ts) => {
                        let summary = if ts.axis == LogicalAxis::E {
                            format!(
                                "Ensemble series ({} members, {} pts): mean={}",
                                ts.mean.len(),
                                ts.point_count,
                                format_compact_value(ts.overall_mean)
                            )
                        } else {
                            format!(
                                "Time series ({} steps, {} pts): mean={}",
                                ts.mean.len(),
                                ts.point_count,
                                format_compact_value(ts.overall_mean)
                            )
                        };
                        self.state.time_series = Some(ts);
                        self.state.set_status(StatusLevel::Info, summary);
                    }
                    Err(err) => {
                        self.state.close_split();
                        self.state.set_status(StatusLevel::Warning, err);
                    }
                }
            }
            SecondaryPane::VerticalXSec { spec } => {
                self.state.time_series = None;
                match compute_xsec(&self.storage, &self.state, &spec) {
                    Ok(xsec) => {
                        let summary = format!(
                            "Cross-section ({}x{}, {}): {} ({})",
                            xsec.slice.width,
                            xsec.slice.height,
                            xsec.interp_label,
                            xsec.title,
                            xsec.subtitle
                        );
                        self.state.set_xsec_data(Some(xsec));
                        self.state.set_status(StatusLevel::Info, summary);
                    }
                    Err(err) => {
                        self.state.close_split();
                        self.state.set_status(StatusLevel::Warning, err);
                    }
                }
            }
            SecondaryPane::Text => {
                self.state.time_series = None;
                self.state.set_xsec_data(None);
                if self.state.info_panel.is_none() {
                    self.state.close_split();
                }
            }
        }
    }

    fn maybe_live_update_split_on_cursor(&mut self) {
        if self.state.mode != VimMode::Normal || self.state.focused_pane != FocusedPane::PrimaryMap {
            return;
        }
        match self.state.layout.secondary().cloned() {
            Some(SecondaryPane::TimeSeries) => {
                if self.state.selection.is_none()
                    && self.all_t_slices_cached()
                    && let Ok(ts) = compute_time_series(&self.storage, &self.state)
                {
                    self.state.time_series = Some(ts);
                }
            }
            Some(SecondaryPane::VerticalXSec { spec }) => {
                let is_cursor_driven = spec.axes.is_empty()
                    && matches!(
                        spec.preset,
                        XSecPreset::Auto | XSecPreset::Zonal | XSecPreset::Meridional
                    )
                    && spec.vertical_axis.is_none();
                if is_cursor_driven && self.state.selection.is_none() && self.all_z_slices_cached() {
                    if let Ok(xsec) = compute_xsec(&self.storage, &self.state, &spec) {
                        self.state.set_xsec_data(Some(xsec));
                    }
                } else if !self.state.is_unstructured
                    && is_cursor_driven
                    && let Some(ref mut xsec) = self.state.xsec
                {
                    let idx = match xsec.fixed_axis {
                        LogicalAxis::Y => self
                            .state
                            .cursor
                            .i
                            .min(xsec.slice.width.saturating_sub(1)),
                        LogicalAxis::X => {
                            let ny = xsec.slice.width;
                            let j = self.state.cursor.j.min(ny.saturating_sub(1));
                            if self.state.y_descending {
                                ny.saturating_sub(1).saturating_sub(j)
                            } else {
                                j
                            }
                        }
                        _ => 0,
                    };
                    xsec.active_x_index = Some(idx);
                }
            }
            Some(SecondaryPane::Text) | None => {}
        }
    }

    fn schedule_prefetch(&self, direction: isize) {
        let vars = self.referenced_vars();
        self.prefetcher.schedule_time_neighbors(
            &vars,
            self.state.t_index,
            self.state.t_len,
            self.state.z_index,
            self.state.e_index,
            direction,
        );
    }

    fn update_hud(&mut self) {
        if let Some(ref win) = self.window {
            let size = win.inner_size();
            let scale = win.scale_factor() as f32;
            let (rows, cols) = WindowLayout::compute_text_pane_capacity(
                size.width,
                size.height,
                scale,
                self.state.split_ratio,
            );
            self.state.set_text_pane_viewport(rows, cols);

            let is_help_open = matches!(self.state.layout.secondary(), Some(SecondaryPane::Text))
                && self
                    .state
                    .info_panel
                    .as_ref()
                    .is_some_and(|p| p.title.starts_with("HELP"));
            if !is_help_open {
                self.active_help_target = None;
            } else if let Some(ref target) = self.active_help_target {
                let wrap_cols = self
                    .state
                    .text_page_cols
                    .saturating_sub(2)
                    .clamp(40, HELP_WRAP_COLS);
                if wrap_cols != self.active_help_wrap_cols {
                    self.active_help_wrap_cols = wrap_cols;
                    let meta = self.storage.metadata();
                    self.state.info_panel =
                        Some(build_help_panel_with_width(target, meta, wrap_cols));
                    self.state.set_text_pane_viewport(rows, cols);
                }
            }
        }
        let Some(ref slice) = self.current_slice else {
            return;
        };
        let meta = self.storage.metadata();
        let probe = self.state.probe(slice, meta);
        let hud = HudSnapshot::capture(&self.state, meta, slice, probe);

        if let Some(ref win) = self.window {
            win.set_title(&hud.format_window_title());
        }
        self.current_hud = Some(hud);
    }

    fn execute_action(&mut self, action: StateAction, event_loop: &ActiveEventLoop) {
        match action {
            StateAction::None => {}
            StateAction::Redraw => {
                self.maybe_live_update_split_on_cursor();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::ReloadSlice => {
                self.reload_slice();
                if self.state.mode == VimMode::VisualTime
                    && let Some((t0, t1)) = self.state.active_ts_selection()
                    && let Some(msg) = self.state.format_ts_range_summary(t0, t1)
                {
                    self.state.set_status(
                        StatusLevel::Info,
                        format!("VISUAL TIME: {msg} (o=swap, Enter=keep, z=zoom, y=yank)"),
                    );
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::MoveDirectional { dir, count } => {
                self.state
                    .move_directional(dir, count, &self.storage.metadata().grid);
                self.maybe_live_update_split_on_cursor();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::JumpGeoTarget(target) => {
                self.state
                    .jump_geo_target(target, &self.storage.metadata().grid);
                self.maybe_live_update_split_on_cursor();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::SyncVisualBox => {
                self.state
                    .sync_visual_geo_selection(&self.storage.metadata().grid);
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::CommitVisualBox { zoom } => {
                self.state
                    .commit_visual_box(Some(&self.storage.metadata().grid), zoom);
                if self.state.layout.is_split() {
                    self.refresh_split_pane();
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::SyncVisualLine => {
                self.state.sync_visual_line(&self.storage.metadata().grid);
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::CommitVisualLine => {
                let grid = self.storage.metadata().grid.clone();
                let spec = self.state.commit_visual_line(&grid);
                self.state.open_xsec_pane(spec);
                self.refresh_split_pane();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::EnterCommandFromVisual => {
                let grid = self.storage.metadata().grid.clone();
                self.state.enter_command_from_visual(Some(&grid));
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::ZoomToSelection => {
                if let Err(msg) = self
                    .state
                    .zoom_to_selection(Some(&self.storage.metadata().grid))
                {
                    self.state.set_status(StatusLevel::Warning, msg);
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::ExecuteCommands(cmds) => {
                let mut needs_reload = false;
                let mut split_refresh = false;
                let mut inspect_request = None;

                for cmd in cmds {
                    let meta = self.storage.metadata().clone();
                    match self.state.apply_command(cmd, &meta) {
                        Ok(step) => {
                            if step.should_quit {
                                event_loop.exit();
                                return;
                            }
                            if let Some(target_buf) = step.switch_buffer {
                                if let Err(msg) = self.switch_to_buffer(target_buf) {
                                    self.state.set_status(StatusLevel::Error, msg);
                                    break;
                                }
                                needs_reload = false;
                                split_refresh = false;
                                continue;
                            }
                            needs_reload |= step.needs_reload;
                            split_refresh |= step.split_refresh;
                            if step.inspect_request.is_some() {
                                inspect_request = step.inspect_request;
                            }
                            if let Some(io_req) = step.io_request {
                                if needs_reload {
                                    self.reload_slice();
                                    needs_reload = false;
                                }
                                if split_refresh {
                                    self.refresh_split_pane();
                                    split_refresh = false;
                                }
                                #[cfg(target_os = "windows")]
                                if matches!(
                                    io_req,
                                    IoRequest::OpenLauncher
                                        | IoRequest::Edit {
                                            path: None,
                                            force: false
                                        }
                                ) {
                                    self.open_launcher_modal();
                                    break;
                                }
                                #[cfg(not(target_os = "windows"))]
                                if matches!(io_req, IoRequest::OpenLauncher) {
                                    self.open_launcher_modal();
                                    break;
                                }
                                #[cfg(target_os = "windows")]
                                let io_req = match io_req {
                                    IoRequest::Write {
                                        source,
                                        target: crate::vim_state::WriteTarget::BrowseDialog { .. },
                                    } => {
                                        let parent_hwnd =
                                            self.window.as_ref().and_then(window_hwnd_isize);
                                        let default_name = match source {
                                            crate::vim_state::WriteSource::TimeSeries => {
                                                "ncvi_timeseries.csv"
                                            }
                                            crate::vim_state::WriteSource::XSec => "ncvi_xsec.csv",
                                            _ => "ncvi_export.csv",
                                        };
                                        let Some(chosen) = windows_launcher::pick_save_export_path(
                                            parent_hwnd,
                                            default_name,
                                            false,
                                        ) else {
                                            self.state.set_status(
                                                StatusLevel::Info,
                                                "Export cancelled",
                                            );
                                            break;
                                        };
                                        IoRequest::Write {
                                            source,
                                            target: crate::vim_state::WriteTarget::File {
                                                path: chosen.to_string_lossy().replace('%', "%%"),
                                                force: true,
                                            },
                                        }
                                    }
                                    IoRequest::ExportToml {
                                        path: Some(ref p),
                                        ..
                                    } if p.eq_ignore_ascii_case("browse") => {
                                        let parent_hwnd =
                                            self.window.as_ref().and_then(window_hwnd_isize);
                                        let Some(chosen) = windows_launcher::pick_save_export_path(
                                            parent_hwnd,
                                            "ncvi_overlay.toml",
                                            true,
                                        ) else {
                                            self.state.set_status(
                                                StatusLevel::Info,
                                                "TOML export cancelled",
                                            );
                                            break;
                                        };
                                        IoRequest::ExportToml {
                                            path: Some(chosen.to_string_lossy().replace('%', "%%")),
                                            force: true,
                                        }
                                    }
                                    other => other,
                                };
                                let cache_cap = self.storage.metrics().capacity.max(1);
                                match dispatch_io_request(
                                    io_req,
                                    self.current_slice.as_deref(),
                                    &mut self.buffer_manager,
                                    &mut self.storage,
                                    &mut self.state,
                                    &self.resolved,
                                    cache_cap,
                                ) {
                                    Ok(out) => {
                                        if let Some(notice) = out.cli_notice {
                                            tracing::info!("{notice}");
                                        }
                                        if out.session_replaced {
                                            self.sync_session_after_storage_replace();
                                        }
                                    }
                                    Err(msg) => {
                                        self.state.set_status(StatusLevel::Error, msg);
                                        break;
                                    }
                                }
                            }
                        }
                        Err(msg) => {
                            self.state.set_status(StatusLevel::Error, msg);
                            break;
                        }
                    }
                }
                if needs_reload {
                    self.reload_slice();
                }
                if split_refresh {
                    self.refresh_split_pane();
                }
                if let Some(req) = inspect_request {
                    let meta = self.storage.metadata().clone();
                    let panel = match req {
                        InspectRequest::Info(target) => {
                            self.active_help_target = None;
                            build_info_panel(
                                &target,
                                &self.state,
                                &meta,
                                self.current_slice.as_deref(),
                                self.storage.metrics(),
                            )
                        }
                        InspectRequest::Help(target) => {
                            let wrap_cols = self
                                .state
                                .text_page_cols
                                .saturating_sub(2)
                                .clamp(40, HELP_WRAP_COLS);
                            let panel = build_help_panel_with_width(&target, &meta, wrap_cols);
                            self.active_help_target = Some(target);
                            self.active_help_wrap_cols = wrap_cols;
                            panel
                        }
                    };
                    tracing::info!("Opened text split pane: {} ({} lines)", panel.title, panel.lines.len());
                    self.state.open_text_pane(panel);
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::OpenTimeSeries => {
                if self.state.is_unstructured && self.state.mode == VimMode::VisualBox {
                    let grid = self.storage.metadata().grid.clone();
                    self.state.commit_visual_box(Some(&grid), false);
                }
                self.refresh_split_pane();
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::OpenLauncher => {
                self.open_launcher_modal();
            }
            StateAction::YankSummary(region) => {
                let meta = self.storage.metadata();
                let summary = format!(
                    "field={} t={} z={} box=i[{}..{}],j[{}..{}] lonlat_sw={:?} lonlat_ne={:?}",
                    self.state.active_field.display_label(),
                    self.state.t_index,
                    self.state.z_index,
                    region.i_min,
                    region.i_max,
                    region.j_min,
                    region.j_max,
                    meta.grid.lon_lat_at(region.i_min, region.j_min),
                    meta.grid.lon_lat_at(region.i_max, region.j_max),
                );
                let copied = copy_to_clipboard(&summary);
                tracing::info!("[YANK] {summary}");
                self.state.set_status(
                    StatusLevel::Info,
                    if copied {
                        format!("Yanked (clipboard): {summary}")
                    } else {
                        format!("Yanked: {summary}")
                    },
                );
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::YankVisualPoints => {
                let grid = self.storage.metadata().grid.clone();
                self.state.sync_visual_geo_selection(&grid);
                let geo_box = self.state.visual_geo_box;
                self.state.commit_visual_box(Some(&grid), false);
                let stats_str = self
                    .state
                    .selection
                    .as_ref()
                    .zip(self.current_slice.as_deref())
                    .map(|(sel, sl)| {
                        let st = sel.compute_stats(sl);
                        format!(
                            "pts={} min={:.3} max={:.3} mean={:.3}",
                            sel.count(),
                            st.min,
                            st.max,
                            st.mean
                        )
                    })
                    .unwrap_or_else(|| "pts=0".to_string());
                let box_str = geo_box
                    .map(|gb| {
                        format!(
                            "lon=[{:.3}..{:.3}] lat=[{:.3}..{:.3}]",
                            gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max
                        )
                    })
                    .unwrap_or_default();
                let summary = format!(
                    "field={} t={} z={} {box_str} {stats_str}",
                    self.state.active_field.display_label(),
                    self.state.t_index,
                    self.state.z_index,
                );
                let copied = copy_to_clipboard(&summary);
                tracing::info!("[YANK] {summary}");
                self.state.set_status(
                    StatusLevel::Info,
                    if copied {
                        format!("Yanked (clipboard): {summary}")
                    } else {
                        format!("Yanked: {summary}")
                    },
                );
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::YankTimeRange(t0, t1) => {
                let range_str = self
                    .state
                    .format_ts_range_summary(t0, t1)
                    .unwrap_or_else(|| format!("t=[{t0}..{t1}]"));
                let summary = format!(
                    "field={} z={} {range_str}",
                    self.state.active_field.display_label(),
                    self.state.z_index,
                );
                let copied = copy_to_clipboard(&summary);
                tracing::info!("[YANK] {summary}");
                self.state.set_status(
                    StatusLevel::Info,
                    if copied {
                        format!("Yanked (clipboard): {summary}")
                    } else {
                        format!("Yanked: {summary}")
                    },
                );
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::SwitchBuffer(target_idx) => {
                if let Err(msg) = self.switch_to_buffer(target_idx) {
                    self.state.set_status(StatusLevel::Error, msg);
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            StateAction::Quit => {
                event_loop.exit();
            }
        }
    }
}

impl ApplicationHandler<AppUserEvent> for NcviApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "macos")]
        macos_open::configure_macos_app_menu();

        if self.window.is_some() {
            return;
        }

        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title("ncvi")
            .with_inner_size(LogicalSize::new(1120.0, 780.0));
        #[cfg(target_os = "windows")]
        {
            const ICON_RGBA_32: &[u8] = include_bytes!("../../packaging/windows/ncvi-icon-32.rgba");
            if let Ok(icon) = winit::window::Icon::from_rgba(ICON_RGBA_32.to_vec(), 32, 32) {
                attrs = attrs.with_window_icon(Some(icon));
            }
        }

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                tracing::error!("Failed to create native window: {e}");
                #[cfg(target_os = "windows")]
                windows_launcher::show_error_box(
                    None,
                    "ncvi — GPU / Window Error",
                    &format!("Failed to create native window: {e}"),
                );
                event_loop.exit();
                return;
            }
        };

        let display_handle = event_loop.owned_display_handle();
        match WgpuRenderer::new(Arc::clone(&window), display_handle) {
            Ok(mut renderer) => {
                if let Some(ref slice) = self.current_slice {
                    renderer.upload_slice(slice, &self.storage.metadata().grid);
                }
                self.renderer = Some(renderer);
                self.window = Some(window);
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            Err(e) => {
                tracing::error!("Failed to initialize Metal/wgpu renderer: {e}");
                #[cfg(target_os = "windows")]
                windows_launcher::show_error_box(
                    window_hwnd_isize(&window),
                    "ncvi — GPU / Window Error",
                    &format!("Failed to initialize GPU renderer: {e}"),
                );
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppUserEvent) {
        match event {
            AppUserEvent::OpenPaths(paths) => {
                self.open_external_paths(&paths);
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::DroppedFile(path) => {
                self.open_external_paths(std::slice::from_ref(&path));
            }
            WindowEvent::Resized(new_size) => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.resize(new_size.width, new_size.height);
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(ref mut renderer) = self.renderer {
                    renderer.set_scale_factor(scale_factor);
                }
                self.update_hud();
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && matches!(self.state.mode, VimMode::Command | VimMode::Search)
                    && is_paste_shortcut(&event, self.modifiers)
                {
                    if let Some(clip) = read_from_clipboard()
                        && self.state.insert_text_input(&clip)
                    {
                        self.update_hud();
                        if let Some(ref win) = self.window {
                            win.request_redraw();
                        }
                    }
                    return;
                }
                if let Some(key_input) = translate_key_event(&event, self.modifiers, self.state.mode)
                {
                    let action = self.state.handle_key(key_input);
                    self.execute_action(action, event_loop);
                }
            }
            WindowEvent::RedrawRequested => {
                if self.current_hud.is_none() {
                    self.update_hud();
                }
                if let (Some(renderer), Some(hud)) =
                    (self.renderer.as_mut(), self.current_hud.as_ref())
                    && let Err(e) = renderer.render(&self.state, hud)
                {
                    tracing::warn!("Frame render error: {e}");
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.playing && self.state.t_len > 1 {
            let interval = Duration::from_secs_f32(1.0 / self.state.playback_fps.max(1.0));
            let now = Instant::now();
            let due = self.next_playback_tick.unwrap_or(now);
            if now >= due {
                if self.state.advance_playback_frame() {
                    self.reload_slice();
                    self.update_hud();
                    if let Some(ref win) = self.window {
                        win.request_redraw();
                    }
                }
                self.next_playback_tick = Some(now + interval);
            }
            if let Some(next_tick) = self.next_playback_tick {
                event_loop.set_control_flow(ControlFlow::WaitUntil(next_tick));
            }
        } else {
            self.next_playback_tick = None;
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

#[cfg(target_os = "windows")]
fn window_hwnd_isize(win: &Arc<Window>) -> Option<isize> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = win.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

fn is_paste_shortcut(event: &KeyEvent, modifiers: ModifiersState) -> bool {
    let paste_mod = modifiers.control_key()
        || (cfg!(target_os = "macos") && modifiers.super_key());
    if !paste_mod {
        return false;
    }
    event.physical_key == PhysicalKey::Code(KeyCode::KeyV)
        || matches!(
            &event.logical_key,
            Key::Character(s) if s.eq_ignore_ascii_case("v") || s == "\u{16}"
        )
}

fn translate_key_event(
    event: &KeyEvent,
    modifiers: ModifiersState,
    mode: VimMode,
) -> Option<KeyInput> {
    if event.state != ElementState::Pressed {
        return None;
    }
    if modifiers.control_key() {
        let ctrl_match = |code: KeyCode, ch: &str, ctrl_byte: &str| -> bool {
            event.physical_key == PhysicalKey::Code(code)
                || matches!(
                    &event.logical_key,
                    Key::Character(s) if s.eq_ignore_ascii_case(ch) || s == ctrl_byte
                )
        };
        if ctrl_match(KeyCode::KeyW, "w", "\u{17}") {
            return Some(KeyInput::CtrlW);
        }
        if ctrl_match(KeyCode::KeyO, "o", "\u{0f}") {
            return Some(KeyInput::CtrlO);
        }
        if ctrl_match(KeyCode::KeyD, "d", "\u{04}") {
            return Some(KeyInput::CtrlD);
        }
        if ctrl_match(KeyCode::KeyU, "u", "\u{15}") {
            return Some(KeyInput::CtrlU);
        }
        if ctrl_match(KeyCode::KeyF, "f", "\u{06}") {
            return Some(KeyInput::CtrlF);
        }
        if ctrl_match(KeyCode::KeyB, "b", "\u{02}") {
            return Some(KeyInput::CtrlB);
        }
        return None;
    }
    match &event.logical_key {
        Key::Named(NamedKey::Tab) => Some(KeyInput::Tab),
        Key::Named(NamedKey::Enter) => Some(KeyInput::Enter),
        Key::Named(NamedKey::Escape) => Some(KeyInput::Escape),
        Key::Named(NamedKey::Backspace) => Some(KeyInput::Backspace),
        Key::Named(NamedKey::Space) => Some(KeyInput::Space),
        Key::Named(NamedKey::ArrowUp) => Some(KeyInput::Up),
        Key::Named(NamedKey::ArrowDown) => Some(KeyInput::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(KeyInput::Left),
        Key::Named(NamedKey::ArrowRight) => Some(KeyInput::Right),
        Key::Named(NamedKey::PageUp) => Some(KeyInput::PageUp),
        Key::Named(NamedKey::PageDown) => Some(KeyInput::PageDown),
        Key::Named(NamedKey::Home) => Some(KeyInput::Home),
        Key::Named(NamedKey::End) => Some(KeyInput::End),
        Key::Character(s) => {
            let mut chars = s.chars();
            if let Some(ch) = chars.next()
                && chars.next().is_none()
                && !ch.is_control()
            {
                if !ch.is_ascii()
                    && !matches!(mode, VimMode::Command | VimMode::Search)
                    && let PhysicalKey::Code(code) = event.physical_key
                    && let Some(ascii) = physical_key_to_ascii_fallback(code, modifiers.shift_key())
                {
                    return Some(KeyInput::Char(ascii));
                }
                return Some(KeyInput::Char(ch));
            }
            if !matches!(mode, VimMode::Command | VimMode::Search)
                && let PhysicalKey::Code(code) = event.physical_key
                && let Some(ascii) = physical_key_to_ascii_fallback(code, modifiers.shift_key())
            {
                return Some(KeyInput::Char(ascii));
            }
            None
        }
        _ => {
            if !matches!(mode, VimMode::Command | VimMode::Search)
                && let PhysicalKey::Code(code) = event.physical_key
                && let Some(ascii) = physical_key_to_ascii_fallback(code, modifiers.shift_key())
            {
                return Some(KeyInput::Char(ascii));
            }
            None
        }
    }
}

/// Physical US-QWERTY fallback for Normal/Visual modes when an OS IME (e.g. Korean) is active.
pub fn physical_key_to_ascii_fallback(code: KeyCode, shift: bool) -> Option<char> {
    let ch = match code {
        KeyCode::KeyA => if shift { 'A' } else { 'a' },
        KeyCode::KeyB => if shift { 'B' } else { 'b' },
        KeyCode::KeyC => if shift { 'C' } else { 'c' },
        KeyCode::KeyD => if shift { 'D' } else { 'd' },
        KeyCode::KeyE => if shift { 'E' } else { 'e' },
        KeyCode::KeyF => if shift { 'F' } else { 'f' },
        KeyCode::KeyG => if shift { 'G' } else { 'g' },
        KeyCode::KeyH => if shift { 'H' } else { 'h' },
        KeyCode::KeyI => if shift { 'I' } else { 'i' },
        KeyCode::KeyJ => if shift { 'J' } else { 'j' },
        KeyCode::KeyK => if shift { 'K' } else { 'k' },
        KeyCode::KeyL => if shift { 'L' } else { 'l' },
        KeyCode::KeyM => if shift { 'M' } else { 'm' },
        KeyCode::KeyN => if shift { 'N' } else { 'n' },
        KeyCode::KeyO => if shift { 'O' } else { 'o' },
        KeyCode::KeyP => if shift { 'P' } else { 'p' },
        KeyCode::KeyQ => if shift { 'Q' } else { 'q' },
        KeyCode::KeyR => if shift { 'R' } else { 'r' },
        KeyCode::KeyS => if shift { 'S' } else { 's' },
        KeyCode::KeyT => if shift { 'T' } else { 't' },
        KeyCode::KeyU => if shift { 'U' } else { 'u' },
        KeyCode::KeyV => if shift { 'V' } else { 'v' },
        KeyCode::KeyW => if shift { 'W' } else { 'w' },
        KeyCode::KeyX => if shift { 'X' } else { 'x' },
        KeyCode::KeyY => if shift { 'Y' } else { 'y' },
        KeyCode::KeyZ => if shift { 'Z' } else { 'z' },
        KeyCode::Digit0 => if shift { ')' } else { '0' },
        KeyCode::Digit1 => if shift { '!' } else { '1' },
        KeyCode::Digit2 => if shift { '@' } else { '2' },
        KeyCode::Digit3 => if shift { '#' } else { '3' },
        KeyCode::Digit4 => if shift { '$' } else { '4' },
        KeyCode::Digit5 => if shift { '%' } else { '5' },
        KeyCode::Digit6 => if shift { '^' } else { '6' },
        KeyCode::Digit7 => if shift { '&' } else { '7' },
        KeyCode::Digit8 => if shift { '*' } else { '8' },
        KeyCode::Digit9 => if shift { '(' } else { '9' },
        KeyCode::BracketLeft => if shift { '{' } else { '[' },
        KeyCode::BracketRight => if shift { '}' } else { ']' },
        KeyCode::Semicolon => if shift { ':' } else { ';' },
        KeyCode::Slash => if shift { '?' } else { '/' },
        KeyCode::Comma => if shift { '<' } else { ',' },
        KeyCode::Period => if shift { '>' } else { '.' },
        KeyCode::Minus => if shift { '_' } else { '-' },
        KeyCode::Equal => if shift { '+' } else { '=' },
        _ => return None,
    };
    Some(ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{InMemoryBackend, StorageBackend};

    #[test]
    fn ime_physical_key_fallback_and_clipboard_insert_work() {
        assert_eq!(physical_key_to_ascii_fallback(KeyCode::KeyH, false), Some('h'));
        assert_eq!(physical_key_to_ascii_fallback(KeyCode::KeyV, true), Some('V'));
        assert_eq!(physical_key_to_ascii_fallback(KeyCode::Semicolon, true), Some(':'));
        assert_eq!(physical_key_to_ascii_fallback(KeyCode::Digit4, true), Some('$'));
        assert_eq!(physical_key_to_ascii_fallback(KeyCode::BracketRight, true), Some('}'));

        let backend = InMemoryBackend::demo();
        let mut state = ViewerState::from_metadata(backend.metadata(), None);
        assert_eq!(state.handle_key(KeyInput::CtrlO), StateAction::OpenLauncher);

        state.handle_key(KeyInput::Char(':'));
        assert_eq!(state.mode, VimMode::Command);
        assert!(state.insert_text_input("e C:\\Data\\태풍.nc\r\n"));
        assert_eq!(state.cmdline_buffer, "e C:\\Data\\태풍.nc  ");
    }
}
