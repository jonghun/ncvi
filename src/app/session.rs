//! Unified session construction and lightweight dataset probing shared by CLI entry,
//! Windows direct-open (`argv`), Windows session launcher, and mid-session `:open` / `Ctrl+O`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::descriptor::{
    CliOverrides, ConcatAxis, DescriptorResolver, ResolvedDescriptor, list_available_profiles,
};
use crate::storage::{
    CachedStorage, DiagnoseOptions, InMemoryBackend, InMemoryPointsBackend, StorageError,
    diagnose_dataset, expand_file_patterns, open_dataset, open_datasets,
};
use crate::vim_state::{
    Command, InfoPanel, InspectRequest, InspectTarget, StatusLevel, StatusMessage, ViewerState,
    build_help_panel, build_info_panel,
};

use super::buffers::{BufferManager, switch_buffer_session};
use super::compute::compute_active_slice;
use super::launcher_parser::PostOpenPanel;
use super::external_io::{resolve_unicode_path_fallback, run_export_toml, run_live_diagnose};
use super::dispatch_io_request;

#[derive(Debug, Clone)]
pub struct SessionRequest {
    pub datasets: Vec<PathBuf>,
    pub explicit_descriptor: Option<PathBuf>,
    pub overrides: CliOverrides,
    pub cache_slices: usize,
    pub demo: bool,
    pub demo_points: bool,
    pub bundle_gui_launch: bool,
    pub startup_commands: Vec<Command>,
    pub post_open_panel: Option<PostOpenPanel>,
}

impl Default for SessionRequest {
    fn default() -> Self {
        Self {
            datasets: Vec::new(),
            explicit_descriptor: None,
            overrides: CliOverrides::default(),
            cache_slices: 64,
            demo: false,
            demo_points: false,
            bundle_gui_launch: false,
            startup_commands: Vec::new(),
            post_open_panel: None,
        }
    }
}

pub struct BuiltSession {
    pub storage: Arc<CachedStorage>,
    pub state: ViewerState,
    pub buffer_manager: Option<BufferManager>,
    pub resolved: ResolvedDescriptor,
    pub pending_inspect: Option<InspectRequest>,
    pub startup_quit: bool,
    pub cli_notices: Vec<String>,
    pub opened_paths: Vec<PathBuf>,
}

fn resolve_explicit_and_datasets(
    datasets: &[PathBuf],
    explicit_descriptor: Option<&Path>,
) -> (Option<PathBuf>, Vec<PathBuf>) {
    let mut desc = explicit_descriptor.map(resolve_unicode_path_fallback);
    let mut ds: Vec<PathBuf> = datasets
        .iter()
        .map(|p| {
            let s = p.to_string_lossy();
            if s.contains(['*', '?', '[']) {
                p.clone()
            } else {
                resolve_unicode_path_fallback(p)
            }
        })
        .collect();

    if desc.is_none()
        && let Some(first) = ds.first()
        && first
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
    {
        desc = Some(ds.remove(0));
    }
    (desc, ds)
}

pub fn build_session(req: &SessionRequest) -> Result<BuiltSession, String> {
    let resolver = DescriptorResolver::with_default_search_dirs();
    let (explicit_descriptor, cli_datasets) =
        resolve_explicit_and_datasets(&req.datasets, req.explicit_descriptor.as_deref());

    let resolved = resolver
        .resolve(explicit_descriptor.as_deref(), &req.overrides)
        .map_err(|e| format!("failed to resolve TOML overlay descriptor / profile: {e}"))?;

    let effective_concat = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.concat_axis)
        .unwrap_or(ConcatAxis::Auto);

    let mut buffer_manager: Option<BufferManager> = None;
    let mut initial_notice: Option<(StatusLevel, String)> = None;
    let mut opened_paths: Vec<PathBuf> = Vec::new();
    let cache_slices = req.cache_slices.max(1);

    let mut storage: Arc<CachedStorage> = if req.demo_points {
        Arc::new(CachedStorage::new(
            Box::new(InMemoryPointsBackend::demo()),
            cache_slices,
        ))
    } else if req.demo || req.bundle_gui_launch {
        if req.bundle_gui_launch {
            initial_notice = Some((
                StatusLevel::Info,
                "Drop a .nc/.zarr/.toml file onto the window, use Finder Open With, or run :e <path>"
                    .to_string(),
            ));
        }
        Arc::new(CachedStorage::new(
            Box::new(InMemoryBackend::demo()),
            cache_slices,
        ))
    } else {
        let expanded: Vec<PathBuf> = if !cli_datasets.is_empty() {
            let patterns: Vec<String> = cli_datasets
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            expand_file_patterns(&patterns, None)
                .map_err(|e| format!("failed to resolve dataset path(s): {e}"))?
        } else if let Some(files) = resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.files.as_ref())
            .filter(|f| !f.is_empty())
        {
            expand_file_patterns(files, resolved.descriptor_dir.as_deref())
                .map_err(|e| format!("failed to resolve `[dataset].files` from TOML descriptor: {e}"))?
        } else {
            return Err(
                "provide one or more NetCDF/Zarr paths, a descriptor (`-d`) with `[dataset].files`, or pass `--demo` / `--demo-points` (run `ncvi --help` for usage)"
                    .to_string(),
            );
        };
        opened_paths = expanded.clone();

        if expanded.len() > 1 && effective_concat == ConcatAxis::Buffers {
            let mut mgr = BufferManager::new(expanded, resolved.clone(), cache_slices);
            let first = mgr.open_buffer(0)?;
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
                Ok(backend) => Arc::new(CachedStorage::new(backend, cache_slices)),
                Err(StorageError::GridMismatch(_))
                    if expanded.len() > 1 && effective_concat == ConcatAxis::Auto =>
                {
                    let mut mgr = BufferManager::new(expanded, resolved.clone(), cache_slices);
                    let first = mgr.open_buffer(0)?;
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
                    return Err(format!(
                        "failed to open {} dataset file(s) starting with '{}': {err}",
                        expanded.len(),
                        expanded[0].display()
                    ));
                }
            }
        }
    };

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
        return Err(format!(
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
        ));
    }

    let mut state =
        ViewerState::from_metadata(storage.metadata(), resolved.descriptor.defaults.as_ref());
    if let Some(ref mgr) = buffer_manager {
        state.set_buffers(mgr.entries().to_vec(), 0, None);
    }

    let mut pending_inspect: Option<InspectRequest> = None;
    let mut startup_quit = false;
    let mut cli_notices = Vec::new();

    for cmd in req.startup_commands.clone() {
        let meta = storage.metadata().clone();
        let outcome = state.apply_command(cmd, &meta)?;
        if let Some(target_buf) = outcome.switch_buffer {
            let mgr = buffer_manager.as_mut().ok_or_else(|| {
                "buffer switching requires multiple files open as buffers".to_string()
            })?;
            switch_buffer_session(mgr, target_buf, &mut storage, &mut state, &resolved)?;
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
                cache_slices,
            )?;
            if let Some(notice) = out.cli_notice {
                cli_notices.push(notice);
            }
        }
        if outcome.should_quit {
            startup_quit = true;
            break;
        }
    }

    if !startup_quit && let Some(panel_kind) = req.post_open_panel {
        match panel_kind {
            PostOpenPanel::Diagnose => {
                let (level, status, panel) = run_live_diagnose(&storage, &state, &resolved);
                state.set_status(level, status);
                state.open_text_pane(panel);
            }
            PostOpenPanel::ExportToml => {
                let out = run_export_toml(None, false, &storage, &state, &resolved)?;
                state.set_status(StatusLevel::Info, out.status);
                if let Some(panel) = out.panel {
                    state.open_text_pane(panel);
                }
            }
            PostOpenPanel::Help => {
                pending_inspect = Some(InspectRequest::Help(InspectTarget::Overview));
            }
            PostOpenPanel::Profiles => {
                let mut lines = Vec::new();
                for entry in list_available_profiles(resolver.search_dirs()) {
                    lines.push(format!(
                        "{:<16} [{}] {}",
                        entry.name, entry.source_label, entry.description
                    ));
                }
                lines.push(String::new());
                lines.push("Search directories:".to_string());
                for (idx, dir) in resolver.search_dirs().iter().enumerate() {
                    lines.push(format!("  {}. {}", idx + 1, dir.display()));
                }
                state.open_text_pane(InfoPanel {
                    title: "TOML CALIBRATION PROFILES".to_string(),
                    lines,
                });
            }
        }
    }

    let meta = storage.metadata().clone();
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

    if !startup_quit && let Some(ref req_inspect) = pending_inspect {
        let slice = compute_active_slice(&storage, &state).ok();
        if let Some(ref s) = slice {
            state.sync_scale_from_slice(s);
        }
        let panel = match req_inspect {
            InspectRequest::Info(target) => {
                build_info_panel(target, &state, &meta, slice.as_deref(), storage.metrics())
            }
            InspectRequest::Help(target) => build_help_panel(target, &meta),
        };
        state.open_text_pane(panel);
    }

    Ok(BuiltSession {
        storage,
        state,
        buffer_manager,
        resolved,
        pending_inspect,
        startup_quit,
        cli_notices,
        opened_paths,
    })
}

/// Fast metadata-only probe used by the Windows session launcher UI to show grid/variable summary.
pub fn quick_probe_dataset_summary(
    paths: &[PathBuf],
    profile: Option<&str>,
    descriptor: Option<&Path>,
) -> String {
    if paths.is_empty() && descriptor.is_none() {
        return "Select NetCDF (.nc/.nc4), Zarr (.zarr), or TOML descriptor files.".to_string();
    }
    let resolver = DescriptorResolver::with_default_search_dirs();
    let (explicit_desc, cli_ds) = resolve_explicit_and_datasets(paths, descriptor);
    let overrides = CliOverrides {
        profile: profile.map(ToString::to_string),
        ..Default::default()
    };
    let resolved = match resolver.resolve(explicit_desc.as_deref(), &overrides) {
        Ok(r) => r,
        Err(e) => return format!("Overlay error: {e}"),
    };
    let expanded = if !cli_ds.is_empty() {
        let pats: Vec<String> = cli_ds.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        match expand_file_patterns(&pats, None) {
            Ok(v) => v,
            Err(e) => return format!("Path error: {e}"),
        }
    } else if let Some(files) = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.files.as_ref())
        .filter(|f| !f.is_empty())
    {
        match expand_file_patterns(files, resolved.descriptor_dir.as_deref()) {
            Ok(v) => v,
            Err(e) => return format!("Descriptor file list error: {e}"),
        }
    } else {
        return "Descriptor loaded (add dataset files to preview)".to_string();
    };

    let backend = match open_dataset(&expanded[0], &resolved) {
        Ok(b) => b,
        Err(e) => return format!("Open error: {e}"),
    };
    let meta = backend.metadata();
    let (nx, ny) = meta.grid.dims();
    let grid_kind = if meta.grid.is_unstructured() {
        format!("Unstructured {} pts", meta.grid.point_count())
    } else {
        format!("Grid {nx}x{ny}")
    };
    let nt = meta.t_axis.as_ref().map_or(1, |a| a.len.max(1));
    let nz = meta.z_axis.as_ref().map_or(1, |a| a.len.max(1));
    let vars = meta.plottable_variable_names();
    let var_preview = if vars.is_empty() {
        "none (click Diagnose / TOML...)".to_string()
    } else {
        let head: Vec<&str> = vars.iter().take(5).map(String::as_str).collect();
        if vars.len() > 5 {
            format!("{}, +{} more", head.join(", "), vars.len() - 5)
        } else {
            head.join(", ")
        }
    };
    let warn_count = meta.diagnostics.unknown_count() + meta.diagnostics.mismatch_count();
    let mut out = format!(
        "{} file(s) · {grid_kind} · z={nz} · t={nt} · vars: {var_preview}",
        expanded.len()
    );
    if warn_count > 0 {
        let _ = write!(out, " · {warn_count} diagnostic notice(s)");
    }
    out
}

/// Run deep metadata audit and generate executable TOML even if 0 plottable variables are recognized.
pub fn diagnose_and_emit_toml_for_paths(
    paths: &[PathBuf],
    profile: Option<&str>,
    descriptor: Option<&Path>,
) -> Result<(String, String), String> {
    let resolver = DescriptorResolver::with_default_search_dirs();
    let (explicit_desc, cli_ds) = resolve_explicit_and_datasets(paths, descriptor);
    let overrides = CliOverrides {
        profile: profile.map(ToString::to_string),
        ..Default::default()
    };
    let resolved = resolver
        .resolve(explicit_desc.as_deref(), &overrides)
        .map_err(|e| format!("failed to resolve descriptor/profile: {e}"))?;

    let expanded = if !cli_ds.is_empty() {
        let pats: Vec<String> = cli_ds.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        expand_file_patterns(&pats, None).map_err(|e| format!("failed to resolve dataset paths: {e}"))?
    } else if let Some(files) = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.files.as_ref())
        .filter(|f| !f.is_empty())
    {
        expand_file_patterns(files, resolved.descriptor_dir.as_deref())
            .map_err(|e| format!("failed to resolve `[dataset].files`: {e}"))?
    } else {
        return Err("select a NetCDF or Zarr dataset first".to_string());
    };

    let backend = match open_datasets(&expanded, &resolved) {
        Ok(b) => b,
        Err(StorageError::GridMismatch(_)) => open_dataset(&expanded[0], &resolved)
            .map_err(|e| format!("failed to open '{}': {e}", expanded[0].display()))?,
        Err(e) => {
            return Err(format!(
                "failed to open '{}': {e}",
                expanded[0].display()
            ));
        }
    };

    let opts = DiagnoseOptions {
        sample_slices: true,
        max_sample_vars: 12,
        active_var: None,
        active_colormap: None,
        active_scale: None,
        source_paths: expanded,
        concat_axis: resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.concat_axis),
    };
    let diag = diagnose_dataset(backend.as_ref(), &resolved, &opts);
    Ok((diag.render_text_report(), diag.render_executable_toml()))
}
