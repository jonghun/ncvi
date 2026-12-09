#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::PathBuf;
#[cfg(not(target_os = "windows"))]
use std::fmt::Write as _;
#[cfg(not(target_os = "windows"))]
use std::io::IsTerminal;
#[cfg(not(target_os = "windows"))]
use std::sync::Arc;

use anyhow::Result;
#[cfg(not(target_os = "windows"))]
use anyhow::{Context, bail};
#[cfg(not(target_os = "windows"))]
use clap::Parser;
#[cfg(not(target_os = "windows"))]
use tracing_subscriber::EnvFilter;

#[cfg(not(target_os = "windows"))]
use ncvi::app::{
    BufferManager, NcviApp, compute_active_slice, compute_time_series, compute_xsec,
    dispatch_io_request, switch_buffer_session, write_stdout_bytes,
};
#[cfg(target_os = "windows")]
use ncvi::app::{
    LauncherHistory, NcviApp, SessionRequest, build_session, parse_launcher_input_with_options,
    windows_launcher,
};
#[cfg(not(target_os = "windows"))]
use ncvi::descriptor::{
    CliOverrides, ConcatAxis, DescriptorResolver, DuplicateTimePolicy, list_available_profiles,
};
#[cfg(not(target_os = "windows"))]
use ncvi::renderer::{HudSnapshot, format_compact_value};
#[cfg(not(target_os = "windows"))]
use ncvi::storage::{
    CachedStorage, DiagnoseOptions, InMemoryBackend, InMemoryPointsBackend, StorageError,
    diagnose_dataset, expand_file_patterns, open_datasets,
};
#[cfg(not(target_os = "windows"))]
use ncvi::vim_state::{
    InspectRequest, SecondaryPane, StatusLevel, StatusMessage, ViewerState, build_help_panel,
    build_info_panel, parse_command_line,
};

#[cfg(not(target_os = "windows"))]
const LONG_VERSION: &str = concat!(
    env!("NCVI_DISPLAY_VERSION"),
    "\nCopyright (C) 2026 ",
    env!("CARGO_PKG_AUTHORS"),
    "\nLicense GPL-3.0-only: GNU GPL version 3 <https://www.gnu.org/licenses/gpl-3.0.html>",
    "\nThis is free software: you are free to change and redistribute it under GPL-3.0-only.",
    "\nThere is NO WARRANTY, to the extent permitted by law."
);

/// NetCDF Visualizer — native GPU interactive visualizer for NetCDF and Zarr gridded and point datasets.
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Parser)]
#[command(name = "ncvi", version = env!("NCVI_DISPLAY_VERSION"), long_version = LONG_VERSION, about)]
struct Cli {
    /// NetCDF (.nc/.nc4), Zarr (.zarr), wildcard glob paths, or an explicit `.toml` descriptor.
    #[arg(value_name = "DATASET")]
    datasets: Vec<PathBuf>,

    /// Path to an explicit TOML metadata overlay descriptor.
    #[arg(short = 'd', long = "descriptor")]
    descriptor: Option<PathBuf>,

    /// Experimental TOML profile name (bundled samples: `era5`, `cmip6`) or custom profile path.
    #[arg(short = 'p', long = "profile")]
    profile: Option<String>,

    /// List available TOML profiles (user profiles and bundled samples) and search paths, then exit.
    #[arg(long = "list-profiles")]
    list_profiles: bool,

    /// Audit dataset metadata and representative slices, print findings, and exit.
    #[arg(long = "diagnose")]
    diagnose: bool,

    /// Audit the dataset and print an annotated executable TOML descriptor to stdout.
    #[arg(long = "emit-toml")]
    emit_toml: bool,

    /// Format `--diagnose` output as machine-readable JSON.
    #[arg(long = "json")]
    json: bool,

    /// Multi-file combination mode (`auto` [default], `t`/`time`, `e`/`ensemble`, `buffers`).
    #[arg(long = "concat-axis")]
    concat_axis: Option<String>,

    /// Open multiple files as independent Vim buffers (shorthand for `--concat-axis buffers`).
    #[arg(long = "buffers")]
    buffers: bool,

    /// Duplicate timestamp policy for time concatenation (`last`, `first`, `keep`, `error`).
    #[arg(long = "duplicate-time")]
    duplicate_time: Option<String>,

    /// Initial variable name or alias to display.
    #[arg(short = 'v', long = "var")]
    var: Option<String>,

    /// Initial `:d <expr>` derived expression (e.g. `hypot(u10, v10)`).
    #[arg(long = "expr")]
    expr: Option<String>,

    /// Initial time selection (physical value / ISO timestamp, or `#idx` for 0-based index).
    #[arg(short = 't', long = "time")]
    time: Option<String>,

    /// Initial vertical level selection (physical value, e.g. `850`, or `#idx` for 0-based index).
    #[arg(short = 'z', long = "level")]
    level: Option<String>,

    /// Execute one or more Ex commands on startup (supports `|` chaining).
    #[arg(short = 'c', long = "cmd")]
    cmds: Vec<String>,

    /// Initial colormap (`viridis`, `turbo`, `rdbu`, `plasma`, `gray`).
    #[arg(long = "cmap")]
    cmap: Option<String>,

    /// External CDO `griddes` file overriding grid coordinates.
    #[arg(long = "griddes")]
    griddes: Option<PathBuf>,

    /// Explicit PROJ.4 string or EPSG code overriding horizontal CRS.
    #[arg(long = "proj")]
    proj: Option<String>,

    /// Maximum number of 2D `float32` slices retained in the LRU cache.
    #[arg(long = "cache-slices", default_value_t = 64)]
    cache_slices: usize,

    /// Launch with a built-in synthetic 4D gridded atmospheric dataset.
    #[arg(long = "demo")]
    demo: bool,

    /// Launch with a built-in 4,096-point unstructured atmospheric dataset.
    #[arg(long = "demo-points")]
    demo_points: bool,

    /// Open dataset, evaluate initial slice and `-c` commands, print summary, and exit.
    #[arg(long = "check-only")]
    check_only: bool,
}

fn main() -> Result<()> {
    if std::env::var_os("HDF5_USE_FILE_LOCKING").is_none() {
        // SAFETY: Called on the main thread before spawning any worker threads; avoids HDF5
        // flock() failures on APFS, NFS, SMB, and cloud mounts when launched from Finder or CLI.
        unsafe {
            std::env::set_var("HDF5_USE_FILE_LOCKING", "FALSE");
        }
    }

    #[cfg(target_os = "windows")]
    {
        windows_main()
    }

    #[cfg(not(target_os = "windows"))]
    {
        unix_main()
    }
}

#[cfg(target_os = "windows")]
fn quote_windows_cli_token(tok: &str) -> String {
    if !tok.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'') {
        return tok.to_string();
    }
    if !tok.contains('"') {
        format!("\"{tok}\"")
    } else if !tok.contains('\'') {
        format!("'{tok}'")
    } else {
        format!("\"{}\"", tok.replace('"', "'"))
    }
}

#[cfg(target_os = "windows")]
fn windows_main() -> Result<()> {
    windows_launcher::init_windows_file_logger();

    let raw_args: Vec<String> = std::env::args_os()
        .skip(1)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let argv_paths: Vec<PathBuf> = raw_args
        .iter()
        .filter(|s| !s.starts_with('-'))
        .map(PathBuf::from)
        .collect();
    let has_cli_flags = raw_args.iter().any(|s| s.starts_with('-'));

    let built_opt = if !raw_args.is_empty() {
        let req_res: std::result::Result<SessionRequest, String> = if has_cli_flags {
            let joined = raw_args
                .iter()
                .map(|s| quote_windows_cli_token(s))
                .collect::<Vec<_>>()
                .join(" ");
            parse_launcher_input_with_options(&joined, false).map(|parsed| SessionRequest {
                datasets: parsed.extra_datasets,
                explicit_descriptor: parsed.descriptor_path,
                overrides: parsed.overrides,
                cache_slices: parsed.cache_slices.unwrap_or(64),
                demo: parsed.demo,
                demo_points: parsed.demo_points,
                bundle_gui_launch: false,
                startup_commands: parsed.commands,
                post_open_panel: parsed.post_open_panel,
            })
        } else {
            Ok(SessionRequest {
                datasets: argv_paths.clone(),
                ..Default::default()
            })
        };

        match req_res.and_then(|req| build_session(&req)) {
            Ok(built) => {
                let mut hist = LauncherHistory::load_default();
                if !built.opened_paths.is_empty() {
                    hist.record_files(&built.opened_paths);
                } else if !argv_paths.is_empty() {
                    hist.record_files(&argv_paths);
                }
                let _ = hist.save_default();
                Some(built)
            }
            Err(err) => {
                windows_launcher::show_error_box(None, "ncvi — Failed to Open Dataset", &err);
                windows_launcher::run_launcher_and_build_session(
                    None,
                    &argv_paths,
                    Some(&err),
                    64,
                )
            }
        }
    } else {
        windows_launcher::run_launcher_and_build_session(None, &[], None, 64)
    };

    if let Some(built) = built_opt
        && let Err(err) = NcviApp::from_built_session(built).run()
    {
        let msg = format!("{err:#}");
        tracing::error!("Runtime error: {msg}");
        windows_launcher::show_error_box(None, "ncvi — Runtime Error", &msg);
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn unix_main() -> Result<()> {

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("ncvi=warn")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();

    let resolver = DescriptorResolver::with_default_search_dirs();
    if cli.list_profiles {
        let mut out = String::from("Available ncvi TOML profiles (experimental):\n");
        for entry in list_available_profiles(resolver.search_dirs()) {
            let _ = writeln!(
                out,
                "  {:<18} {:<40} {}",
                entry.name,
                format!("[{}]", entry.source_label),
                entry.description
            );
        }
        out.push_str("\nSearch order:\n");
        out.push_str("  1. Descriptor directory (relative extends)\n");
        for (i, dir) in resolver.search_dirs().iter().enumerate() {
            let _ = writeln!(out, "  {}. {}", i + 2, dir.display());
        }
        out.push_str("  *. Built-in sample profiles (fallback)\n");
        write_stdout_bytes(out.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
        return Ok(());
    }

    let concat_axis = if cli.buffers {
        Some(ConcatAxis::Buffers)
    } else {
        match cli.concat_axis.as_deref() {
            Some(raw) => Some(ConcatAxis::parse(raw).ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid --concat-axis '{raw}' (expected: auto, t/time, e/ensemble, buffers)"
                )
            })?),
            None => None,
        }
    };

    let duplicate_time = match cli.duplicate_time.as_deref() {
        Some(raw) => Some(DuplicateTimePolicy::parse(raw).ok_or_else(|| {
            anyhow::anyhow!(
                "invalid --duplicate-time '{raw}' (expected: last, first, keep, error)"
            )
        })?),
        None => None,
    };

    let overrides = CliOverrides {
        profile: cli.profile.clone(),
        variable: cli.var.clone(),
        colormap: cli.cmap.clone(),
        griddes_file: cli.griddes.clone(),
        proj: cli.proj.clone(),
        concat_axis,
        duplicate_time,
        ..Default::default()
    };

    let mut explicit_descriptor = cli.descriptor.clone();
    let mut cli_datasets = cli.datasets.clone();
    if explicit_descriptor.is_none()
        && let Some(first) = cli_datasets.first()
        && first
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
    {
        explicit_descriptor = Some(cli_datasets.remove(0));
    }

    let resolved = resolver
        .resolve(explicit_descriptor.as_deref(), &overrides)
        .context("failed to resolve TOML overlay descriptor / profile")?;

    let effective_concat = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.concat_axis)
        .unwrap_or(ConcatAxis::Auto);

    let mut buffer_manager: Option<BufferManager> = None;
    let mut initial_notice: Option<(StatusLevel, String)> = None;

    let bundle_gui_launch = cli_datasets.is_empty()
        && explicit_descriptor.is_none()
        && !cli.demo
        && !cli.demo_points
        && !cli.diagnose
        && !cli.emit_toml
        && !cli.check_only
        && is_app_bundle_gui_launch();

    let mut storage: Arc<CachedStorage> = if cli.demo_points {
        Arc::new(CachedStorage::new(
            Box::new(InMemoryPointsBackend::demo()),
            cli.cache_slices,
        ))
    } else if cli.demo || bundle_gui_launch {
        if bundle_gui_launch {
            initial_notice = Some((
                StatusLevel::Info,
                "Drop a .nc/.zarr/.toml file onto the window, use Finder Open With, or run :e <path>"
                    .to_string(),
            ));
        }
        Arc::new(CachedStorage::new(
            Box::new(InMemoryBackend::demo()),
            cli.cache_slices,
        ))
    } else {
        let expanded: Vec<PathBuf> = if !cli_datasets.is_empty() {
            let patterns: Vec<String> = cli_datasets
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            expand_file_patterns(&patterns, None).context("failed to resolve CLI dataset path(s)")?
        } else if let Some(files) = resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.files.as_ref())
            .filter(|f| !f.is_empty())
        {
            expand_file_patterns(files, resolved.descriptor_dir.as_deref())
                .context("failed to resolve `[dataset].files` from TOML descriptor")?
        } else {
            bail!(
                "provide one or more NetCDF/Zarr paths, a descriptor (`-d`) with `[dataset].files`, or pass `--demo` / `--demo-points` (run `ncvi --help` for usage)"
            );
        };

        if expanded.len() > 1 && effective_concat == ConcatAxis::Buffers {
            let mut mgr = BufferManager::new(expanded, resolved.clone(), cli.cache_slices);
            let first = mgr.open_buffer(0).map_err(|e| anyhow::anyhow!(e))?;
            initial_notice = Some((
                StatusLevel::Info,
                format!(
                    "Opened {} buffers — use :ls, :bn/:bp, :b <name>, or ) / ( to switch",
                    mgr.len()
                ),
            ));
            buffer_manager = Some(mgr);
            first
        } else {
            match open_datasets(&expanded, &resolved) {
                Ok(backend) => Arc::new(CachedStorage::new(backend, cli.cache_slices)),
                Err(StorageError::GridMismatch(_))
                    if expanded.len() > 1 && effective_concat == ConcatAxis::Auto =>
                {
                    let mut mgr = BufferManager::new(expanded, resolved.clone(), cli.cache_slices);
                    let first = mgr.open_buffer(0).map_err(|e| anyhow::anyhow!(e))?;
                    initial_notice = Some((
                        StatusLevel::Info,
                        format!(
                            "Opened {} buffers (heterogeneous grids) — :ls, :bn/:bp, :b <name>, or ) / (",
                            mgr.len()
                        ),
                    ));
                    buffer_manager = Some(mgr);
                    first
                }
                Err(err) => {
                    return Err(anyhow::Error::new(err)).with_context(|| {
                        format!(
                            "failed to open {} dataset file(s) starting with '{}'",
                            expanded.len(),
                            expanded[0].display()
                        )
                    });
                }
            }
        }
    };

    if cli.diagnose || cli.emit_toml {
        let (source_paths, diag_concat) = if let Some(ref mgr) = buffer_manager {
            (
                mgr.entries().iter().map(|e| e.path.clone()).collect(),
                Some(ConcatAxis::Buffers),
            )
        } else {
            (
                storage.all_source_paths(),
                resolved
                    .descriptor
                    .dataset
                    .as_ref()
                    .and_then(|d| d.concat_axis),
            )
        };
        let diag_opts = DiagnoseOptions {
            sample_slices: true,
            max_sample_vars: 12,
            active_var: cli.var.clone(),
            active_colormap: cli.cmap.clone(),
            active_scale: None,
            source_paths,
            concat_axis: diag_concat,
        };
        let diagnosis = diagnose_dataset(storage.backend(), &resolved, &diag_opts);
        if cli.emit_toml {
            let toml_out = diagnosis.render_executable_toml();
            write_stdout_bytes(toml_out.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
        } else if cli.json {
            let mut json = diagnosis
                .render_json()
                .context("failed to serialize diagnostic JSON")?;
            json.push('\n');
            write_stdout_bytes(json.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
        } else {
            if let Some(ref mgr) = buffer_manager {
                eprintln!(
                    "Note: {} files have heterogeneous grids (concat=buffers); diagnosing buffer 1/{} ({}).",
                    mgr.len(),
                    mgr.len(),
                    mgr.entries()[0].label
                );
            }
            let report = diagnosis.render_text_report();
            write_stdout_bytes(report.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
        }
        return Ok(());
    }

    if storage.metadata().plottable_variable_names().is_empty() {
        let meta = storage.metadata();
        let dims: Vec<String> = meta
            .grid_provenance
            .all_dims
            .iter()
            .map(|(n, l)| format!("{n}={l}"))
            .collect();
        let vars: Vec<String> = meta
            .variables
            .iter()
            .take(10)
            .map(|v| {
                let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
                format!("{}[{}]", v.name, sh.join(","))
            })
            .collect();
        bail!(
            "no plottable horizontal (y, x) or unstructured (p) variables were recognized in '{}'.\n\
             Discovered dims: [{}]\n\
             Discovered vars: [{}]\n\
             Hint: map non-standard dimension/variable names in TOML without editing the source file:\n\
               ncvi --emit-toml {} > fix.toml\n\
               # replace \"unknown\" keys in fix.toml, then run:\n\
               ncvi fix.toml",
            meta.path.display(),
            dims.join(", "),
            vars.join(", "),
            meta.path.display()
        );
    }

    let mut state =
        ViewerState::from_metadata(storage.metadata(), resolved.descriptor.defaults.as_ref());
    if let Some(ref mgr) = buffer_manager {
        state.set_buffers(mgr.entries().to_vec(), 0, None);
    }

    let mut startup_lines: Vec<String> = Vec::new();
    if let Some(ref t_arg) = cli.time {
        if let Some(idx) = t_arg.strip_prefix('#') {
            startup_lines.push(format!("isel t={idx}"));
        } else {
            startup_lines.push(format!("sel time={t_arg}"));
        }
    }
    if let Some(ref z_arg) = cli.level {
        if let Some(idx) = z_arg.strip_prefix('#') {
            startup_lines.push(format!("isel z={idx}"));
        } else {
            startup_lines.push(format!("sel lev={z_arg}"));
        }
    }
    if let Some(ref expr_arg) = cli.expr {
        startup_lines.push(format!("d {expr_arg}"));
    }
    startup_lines.extend(cli.cmds.clone());

    let mut pending_inspect: Option<InspectRequest> = None;
    let mut startup_quit = false;
    'startup: for line in &startup_lines {
        let cmds = parse_command_line(line)
            .with_context(|| format!("failed to parse startup command '{line}'"))?;
        for cmd in cmds {
            let meta = storage.metadata().clone();
            let outcome = state
                .apply_command(cmd, &meta)
                .map_err(|e| anyhow::anyhow!(e))?;
            if let Some(target_buf) = outcome.switch_buffer {
                let mgr = buffer_manager.as_mut().ok_or_else(|| {
                    anyhow::anyhow!("buffer switching requires multiple files open as buffers")
                })?;
                switch_buffer_session(mgr, target_buf, &mut storage, &mut state, &resolved)
                    .map_err(|e| anyhow::anyhow!(e))?;
                continue;
            }
            if outcome.inspect_request.is_some() {
                pending_inspect = outcome.inspect_request;
            }
            if let Some(io_req) = outcome.io_request {
                let out = dispatch_io_request(
                    io_req,
                    None,
                    &mut buffer_manager,
                    &mut storage,
                    &mut state,
                    &resolved,
                    cli.cache_slices,
                )
                .map_err(|e| anyhow::anyhow!(e))?;
                if cli.check_only
                    && let Some(notice) = out.cli_notice
                {
                    eprintln!("{notice}");
                }
            }
            if outcome.should_quit {
                startup_quit = true;
                break 'startup;
            }
        }
    }

    let meta = storage.metadata().clone();
    if startup_quit && !cli.check_only {
        if let Some(req) = pending_inspect {
            let slice = compute_active_slice(&storage, &state).ok();
            if let Some(ref s) = slice {
                state.sync_scale_from_slice(s);
            }
            let panel = match req {
                InspectRequest::Info(target) => {
                    build_info_panel(&target, &state, &meta, slice.as_deref(), storage.metrics())
                }
                InspectRequest::Help(target) => build_help_panel(&target, &meta),
            };
            emit_panel_stdout(&panel)?;
        } else if let Some(ref panel) = state.info_panel {
            emit_panel_stdout(panel)?;
        }
        return Ok(());
    }
    if state.status_message.is_none() {
        let unknowns = meta.diagnostics.unknown_count();
        let mismatches = meta.diagnostics.mismatch_count();
        if mismatches > 0 || unknowns > 0 {
            let mut parts = Vec::new();
            if mismatches > 0 {
                parts.push(format!("{mismatches} mismatch(es)"));
            }
            if unknowns > 0 {
                parts.push(format!("{unknowns} unknown field(s)"));
            }
            state.status_message = Some(StatusMessage {
                level: StatusLevel::Warning,
                text: format!(
                    "Diagnostics: {} (using safe fallback — see :i @diag or :diagnose)",
                    parts.join(", ")
                ),
            });
        } else if !meta.diagnostics.warnings.is_empty() {
            let count = meta.diagnostics.warnings.len();
            let first = &meta.diagnostics.warnings[0];
            let summary = if count == 1 {
                format!("{first} (see :i @diag)")
            } else {
                format!("{first} (+{} more; see :i @diag)", count - 1)
            };
            state.status_message = Some(StatusMessage {
                level: StatusLevel::Warning,
                text: summary,
            });
        } else if let Some((level, text)) = initial_notice {
            state.status_message = Some(StatusMessage { level, text });
        }
    }

    if cli.check_only {
        let slice = compute_active_slice(&storage, &state).map_err(|e| anyhow::anyhow!(e))?;
        state.sync_scale_from_slice(&slice);
        if let Some(req) = pending_inspect {
            let panel = match req {
                InspectRequest::Info(target) => {
                    build_info_panel(&target, &state, &meta, Some(&slice), storage.metrics())
                }
                InspectRequest::Help(target) => build_help_panel(&target, &meta),
            };
            emit_panel_stdout(&panel)?;
            return Ok(());
        }
        if let Some(ref panel) = state.info_panel {
            emit_panel_stdout(panel)?;
            return Ok(());
        }
        let mut out = String::new();
        if let Some(pane) = state.layout.secondary().cloned() {
            match pane {
                SecondaryPane::TimeSeries => {
                    let ts = compute_time_series(&storage, &state)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    let _ = writeln!(
                        out,
                        "Split TS: {} | {} | steps={} pts={} range=[{}..{}] mean={}",
                        ts.title,
                        ts.subtitle,
                        ts.mean.len(),
                        ts.point_count,
                        format_compact_value(ts.y_min),
                        format_compact_value(ts.y_max),
                        format_compact_value(ts.overall_mean)
                    );
                }
                SecondaryPane::VerticalXSec { spec } => {
                    let xsec = compute_xsec(&storage, &state, &spec)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    let _ = writeln!(
                        out,
                        "Split XSec: {} [{}] | {} | dims={}x{} flip_z={} range=[{}..{}] mean={}",
                        xsec.title,
                        xsec.interp_label,
                        xsec.subtitle,
                        xsec.slice.width,
                        xsec.slice.height,
                        xsec.flip_z,
                        format_compact_value(xsec.slice.stats.min),
                        format_compact_value(xsec.slice.stats.max),
                        format_compact_value(xsec.slice.stats.mean)
                    );
                }
                SecondaryPane::Text => {}
            }
        }
        let probe = state.probe(&slice, &meta);
        let hud = HudSnapshot::capture(&state, &meta, &slice, probe);
        let _ = writeln!(out, "Dataset: {} ({:?})", meta.path.display(), meta.format);
        let _ = writeln!(
            out,
            "Variables (2D): {:?}",
            meta.plottable_variable_names()
        );
        for w in &meta.diagnostics.warnings {
            eprintln!("Warning: {w}");
        }
        let _ = writeln!(out, "HUD: {}", hud.format_console_line());
        write_stdout_bytes(out.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
        return Ok(());
    }

    if let Some(req) = pending_inspect {
        let slice = compute_active_slice(&storage, &state).ok();
        let panel = match req {
            InspectRequest::Info(target) => {
                build_info_panel(&target, &state, &meta, slice.as_deref(), storage.metrics())
            }
            InspectRequest::Help(target) => build_help_panel(&target, &meta),
        };
        state.open_text_pane(panel);
    }

    let app = NcviApp::with_buffers(storage, state, buffer_manager, resolved);
    app.run()
}

#[cfg(not(target_os = "windows"))]
fn is_app_bundle_gui_launch() -> bool {
    if std::io::stdin().is_terminal() {
        return false;
    }
    std::env::args_os().next().is_some_and(|arg0| {
        PathBuf::from(arg0).ancestors().any(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("app"))
        })
    })
}

#[cfg(not(target_os = "windows"))]
fn emit_panel_stdout(panel: &ncvi::vim_state::InfoPanel) -> Result<()> {
    let mut buf = String::new();
    let _ = writeln!(buf, "=== {} ===", panel.title);
    for line in &panel.lines {
        let _ = writeln!(buf, "{line}");
    }
    write_stdout_bytes(buf.as_bytes()).map_err(|e| anyhow::anyhow!(e))?;
    Ok(())
}
