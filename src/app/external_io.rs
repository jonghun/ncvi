use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::{Command as ProcessCommand, Stdio};

use crate::descriptor::{LogicalAxis, ResolvedDescriptor};
use crate::storage::{
    CachedStorage, DiagnoseOptions, PointRef, Slice2D, SpatialDomain, diagnose_dataset,
    strip_windows_verbatim_prefix,
};
use crate::vim_state::{
    ActiveField, FocusedPane, InfoPanel, PointSelection, SecondaryPane, StatusLevel,
    TimeSeriesData, ViewerState, WriteSource, WriteTarget, XSecData,
};

use super::{compute_active_slice, compute_time_series, compute_xsec};

const MAX_SHELL_PANEL_LINES: usize = 4000;

pub const WINDOWS_SHELL_UNSUPPORTED_MSG: &str = "External shell commands (:!, :w !) are not supported on Windows — use ':w <file.csv|file.nc>' or ':export-toml <file.toml>'";

#[derive(Debug, Clone)]
pub struct WriteOutcome {
    pub status: String,
    pub panel: Option<InfoPanel>,
    pub wrote_stdout: bool,
}

pub fn write_stdout_bytes(bytes: &[u8]) -> Result<bool, String> {
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    match handle.write_all(bytes).and_then(|()| handle.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(format!("failed writing to stdout: {e}")),
    }
}

#[derive(Debug, Clone)]
pub struct ShellOutcome {
    pub exit_code: i32,
    pub status: String,
    pub panel: InfoPanel,
}

pub fn shell_quote(raw: &str) -> String {
    if raw.is_empty() {
        return "''".to_string();
    }
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn active_geo_bbox(
    storage: &CachedStorage,
    state: &ViewerState,
) -> Option<(f64, f64, f64, f64)> {
    let grid = &storage.metadata().grid;
    if let Some(ref sel) = state.selection {
        let mut lo_min = f64::INFINITY;
        let mut lo_max = f64::NEG_INFINITY;
        let mut la_min = f64::INFINITY;
        let mut la_max = f64::NEG_INFINITY;
        let mut push_pt = |pt: PointRef| {
            if let Some((lo, la)) = grid.lon_lat_of(pt)
                && lo.is_finite()
                && la.is_finite()
            {
                lo_min = lo_min.min(lo);
                lo_max = lo_max.max(lo);
                la_min = la_min.min(la);
                la_max = la_max.max(la);
            }
        };
        match sel {
            PointSelection::GridBox { region, .. } => {
                for j in region.j_min..=region.j_max {
                    for i in region.i_min..=region.i_max {
                        push_pt(PointRef::Grid { i, j });
                    }
                }
            }
            PointSelection::Points { indices, .. } => {
                for &idx in indices {
                    if state.is_unstructured {
                        push_pt(PointRef::Point(idx));
                    } else if state.grid_width > 0 {
                        push_pt(PointRef::Grid {
                            i: idx % state.grid_width,
                            j: idx / state.grid_width,
                        });
                    }
                }
            }
        }
        if lo_min.is_finite() && la_min.is_finite() {
            return Some((lo_min, lo_max, la_min, la_max));
        }
    }

    if state.is_unstructured {
        if let Some(gb) = state.geo_viewport.or(state.full_geo_bounds) {
            return Some((gb.lon_min, gb.lon_max, gb.lat_min, gb.lat_max));
        }
    } else {
        let vp = state.viewport;
        let mut lo_min = f64::INFINITY;
        let mut lo_max = f64::NEG_INFINITY;
        let mut la_min = f64::INFINITY;
        let mut la_max = f64::NEG_INFINITY;
        for i in vp.i_min..=vp.i_max {
            for j in [vp.j_min, vp.j_max] {
                if let Some((lo, la)) = grid.lon_lat_at(i, j)
                    && lo.is_finite()
                    && la.is_finite()
                {
                    lo_min = lo_min.min(lo);
                    lo_max = lo_max.max(lo);
                    la_min = la_min.min(la);
                    la_max = la_max.max(la);
                }
            }
        }
        for j in vp.j_min..=vp.j_max {
            for i in [vp.i_min, vp.i_max] {
                if let Some((lo, la)) = grid.lon_lat_at(i, j)
                    && lo.is_finite()
                    && la.is_finite()
                {
                    lo_min = lo_min.min(lo);
                    lo_max = lo_max.max(lo);
                    la_min = la_min.min(la);
                    la_max = la_max.max(la);
                }
            }
        }
        if lo_min.is_finite() && la_min.is_finite() {
            return Some((lo_min, lo_max, la_min, la_max));
        }
    }

    grid.coordinate_bounds()
        .map(|((lo0, lo1), (la0, la1))| (lo0, lo1, la0, la1))
}

fn active_timestamp_token(storage: &CachedStorage, state: &ViewerState) -> String {
    if let Some(ts) = storage
        .metadata()
        .t_axis
        .as_ref()
        .and_then(|a| a.format_time_at(state.t_index))
    {
        ts.replace(' ', "T")
    } else {
        format!("#{}", state.t_index)
    }
}

fn active_field_token(state: &ViewerState) -> String {
    match &state.active_field {
        ActiveField::Variable(v) => v.clone(),
        ActiveField::Expression { source, .. } => source.clone(),
    }
}

pub fn expand_shell_placeholders(
    template: &str,
    storage: &CachedStorage,
    state: &ViewerState,
) -> Result<String, String> {
    expand_placeholders_inner(template, storage, state, true)
}

/// Decompose Hangul syllables (`U+AC00..=U+D7A3`) to NFD Jamo for NFC/NFD equivalence checks.
pub fn decompose_hangul_nfd(input: &str) -> String {
    const S_BASE: u32 = 0xAC00;
    const L_BASE: u32 = 0x1100;
    const V_BASE: u32 = 0x1161;
    const T_BASE: u32 = 0x11A7;
    const N_COUNT: u32 = 21 * 28;
    const S_COUNT: u32 = 19 * N_COUNT;

    let mut out = String::with_capacity(input.len() * 2);
    for ch in input.chars() {
        let cp = ch as u32;
        if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
            let s_index = cp - S_BASE;
            let l = L_BASE + s_index / N_COUNT;
            let v = V_BASE + (s_index % N_COUNT) / 28;
            let t = s_index % 28;
            if let Some(lc) = char::from_u32(l) {
                out.push(lc);
            }
            if let Some(vc) = char::from_u32(v) {
                out.push(vc);
            }
            if t > 0
                && let Some(tc) = char::from_u32(T_BASE + t)
            {
                out.push(tc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Compose NFD Hangul Jamo sequences back into NFC syllables (`U+AC00..=U+D7A3`).
pub fn compose_hangul_nfc(input: &str) -> String {
    const S_BASE: u32 = 0xAC00;
    const L_BASE: u32 = 0x1100;
    const V_BASE: u32 = 0x1161;
    const T_BASE: u32 = 0x11A7;

    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0_usize;

    while i < chars.len() {
        let l_cp = chars[i] as u32;
        if (L_BASE..L_BASE + 19).contains(&l_cp)
            && i + 1 < chars.len()
            && (V_BASE..V_BASE + 21).contains(&(chars[i + 1] as u32))
        {
            let l_idx = l_cp - L_BASE;
            let v_idx = (chars[i + 1] as u32) - V_BASE;
            let mut t_idx = 0_u32;
            let mut advance = 2_usize;
            if i + 2 < chars.len() {
                let t_cp = chars[i + 2] as u32;
                if (T_BASE + 1..=T_BASE + 27).contains(&t_cp) {
                    t_idx = t_cp - T_BASE;
                    advance = 3;
                }
            }
            let syllable = S_BASE + (l_idx * 21 + v_idx) * 28 + t_idx;
            if let Some(sc) = char::from_u32(syllable) {
                out.push(sc);
                i += advance;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Resolve paths whose Korean characters differ only in NFC vs NFD normalization on disk.
pub fn resolve_unicode_path_fallback(path: &Path) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    let raw = path.to_string_lossy();
    let nfc = PathBuf::from(compose_hangul_nfc(&raw));
    if nfc.exists() {
        return nfc;
    }
    let nfd = PathBuf::from(decompose_hangul_nfd(&raw));
    if nfd.exists() {
        return nfd;
    }
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) {
        let resolved_parent = if parent.as_os_str().is_empty() {
            PathBuf::from(".")
        } else if parent.exists() {
            parent.to_path_buf()
        } else {
            resolve_unicode_path_fallback(parent)
        };
        if resolved_parent.is_dir()
            && let Ok(entries) = fs::read_dir(&resolved_parent)
        {
            let target_nfd = decompose_hangul_nfd(&file_name.to_string_lossy());
            for entry in entries.flatten() {
                let name = entry.file_name();
                if decompose_hangul_nfd(&name.to_string_lossy()) == target_nfd {
                    return entry.path();
                }
            }
        }
        if resolved_parent != parent {
            return resolved_parent.join(file_name);
        }
    }
    path.to_path_buf()
}

fn resolve_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

pub fn expand_path_arg(
    raw: &str,
    storage: &CachedStorage,
    state: &ViewerState,
) -> Result<String, String> {
    let expanded = expand_placeholders_inner(raw.trim(), storage, state, false)?;
    if let Some(rest) = expanded
        .strip_prefix("~/")
        .or_else(|| expanded.strip_prefix(r"~\"))
        && let Some(home) = resolve_home_dir()
    {
        let joined = home.join(rest);
        let resolved = resolve_unicode_path_fallback(&joined);
        return Ok(resolved.to_string_lossy().into_owned());
    }
    if expanded == "~"
        && let Some(home) = resolve_home_dir()
    {
        return Ok(home.to_string_lossy().into_owned());
    }
    let resolved = resolve_unicode_path_fallback(Path::new(&expanded));
    Ok(resolved.to_string_lossy().into_owned())
}

fn is_bare_percent_boundary(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(c) => {
            c.is_whitespace() || matches!(c, '|' | ';' | ')' | '>' | '<' | '&' | ',')
        }
    }
}

fn is_token_boundary(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric(),
    }
}

fn expand_placeholders_inner(
    template: &str,
    storage: &CachedStorage,
    state: &ViewerState,
    quote_for_shell: bool,
) -> Result<String, String> {
    let fmt_val = |s: &str| -> String {
        if quote_for_shell {
            shell_quote(s)
        } else {
            s.to_string()
        }
    };

    let current_file = || -> Result<PathBuf, String> {
        storage
            .source_path_at(state.t_index, state.e_index)
            .ok_or_else(|| {
                "placeholder '%' requires an on-disk dataset (not available in --demo mode)"
                    .to_string()
            })
    };

    let chars: Vec<char> = template.chars().collect();
    let mut out = String::with_capacity(template.len() + 32);
    let mut i = 0;

    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        let next2 = chars.get(i + 2).copied();
        let next3 = chars.get(i + 3).copied();

        match next {
            Some('%') => {
                out.push('%');
                i += 2;
            }
            Some('*') if is_token_boundary(next2) => {
                let paths = storage.all_source_paths();
                if paths.is_empty() {
                    return Err(
                        "placeholder '%*' requires on-disk dataset files (not available in --demo mode)"
                            .to_string(),
                    );
                }
                let joined: Vec<String> = paths
                    .iter()
                    .map(|p| fmt_val(&p.to_string_lossy()))
                    .collect();
                out.push_str(&joined.join(" "));
                i += 2;
            }
            Some('t') if next2 == Some('0') && is_token_boundary(next3) => {
                out.push_str(&active_timestamp_token(storage, state));
                i += 3;
            }
            Some('h') if is_token_boundary(next2) => {
                let p = current_file()?;
                let dir = p.parent().unwrap_or_else(|| Path::new("."));
                out.push_str(&fmt_val(&dir.to_string_lossy()));
                i += 2;
            }
            Some('t') if is_token_boundary(next2) => {
                let p = current_file()?;
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                out.push_str(&fmt_val(name));
                i += 2;
            }
            Some('r') if is_token_boundary(next2) => {
                let p = current_file()?;
                let root = p.with_extension("");
                out.push_str(&fmt_val(&root.to_string_lossy()));
                i += 2;
            }
            Some('v') if is_token_boundary(next2) => {
                let f = active_field_token(state);
                out.push_str(&fmt_val(&f));
                i += 2;
            }
            Some('B') if is_token_boundary(next2) => {
                let (lo0, lo1, la0, la1) = active_geo_bbox(storage, state).ok_or_else(|| {
                    "placeholder '%B' requires geographic (lon, lat) coordinates".to_string()
                })?;
                let _ = write!(out, "{lo0:.4},{lo1:.4},{la0:.4},{la1:.4}");
                i += 2;
            }
            _ if is_bare_percent_boundary(next) => {
                let p = current_file()?;
                out.push_str(&fmt_val(&p.to_string_lossy()));
                i += 1;
            }
            _ => {
                out.push('%');
                i += 1;
            }
        }
    }

    Ok(out)
}

pub fn run_shell_command(
    raw_cmd: &str,
    storage: &CachedStorage,
    state: &ViewerState,
) -> Result<ShellOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = (raw_cmd, storage, state);
        Err(WINDOWS_SHELL_UNSUPPORTED_MSG.to_string())
    }

    #[cfg(not(target_os = "windows"))]
    {
        let expanded = expand_shell_placeholders(raw_cmd, storage, state)?;
        let output = ProcessCommand::new("/bin/sh")
            .arg("-c")
            .arg(&expanded)
            .output()
            .map_err(|e| format!("failed to run shell command: {e}"))?;

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        let panel = build_shell_output_panel(
            &format!("SHELL (:! {}) [exit {}]", truncate_label(&expanded, 56), exit_code),
            &expanded,
            &stdout,
            &stderr,
        );
        let total_lines = stdout.lines().count() + stderr.lines().count();
        let status = if exit_code == 0 {
            format!(":! exited 0 ({total_lines} output lines; Esc closes panel)")
        } else {
            format!(":! exited {exit_code} ({total_lines} output lines; Esc closes panel)")
        };

        Ok(ShellOutcome {
            exit_code,
            status,
            panel,
        })
    }
}

pub fn execute_write(
    source: WriteSource,
    target: &WriteTarget,
    storage: &CachedStorage,
    state: &ViewerState,
    current_slice: Option<&Slice2D>,
) -> Result<WriteOutcome, String> {
    let kind = resolve_export_kind(source, state)?;

    match target {
        WriteTarget::BrowseDialog { .. } => Err(
            ":w[!] [slice|sel|ts|xsec] <path.csv|path.nc>  or  :w [src] !<shell cmd>".to_string(),
        ),
        WriteTarget::ShellPipe { command } => {
            #[cfg(target_os = "windows")]
            {
                let _ = command;
                Err(WINDOWS_SHELL_UNSUPPORTED_MSG.to_string())
            }

            #[cfg(not(target_os = "windows"))]
            {
                let csv = build_csv_payload(kind, storage, state, current_slice)?;
                let expanded = expand_shell_placeholders(command, storage, state)?;
                let mut child = ProcessCommand::new("/bin/sh")
                    .arg("-c")
                    .arg(&expanded)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("failed to spawn pipe command: {e}"))?;

                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(csv.as_bytes());
                }
                let output = child
                    .wait_with_output()
                    .map_err(|e| format!("pipe command failed: {e}"))?;
                let exit_code = output.status.code().unwrap_or(-1);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let panel = build_shell_output_panel(
                    &format!(
                        "PIPE (:w !{}) [exit {}]",
                        truncate_label(&expanded, 54),
                        exit_code
                    ),
                    &format!("stdin: {} bytes CSV -> {}", csv.len(), expanded),
                    &stdout,
                    &stderr,
                );
                let status = if exit_code == 0 {
                    format!(
                        "Piped {} bytes CSV -> !{} (exit 0)",
                        csv.len(),
                        truncate_label(&expanded, 36)
                    )
                } else {
                    format!(
                        "Pipe !{} exited {exit_code} ({} bytes CSV sent)",
                        truncate_label(&expanded, 36),
                        csv.len()
                    )
                };
                Ok(WriteOutcome {
                    status,
                    panel: Some(panel),
                    wrote_stdout: false,
                })
            }
        }
        WriteTarget::File { path, force } => {
            if path.trim() == "-" {
                let csv = build_csv_payload(kind, storage, state, current_slice)?;
                let row_count = csv.lines().count().saturating_sub(1);
                write_stdout_bytes(csv.as_bytes())?;
                return Ok(WriteOutcome {
                    status: format!(
                        "Wrote {row_count} rows ({}) -> stdout",
                        format_byte_size(csv.len())
                    ),
                    panel: None,
                    wrote_stdout: true,
                });
            }
            let expanded = expand_path_arg(path, storage, state)?;
            let dest = PathBuf::from(&expanded);
            if is_currently_open_source_path(&dest, storage) {
                return Err(format!(
                    "cannot overwrite currently open dataset '{}' — save to a different filename",
                    dest.display()
                ));
            }
            if dest.exists() && !force {
                return Err(format!(
                    "file '{}' already exists (add ! to overwrite: :w! {})",
                    dest.display(),
                    path
                ));
            }
            if let Some(parent) = dest.parent()
                && !parent.as_os_str().is_empty()
                && !parent.exists()
            {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("failed to create directory '{}': {e}", parent.display())
                })?;
            }

            let ext = dest
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());

            match ext.as_deref() {
                Some("nc" | "nc4") => {
                    let desc = write_netcdf_file(&dest, kind, storage, state, current_slice)?;
                    Ok(WriteOutcome {
                        status: format!("Wrote {desc} -> {}", dest.display()),
                        panel: None,
                        wrote_stdout: false,
                    })
                }
                _ => {
                    let csv = build_csv_payload(kind, storage, state, current_slice)?;
                    let row_count = csv.lines().count().saturating_sub(1);
                    fs::write(&dest, csv.as_bytes())
                        .map_err(|e| format!("failed to write '{}': {e}", dest.display()))?;
                    Ok(WriteOutcome {
                        status: format!(
                            "Wrote {row_count} rows ({}) -> {}",
                            format_byte_size(csv.len()),
                            dest.display()
                        ),
                        panel: None,
                        wrote_stdout: false,
                    })
                }
            }
        }
    }
}

fn is_currently_open_source_path(dest: &Path, storage: &CachedStorage) -> bool {
    let dest_key = canonical_path_key(dest);
    storage
        .all_source_paths()
        .iter()
        .any(|src| canonical_path_key(src) == dest_key)
}

fn canonical_path_key(path: &Path) -> PathBuf {
    let p = strip_windows_verbatim_prefix(
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
    );
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(p.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(target_os = "windows"))]
    {
        p
    }
}

pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        super::windows_launcher::clipboard_set_text_w(text)
    }

    #[cfg(target_os = "macos")]
    {
        spawn_clipboard_writer("pbcopy", &[], text)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        spawn_clipboard_writer("wl-copy", &[], text)
            || spawn_clipboard_writer("xclip", &["-selection", "clipboard"], text)
            || spawn_clipboard_writer("xsel", &["--clipboard", "--input"], text)
    }
}

pub fn read_from_clipboard() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        super::windows_launcher::clipboard_get_text_w()
    }

    #[cfg(target_os = "macos")]
    {
        spawn_clipboard_reader("pbpaste", &[])
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        spawn_clipboard_reader("wl-paste", &["-n"])
            .or_else(|| spawn_clipboard_reader("xclip", &["-selection", "clipboard", "-o"]))
            .or_else(|| spawn_clipboard_reader("xsel", &["--clipboard", "--output"]))
    }
}

#[cfg(unix)]
fn spawn_clipboard_writer(cmd: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = ProcessCommand::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok_and(|st| st.success())
}

#[cfg(unix)]
fn spawn_clipboard_reader(cmd: &str, args: &[&str]) -> Option<String> {
    let output = ProcessCommand::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportKind {
    Slice,
    Selection,
    TimeSeries,
    XSec,
}

fn resolve_export_kind(source: WriteSource, state: &ViewerState) -> Result<ExportKind, String> {
    match source {
        WriteSource::Slice => Ok(ExportKind::Slice),
        WriteSource::Selection => {
            if state.selection.is_some() {
                Ok(ExportKind::Selection)
            } else {
                Err("no active PointSelection to export (use :sel, :isel, or 'v')".to_string())
            }
        }
        WriteSource::TimeSeries => Ok(ExportKind::TimeSeries),
        WriteSource::XSec => {
            if state.xsec.is_some()
                || matches!(
                    state.layout.secondary(),
                    Some(SecondaryPane::VerticalXSec { .. })
                )
            {
                Ok(ExportKind::XSec)
            } else {
                Err("no active :xsec cross-section to export".to_string())
            }
        }
        WriteSource::Auto => {
            if state.focused_pane == FocusedPane::Secondary {
                match state.layout.secondary() {
                    Some(SecondaryPane::TimeSeries) => return Ok(ExportKind::TimeSeries),
                    Some(SecondaryPane::VerticalXSec { .. }) => return Ok(ExportKind::XSec),
                    Some(SecondaryPane::Text) | None => {}
                }
            }
            if state.selection.is_some() {
                Ok(ExportKind::Selection)
            } else {
                Ok(ExportKind::Slice)
            }
        }
    }
}

fn resolve_slice<'a>(
    storage: &CachedStorage,
    state: &ViewerState,
    current_slice: Option<&'a Slice2D>,
) -> Result<std::borrow::Cow<'a, Slice2D>, String> {
    if let Some(s) = current_slice {
        Ok(std::borrow::Cow::Borrowed(s))
    } else {
        let computed = compute_active_slice(storage, state)?;
        Ok(std::borrow::Cow::Owned((*computed).clone()))
    }
}

fn resolve_ts<'a>(
    storage: &CachedStorage,
    state: &'a ViewerState,
) -> Result<std::borrow::Cow<'a, TimeSeriesData>, String> {
    if let Some(ref ts) = state.time_series {
        Ok(std::borrow::Cow::Borrowed(ts))
    } else {
        Ok(std::borrow::Cow::Owned(compute_time_series(storage, state)?))
    }
}

fn resolve_xsec<'a>(
    storage: &CachedStorage,
    state: &'a ViewerState,
) -> Result<std::borrow::Cow<'a, XSecData>, String> {
    if let Some(ref xsec) = state.xsec {
        Ok(std::borrow::Cow::Borrowed(xsec))
    } else if let Some(SecondaryPane::VerticalXSec { spec }) = state.layout.secondary() {
        Ok(std::borrow::Cow::Owned(compute_xsec(storage, state, spec)?))
    } else {
        Err("no active :xsec cross-section to export".to_string())
    }
}

fn build_csv_payload(
    kind: ExportKind,
    storage: &CachedStorage,
    state: &ViewerState,
    current_slice: Option<&Slice2D>,
) -> Result<String, String> {
    let mut out = String::new();
    match kind {
        ExportKind::TimeSeries => {
            let ts = resolve_ts(storage, state)?;
            let (lo, hi) = if let Some((a, b)) = state.ts_selection {
                (a.min(b), a.max(b).min(ts.mean.len().saturating_sub(1)))
            } else if let Some((a, b)) = state.ts_viewport {
                (a.min(b), a.max(b).min(ts.mean.len().saturating_sub(1)))
            } else {
                (0, ts.mean.len().saturating_sub(1))
            };
            let has_band = ts.band_min.is_some() && ts.band_max.is_some();
            if has_band {
                out.push_str("index,coord,label,mean,min,max\n");
            } else {
                out.push_str("index,coord,label,value\n");
            }
            for idx in lo..=hi {
                let coord = ts.t_coords.get(idx).copied().unwrap_or(idx as f64);
                let label = ts
                    .t_labels
                    .get(idx)
                    .map(|s| csv_escape(s))
                    .unwrap_or_default();
                let mean = ts.mean.get(idx).copied().unwrap_or(f32::NAN);
                if has_band {
                    let bmin = ts
                        .band_min
                        .as_ref()
                        .and_then(|v| v.get(idx))
                        .copied()
                        .unwrap_or(f32::NAN);
                    let bmax = ts
                        .band_max
                        .as_ref()
                        .and_then(|v| v.get(idx))
                        .copied()
                        .unwrap_or(f32::NAN);
                    let _ = writeln!(out, "{idx},{coord},{label},{mean},{bmin},{bmax}");
                } else {
                    let _ = writeln!(out, "{idx},{coord},{label},{mean}");
                }
            }
        }
        ExportKind::XSec => {
            let xsec = resolve_xsec(storage, state)?;
            let w = xsec.slice.width;
            let h = xsec.slice.height;
            out.push_str("v_idx,v_coord,v_label,h_idx,h_coord,value\n");
            for r in 0..h {
                let vc = xsec.z_coords.get(r).copied().unwrap_or(r as f64);
                let vl = xsec
                    .y_labels
                    .as_ref()
                    .and_then(|v| v.get(r))
                    .map(|s| csv_escape(s))
                    .unwrap_or_default();
                for c in 0..w {
                    let hc = xsec.x_coords.get(c).copied().unwrap_or(c as f64);
                    let val = xsec.slice.get(c, r).unwrap_or(f32::NAN);
                    let _ = writeln!(out, "{r},{vc},{vl},{c},{hc},{val}");
                }
            }
        }
        ExportKind::Selection | ExportKind::Slice => {
            let slice = resolve_slice(storage, state, current_slice)?;
            let grid = &storage.metadata().grid;
            if state.is_unstructured {
                out.push_str("index,id,lon,lat,value\n");
                let indices: Vec<usize> = if kind == ExportKind::Selection
                    && let Some(ref sel) = state.selection
                {
                    match sel {
                        PointSelection::Points { indices, .. } => indices.clone(),
                        PointSelection::GridBox { region, .. } => {
                            (region.i_min..=region.i_max).collect()
                        }
                    }
                } else if let Some(gb) = state.geo_viewport {
                    grid.select_points_in_lonlat(
                        Some((gb.lon_min, gb.lon_max)),
                        Some((gb.lat_min, gb.lat_max)),
                    )
                } else {
                    (0..slice.width).collect()
                };
                for idx in indices {
                    let id = grid
                        .point_id_of(PointRef::Point(idx))
                        .map(csv_escape)
                        .unwrap_or_default();
                    let (lo, la) = grid
                        .lon_lat_of(PointRef::Point(idx))
                        .unwrap_or((f64::NAN, f64::NAN));
                    let v = slice.get(idx, 0).unwrap_or(f32::NAN);
                    let _ = writeln!(out, "{idx},{id},{lo:.6},{la:.6},{v}");
                }
            } else {
                out.push_str("i,j,lon,lat,value\n");
                if kind == ExportKind::Selection
                    && let Some(ref sel) = state.selection
                {
                    match sel {
                        PointSelection::GridBox { region, .. } => {
                            for j in region.j_min..=region.j_max {
                                for i in region.i_min..=region.i_max {
                                    let (lo, la) =
                                        grid.lon_lat_at(i, j).unwrap_or((f64::NAN, f64::NAN));
                                    let v = slice.get(i, j).unwrap_or(f32::NAN);
                                    let _ = writeln!(out, "{i},{j},{lo:.6},{la:.6},{v}");
                                }
                            }
                        }
                        PointSelection::Points { indices, .. } => {
                            let w = slice.width.max(1);
                            for &idx in indices {
                                let i = idx % w;
                                let j = idx / w;
                                let (lo, la) =
                                    grid.lon_lat_at(i, j).unwrap_or((f64::NAN, f64::NAN));
                                let v = slice.get(i, j).unwrap_or(f32::NAN);
                                let _ = writeln!(out, "{i},{j},{lo:.6},{la:.6},{v}");
                            }
                        }
                    }
                } else {
                    let vp = state.viewport;
                    for j in vp.j_min..=vp.j_max {
                        for i in vp.i_min..=vp.i_max {
                            let (lo, la) = grid.lon_lat_at(i, j).unwrap_or((f64::NAN, f64::NAN));
                            let v = slice.get(i, j).unwrap_or(f32::NAN);
                            let _ = writeln!(out, "{i},{j},{lo:.6},{la:.6},{v}");
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(feature = "netcdf-backend")]
fn write_netcdf_file(
    dest: &Path,
    kind: ExportKind,
    storage: &CachedStorage,
    state: &ViewerState,
    current_slice: Option<&Slice2D>,
) -> Result<String, String> {
    let meta = storage.metadata();
    let raw_field = active_field_token(state);
    let var_name = sanitize_nc_ident(&raw_field);
    let units = match &state.active_field {
        ActiveField::Variable(v) => meta.variable(v).and_then(|vm| vm.units.clone()),
        ActiveField::Expression { .. } => None,
    };
    let long_name = match &state.active_field {
        ActiveField::Variable(v) => meta.variable(v).and_then(|vm| vm.long_name.clone()),
        ActiveField::Expression { source, .. } => Some(format!("Derived: {source}")),
    };

    let _ffi = crate::storage::NETCDF_FFI_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut nc = netcdf::create(dest)
        .map_err(|e| format!("failed to create NetCDF file '{}': {e}", dest.display()))?;
    let _ = nc.add_attribute("Conventions", "CF-1.7");
    let _ = nc.add_attribute("history", "Exported by ncvi");
    let _ = nc.add_attribute("ncvi_source", meta.path.to_string_lossy().as_ref());
    let _ = nc.add_attribute("ncvi_field", raw_field.as_str());
    let _ = nc.add_attribute("ncvi_time", active_timestamp_token(storage, state).as_str());
    if let Some(ref z_ax) = meta.z_axis
        && let Some(zv) = z_ax.value_at(state.z_index)
    {
        let _ = nc.add_attribute("ncvi_level", zv);
    }

    match kind {
        ExportKind::TimeSeries => {
            let ts = resolve_ts(storage, state)?;
            let (lo, hi) = if let Some((a, b)) = state.ts_selection {
                (a.min(b), a.max(b).min(ts.mean.len().saturating_sub(1)))
            } else if let Some((a, b)) = state.ts_viewport {
                (a.min(b), a.max(b).min(ts.mean.len().saturating_sub(1)))
            } else {
                (0, ts.mean.len().saturating_sub(1))
            };
            let n = hi.saturating_sub(lo) + 1;
            let dim_name = if ts.axis == LogicalAxis::E {
                "member"
            } else {
                "time"
            };
            nc.add_dimension(dim_name, n).map_err(|e| e.to_string())?;
            let coords: Vec<f64> = (lo..=hi)
                .map(|i| ts.t_coords.get(i).copied().unwrap_or(i as f64))
                .collect();
            let mut cv = nc
                .add_variable::<f64>(dim_name, &[dim_name])
                .map_err(|e| e.to_string())?;
            if ts.axis == LogicalAxis::T
                && let Some(ref u) = meta.t_axis.as_ref().and_then(|a| a.units.clone())
            {
                let _ = cv.put_attribute("units", u.as_str());
            }
            cv.put_values(&coords, ..).map_err(|e| e.to_string())?;

            let vals: Vec<f32> = ts.mean[lo..=hi].to_vec();
            let mut dv = nc
                .add_variable::<f32>(&var_name, &[dim_name])
                .map_err(|e| e.to_string())?;
            let _ = dv.put_attribute("_FillValue", f32::NAN);
            if let Some(ref u) = units {
                let _ = dv.put_attribute("units", u.as_str());
            }
            if let Some(ref ln) = long_name {
                let _ = dv.put_attribute("long_name", ln.as_str());
            }
            dv.put_values(&vals, ..).map_err(|e| e.to_string())?;

            if let (Some(bmin), Some(bmax)) = (ts.band_min.as_ref(), ts.band_max.as_ref()) {
                let mut vmin = nc
                    .add_variable::<f32>(&format!("{var_name}_min"), &[dim_name])
                    .map_err(|e| e.to_string())?;
                let _ = vmin.put_attribute("_FillValue", f32::NAN);
                vmin.put_values(&bmin[lo..=hi], ..)
                    .map_err(|e| e.to_string())?;
                let mut vmax = nc
                    .add_variable::<f32>(&format!("{var_name}_max"), &[dim_name])
                    .map_err(|e| e.to_string())?;
                let _ = vmax.put_attribute("_FillValue", f32::NAN);
                vmax.put_values(&bmax[lo..=hi], ..)
                    .map_err(|e| e.to_string())?;
            }
            Ok(format!("1D {dim_name}[{n}] NetCDF-4"))
        }
        ExportKind::XSec => {
            let xsec = resolve_xsec(storage, state)?;
            let nx = xsec.slice.width;
            let ny = xsec.slice.height;
            let v_dim = match xsec.vertical_axis {
                LogicalAxis::T => "time",
                LogicalAxis::E => "member",
                _ => "lev",
            };
            let h_dim = "transect";
            nc.add_dimension(v_dim, ny).map_err(|e| e.to_string())?;
            nc.add_dimension(h_dim, nx).map_err(|e| e.to_string())?;

            let mut vv = nc
                .add_variable::<f64>(v_dim, &[v_dim])
                .map_err(|e| e.to_string())?;
            if let Some(ref zu) = xsec.z_units {
                let _ = vv.put_attribute("units", zu.as_str());
            }
            vv.put_values(&xsec.z_coords, ..)
                .map_err(|e| e.to_string())?;

            let mut hv = nc
                .add_variable::<f64>(h_dim, &[h_dim])
                .map_err(|e| e.to_string())?;
            let _ = hv.put_attribute("long_name", xsec.x_axis_label.as_str());
            hv.put_values(&xsec.x_coords, ..)
                .map_err(|e| e.to_string())?;

            let mut dv = nc
                .add_variable::<f32>(&var_name, &[v_dim, h_dim])
                .map_err(|e| e.to_string())?;
            let _ = dv.put_attribute("_FillValue", f32::NAN);
            if let Some(ref u) = units {
                let _ = dv.put_attribute("units", u.as_str());
            }
            if let Some(ref ln) = long_name {
                let _ = dv.put_attribute("long_name", ln.as_str());
            }
            dv.put_values(&xsec.slice.data, ..)
                .map_err(|e| e.to_string())?;
            Ok(format!("2D xsec {nx}x{ny} NetCDF-4"))
        }
        ExportKind::Selection | ExportKind::Slice => {
            let slice = resolve_slice(storage, state, current_slice)?;
            let grid = &meta.grid;

            if state.is_unstructured {
                let indices: Vec<usize> = if kind == ExportKind::Selection
                    && let Some(ref sel) = state.selection
                {
                    match sel {
                        PointSelection::Points { indices, .. } => indices.clone(),
                        PointSelection::GridBox { region, .. } => {
                            (region.i_min..=region.i_max).collect()
                        }
                    }
                } else if let Some(gb) = state.geo_viewport {
                    grid.select_points_in_lonlat(
                        Some((gb.lon_min, gb.lon_max)),
                        Some((gb.lat_min, gb.lat_max)),
                    )
                } else {
                    (0..slice.width).collect()
                };
                let np = indices.len();
                nc.add_dimension("point", np).map_err(|e| e.to_string())?;
                let mut lons = Vec::with_capacity(np);
                let mut lats = Vec::with_capacity(np);
                let mut vals = Vec::with_capacity(np);
                for &idx in &indices {
                    let (lo, la) = grid
                        .lon_lat_of(PointRef::Point(idx))
                        .unwrap_or((f64::NAN, f64::NAN));
                    lons.push(lo);
                    lats.push(la);
                    vals.push(slice.get(idx, 0).unwrap_or(f32::NAN));
                }
                let mut lov = nc
                    .add_variable::<f64>("lon", &["point"])
                    .map_err(|e| e.to_string())?;
                let _ = lov.put_attribute("units", "degrees_east");
                lov.put_values(&lons, ..).map_err(|e| e.to_string())?;
                let mut lav = nc
                    .add_variable::<f64>("lat", &["point"])
                    .map_err(|e| e.to_string())?;
                let _ = lav.put_attribute("units", "degrees_north");
                lav.put_values(&lats, ..).map_err(|e| e.to_string())?;

                let mut dv = nc
                    .add_variable::<f32>(&var_name, &["point"])
                    .map_err(|e| e.to_string())?;
                let _ = dv.put_attribute("_FillValue", f32::NAN);
                let _ = dv.put_attribute("coordinates", "lon lat");
                if let Some(ref u) = units {
                    let _ = dv.put_attribute("units", u.as_str());
                }
                if let Some(ref ln) = long_name {
                    let _ = dv.put_attribute("long_name", ln.as_str());
                }
                dv.put_values(&vals, ..).map_err(|e| e.to_string())?;
                return Ok(format!("unstructured {np} pts NetCDF-4"));
            }

            let region = if kind == ExportKind::Selection
                && let Some(ref sel) = state.selection
                && let Some(bb) = sel.bounding_box()
            {
                bb
            } else {
                state.viewport
            };
            let nx = region.width();
            let ny = region.height();

            let mut mask_set: Option<std::collections::HashSet<usize>> = None;
            if kind == ExportKind::Selection
                && let Some(PointSelection::Points {
                    indices,
                    is_contiguous_rect: false,
                    ..
                }) = state.selection.as_ref()
            {
                mask_set = Some(indices.iter().copied().collect());
            }

            let mut vals = Vec::with_capacity(nx * ny);
            for j in region.j_min..=region.j_max {
                for i in region.i_min..=region.i_max {
                    let linear = j * slice.width + i;
                    let keep = mask_set.as_ref().is_none_or(|s| s.contains(&linear));
                    vals.push(if keep {
                        slice.get(i, j).unwrap_or(f32::NAN)
                    } else {
                        f32::NAN
                    });
                }
            }

            match grid {
                SpatialDomain::Regular2D { lon, lat } => {
                    nc.add_dimension("lat", ny).map_err(|e| e.to_string())?;
                    nc.add_dimension("lon", nx).map_err(|e| e.to_string())?;
                    let mut lav = nc
                        .add_variable::<f64>("lat", &["lat"])
                        .map_err(|e| e.to_string())?;
                    let _ = lav.put_attribute("units", "degrees_north");
                    let _ = lav.put_attribute("standard_name", "latitude");
                    lav.put_values(&lat[region.j_min..=region.j_max], ..)
                        .map_err(|e| e.to_string())?;

                    let mut lov = nc
                        .add_variable::<f64>("lon", &["lon"])
                        .map_err(|e| e.to_string())?;
                    let _ = lov.put_attribute("units", "degrees_east");
                    let _ = lov.put_attribute("standard_name", "longitude");
                    lov.put_values(&lon[region.i_min..=region.i_max], ..)
                        .map_err(|e| e.to_string())?;

                    let mut dv = nc
                        .add_variable::<f32>(&var_name, &["lat", "lon"])
                        .map_err(|e| e.to_string())?;
                    let _ = dv.put_attribute("_FillValue", f32::NAN);
                    if let Some(ref u) = units {
                        let _ = dv.put_attribute("units", u.as_str());
                    }
                    if let Some(ref ln) = long_name {
                        let _ = dv.put_attribute("long_name", ln.as_str());
                    }
                    dv.put_values(&vals, ..).map_err(|e| e.to_string())?;
                }
                SpatialDomain::Curvilinear2D {
                    width,
                    lon,
                    lat,
                    ..
                } => {
                    nc.add_dimension("y", ny).map_err(|e| e.to_string())?;
                    nc.add_dimension("x", nx).map_err(|e| e.to_string())?;
                    let mut sub_lon = Vec::with_capacity(nx * ny);
                    let mut sub_lat = Vec::with_capacity(nx * ny);
                    for j in region.j_min..=region.j_max {
                        for i in region.i_min..=region.i_max {
                            let idx = j * *width + i;
                            sub_lon.push(lon.get(idx).copied().unwrap_or(f64::NAN));
                            sub_lat.push(lat.get(idx).copied().unwrap_or(f64::NAN));
                        }
                    }
                    let mut lav = nc
                        .add_variable::<f64>("lat", &["y", "x"])
                        .map_err(|e| e.to_string())?;
                    let _ = lav.put_attribute("units", "degrees_north");
                    lav.put_values(&sub_lat, ..).map_err(|e| e.to_string())?;

                    let mut lov = nc
                        .add_variable::<f64>("lon", &["y", "x"])
                        .map_err(|e| e.to_string())?;
                    let _ = lov.put_attribute("units", "degrees_east");
                    lov.put_values(&sub_lon, ..).map_err(|e| e.to_string())?;

                    let mut dv = nc
                        .add_variable::<f32>(&var_name, &["y", "x"])
                        .map_err(|e| e.to_string())?;
                    let _ = dv.put_attribute("_FillValue", f32::NAN);
                    let _ = dv.put_attribute("coordinates", "lon lat");
                    if let Some(ref u) = units {
                        let _ = dv.put_attribute("units", u.as_str());
                    }
                    if let Some(ref ln) = long_name {
                        let _ = dv.put_attribute("long_name", ln.as_str());
                    }
                    dv.put_values(&vals, ..).map_err(|e| e.to_string())?;
                }
                _ => {
                    nc.add_dimension("y", ny).map_err(|e| e.to_string())?;
                    nc.add_dimension("x", nx).map_err(|e| e.to_string())?;
                    let mut dv = nc
                        .add_variable::<f32>(&var_name, &["y", "x"])
                        .map_err(|e| e.to_string())?;
                    let _ = dv.put_attribute("_FillValue", f32::NAN);
                    if let Some(ref u) = units {
                        let _ = dv.put_attribute("units", u.as_str());
                    }
                    if let Some(ref ln) = long_name {
                        let _ = dv.put_attribute("long_name", ln.as_str());
                    }
                    dv.put_values(&vals, ..).map_err(|e| e.to_string())?;
                }
            }
            Ok(format!("2D {nx}x{ny} NetCDF-4"))
        }
    }
}

#[cfg(not(feature = "netcdf-backend"))]
fn write_netcdf_file(
    _dest: &Path,
    _kind: ExportKind,
    _storage: &CachedStorage,
    _state: &ViewerState,
    _current_slice: Option<&Slice2D>,
) -> Result<String, String> {
    Err("NetCDF export requires the 'netcdf-backend' feature (use .csv instead)".to_string())
}

fn sanitize_nc_ident(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            s.push(ch);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() || trimmed.as_bytes()[0].is_ascii_digit() {
        format!("field_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn run_live_diagnose(
    storage: &CachedStorage,
    state: &ViewerState,
    resolved: &ResolvedDescriptor,
) -> (StatusLevel, String, InfoPanel) {
    let active_var = match &state.active_field {
        ActiveField::Variable(v) => Some(v.clone()),
        ActiveField::Expression { .. } => state.var_names.get(state.var_index).cloned(),
    };
    let opts = DiagnoseOptions {
        sample_slices: true,
        max_sample_vars: 12,
        active_var,
        active_colormap: Some(state.scale.colormap.name().to_string()),
        active_scale: state.scale.locked.then_some((state.scale.vmin, state.scale.vmax)),
        source_paths: storage.all_source_paths(),
        concat_axis: resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.concat_axis),
    };
    let diag = diagnose_dataset(storage.backend(), resolved, &opts);
    let report = diag.render_text_report();
    let lines: Vec<String> = report.lines().map(ToString::to_string).collect();
    let level = if diag.counts.mismatch > 0 || diag.counts.unknown > 0 {
        StatusLevel::Warning
    } else {
        StatusLevel::Info
    };
    let status = format!(
        "Diagnose: {} OK | {} UNKNOWN | {} MISMATCH | {} WARN",
        diag.counts.recognized, diag.counts.unknown, diag.counts.mismatch, diag.counts.warning
    );
    let panel = InfoPanel {
        title: format!(
            "DIAGNOSE — {} ({} unknown, {} mismatch)",
            diag.dataset_label, diag.counts.unknown, diag.counts.mismatch
        ),
        lines,
    };
    (level, status, panel)
}

pub fn run_export_toml(
    path: Option<&str>,
    force: bool,
    storage: &CachedStorage,
    state: &ViewerState,
    resolved: &ResolvedDescriptor,
) -> Result<WriteOutcome, String> {
    let active_var = match &state.active_field {
        ActiveField::Variable(v) => Some(v.clone()),
        ActiveField::Expression { .. } => state.var_names.get(state.var_index).cloned(),
    };
    let opts = DiagnoseOptions {
        sample_slices: true,
        max_sample_vars: 12,
        active_var,
        active_colormap: Some(state.scale.colormap.name().to_string()),
        active_scale: state.scale.locked.then_some((state.scale.vmin, state.scale.vmax)),
        source_paths: storage.all_source_paths(),
        concat_axis: resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.concat_axis),
    };
    let diag = diagnose_dataset(storage.backend(), resolved, &opts);
    let toml_text = diag.render_executable_toml();

    if let Some(raw_path) = path {
        if raw_path.trim() == "-" {
            write_stdout_bytes(toml_text.as_bytes())?;
            return Ok(WriteOutcome {
                status: format!(
                    "Exported TOML -> stdout ({}; {} unknown, {} mismatch)",
                    format_byte_size(toml_text.len()),
                    diag.counts.unknown,
                    diag.counts.mismatch
                ),
                panel: None,
                wrote_stdout: true,
            });
        }
        let out_path = PathBuf::from(expand_path_arg(raw_path, storage, state)?);
        if out_path.exists() && !force {
            return Err(format!(
                "file '{}' already exists (use ':export-toml! {}' to overwrite)",
                out_path.display(),
                raw_path
            ));
        }
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory '{}': {e}", parent.display()))?;
        }
        fs::write(&out_path, &toml_text)
            .map_err(|e| format!("failed to write '{}': {e}", out_path.display()))?;
        Ok(WriteOutcome {
            status: format!(
                "Exported TOML -> {} ({}; {} unknown, {} mismatch)",
                out_path.display(),
                format_byte_size(toml_text.len()),
                diag.counts.unknown,
                diag.counts.mismatch
            ),
            panel: None,
            wrote_stdout: false,
        })
    } else {
        let mut lines: Vec<String> = toml_text
            .lines()
            .take(MAX_SHELL_PANEL_LINES)
            .map(ToString::to_string)
            .collect();
        let total = toml_text.lines().count();
        if total > MAX_SHELL_PANEL_LINES {
            lines.push(format!(
                "... ({} more lines; pass ':export-toml <file.toml>' to save full file)",
                total - MAX_SHELL_PANEL_LINES
            ));
        }
        Ok(WriteOutcome {
            status: format!(
                "TOML preview ({} unknown, {} mismatch) — save with ':export-toml <file.toml>'",
                diag.counts.unknown, diag.counts.mismatch
            ),
            panel: Some(InfoPanel {
                title: "EXPORT TOML — Executable Descriptor Preview".to_string(),
                lines,
            }),
            wrote_stdout: false,
        })
    }
}

fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(not(target_os = "windows"))]
fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let head: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{head}...")
    }
}

#[cfg(not(target_os = "windows"))]
fn build_shell_output_panel(
    title: &str,
    command_line: &str,
    stdout: &str,
    stderr: &str,
) -> InfoPanel {
    let mut lines = Vec::new();
    lines.push(format!("$ {command_line}"));
    let mut total = 0_usize;
    for l in stdout.lines() {
        if total < MAX_SHELL_PANEL_LINES {
            lines.push(l.to_string());
        }
        total += 1;
    }
    for l in stderr.lines() {
        if total < MAX_SHELL_PANEL_LINES {
            lines.push(format!("[stderr] {l}"));
        }
        total += 1;
    }
    if total == 0 {
        lines.push("(no output)".to_string());
    } else if total > MAX_SHELL_PANEL_LINES {
        lines.push(format!(
            "... ({} more lines omitted; redirect to a file for full output)",
            total - MAX_SHELL_PANEL_LINES
        ));
    }
    lines.push("Tip: j/k (C-d/C-u) to scroll, h/l to pan, :close (Ctrl-W c) to close".to_string());
    InfoPanel {
        title: title.to_string(),
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::InMemoryBackend;

    #[test]
    fn placeholder_expansion_preserves_printf_and_expands_bbox_and_var() {
        let backend = Box::new(InMemoryBackend::demo());
        let storage = CachedStorage::new(backend, 8);
        let state = ViewerState::from_metadata(storage.metadata(), None);

        let ((lo0, lo1), (la0, la1)) = storage.metadata().grid.coordinate_bounds().unwrap();
        let expected_bbox = format!("{lo0:.4},{lo1:.4},{la0:.4},{la1:.4}");
        let cmd = expand_shell_placeholders(
            "echo %v %B %t0 && awk -F, '{printf \"%.2f%% %d\\n\", $5, NR}'",
            &storage,
            &state,
        )
        .expect("expand placeholders");
        assert!(cmd.contains("'t2m'"));
        assert!(cmd.contains(&expected_bbox), "got: {cmd}");
        assert!(cmd.contains("2026-07-01T00:00"));
        assert!(cmd.contains("%.2f% %d"));
    }

    #[test]
    fn hangul_nfc_nfd_roundtrip_and_path_fallback_work() {
        let nfc = "한글_기상_태풍.nc";
        let nfd = decompose_hangul_nfd(nfc);
        assert_ne!(nfc, nfd);
        assert_eq!(compose_hangul_nfc(&nfd), nfc);

        let dir = std::env::temp_dir().join(format!(
            "ncvi_nfd_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&dir);
        let disk_file = dir.join(&nfd);
        fs::write(&disk_file, b"ok").expect("write NFD file");

        let queried_nfc = dir.join(nfc);
        let resolved = resolve_unicode_path_fallback(&queried_nfc);
        assert!(resolved.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
