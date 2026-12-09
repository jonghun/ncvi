use crate::descriptor::DiagnosticSeverity;
use crate::storage::{CacheMetrics, CoordAxis, DatasetMetadata, Slice2D, VariableMeta};

use super::command::{InspectTarget, SymbolNamespace};
use super::{ActiveField, InfoPanel, ViewerState};

/// Default maximum display width (in characters) for wrapped `:help` panels.
pub const HELP_WRAP_COLS: usize = 84;

const MIN_HELP_WRAP_COLS: usize = 36;

/// Wrap a single line or newline-delimited block to at most `max_width` characters per line,
/// breaking at whitespace boundaries when possible and prefixing wrapped continuation lines
/// with `cont_indent`.
pub fn wrap_text_lines(text: &str, max_width: usize, cont_indent: &str) -> Vec<String> {
    let width = max_width.max(MIN_HELP_WRAP_COLS);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        if raw_line.chars().count() <= width {
            out.push(raw_line.to_string());
            continue;
        }

        let lead_len = raw_line.len() - raw_line.trim_start_matches(' ').len();
        let first_indent = &raw_line[..lead_len];
        let first_indent_chars = first_indent.chars().count();

        let cont_chars = cont_indent.chars().count();
        let effective_cont = if cont_chars + 12 <= width {
            cont_indent
        } else {
            "  "
        };
        let effective_cont_chars = effective_cont.chars().count();

        let mut current = if first_indent_chars + 12 <= width {
            first_indent.to_string()
        } else {
            String::new()
        };
        let mut current_len = current.chars().count();
        let mut has_word = false;

        for word in raw_line.split_whitespace() {
            let word_len = word.chars().count();
            let sep_len = usize::from(has_word);

            if has_word && current_len + sep_len + word_len <= width {
                current.push(' ');
                current.push_str(word);
                current_len += 1 + word_len;
                continue;
            }
            if !has_word && current_len + word_len <= width {
                current.push_str(word);
                current_len += word_len;
                has_word = true;
                continue;
            }

            if has_word {
                out.push(current);
                current = effective_cont.to_string();
                current_len = effective_cont_chars;
                has_word = false;
            }

            if current_len + word_len <= width {
                current.push_str(word);
                current_len += word_len;
                has_word = true;
            } else {
                // Unbreakable long token: slice cleanly on char boundaries.
                let chars: Vec<char> = word.chars().collect();
                let mut pos = 0_usize;
                while pos < chars.len() {
                    let avail = width.saturating_sub(current_len).max(1);
                    let take = (chars.len() - pos).min(avail);
                    current.extend(&chars[pos..pos + take]);
                    pos += take;
                    current_len += take;
                    has_word = true;
                    if pos < chars.len() {
                        out.push(current);
                        current = effective_cont.to_string();
                        current_len = effective_cont_chars;
                        has_word = false;
                    }
                }
            }
        }

        if has_word || !current.is_empty() {
            out.push(current);
        }
    }
    out
}

fn push_wrapped(out: &mut Vec<String>, text: &str, max_width: usize, cont_indent: &str) {
    out.extend(wrap_text_lines(text, max_width, cont_indent));
}

fn push_help_cmd_row(out: &mut Vec<String>, cmd: &str, desc: &str, width: usize) {
    let one_line = format!("  {cmd:<27} {desc}");
    if one_line.chars().count() <= width {
        out.push(one_line);
    } else {
        push_wrapped(out, &format!("  {cmd}"), width, "    ");
        push_wrapped(out, &format!("      {desc}"), width, "      ");
    }
}

pub fn build_info_panel(
    target: &InspectTarget,
    state: &ViewerState,
    meta: &DatasetMetadata,
    slice: Option<&Slice2D>,
    cache: CacheMetrics,
) -> InfoPanel {
    match target {
        InspectTarget::Overview => build_overview_info(state, meta, slice, cache),
        InspectTarget::Special(special) => match special.as_str() {
            "vars" => build_vars_info(meta),
            "sel" => build_selection_info(state, meta, slice),
            "diag" => build_diagnostics_info(meta),
            "axes" => build_axes_info(meta),
            other => InfoPanel {
                title: format!("INFO @{other}"),
                lines: vec![
                    format!("Unknown special target '@{other}'."),
                    "Available: @vars, @sel, @diag, @axes".to_string(),
                ],
            },
        },
        InspectTarget::Scoped { ns, name } => {
            let mut lines = Vec::new();
            match ns {
                SymbolNamespace::Var => append_var_info(name, state, meta, slice, &mut lines),
                SymbolNamespace::Dim => append_dim_info(name, meta, &mut lines),
                SymbolNamespace::Cmd => append_cmd_info(name, &mut lines),
                SymbolNamespace::Fn => append_fn_info(name, &mut lines),
                SymbolNamespace::Opt => append_opt_info(name, state, &mut lines),
            }
            if lines.is_empty() {
                lines.push(format!("No entry found for '{name}' in namespace {ns:?}."));
            }
            InfoPanel {
                title: format!("INFO {ns:?}:{name}"),
                lines,
            }
        }
        InspectTarget::Auto(name) => {
            let mut data_lines = Vec::new();
            append_var_info(name, state, meta, slice, &mut data_lines);
            append_dim_info(name, meta, &mut data_lines);

            let mut prog_lines = Vec::new();
            append_cmd_info(name, &mut prog_lines);
            append_fn_info(name, &mut prog_lines);
            append_opt_info(name, state, &mut prog_lines);

            let mut lines = Vec::new();
            match (data_lines.is_empty(), prog_lines.is_empty()) {
                (false, true) => lines.extend(data_lines),
                (true, false) => lines.extend(prog_lines),
                (false, false) => {
                    lines.push("[data namespace] (disambiguate with var: / dim:)".to_string());
                    lines.extend(data_lines);
                    lines.push(String::new());
                    lines.push("[program namespace] (disambiguate with cmd: / fn: / opt:)".to_string());
                    lines.extend(prog_lines);
                }
                (true, true) => {
                    lines.push(format!(
                        "Symbol '{name}' not found in dataset or built-in commands/functions/options."
                    ));
                    lines.push("Tip: try ':i @vars', ':i @axes', ':i @sel', or ':h'.".to_string());
                }
            }

            InfoPanel {
                title: format!("INFO {name}"),
                lines,
            }
        }
    }
}

pub fn build_help_panel(target: &InspectTarget, meta: &DatasetMetadata) -> InfoPanel {
    build_help_panel_with_width(target, meta, HELP_WRAP_COLS)
}

pub fn build_help_panel_with_width(
    target: &InspectTarget,
    meta: &DatasetMetadata,
    max_cols: usize,
) -> InfoPanel {
    let width = max_cols.max(MIN_HELP_WRAP_COLS);
    match target {
        InspectTarget::Overview => {
            let mut lines = Vec::new();
            push_wrapped(
                &mut lines,
                "Ex Grammar: :<verb> [args...]  [| <verb> [args...] ...]",
                width,
                "  ",
            );
            push_help_cmd_row(
                &mut lines,
                ":sel  <axis>=<val|lo..hi>",
                "Physical coordinate selection (inclusive)",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":isel <axis>=<idx|a:b>",
                "0-based index selection ([a,b), neg -1)",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":d    <var|expr>",
                "Display variable or formula (:d hypot(u, v))",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":set  <opt>=<val>|!|?",
                "Options: cmap, scale, aspect, coast, grid, interp, lock, diff, fps, psize",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":info (:i) [sym|@target]",
                "CDO-style numeric/structural info (@vars, @axes, @sel, @diag)",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":help (:h) [sym]",
                "Variable metadata or command/fn/opt usage",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":ts | :xsec [axis=a..b]",
                "1D time-series & 2D cross-section splits",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":close | :only",
                "Close focused lower pane / keep map only",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":ls | :bn | :bp | :b <ref>",
                "Multi-buffer list & geo+date-synced switching",
                width,
            );
            #[cfg(target_os = "windows")]
            {
                push_help_cmd_row(
                    &mut lines,
                    ":w[!] [src] [file.csv|nc]",
                    "Export slice/sel/ts/xsec (omit path: Save dialog)",
                    width,
                );
                push_help_cmd_row(
                    &mut lines,
                    ":open | :e[!] [path|glob]",
                    "Open launcher (Ctrl-O), dataset path, or reload (:e!)",
                    width,
                );
            }
            #[cfg(not(target_os = "windows"))]
            {
                push_help_cmd_row(
                    &mut lines,
                    ":w[!] [src] <file.csv|nc>",
                    "Export slice/sel/ts/xsec (:w !<cmd> pipes CSV to Unix)",
                    width,
                );
                push_help_cmd_row(
                    &mut lines,
                    ":!<shell> | :e[!] [path]",
                    "Run Unix tool (%, %*, %B, %v, %t0) / open or reload",
                    width,
                );
            }
            push_help_cmd_row(
                &mut lines,
                ":diagnose | :export-toml",
                "Metadata/slice audit & executable TOML overlay export",
                width,
            );
            push_help_cmd_row(
                &mut lines,
                ":zoom|:unzoom|:clear|:q",
                "Camera framing, selection clear, :reset, quit",
                width,
            );

            lines.push(String::new());
            lines.push("Normal Mode:".to_string());
            push_wrapped(
                &mut lines,
                "  h/j/k/l (+count)  0/$ gg/G M   Spatial cursor motion",
                width,
                "  ",
            );
            push_wrapped(
                &mut lines,
                "  ]/[ time   }/{ lev   )/( ens or buf   gt/gT var   / search   Space play",
                width,
                "  ",
            );
            push_wrapped(
                &mut lines,
                "  f lock scale   c cmap   d step-diff   a aspect   +/- psize   v/V visual",
                width,
                "  ",
            );
            #[cfg(target_os = "windows")]
            push_wrapped(
                &mut lines,
                "  Ctrl-O session launcher   y yank (clipboard)   q quit",
                width,
                "  ",
            );
            #[cfg(not(target_os = "windows"))]
            push_wrapped(&mut lines, "  y yank (clipboard)   q quit", width, "  ");

            lines.push("Visual Mode:".to_string());
            push_wrapped(
                &mut lines,
                "  h/j/k/l move   o swap corner   Enter commit   Esc cancel",
                width,
                "  ",
            );
            push_wrapped(
                &mut lines,
                "  : cmd on selection (Esc restores)   z zoom   s ts   y yank",
                width,
                "  ",
            );

            lines.push("Split Panes:".to_string());
            push_wrapped(
                &mut lines,
                "  Tab or Ctrl-W w/j/k (focus)   Ctrl-W +/-/= (resize)",
                width,
                "  ",
            );
            push_wrapped(
                &mut lines,
                "  :close / Ctrl-W c (from lower)   :only / Ctrl-W o (from map)",
                width,
                "  ",
            );

            lines.push(String::new());
            push_wrapped(
                &mut lines,
                &format!(
                    "Copyright (C) 2026 {} — Licensed under GNU GPL v3.0 only (GPL-3.0-only).",
                    env!("CARGO_PKG_AUTHORS")
                ),
                width,
                "",
            );
            push_wrapped(
                &mut lines,
                "NO WARRANTY; free to redistribute under GPL-3.0-only (see LICENSE).",
                width,
                "",
            );
            push_wrapped(
                &mut lines,
                "Tip: ':h <cmd|fn|opt|var>' for details; ':close' or Ctrl-W c closes this pane.",
                width,
                "  ",
            );

            InfoPanel {
                title: "HELP — ncvi Ex Commands & Modes".to_string(),
                lines,
            }
        }
        InspectTarget::Special(special) => {
            let mut lines = Vec::new();
            for row in [
                "@vars  — list all plottable variables with shapes and units",
                "@axes  — inspect t/z/e and horizontal spatial domain coordinates",
                "@sel   — inspect active PointSelection count and value statistics",
                "@diag  — inspect TOML overlay / profile merge provenance & warnings",
            ] {
                push_wrapped(&mut lines, row, width, "         ");
            }
            InfoPanel {
                title: format!("HELP @{special}"),
                lines,
            }
        }
        InspectTarget::Scoped { ns, name } => {
            let mut lines = Vec::new();
            match ns {
                SymbolNamespace::Var => append_var_help(name, meta, width, &mut lines),
                SymbolNamespace::Dim => append_dim_help(name, meta, width, &mut lines),
                SymbolNamespace::Cmd => append_cmd_help(name, width, &mut lines),
                SymbolNamespace::Fn => append_fn_help(name, width, &mut lines),
                SymbolNamespace::Opt => append_opt_help(name, width, &mut lines),
            }
            if lines.is_empty() {
                push_wrapped(
                    &mut lines,
                    &format!("No help entry for '{name}' in namespace {ns:?}."),
                    width,
                    "  ",
                );
            }
            InfoPanel {
                title: format!("HELP {ns:?}:{name}"),
                lines,
            }
        }
        InspectTarget::Auto(name) => {
            let mut data_lines = Vec::new();
            append_var_help(name, meta, width, &mut data_lines);
            append_dim_help(name, meta, width, &mut data_lines);

            let mut prog_lines = Vec::new();
            append_cmd_help(name, width, &mut prog_lines);
            append_fn_help(name, width, &mut prog_lines);
            append_opt_help(name, width, &mut prog_lines);

            let mut lines = Vec::new();
            match (data_lines.is_empty(), prog_lines.is_empty()) {
                (false, true) => lines.extend(data_lines),
                (true, false) => lines.extend(prog_lines),
                (false, false) => {
                    push_wrapped(
                        &mut lines,
                        "[data metadata] (use var: / dim: to isolate)",
                        width,
                        "  ",
                    );
                    lines.extend(data_lines);
                    lines.push(String::new());
                    push_wrapped(
                        &mut lines,
                        "[command/symbol usage] (use cmd: / fn: / opt: to isolate)",
                        width,
                        "  ",
                    );
                    lines.extend(prog_lines);
                }
                (true, true) => {
                    push_wrapped(&mut lines, &format!("No help found for '{name}'."), width, "  ");
                    push_wrapped(
                        &mut lines,
                        "Try ':h' for command overview, or ':h sel', ':h isel', ':h hypot', ':h cmap'.",
                        width,
                        "  ",
                    );
                }
            }
            InfoPanel {
                title: format!("HELP {name}"),
                lines,
            }
        }
    }
}

fn build_overview_info(
    state: &ViewerState,
    meta: &DatasetMetadata,
    slice: Option<&Slice2D>,
    cache: CacheMetrics,
) -> InfoPanel {
    let mut lines = Vec::new();
    lines.push(format!(
        "File:   {} ({:?})",
        meta.path.display(),
        meta.format
    ));
    let (nx, ny) = meta.grid.dims();
    let bounds_str = meta
        .grid
        .coordinate_bounds()
        .map(|((x0, x1), (y0, y1))| format!("lon=[{x0:.2}..{x1:.2}] lat=[{y0:.2}..{y1:.2}]"))
        .unwrap_or_else(|| "index-only".to_string());
    lines.push(format!(
        "Domain: {} ({} pts, {}x{}, y_desc={}) {}",
        meta.grid.kind_name(),
        meta.grid.point_count(),
        nx,
        ny,
        meta.grid.y_is_descending(),
        bounds_str
    ));
    if let Some(ref crs) = meta.grid_crs {
        lines.push(format!("CRS:    {crs}"));
    }
    let t_desc = meta
        .t_axis
        .as_ref()
        .map(|a| {
            let dt = a
                .format_time_at(state.t_index)
                .map(|s| format!(" ({s})"))
                .unwrap_or_default();
            format!("{}={}/{}{}", a.name, state.t_index, state.t_len.saturating_sub(1), dt)
        })
        .unwrap_or_else(|| "t=none".to_string());
    let z_desc = meta
        .z_axis
        .as_ref()
        .map(|a| {
            let zv = a
                .value_at(state.z_index)
                .map(|v| format!(" ({v:.1}{})", a.units.as_deref().unwrap_or("")))
                .unwrap_or_default();
            format!("{}={}/{}{}", a.name, state.z_index, state.z_len.saturating_sub(1), zv)
        })
        .unwrap_or_else(|| "z=none".to_string());
    let e_desc = match meta
        .e_axis
        .as_ref()
        .and_then(|a| a.label_at(state.e_index))
    {
        Some(lbl) => format!("e={}/{} ({lbl})", state.e_index, state.e_len.saturating_sub(1)),
        None => format!("e={}/{}", state.e_index, state.e_len.saturating_sub(1)),
    };
    lines.push(format!("Axes:   {t_desc} | {z_desc} | {e_desc}"));
    let derived_str = if cache.derived_entries > 0 || cache.derived_hits > 0 {
        format!(
            " | derived={}/{} (hits={})",
            cache.derived_entries, cache.derived_capacity, cache.derived_hits
        )
    } else {
        String::new()
    };
    lines.push(format!(
        "Field:  {} | vars={} | cache={}/{} (hits={} misses={}){}",
        state.active_field.display_label(),
        meta.plottable_variable_names().len(),
        cache.entries,
        cache.capacity,
        cache.hits,
        cache.misses,
        derived_str
    ));

    if let Some(s) = slice {
        lines.push(format!(
            "Slice:  min={:.4} max={:.4} mean={:.4} valid={} nan={} ({:.1}%)",
            s.stats.min,
            s.stats.max,
            s.stats.mean,
            s.stats.valid_count,
            s.stats.nan_count,
            s.stats.nan_percent()
        ));
        if let Some(ref sel) = state.selection {
            let ss = sel.compute_stats(s);
            lines.push(format!(
                "Select: {} ({} pts) min={:.4} max={:.4} mean={:.4} nan={:.1}%",
                sel.summary_label(),
                sel.count(),
                ss.min,
                ss.max,
                ss.mean,
                ss.nan_percent()
            ));
        }
    }
    lines.push("Tip: ':i @vars', ':i @sel', ':i @diag', ':i <var|dim>' | :close (Ctrl-W c)".to_string());

    InfoPanel {
        title: "INFO — Dataset & Session Summary".to_string(),
        lines,
    }
}

fn build_vars_info(meta: &DatasetMetadata) -> InfoPanel {
    let mut lines = Vec::new();
    for v in &meta.variables {
        if !v.is_plottable() {
            continue;
        }
        let shape: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
        let alias = v
            .alias
            .as_deref()
            .map(|a| format!(" (alias:{a})"))
            .unwrap_or_default();
        let units = v.units.as_deref().unwrap_or("-");
        let stag = v
            .stagger_axis
            .map(|a| format!(" [stag:{}]", a.as_str()))
            .unwrap_or_default();
        lines.push(format!(
            "  {:<12} [{}] units={}{}{}",
            v.name,
            shape.join(", "),
            units,
            alias,
            stag
        ));
    }
    if lines.is_empty() {
        lines.push("No plottable gridded variables found.".to_string());
    }
    InfoPanel {
        title: format!("INFO @vars ({} variables)", lines.len()),
        lines,
    }
}

fn build_selection_info(
    state: &ViewerState,
    meta: &DatasetMetadata,
    slice: Option<&Slice2D>,
) -> InfoPanel {
    let Some(ref sel) = state.selection else {
        return InfoPanel {
            title: "INFO @sel".to_string(),
            lines: vec![
                "No active PointSelection.".to_string(),
                "Select points with ':sel lon=124..132 lat=33..40', ':isel x=20:80 y=10:60', or Visual 'v'."
                    .to_string(),
            ],
        };
    };

    let mut lines = vec![format!(
        "Selector: {} ({} points)",
        sel.summary_label(),
        sel.count()
    )];
    if let Some(b) = sel.bounding_box() {
        let sw = meta.grid.lon_lat_at(b.i_min, b.j_min);
        let ne = meta.grid.lon_lat_at(b.i_max, b.j_max);
        lines.push(format!(
            "Bounds:   i=[{}..{}] j=[{}..{}] sw={:?} ne={:?}",
            b.i_min, b.i_max, b.j_min, b.j_max, sw, ne
        ));
    }
    if let Some(s) = slice {
        let st = sel.compute_stats(s);
        lines.push(format!(
            "Stats:    min={:.4} max={:.4} mean={:.4} valid={} nan={} ({:.1}%)",
            st.min,
            st.max,
            st.mean,
            st.valid_count,
            st.nan_count,
            st.nan_percent()
        ));
    }
    InfoPanel {
        title: "INFO @sel — Active PointSet".to_string(),
        lines,
    }
}

fn build_diagnostics_info(meta: &DatasetMetadata) -> InfoPanel {
    let mut lines = Vec::new();
    let mismatches: Vec<_> = meta
        .diagnostics
        .findings
        .iter()
        .filter(|f| f.severity == DiagnosticSeverity::Mismatch)
        .collect();
    let unknowns: Vec<_> = meta
        .diagnostics
        .findings
        .iter()
        .filter(|f| f.severity == DiagnosticSeverity::Unknown)
        .collect();
    let plain_warnings: Vec<_> = meta
        .diagnostics
        .warnings
        .iter()
        .filter(|w| !w.starts_with("[MISMATCH "))
        .collect();

    if mismatches.is_empty()
        && unknowns.is_empty()
        && meta.diagnostics.applied_sources.is_empty()
        && plain_warnings.is_empty()
    {
        lines.push("No TOML overlays, mismatches, or unresolved 'unknown' fields recorded.".to_string());
    } else {
        if !mismatches.is_empty() {
            lines.push(format!(
                "Mismatches — Metadata vs Actual Data ({}):",
                mismatches.len()
            ));
            for f in &mismatches {
                lines.push(format!("  [MISMATCH] {}: {}", f.field, f.message));
                if let Some(ref c) = f.metadata_claim {
                    lines.push(format!("      metadata: {c}"));
                }
                if let Some(ref o) = f.data_observed {
                    lines.push(format!("      observed: {o}"));
                }
                if let Some(ref s) = f.suggestion {
                    lines.push(format!("      hint:     {s}"));
                }
            }
        }
        if !unknowns.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("Unresolved 'unknown' Fields ({}):", unknowns.len()));
            for f in &unknowns {
                lines.push(format!("  [UNKNOWN] {}: {}", f.field, f.message));
                if let Some(ref s) = f.suggestion {
                    lines.push(format!("      hint:     {s}"));
                }
            }
        }
        if !meta.diagnostics.applied_sources.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push("Provenance:".to_string());
            for (field, prio, detail) in &meta.diagnostics.applied_sources {
                lines.push(format!("  [{}] {}: {}", prio.label(), field, detail));
            }
        }
        for w in plain_warnings {
            lines.push(format!("  [WARN] {w}"));
        }
    }
    lines.push(String::new());
    lines.push("Tip: ':diagnose' runs deep slice audit; ':export-toml fix.toml' saves editable TOML.".to_string());
    InfoPanel {
        title: "INFO @diag — Metadata Provenance & Diagnostics".to_string(),
        lines,
    }
}

fn build_axes_info(meta: &DatasetMetadata) -> InfoPanel {
    let mut lines = Vec::new();
    for axis in [
        meta.t_axis.as_ref(),
        meta.z_axis.as_ref(),
        meta.e_axis.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        lines.push(format_axis_summary(axis));
    }
    let (nx, ny) = meta.grid.dims();
    lines.push(format!(
        "  spatial ({}) dims={}x{} pts={} y_desc={}",
        meta.grid.kind_name(),
        nx,
        ny,
        meta.grid.point_count(),
        meta.grid.y_is_descending()
    ));
    if let Some(((x0, x1), (y0, y1))) = meta.grid.coordinate_bounds() {
        lines.push(format!("  bounds  lon=[{x0:.3}..{x1:.3}]  lat=[{y0:.3}..{y1:.3}]"));
    }
    if let Some(ref crs) = meta.grid_crs {
        lines.push(format!("  crs     {crs}"));
    }
    InfoPanel {
        title: "INFO @axes".to_string(),
        lines,
    }
}

fn format_axis_summary(axis: &CoordAxis) -> String {
    let first = axis.values.first().copied().unwrap_or(f64::NAN);
    let last = axis.values.last().copied().unwrap_or(f64::NAN);
    let units = axis.units.as_deref().unwrap_or("-");
    let cal = axis
        .calendar
        .map(|c| format!(" cal={c:?}"))
        .unwrap_or_default();
    let pos = axis
        .positive
        .map(|p| format!(" pos={p:?}"))
        .unwrap_or_default();
    let span = match (
        axis.format_time_at(0),
        axis.format_time_at(axis.len.saturating_sub(1)),
    ) {
        (Some(t0), Some(t1)) => format!(" [{t0} .. {t1}]"),
        _ => match (
            axis.label_at(0),
            axis.label_at(axis.len.saturating_sub(1)),
        ) {
            (Some(l0), Some(l1)) => format!(" [{l0} .. {l1}]"),
            _ => String::new(),
        },
    };
    format!(
        "  {} (logical={}) len={} range=[{:.2}..{:.2}] units={}{}{}{}",
        axis.name,
        axis.logical.as_str(),
        axis.len,
        first,
        last,
        units,
        cal,
        pos,
        span
    )
}

fn append_var_info(
    name: &str,
    state: &ViewerState,
    meta: &DatasetMetadata,
    slice: Option<&Slice2D>,
    out: &mut Vec<String>,
) {
    let Some(v) = meta.variable(name) else {
        return;
    };
    let dims: Vec<String> = v
        .dims
        .iter()
        .zip(v.logical_axes.iter())
        .map(|((d, n), a)| match a {
            Some(la) => format!("{d}({}):{n}", la.as_str()),
            None => format!("{d}:{n}"),
        })
        .collect();
    out.push(format!(
        "var {} | shape=[{}] | units={}",
        v.name,
        dims.join(", "),
        v.units.as_deref().unwrap_or("-")
    ));
    out.push(format!(
        "  packing: scale={} offset={} fill={:?} missing={:?} stagger={:?}",
        v.scale_factor, v.add_offset, v.fill_value, v.missing_value, v.stagger_axis
    ));
    if let (ActiveField::Variable(active), Some(s)) = (&state.active_field, slice)
        && active == &v.name
    {
        out.push(format!(
            "  active slice: min={:.4} max={:.4} mean={:.4} valid={} nan={} ({:.1}%)",
            s.stats.min,
            s.stats.max,
            s.stats.mean,
            s.stats.valid_count,
            s.stats.nan_count,
            s.stats.nan_percent()
        ));
    }
}

fn append_dim_info(name: &str, meta: &DatasetMetadata, out: &mut Vec<String>) {
    let lower = name.to_ascii_lowercase();
    for axis in [
        meta.t_axis.as_ref(),
        meta.z_axis.as_ref(),
        meta.e_axis.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if axis.name.eq_ignore_ascii_case(name) || axis.logical.as_str() == lower {
            out.push(format_axis_summary(axis));
        }
    }
    if matches!(
        lower.as_str(),
        "x" | "lon" | "longitude" | "y" | "lat" | "latitude" | "p" | "point" | "ncol"
    ) {
        let (nx, ny) = meta.grid.dims();
        let bounds = meta
            .grid
            .coordinate_bounds()
            .map(|((x0, x1), (y0, y1))| format!("lon=[{x0:.3}..{x1:.3}] lat=[{y0:.3}..{y1:.3}]"))
            .unwrap_or_else(|| "index-only".to_string());
        out.push(format!(
            "  spatial({}) dims={}x{} pts={} y_desc={} {}",
            meta.grid.kind_name(),
            nx,
            ny,
            meta.grid.point_count(),
            meta.grid.y_is_descending(),
            bounds
        ));
    }
}

fn append_cmd_info(name: &str, out: &mut Vec<String>) {
    if let Some(desc) = command_doc(name) {
        push_cmd_doc(out, &format!("cmd :{name}"), desc, HELP_WRAP_COLS);
    }
}

fn append_fn_info(name: &str, out: &mut Vec<String>) {
    if let Some(desc) = expr_fn_doc(name) {
        push_wrapped(out, &format!("fn {desc}"), HELP_WRAP_COLS, "  ");
    }
}

fn append_opt_info(name: &str, state: &ViewerState, out: &mut Vec<String>) {
    if let Some(val) = state.query_option(name) {
        out.push(format!("opt {name} = {val}"));
    }
}

fn append_var_help(name: &str, meta: &DatasetMetadata, width: usize, out: &mut Vec<String>) {
    let Some(v) = meta.variable(name) else {
        return;
    };
    push_wrapped(out, &format_var_help_line(v), width, "  ");
}

fn format_var_help_line(v: &VariableMeta) -> String {
    let long_name = v
        .long_name
        .as_deref()
        .unwrap_or("(no long_name / standard_name attribute)");
    let alias = v
        .alias
        .as_deref()
        .map(|a| format!(" | alias={a}"))
        .unwrap_or_default();
    let units = v.units.as_deref().unwrap_or("-");
    format!("var {} — {} [units: {}]{}", v.name, long_name, units, alias)
}

fn append_dim_help(name: &str, meta: &DatasetMetadata, width: usize, out: &mut Vec<String>) {
    let lower = name.to_ascii_lowercase();
    for axis in [
        meta.t_axis.as_ref(),
        meta.z_axis.as_ref(),
        meta.e_axis.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if axis.name.eq_ignore_ascii_case(name) || axis.logical.as_str() == lower {
            let line = format!(
                "dim {} (logical '{}') — units={} calendar={:?} positive={:?}",
                axis.name,
                axis.logical.as_str(),
                axis.units.as_deref().unwrap_or("-"),
                axis.calendar,
                axis.positive
            );
            push_wrapped(out, &line, width, "  ");
        }
    }
}

fn push_cmd_doc(out: &mut Vec<String>, prefix: &str, desc: &str, width: usize) {
    if let Some((body, examples)) = desc.split_once(" Ex: ") {
        push_wrapped(out, &format!("{prefix} — {body}"), width, "  ");
        push_wrapped(out, &format!("  Ex: {examples}"), width, "      ");
    } else {
        push_wrapped(out, &format!("{prefix} — {desc}"), width, "  ");
    }
}

fn append_cmd_help(name: &str, width: usize, out: &mut Vec<String>) {
    if let Some(desc) = command_doc(name) {
        push_cmd_doc(out, &format!(":{name}"), desc, width);
    }
}

fn append_fn_help(name: &str, width: usize, out: &mut Vec<String>) {
    if let Some(desc) = expr_fn_doc(name) {
        push_wrapped(out, desc, width, "  ");
    }
}

fn append_opt_help(name: &str, width: usize, out: &mut Vec<String>) {
    if let Some(desc) = option_doc(name) {
        push_wrapped(out, &format!(":set {name} — {desc}"), width, "  ");
    }
}

fn command_doc(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "sel" => Some(
            "Select point(s) by physical coordinates (inclusive lo..hi). Ex: :sel lon=124..132 lat=33..40 lev=500 time=2026-07-01T12:00",
        ),
        "isel" => Some(
            "Select point(s) by 0-based index / Python half-open [a,b) slice, neg -1, ':' all. Ex: :isel x=20:80 y=10:60 t=-1 z=3",
        ),
        "d" | "display" => Some(
            "Display a variable or slice expression. Ex: :d t2m | :d hypot(u, v) | :d wdir(u, v) | :d anom_t(tas) | :d mean_e(hypot(u, v)) | :d diff(tp, 6)",
        ),
        "set" => Some(
            "Configure/query viewer options: :set opt=val, :set opt! (toggle), :set opt? (query), :set (all). Options: cmap, scale, aspect, coast, grid, interp, lock, diff, fps, psize",
        ),
        "i" | "info" => Some(
            "CDO-style numerical/structural/diagnostic info. Ex: :i, :i t2m, :i @sel, :i @vars, :i @diag, :i var:d",
        ),
        "h" | "help" => Some(
            "Metadata (long_name) and usage reference for variables, commands, functions, and options. Ex: :h isel, :h t2m, :h hypot",
        ),
        "ts" | "timeseries" => Some(
            "Open 1D time-series split pane over active PointSelection (mean ± min/max) or cursor point.",
        ),
        "xsec" => Some(
            "Multi-axis 2D cross-section with bilinear/bicubic/nearest interpolation. Ex: :xsec lon=126.5..129.5 lat=33.5..38.0 | :xsec time=.. | :xsec v=t lon=120..140 lat=36 | :xsec ... interp=bicubic n=128",
        ),
        "close" | "clo" => Some("Close the focused lower split pane and return focus to the primary map (same as Ctrl-W c)."),
        "only" | "on" => Some("From the primary map pane, close the lower split pane and keep only the map (same as Ctrl-W o)."),
        "ls" | "buffers" | "files" => Some("List all open dataset buffers in a multi-buffer session."),
        "bn" | "bnext" | "bp" | "bprev" | "b" | "buf" | "buffer" => Some(
            "Switch dataset buffers with geo+date sync. Ex: :bn, :bp, :b 3, :b #, :b KACE",
        ),
        "w" | "w!" | "write" | "write!" => Some(if cfg!(target_os = "windows") {
            "Export active selection/slice/ts/xsec to .csv or .nc (omit path for Windows Save dialog; use :w! to overwrite). Ex: :w, :w out.csv, :w! crop.nc"
        } else {
            "Export active selection/slice/ts/xsec to .csv or .nc (use :w! to overwrite), or pipe CSV via :w !<cmd>. Ex: :w out.csv | :w! crop.nc | :w ts !awk ..."
        }),
        "!" | "shell" => Some(if cfg!(target_os = "windows") {
            "External shell commands (:!, :w !) are Unix-only and disabled on Windows; use built-in ':w <file.csv|file.nc>' or ':export-toml <file.toml>'."
        } else {
            "Execute external Unix command via /bin/sh. Placeholders: % (file), %* (all files), %h (dir), %t (name), %r (root), %v (field), %B (lon0,lon1,lat0,lat1), %t0 (time). Ex: :!cdo sellonlatbox,%B % /tmp/crop.nc"
        }),
        "e" | "e!" | "edit" | "edit!" => Some(if cfg!(target_os = "windows") {
            "Open a new NetCDF/Zarr file or glob as a buffer (preserving :b #), bare :e or :open to show launcher, or :e! to reload current file."
        } else {
            "Open a new NetCDF/Zarr file or glob as a buffer (preserving :b #), or bare :e! to reload current file from disk."
        }),
        "open" | "launcher" => Some(
            "Open the session launcher dialog (Ctrl-O on Windows) or open a dataset path (:open <path>).",
        ),
        "diagnose" | "diag" => Some(
            "Run deep metadata & slice consistency audit (detects unknown fields, undeclared fills, unit/range mismatches).",
        ),
        "export-toml" | "export_toml" | "toml" => Some(
            "Emit an annotated, executable TOML descriptor (:export-toml [path.toml], use ! to overwrite).",
        ),
        "zoom" => Some("Frame camera viewport tightly around the active PointSelection."),
        "unzoom" => Some("Reset camera viewport to the full spatial domain."),
        "clear" => Some("Clear the active spatial or time-series selection."),
        "reset" => Some("Reset viewport, selection, step-diff mode, and scale lock."),
        "q" | "quit" => Some("Exit ncvi."),
        _ => None,
    }
}

fn expr_fn_doc(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "hypot" => Some("hypot(u, v) — Euclidean magnitude sqrt(u^2 + v^2) with auto Arakawa-C destagger."),
        "wdir" => Some("wdir(u, v) — Meteorological wind direction ('from' degrees [0, 360), 0=N, 90=E, 180=S, 270=W) with auto destagger."),
        "sqrt" => Some("sqrt(x) — Element-wise square root."),
        "abs" => Some("abs(x) — Element-wise absolute value."),
        "log" | "ln" => Some("log(x) — Natural logarithm."),
        "log10" => Some("log10(x) — Base-10 logarithm."),
        "exp" => Some("exp(x) — Exponential e^x."),
        "pow" => Some("pow(a, b) — Element-wise power a^b (same as a ^ b)."),
        "sin" => Some("sin(x) — Sine (radians; combine with deg2rad(x) for degrees)."),
        "cos" => Some("cos(x) — Cosine (radians)."),
        "tan" => Some("tan(x) — Tangent (radians)."),
        "asin" => Some("asin(x) — Inverse sine in radians."),
        "acos" => Some("acos(x) — Inverse cosine in radians."),
        "atan" => Some("atan(x) — Inverse tangent in radians."),
        "atan2" => Some("atan2(y, x) — Four-quadrant arctangent in radians."),
        "deg2rad" | "rad" => Some("deg2rad(x) — Convert degrees to radians (x * pi / 180)."),
        "rad2deg" | "deg" => Some("rad2deg(x) — Convert radians to degrees (x * 180 / pi)."),
        "floor" => Some("floor(x) — Element-wise floor."),
        "ceil" => Some("ceil(x) — Element-wise ceiling."),
        "round" => Some("round(x) — Element-wise nearest integer."),
        "sign" => Some("sign(x) — Element-wise sign (-1, 0, +1; preserves NaN)."),
        "min" => Some("min(a, b) — Element-wise minimum of two grids or grid and scalar (preserves NaN)."),
        "max" => Some("max(a, b) — Element-wise maximum of two grids or grid and scalar (preserves NaN)."),
        "clip" | "clamp" => Some("clip(x, lo, hi) — Clamp finite values to [lo, hi], preserving NaN."),
        "mask_lt" | "mask_below" => Some("mask_below(x, thresh) — Mask values < thresh to NaN (e.g. hide light drizzle or weak wind)."),
        "mask_gt" | "mask_above" => Some("mask_above(x, thresh) — Mask values > thresh to NaN."),
        "destagger" => Some("destagger(expr[, x|y]) — Average staggered face values onto mass points."),
        "diff" | "diff_t" => Some("diff(expr[, lag]) — Backward time difference expr[t] - expr[t-lag] (default lag=1, NaN for t<lag)."),
        "diff_z" => Some("diff_z(expr[, lag]) — Vertical difference expr[z] - expr[z-lag] (default lag=1)."),
        "roll_t" | "ma_t" => Some("roll_t(expr, window) — Centered rolling mean over `window` time steps (cached)."),
        "mean_e" => Some("mean_e(expr) — Streaming ensemble mean across axis e (supports nested exprs, cached)."),
        "std_e" => Some("std_e(expr) — Streaming Welford ensemble std across axis e (cached)."),
        "var_e" => Some("var_e(expr) — Streaming Welford ensemble variance across axis e (cached)."),
        "min_e" => Some("min_e(expr) — Ensemble minimum across axis e (cached)."),
        "max_e" => Some("max_e(expr) — Ensemble maximum across axis e (cached)."),
        "sum_e" => Some("sum_e(expr) — Ensemble sum across axis e (cached)."),
        "range_e" => Some("range_e(expr) — Ensemble spread max_e(expr) - min_e(expr) (cached)."),
        "anom_e" => Some("anom_e(expr) — Member anomaly expr[e] - mean_e(expr) (reuses cached mean_e)."),
        "zscore_e" => Some("zscore_e(expr) — Standardized ensemble anomaly (expr[e] - mean_e(expr)) / std_e(expr)."),
        "mean_t" => Some("mean_t(expr) — Streaming time mean across all steps t (O(1) RAM, cached)."),
        "std_t" => Some("std_t(expr) — Streaming Welford time std across all steps t (O(1) RAM, cached)."),
        "var_t" => Some("var_t(expr) — Streaming Welford time variance across all steps t (cached)."),
        "min_t" => Some("min_t(expr) — Time minimum across all steps t (cached)."),
        "max_t" => Some("max_t(expr) — Time maximum across all steps t (cached)."),
        "sum_t" => Some("sum_t(expr) — Time accumulation/sum across all steps t (cached)."),
        "range_t" => Some("range_t(expr) — Temporal range max_t(expr) - min_t(expr) (cached)."),
        "anom_t" => Some("anom_t(expr) — Time anomaly expr[t] - mean_t(expr) (60fps+ via cached mean_t)."),
        "zscore_t" => Some("zscore_t(expr) — Standardized time anomaly (expr[t] - mean_t(expr)) / std_t(expr)."),
        "mean_z" => Some("mean_z(expr) — Vertical column mean across axis z (cached)."),
        "std_z" => Some("std_z(expr) — Vertical column std across axis z (cached)."),
        "var_z" => Some("var_z(expr) — Vertical column variance across axis z (cached)."),
        "min_z" => Some("min_z(expr) — Vertical column minimum across axis z (cached)."),
        "max_z" => Some("max_z(expr) — Vertical column maximum across axis z (e.g. max_z(hypot(U, V)))."),
        "sum_z" => Some("sum_z(expr) — Vertical column sum across axis z (cached)."),
        "range_z" => Some("range_z(expr) — Vertical column range max_z(expr) - min_z(expr) (cached)."),
        "anom_z" => Some("anom_z(expr) — Vertical anomaly expr[z] - mean_z(expr) (cached)."),
        "zscore_z" => Some("zscore_z(expr) — Standardized vertical anomaly (expr[z] - mean_z(expr)) / std_z(expr)."),
        _ => None,
    }
}

fn option_doc(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "cmap" | "colormap" => Some("Colormap LUT: viridis | turbo | rdbu | plasma | gray (default: viridis)."),
        "scale" | "clim" => Some("Value range: 'auto' or '<vmin>..<vmax>' (e.g. :set scale=280..300)."),
        "aspect" => Some("Canvas aspect ratio policy: fit (preserve grid ratio) | fill (stretch)."),
        "coast" | "coastline" => Some(
            "Background Natural Earth coastline overlay (only when valid geographic lon/lat coordinates are resolved): auto (default) | low (1:110m) | med (1:50m) | high (1:10m) | off (:set coast!, :set nocoast).",
        ),
        "grid" | "graticule" => Some(
            "Latitude/longitude graticule gridlines and map-border degree ticks (only when valid geographic lon/lat coordinates are resolved): on (default) | off (:set grid!, :set nogrid).",
        ),
        "lock" => Some("Lock color scale across slices (:set lock, :set nolock, :set lock!, :set lock?)."),
        "diff" => Some("Step-difference mode field[t] - field[t-1] (:set diff, :set nodiff, :set diff!)."),
        "fps" => Some("Playback speed in frames/sec for Space animation (e.g. :set fps=12)."),
        "psize" => Some("Disc size in logical px for unstructured point clouds (1.0..32.0, keys +/-)."),
        "interp" | "method" => Some(
            "Spatial interpolation for oblique/unstructured :xsec: bilinear (default) | bicubic | nearest.",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{InMemoryBackend, StorageBackend};

    #[test]
    fn help_overview_and_long_entries_wrap_within_target_width() {
        let backend = InMemoryBackend::demo();
        let meta = backend.metadata();

        let overview = build_help_panel(&InspectTarget::Overview, meta);
        assert!(overview.lines.len() >= 20);
        for line in &overview.lines {
            assert!(
                line.chars().count() <= HELP_WRAP_COLS,
                "overview line exceeded {HELP_WRAP_COLS} chars ({}): {line}",
                line.chars().count()
            );
        }

        for sym in [
            "!", "xsec", "coast", "grid", "set", "d", "w", "wdir", "hypot", "sel", "isel",
            "t2m",
        ] {
            let panel = build_help_panel(&InspectTarget::Auto(sym.to_string()), meta);
            assert!(
                !panel.lines.is_empty(),
                "help panel for '{sym}' should not be empty"
            );
            for line in &panel.lines {
                assert!(
                    line.chars().count() <= HELP_WRAP_COLS,
                    "help line for '{sym}' exceeded {HELP_WRAP_COLS} chars ({}): {line}",
                    line.chars().count()
                );
            }
        }

        // :h xsec separates Ex: examples onto a dedicated indented block.
        let xsec_help = build_help_panel(&InspectTarget::Auto("xsec".to_string()), meta);
        assert!(xsec_help.lines.iter().any(|l| l.starts_with("  Ex: ")));
        assert!(xsec_help.lines.len() >= 3);

        // :h hypot does not duplicate its signature prefix.
        let hypot_help = build_help_panel(&InspectTarget::Auto("hypot".to_string()), meta);
        let joined = hypot_help.lines.join(" ");
        assert!(joined.contains("hypot(u, v)"));
        assert!(!joined.contains("hypot(...) — hypot(u, v)"));
    }

    #[test]
    fn narrow_width_wrapping_respects_bounds_and_long_tokens() {
        let backend = InMemoryBackend::demo();
        let meta = backend.metadata();
        let narrow = 52_usize;

        for target in [
            InspectTarget::Overview,
            InspectTarget::Special("diag".to_string()),
            InspectTarget::Auto("coast".to_string()),
            InspectTarget::Auto("!".to_string()),
            InspectTarget::Auto("xsec".to_string()),
        ] {
            let panel = build_help_panel_with_width(&target, meta, narrow);
            for line in &panel.lines {
                assert!(
                    line.chars().count() <= narrow,
                    "narrow help line exceeded {narrow} chars ({}): {line}",
                    line.chars().count()
                );
            }
        }

        // Unbreakable long token and Unicode characters wrap safely without panicking.
        let wrapped = wrap_text_lines(
            "prefix 한반도_매우긴식별자_abcdefghijklmnopqrstuvwxyz_0123456789_end tail",
            40,
            "  ",
        );
        assert!(wrapped.len() >= 2);
        for line in &wrapped {
            assert!(
                line.chars().count() <= 40,
                "wrapped token line exceeded 40 chars ({}): {line}",
                line.chars().count()
            );
        }
    }
}
