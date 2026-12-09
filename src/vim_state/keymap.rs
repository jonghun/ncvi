use crate::expr::Expr;
use crate::storage::{CompassDir, GeoJumpTarget};

use super::command::{Command, parse_command_line};
use super::{
    FocusedPane, GridBox, PendingKey, SecondaryPane, StatusLevel, ViewerState, VimMode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Char(char),
    CtrlW,
    CtrlO,
    CtrlD,
    CtrlU,
    CtrlF,
    CtrlB,
    Tab,
    Enter,
    Escape,
    Backspace,
    Space,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StateAction {
    None,
    Redraw,
    ReloadSlice,
    MoveDirectional { dir: CompassDir, count: usize },
    JumpGeoTarget(GeoJumpTarget),
    SyncVisualBox,
    CommitVisualBox { zoom: bool },
    SyncVisualLine,
    CommitVisualLine,
    EnterCommandFromVisual,
    ZoomToSelection,
    ExecuteCommands(Vec<Command>),
    OpenTimeSeries,
    OpenLauncher,
    YankSummary(GridBox),
    YankVisualPoints,
    YankTimeRange(usize, usize),
    SwitchBuffer(usize),
    Quit,
}

impl ViewerState {
    pub fn handle_key(&mut self, key: KeyInput) -> StateAction {
        match self.mode {
            VimMode::Normal => self.handle_normal_key(key),
            VimMode::VisualBox => self.handle_visual_box_key(key),
            VimMode::VisualLine => self.handle_visual_line_key(key),
            VimMode::VisualTime => self.handle_visual_time_key(key),
            VimMode::Command => self.handle_command_key(key),
            VimMode::Search => self.handle_search_key(key),
        }
    }

    fn take_count(&mut self) -> usize {
        self.count_prefix.take().unwrap_or(1).max(1)
    }

    fn handle_normal_key(&mut self, key: KeyInput) -> StateAction {
        if let Some(pending) = self.pending_key.take() {
            match pending {
                PendingKey::CtrlW => {
                    self.count_prefix = None;
                    return match key {
                        KeyInput::Char('w') | KeyInput::Char('W') | KeyInput::CtrlW => {
                            self.toggle_focus();
                            StateAction::Redraw
                        }
                        KeyInput::Char('j') | KeyInput::Down => {
                            self.focus_pane(FocusedPane::Secondary);
                            StateAction::Redraw
                        }
                        KeyInput::Char('k') | KeyInput::Up => {
                            self.focus_pane(FocusedPane::PrimaryMap);
                            StateAction::Redraw
                        }
                        KeyInput::Char('o') => {
                            if !self.layout.is_split() {
                                self.set_status(StatusLevel::Info, "Already in single-map view");
                            } else if self.focused_pane == FocusedPane::PrimaryMap {
                                self.close_split();
                                self.set_status(StatusLevel::Info, "Closed split pane (Ctrl-W o)");
                            } else {
                                self.set_status(
                                    StatusLevel::Warning,
                                    "Use Ctrl-W c (or :close) to close the focused lower pane, or focus MAP for Ctrl-W o",
                                );
                            }
                            StateAction::Redraw
                        }
                        KeyInput::Char('c') | KeyInput::Char('q') => {
                            if self.layout.is_split() && self.focused_pane == FocusedPane::Secondary
                            {
                                self.close_split();
                                self.set_status(StatusLevel::Info, "Closed split pane (Ctrl-W c)");
                            } else if self.layout.is_split() {
                                self.set_status(
                                    StatusLevel::Warning,
                                    "Cannot close primary map pane (use Ctrl-W o / :only, or focus lower pane first)",
                                );
                            } else {
                                self.set_status(
                                    StatusLevel::Warning,
                                    "Cannot close primary map window (use q or :q to quit)",
                                );
                            }
                            StateAction::Redraw
                        }
                        KeyInput::Char('+') => {
                            let delta = if self.focused_pane == FocusedPane::PrimaryMap {
                                0.06
                            } else {
                                -0.06
                            };
                            self.adjust_split_ratio(delta);
                            StateAction::Redraw
                        }
                        KeyInput::Char('-') => {
                            let delta = if self.focused_pane == FocusedPane::PrimaryMap {
                                -0.06
                            } else {
                                0.06
                            };
                            self.adjust_split_ratio(delta);
                            StateAction::Redraw
                        }
                        KeyInput::Char('=') => {
                            if self.layout.is_split() {
                                self.split_ratio = 0.52;
                                self.set_status(
                                    StatusLevel::Info,
                                    "Equalized split panes (52% / 48%)",
                                );
                            }
                            StateAction::Redraw
                        }
                        _ => StateAction::Redraw,
                    };
                }
                PendingKey::G => {
                    return match key {
                        KeyInput::Char('g') => {
                            let count = self.count_prefix.take();
                            if self.focused_pane == FocusedPane::Secondary && self.layout.is_split()
                            {
                                if matches!(self.layout.secondary(), Some(SecondaryPane::Text)) {
                                    self.jump_text_top(count)
                                } else {
                                    self.jump_level_visual_top()
                                }
                            } else if self.is_unstructured {
                                StateAction::JumpGeoTarget(GeoJumpTarget::NorthEdge)
                            } else {
                                self.cursor.j = self.north_edge_j();
                                StateAction::Redraw
                            }
                        }
                        KeyInput::Char('t') => {
                            let step = self.take_count();
                            self.cycle_variable(step as isize)
                        }
                        KeyInput::Char('T') => {
                            let step = self.take_count();
                            self.cycle_variable(-(step as isize))
                        }
                        _ => {
                            self.count_prefix = None;
                            StateAction::None
                        }
                    };
                }
            }
        }

        match key {
            KeyInput::CtrlW => {
                self.pending_key = Some(PendingKey::CtrlW);
                return StateAction::Redraw;
            }
            KeyInput::CtrlO => {
                self.count_prefix = None;
                return StateAction::OpenLauncher;
            }
            KeyInput::Tab => {
                if self.layout.is_split() {
                    self.count_prefix = None;
                    self.toggle_focus();
                    return StateAction::Redraw;
                }
                return StateAction::None;
            }
            _ => {}
        }

        let sec_pane = if self.focused_pane == FocusedPane::Secondary {
            self.layout.secondary().cloned()
        } else {
            None
        };

        match key {
            KeyInput::Escape => {
                self.count_prefix = None;
                self.pending_key = None;
                if matches!(sec_pane, Some(SecondaryPane::TimeSeries))
                    && self.ts_selection.is_some()
                {
                    self.ts_selection = None;
                    self.set_status(StatusLevel::Info, "Time selection cleared");
                } else if matches!(sec_pane, Some(SecondaryPane::TimeSeries))
                    && self.ts_viewport.is_some()
                {
                    self.ts_viewport = None;
                    self.set_status(StatusLevel::Info, "Time axis unzoomed");
                } else if self.selection.is_some() {
                    self.set_selection(None);
                    self.set_status(StatusLevel::Info, "Selection cleared");
                } else {
                    self.status_message = None;
                }
                StateAction::Redraw
            }
            KeyInput::Char(d @ '1'..='9') => {
                let digit = (d as u8 - b'0') as usize;
                let next = self
                    .count_prefix
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(100_000);
                self.count_prefix = Some(next);
                StateAction::Redraw
            }
            KeyInput::Char('0') => {
                if let Some(cur) = self.count_prefix {
                    self.count_prefix = Some(cur.saturating_mul(10).min(100_000));
                    StateAction::Redraw
                } else {
                    match sec_pane {
                        Some(SecondaryPane::TimeSeries) => {
                            let (lo, _) = self.effective_ts_range();
                            self.jump_time(lo)
                        }
                        Some(SecondaryPane::VerticalXSec { .. }) => self.jump_xsec_horizontal(0),
                        Some(SecondaryPane::Text) => self.jump_text_col_start(),
                        None if self.is_unstructured => {
                            StateAction::JumpGeoTarget(GeoJumpTarget::WestEdge)
                        }
                        None => {
                            self.cursor.i = self.viewport.i_min;
                            StateAction::Redraw
                        }
                    }
                }
            }
            KeyInput::Char('h') | KeyInput::Left => {
                let n = self.take_count();
                match sec_pane {
                    Some(SecondaryPane::TimeSeries) => self.step_time_in_view(-(n as isize)),
                    Some(SecondaryPane::VerticalXSec { .. }) => {
                        self.step_xsec_horizontal(-(n as isize))
                    }
                    Some(SecondaryPane::Text) => {
                        self.scroll_text_horizontal(-((n as isize).saturating_mul(4)))
                    }
                    None if self.is_unstructured => StateAction::MoveDirectional {
                        dir: CompassDir::West,
                        count: n,
                    },
                    None => {
                        self.move_cursor_screen(-(n as isize), 0);
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('l') | KeyInput::Right => {
                let n = self.take_count();
                match sec_pane {
                    Some(SecondaryPane::TimeSeries) => self.step_time_in_view(n as isize),
                    Some(SecondaryPane::VerticalXSec { .. }) => {
                        self.step_xsec_horizontal(n as isize)
                    }
                    Some(SecondaryPane::Text) => {
                        self.scroll_text_horizontal((n as isize).saturating_mul(4))
                    }
                    None if self.is_unstructured => StateAction::MoveDirectional {
                        dir: CompassDir::East,
                        count: n,
                    },
                    None => {
                        self.move_cursor_screen(n as isize, 0);
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('k') | KeyInput::Up => {
                let n = self.take_count();
                match sec_pane {
                    Some(SecondaryPane::TimeSeries | SecondaryPane::VerticalXSec { .. }) => {
                        self.step_level_visual(n as isize)
                    }
                    Some(SecondaryPane::Text) => self.scroll_text_vertical(-(n as isize)),
                    None if self.is_unstructured => StateAction::MoveDirectional {
                        dir: CompassDir::North,
                        count: n,
                    },
                    None => {
                        self.move_cursor_screen(0, n as isize);
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('j') | KeyInput::Down => {
                let n = self.take_count();
                match sec_pane {
                    Some(SecondaryPane::TimeSeries | SecondaryPane::VerticalXSec { .. }) => {
                        self.step_level_visual(-(n as isize))
                    }
                    Some(SecondaryPane::Text) => self.scroll_text_vertical(n as isize),
                    None if self.is_unstructured => StateAction::MoveDirectional {
                        dir: CompassDir::South,
                        count: n,
                    },
                    None => {
                        self.move_cursor_screen(0, -(n as isize));
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::CtrlD => {
                let count = self.count_prefix.take();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    let step = count.unwrap_or_else(|| (self.text_page_rows / 2).max(1));
                    self.scroll_text_vertical(step as isize)
                } else {
                    StateAction::None
                }
            }
            KeyInput::CtrlU => {
                let count = self.count_prefix.take();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    let step = count.unwrap_or_else(|| (self.text_page_rows / 2).max(1));
                    self.scroll_text_vertical(-(step as isize))
                } else {
                    StateAction::None
                }
            }
            KeyInput::CtrlF | KeyInput::PageDown => {
                let n = self.take_count();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    let page = self.text_page_rows.saturating_sub(1).max(1);
                    self.scroll_text_vertical((n.saturating_mul(page)) as isize)
                } else {
                    StateAction::None
                }
            }
            KeyInput::CtrlB | KeyInput::PageUp => {
                let n = self.take_count();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    let page = self.text_page_rows.saturating_sub(1).max(1);
                    self.scroll_text_vertical(-((n.saturating_mul(page)) as isize))
                } else {
                    StateAction::None
                }
            }
            KeyInput::Home => {
                let count = self.count_prefix.take();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    self.jump_text_top(count)
                } else {
                    StateAction::None
                }
            }
            KeyInput::End => {
                let count = self.count_prefix.take();
                if matches!(sec_pane, Some(SecondaryPane::Text)) {
                    self.jump_text_bottom(count)
                } else {
                    StateAction::None
                }
            }
            KeyInput::Char('$') => {
                self.count_prefix = None;
                match sec_pane {
                    Some(SecondaryPane::TimeSeries) => {
                        let (_, hi) = self.effective_ts_range();
                        self.jump_time(hi)
                    }
                    Some(SecondaryPane::VerticalXSec { .. }) => {
                        let last = self
                            .xsec
                            .as_ref()
                            .map_or(0, |x| x.slice.width.saturating_sub(1));
                        self.jump_xsec_horizontal(last)
                    }
                    Some(SecondaryPane::Text) => self.jump_text_col_end(),
                    None if self.is_unstructured => {
                        StateAction::JumpGeoTarget(GeoJumpTarget::EastEdge)
                    }
                    None => {
                        self.cursor.i = self.viewport.i_max;
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('G') => {
                let count = self.count_prefix.take();
                match sec_pane {
                    Some(SecondaryPane::TimeSeries | SecondaryPane::VerticalXSec { .. }) => {
                        self.jump_level_visual_bottom()
                    }
                    Some(SecondaryPane::Text) => self.jump_text_bottom(count),
                    None if self.is_unstructured => {
                        StateAction::JumpGeoTarget(GeoJumpTarget::SouthEdge)
                    }
                    None => {
                        self.cursor.j = self.south_edge_j();
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('M') => {
                self.count_prefix = None;
                match sec_pane {
                    Some(SecondaryPane::TimeSeries) => {
                        let (lo, hi) = self.effective_ts_range();
                        self.jump_time((lo + hi) / 2)
                    }
                    Some(SecondaryPane::VerticalXSec { .. }) => {
                        let mid = self.xsec.as_ref().map_or(0, |x| x.slice.width / 2);
                        self.jump_xsec_horizontal(mid)
                    }
                    Some(SecondaryPane::Text) => self.jump_text_middle(),
                    None if self.is_unstructured => {
                        StateAction::JumpGeoTarget(GeoJumpTarget::Center)
                    }
                    None => {
                        self.cursor.i = (self.viewport.i_min + self.viewport.i_max) / 2;
                        self.cursor.j = (self.viewport.j_min + self.viewport.j_max) / 2;
                        StateAction::Redraw
                    }
                }
            }
            KeyInput::Char('g') => {
                self.pending_key = Some(PendingKey::G);
                StateAction::Redraw
            }
            KeyInput::Char('z') => {
                self.count_prefix = None;
                if matches!(sec_pane, Some(SecondaryPane::TimeSeries)) {
                    if let Some((t0, t1)) = self.ts_selection {
                        self.ts_viewport = Some((t0, t1));
                        if self.ts_uses_ensemble() {
                            let prev = self.e_index;
                            self.e_index = self.e_index.clamp(t0, t1);
                            self.set_status(
                                StatusLevel::Info,
                                format!("Zoomed ensemble axis to e=[{t0}..{t1}] (u or Esc to unzoom)"),
                            );
                            if self.e_index != prev {
                                StateAction::ReloadSlice
                            } else {
                                StateAction::Redraw
                            }
                        } else {
                            let prev_t = self.t_index;
                            self.t_index = self.t_index.clamp(t0, t1);
                            self.set_status(
                                StatusLevel::Info,
                                format!("Zoomed time axis to t=[{t0}..{t1}] (u or Esc to unzoom)"),
                            );
                            if self.t_index != prev_t {
                                StateAction::ReloadSlice
                            } else {
                                StateAction::Redraw
                            }
                        }
                    } else {
                        self.set_status(
                            StatusLevel::Warning,
                            "No range selected (press 'v' + h/l to select a window)",
                        );
                        StateAction::Redraw
                    }
                } else {
                    StateAction::ZoomToSelection
                }
            }
            KeyInput::Char('+') | KeyInput::Char('=') => {
                self.count_prefix = None;
                self.point_size = (self.point_size + 1.0).min(32.0);
                self.set_status(StatusLevel::Info, format!("psize={:.1}", self.point_size));
                StateAction::Redraw
            }
            KeyInput::Char('-') => {
                self.count_prefix = None;
                self.point_size = (self.point_size - 1.0).max(1.0);
                self.set_status(StatusLevel::Info, format!("psize={:.1}", self.point_size));
                StateAction::Redraw
            }
            KeyInput::Char(']') => {
                let n = self.take_count();
                self.step_time(n as isize)
            }
            KeyInput::Char('[') => {
                let n = self.take_count();
                self.step_time(-(n as isize))
            }
            KeyInput::Char('}') => {
                let n = self.take_count();
                self.step_level(n as isize)
            }
            KeyInput::Char('{') => {
                let n = self.take_count();
                self.step_level(-(n as isize))
            }
            KeyInput::Char(')') => {
                let n = self.take_count();
                if self.e_len > 1 {
                    self.step_ensemble(n as isize)
                } else if let Some(target) = self.next_buffer_index(n as isize) {
                    StateAction::SwitchBuffer(target)
                } else {
                    StateAction::None
                }
            }
            KeyInput::Char('(') => {
                let n = self.take_count();
                if self.e_len > 1 {
                    self.step_ensemble(-(n as isize))
                } else if let Some(target) = self.next_buffer_index(-(n as isize)) {
                    StateAction::SwitchBuffer(target)
                } else {
                    StateAction::None
                }
            }
            KeyInput::Space | KeyInput::Char(' ') => {
                self.count_prefix = None;
                self.playing = !self.playing;
                self.set_status(
                    StatusLevel::Info,
                    if self.playing {
                        "Time playback started"
                    } else {
                        "Time playback paused"
                    },
                );
                StateAction::Redraw
            }
            KeyInput::Char('f') => {
                self.count_prefix = None;
                self.scale.locked = !self.scale.locked;
                self.set_status(
                    StatusLevel::Info,
                    if self.scale.locked {
                        format!(
                            "Scale locked [{:.3}, {:.3}]",
                            self.scale.vmin, self.scale.vmax
                        )
                    } else {
                        "Scale unlocked (auto per slice)".to_string()
                    },
                );
                StateAction::Redraw
            }
            KeyInput::Char('d') => {
                self.count_prefix = None;
                self.step_diff_mode = !self.step_diff_mode;
                self.set_status(
                    StatusLevel::Info,
                    if self.step_diff_mode {
                        "Step-diff mode ON (t - (t-1))"
                    } else {
                        "Step-diff mode OFF"
                    },
                );
                StateAction::ReloadSlice
            }
            KeyInput::Char('u') => {
                self.count_prefix = None;
                if matches!(sec_pane, Some(SecondaryPane::TimeSeries))
                    && (self.ts_viewport.is_some() || self.ts_selection.is_some())
                {
                    self.ts_viewport = None;
                    self.ts_selection = None;
                    self.set_status(StatusLevel::Info, "Reset time-series zoom and range selection");
                    StateAction::Redraw
                } else {
                    self.reset_view();
                    StateAction::ReloadSlice
                }
            }
            KeyInput::Char('c') => {
                self.count_prefix = None;
                self.scale.colormap = self.scale.colormap.next();
                self.set_status(
                    StatusLevel::Info,
                    format!("Colormap: {}", self.scale.colormap.name()),
                );
                StateAction::Redraw
            }
            KeyInput::Char('a') => {
                self.count_prefix = None;
                self.aspect_mode = self.aspect_mode.toggle();
                self.set_status(
                    StatusLevel::Info,
                    format!("Aspect mode: {}", self.aspect_mode.label()),
                );
                StateAction::Redraw
            }
            KeyInput::Char('v') => {
                self.count_prefix = None;
                self.pending_key = None;
                if matches!(sec_pane, Some(SecondaryPane::TimeSeries)) {
                    self.mode = VimMode::VisualTime;
                    self.ts_visual_anchor = Some(self.ts_active_index());
                    self.set_status(
                        StatusLevel::Info,
                        "VISUAL RANGE: move h/l (0/$/M), o=swap, Enter=keep, :=cmd, z=zoom, y=yank, Esc=cancel",
                    );
                    return StateAction::Redraw;
                }
                if matches!(
                    sec_pane,
                    Some(SecondaryPane::VerticalXSec { .. } | SecondaryPane::Text)
                ) {
                    self.set_status(
                        StatusLevel::Info,
                        "Switch to MAP (Ctrl-W w / Tab) to drag a 2D spatial Visual-Box",
                    );
                    return StateAction::Redraw;
                }
                self.mode = VimMode::VisualBox;
                self.visual_anchor = Some(self.cursor);
                self.set_status(
                    StatusLevel::Info,
                    "VISUAL BOX: move h/j/k/l, o=swap, Enter=keep, :=cmd, z=zoom, s=ts, y=yank",
                );
                if self.is_unstructured {
                    StateAction::SyncVisualBox
                } else {
                    StateAction::Redraw
                }
            }
            KeyInput::Char('V') => {
                self.count_prefix = None;
                self.pending_key = None;
                if sec_pane.is_some() {
                    self.set_status(
                        StatusLevel::Info,
                        "Switch to MAP (Ctrl-W w / Tab) to draw a cross-section line with 'V'",
                    );
                    return StateAction::Redraw;
                }
                self.mode = VimMode::VisualLine;
                self.visual_anchor = Some(self.cursor);
                self.set_status(
                    StatusLevel::Info,
                    format!(
                        "VISUAL XSEC [{}]: move h/j/k/l for diagonal line (o=swap), Enter=slice (or Enter immediately for zonal)",
                        self.interp_method.name()
                    ),
                );
                StateAction::SyncVisualLine
            }
            KeyInput::Char(':') => {
                self.count_prefix = None;
                self.mode = VimMode::Command;
                self.cmdline_buffer.clear();
                self.history_cursor = None;
                StateAction::Redraw
            }
            KeyInput::Char('/') => {
                self.count_prefix = None;
                self.mode = VimMode::Search;
                self.search_query.clear();
                self.refresh_search_matches();
                StateAction::Redraw
            }
            KeyInput::Char('q') => StateAction::Quit,
            _ => StateAction::None,
        }
    }

    fn handle_visual_box_key(&mut self, key: KeyInput) -> StateAction {
        if let Some(PendingKey::G) = self.pending_key.take() {
            return match key {
                KeyInput::Char('g') => {
                    self.count_prefix = None;
                    if self.is_unstructured {
                        StateAction::JumpGeoTarget(GeoJumpTarget::NorthEdge)
                    } else {
                        self.cursor.j = self.north_edge_j();
                        StateAction::Redraw
                    }
                }
                _ => {
                    self.count_prefix = None;
                    StateAction::None
                }
            };
        }

        match key {
            KeyInput::Escape | KeyInput::Char('v') => {
                self.mode = VimMode::Normal;
                self.clear_visual_state();
                self.count_prefix = None;
                self.pending_key = None;
                self.set_status(StatusLevel::Info, "Visual selection cancelled");
                StateAction::Redraw
            }
            KeyInput::Char(d @ '1'..='9') => {
                let digit = (d as u8 - b'0') as usize;
                self.count_prefix = Some(
                    self.count_prefix
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(100_000),
                );
                StateAction::Redraw
            }
            KeyInput::Char('0') => {
                if let Some(cur) = self.count_prefix {
                    self.count_prefix = Some(cur.saturating_mul(10).min(100_000));
                    StateAction::Redraw
                } else if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::WestEdge)
                } else {
                    self.cursor.i = self.viewport.i_min;
                    StateAction::Redraw
                }
            }
            KeyInput::Char('h') | KeyInput::Left => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::West,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(-(n as isize), 0);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('l') | KeyInput::Right => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::East,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(n as isize, 0);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('k') | KeyInput::Up => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::North,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(0, n as isize);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('j') | KeyInput::Down => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::South,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(0, -(n as isize));
                    StateAction::Redraw
                }
            }
            KeyInput::Char('$') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::EastEdge)
                } else {
                    self.cursor.i = self.viewport.i_max;
                    StateAction::Redraw
                }
            }
            KeyInput::Char('G') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::SouthEdge)
                } else {
                    self.cursor.j = self.south_edge_j();
                    StateAction::Redraw
                }
            }
            KeyInput::Char('M') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::Center)
                } else {
                    self.cursor.i = (self.viewport.i_min + self.viewport.i_max) / 2;
                    self.cursor.j = (self.viewport.j_min + self.viewport.j_max) / 2;
                    StateAction::Redraw
                }
            }
            KeyInput::Char('g') => {
                self.pending_key = Some(PendingKey::G);
                StateAction::Redraw
            }
            KeyInput::Char('o') => {
                self.count_prefix = None;
                if let Some(anchor) = self.visual_anchor {
                    self.visual_anchor = Some(self.cursor);
                    self.cursor = anchor;
                }
                if self.is_unstructured {
                    StateAction::SyncVisualBox
                } else {
                    StateAction::Redraw
                }
            }
            KeyInput::Enter => {
                if self.is_unstructured {
                    StateAction::CommitVisualBox { zoom: false }
                } else {
                    self.commit_visual_box(None, false);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('z') => {
                if self.is_unstructured {
                    StateAction::CommitVisualBox { zoom: true }
                } else {
                    self.commit_visual_box(None, true);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('s') => {
                if !self.is_unstructured {
                    self.commit_visual_box(None, false);
                }
                self.open_time_series_pane();
                StateAction::OpenTimeSeries
            }
            KeyInput::Char(':') => {
                if self.is_unstructured {
                    StateAction::EnterCommandFromVisual
                } else {
                    self.enter_command_from_visual(None);
                    StateAction::Redraw
                }
            }
            KeyInput::Char('y') => {
                if self.is_unstructured {
                    StateAction::YankVisualPoints
                } else {
                    let b = self.visual_box().unwrap_or(GridBox::single(self.cursor));
                    self.commit_visual_box(None, false);
                    StateAction::YankSummary(b)
                }
            }
            _ => StateAction::None,
        }
    }

    fn handle_visual_line_key(&mut self, key: KeyInput) -> StateAction {
        if let Some(PendingKey::G) = self.pending_key.take() {
            return match key {
                KeyInput::Char('g') => {
                    self.count_prefix = None;
                    if self.is_unstructured {
                        StateAction::JumpGeoTarget(GeoJumpTarget::NorthEdge)
                    } else {
                        self.cursor.j = self.north_edge_j();
                        StateAction::SyncVisualLine
                    }
                }
                _ => {
                    self.count_prefix = None;
                    StateAction::None
                }
            };
        }

        match key {
            KeyInput::Escape | KeyInput::Char('V') => {
                self.mode = VimMode::Normal;
                self.clear_visual_state();
                self.count_prefix = None;
                self.pending_key = None;
                self.set_status(StatusLevel::Info, "Visual transect cancelled");
                StateAction::Redraw
            }
            KeyInput::Char(d @ '1'..='9') => {
                let digit = (d as u8 - b'0') as usize;
                self.count_prefix = Some(
                    self.count_prefix
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(100_000),
                );
                StateAction::Redraw
            }
            KeyInput::Char('0') => {
                if let Some(cur) = self.count_prefix {
                    self.count_prefix = Some(cur.saturating_mul(10).min(100_000));
                    StateAction::Redraw
                } else if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::WestEdge)
                } else {
                    self.cursor.i = self.viewport.i_min;
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('h') | KeyInput::Left => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::West,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(-(n as isize), 0);
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('l') | KeyInput::Right => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::East,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(n as isize, 0);
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('k') | KeyInput::Up => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::North,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(0, n as isize);
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('j') | KeyInput::Down => {
                let n = self.take_count();
                if self.is_unstructured {
                    StateAction::MoveDirectional {
                        dir: CompassDir::South,
                        count: n,
                    }
                } else {
                    self.move_cursor_screen(0, -(n as isize));
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('$') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::EastEdge)
                } else {
                    self.cursor.i = self.viewport.i_max;
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('G') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::SouthEdge)
                } else {
                    self.cursor.j = self.south_edge_j();
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('M') => {
                self.count_prefix = None;
                if self.is_unstructured {
                    StateAction::JumpGeoTarget(GeoJumpTarget::Center)
                } else {
                    self.cursor.i = (self.viewport.i_min + self.viewport.i_max) / 2;
                    self.cursor.j = (self.viewport.j_min + self.viewport.j_max) / 2;
                    StateAction::SyncVisualLine
                }
            }
            KeyInput::Char('g') => {
                self.pending_key = Some(PendingKey::G);
                StateAction::Redraw
            }
            KeyInput::Char('o') => {
                self.count_prefix = None;
                if let Some(anchor) = self.visual_anchor {
                    self.visual_anchor = Some(self.cursor);
                    self.cursor = anchor;
                }
                StateAction::SyncVisualLine
            }
            KeyInput::Char(':') => StateAction::EnterCommandFromVisual,
            KeyInput::Enter => StateAction::CommitVisualLine,
            _ => StateAction::None,
        }
    }

    fn handle_visual_time_key(&mut self, key: KeyInput) -> StateAction {
        match key {
            KeyInput::Escape | KeyInput::Char('v') => {
                self.mode = VimMode::Normal;
                self.ts_visual_anchor = None;
                self.count_prefix = None;
                self.set_status(StatusLevel::Info, "Visual time selection cancelled");
                StateAction::Redraw
            }
            KeyInput::Char(d @ '1'..='9') => {
                let digit = (d as u8 - b'0') as usize;
                self.count_prefix = Some(
                    self.count_prefix
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit)
                        .min(100_000),
                );
                StateAction::Redraw
            }
            KeyInput::Char('0') => {
                if let Some(cur) = self.count_prefix {
                    self.count_prefix = Some(cur.saturating_mul(10).min(100_000));
                    StateAction::Redraw
                } else {
                    let (lo, _) = self.effective_ts_range();
                    self.jump_time(lo)
                }
            }
            KeyInput::Char('h') | KeyInput::Left => {
                let n = self.take_count();
                self.step_time_in_view(-(n as isize))
            }
            KeyInput::Char('l') | KeyInput::Right => {
                let n = self.take_count();
                self.step_time_in_view(n as isize)
            }
            KeyInput::Char('$') => {
                self.count_prefix = None;
                let (_, hi) = self.effective_ts_range();
                self.jump_time(hi)
            }
            KeyInput::Char('M') => {
                self.count_prefix = None;
                let (lo, hi) = self.effective_ts_range();
                self.jump_time((lo + hi) / 2)
            }
            KeyInput::Char('o') => {
                self.count_prefix = None;
                if let Some(anchor) = self.ts_visual_anchor {
                    let prev = self.ts_active_index();
                    self.ts_visual_anchor = Some(prev);
                    self.jump_time(anchor)
                } else {
                    StateAction::Redraw
                }
            }
            KeyInput::Enter => {
                if let Some((t0, t1)) = self.active_ts_selection() {
                    self.ts_selection = Some((t0, t1));
                    let msg = self
                        .format_ts_range_summary(t0, t1)
                        .unwrap_or_else(|| format!("Selected time range t=[{t0}..{t1}]"));
                    self.set_status(StatusLevel::Info, format!("Selected {msg} (z=zoom, Esc=clear)"));
                }
                self.mode = VimMode::Normal;
                self.ts_visual_anchor = None;
                self.count_prefix = None;
                StateAction::Redraw
            }
            KeyInput::Char('z') => {
                if let Some((t0, t1)) = self.active_ts_selection() {
                    self.ts_selection = Some((t0, t1));
                    self.ts_viewport = Some((t0, t1));
                    let msg = self
                        .format_ts_range_summary(t0, t1)
                        .unwrap_or_else(|| format!("t=[{t0}..{t1}]"));
                    self.set_status(
                        StatusLevel::Info,
                        format!("Zoomed time window {msg} (u or Esc to unzoom)"),
                    );
                }
                self.mode = VimMode::Normal;
                self.ts_visual_anchor = None;
                self.count_prefix = None;
                StateAction::Redraw
            }
            KeyInput::Char(':') => {
                self.enter_command_from_visual(None);
                StateAction::Redraw
            }
            KeyInput::Char('y') => {
                let cur = self.ts_active_index();
                let range = self.active_ts_selection().unwrap_or((cur, cur));
                self.ts_selection = Some(range);
                self.mode = VimMode::Normal;
                self.ts_visual_anchor = None;
                self.count_prefix = None;
                StateAction::YankTimeRange(range.0, range.1)
            }
            _ => StateAction::None,
        }
    }

    fn handle_command_key(&mut self, key: KeyInput) -> StateAction {
        match key {
            KeyInput::Escape => {
                self.mode = VimMode::Normal;
                self.cmdline_buffer.clear();
                self.history_cursor = None;
                self.restore_visual_cmd_origin();
                StateAction::Redraw
            }
            KeyInput::Backspace => {
                self.cmdline_buffer.pop();
                StateAction::Redraw
            }
            KeyInput::Space => {
                self.cmdline_buffer.push(' ');
                StateAction::Redraw
            }
            KeyInput::Char(ch) => {
                self.cmdline_buffer.push(ch);
                StateAction::Redraw
            }
            KeyInput::Up => {
                if !self.cmd_history.is_empty() {
                    let next_idx = match self.history_cursor {
                        None => self.cmd_history.len() - 1,
                        Some(0) => 0,
                        Some(idx) => idx - 1,
                    };
                    self.history_cursor = Some(next_idx);
                    self.cmdline_buffer = self.cmd_history[next_idx].clone();
                }
                StateAction::Redraw
            }
            KeyInput::Down => {
                if let Some(idx) = self.history_cursor {
                    if idx + 1 < self.cmd_history.len() {
                        self.history_cursor = Some(idx + 1);
                        self.cmdline_buffer = self.cmd_history[idx + 1].clone();
                    } else {
                        self.history_cursor = None;
                        self.cmdline_buffer.clear();
                    }
                }
                StateAction::Redraw
            }
            KeyInput::Enter => {
                let raw = std::mem::take(&mut self.cmdline_buffer);
                self.mode = VimMode::Normal;
                self.history_cursor = None;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    self.restore_visual_cmd_origin();
                    return StateAction::Redraw;
                }
                self.visual_cmd_origin = None;
                if self.cmd_history.last().map(String::as_str) != Some(trimmed) {
                    self.cmd_history.push(trimmed.to_string());
                }
                match parse_command_line(trimmed) {
                    Ok(cmds) => StateAction::ExecuteCommands(cmds),
                    Err(e) => {
                        self.set_status(StatusLevel::Error, e.to_string());
                        StateAction::Redraw
                    }
                }
            }
            _ => StateAction::None,
        }
    }

    fn handle_search_key(&mut self, key: KeyInput) -> StateAction {
        match key {
            KeyInput::Escape => {
                self.mode = VimMode::Normal;
                self.search_query.clear();
                self.search_matches.clear();
                StateAction::Redraw
            }
            KeyInput::Backspace => {
                self.search_query.pop();
                self.refresh_search_matches();
                StateAction::Redraw
            }
            KeyInput::Char(ch) => {
                self.search_query.push(ch);
                self.refresh_search_matches();
                StateAction::Redraw
            }
            KeyInput::Enter => {
                self.mode = VimMode::Normal;
                if let Some(matched) = self.search_matches.first().cloned() {
                    return StateAction::ExecuteCommands(vec![Command::DisplayExpr {
                        source: matched.clone(),
                        ast: Expr::Var(matched),
                    }]);
                }
                self.set_status(
                    StatusLevel::Warning,
                    format!("No variable matching '{}'", self.search_query),
                );
                StateAction::Redraw
            }
            _ => StateAction::None,
        }
    }
}
