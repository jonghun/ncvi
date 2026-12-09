use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lru::LruCache;

use crate::descriptor::ResolvedDescriptor;
use crate::storage::{
    CachedStorage, DatasetMetadata, PointRef, StorageError, expand_file_patterns,
    extract_short_file_labels, open_dataset, open_datasets,
};
use crate::vim_state::{ActiveField, BufferEntry, GridCursor, StatusLevel, ViewerState};

use super::external_io::expand_path_arg;

const MAX_OPEN_BUFFERS: usize = 16;

fn format_dims_summary(meta: &DatasetMetadata) -> String {
    let (nx, ny) = meta.grid.dims();
    let nt = meta.t_axis.as_ref().map_or(1, |a| a.len.max(1));
    let nz = meta.z_axis.as_ref().map_or(1, |a| a.len.max(1));
    if meta.grid.is_unstructured() {
        if nz > 1 {
            format!("{}pts, z={nz}, t={nt}", meta.grid.point_count())
        } else {
            format!("{}pts, t={nt}", meta.grid.point_count())
        }
    } else if nz > 1 {
        format!("{nx}x{ny}, z={nz}, t={nt}")
    } else {
        format!("{nx}x{ny}, t={nt}")
    }
}

pub struct BufferManager {
    entries: Vec<BufferEntry>,
    resolved: ResolvedDescriptor,
    cache_slices: usize,
    open_buffers: LruCache<usize, Arc<CachedStorage>>,
}

impl BufferManager {
    pub fn new(
        paths: Vec<PathBuf>,
        resolved: ResolvedDescriptor,
        cache_slices: usize,
    ) -> Self {
        let labels = extract_short_file_labels(&paths);
        let entries: Vec<BufferEntry> = paths
            .into_iter()
            .zip(labels)
            .enumerate()
            .map(|(index, (path, label))| BufferEntry {
                index,
                label,
                path,
                dims_summary: None,
            })
            .collect();
        let cap = NonZeroUsize::new(MAX_OPEN_BUFFERS).expect("cap >= 1");
        Self {
            entries,
            resolved,
            cache_slices,
            open_buffers: LruCache::new(cap),
        }
    }

    pub fn entries(&self) -> &[BufferEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn open_buffer(&mut self, index: usize) -> Result<Arc<CachedStorage>, String> {
        if let Some(cached) = self.open_buffers.get(&index) {
            return Ok(Arc::clone(cached));
        }
        let path = self
            .entries
            .get(index)
            .map(|e| e.path.clone())
            .ok_or_else(|| format!("buffer index {index} out of range"))?;
        let backend = open_dataset(&path, &self.resolved)
            .map_err(|e| format!("failed to open buffer '{}' ({e})", path.display()))?;
        let storage = Arc::new(CachedStorage::new(backend, self.cache_slices));
        let summary = format_dims_summary(storage.metadata());
        if let Some(entry) = self.entries.get_mut(index) {
            entry.dims_summary = Some(summary);
        }
        self.open_buffers.put(index, Arc::clone(&storage));
        Ok(storage)
    }

    pub fn invalidate(&mut self, index: usize) {
        self.open_buffers.pop(&index);
    }

    pub fn seed_open(&mut self, index: usize, storage: Arc<CachedStorage>) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.dims_summary = Some(format_dims_summary(storage.metadata()));
        }
        self.open_buffers.put(index, storage);
    }

    pub fn add_or_find_buffer(&mut self, path: PathBuf) -> usize {
        let canon = path.canonicalize().unwrap_or_else(|_| path.clone());
        if let Some(existing) = self.entries.iter().position(|e| {
            e.path == path || e.path.canonicalize().ok().as_ref() == Some(&canon)
        }) {
            return existing;
        }
        let idx = self.entries.len();
        self.entries.push(BufferEntry {
            index: idx,
            label: path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("buf")
                .to_string(),
            path,
            dims_summary: None,
        });
        let all_paths: Vec<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        let labels = extract_short_file_labels(&all_paths);
        for (entry, lbl) in self.entries.iter_mut().zip(labels) {
            entry.label = lbl;
        }
        idx
    }
}

pub fn switch_buffer_session(
    mgr: &mut BufferManager,
    target_idx: usize,
    storage: &mut Arc<CachedStorage>,
    state: &mut ViewerState,
    resolved: &ResolvedDescriptor,
) -> Result<(), String> {
    let prev_meta = storage.metadata().clone();
    let prev_buf = state.active_buffer;
    let prev_pt = if state.is_unstructured {
        PointRef::Point(state.cursor.i)
    } else {
        PointRef::Grid {
            i: state.cursor.i,
            j: state.cursor.j,
        }
    };
    let prev_lonlat = prev_meta.grid.lon_lat_of(prev_pt);
    let prev_dt = prev_meta
        .t_axis
        .as_ref()
        .and_then(|a| a.datetime_at(state.t_index));
    let prev_z_val = prev_meta
        .z_axis
        .as_ref()
        .and_then(|a| a.value_at(state.z_index));

    let prev_field = state.active_field.clone();
    let prev_scale = state.scale;
    let prev_aspect = state.aspect_mode;
    let prev_coast = state.coastline_mode;
    let prev_grid = state.show_graticule;
    let prev_interp = state.interp_method;
    let prev_psize = state.point_size;
    let prev_diff = state.step_diff_mode;
    let prev_fps = state.playback_fps;
    let prev_layout = state.layout.clone();
    let prev_focus = state.focused_pane;
    let prev_split_ratio = state.split_ratio;
    let prev_info_panel = state.info_panel.clone();
    let prev_text_row = state.text_scroll_row;
    let prev_text_col = state.text_scroll_col;
    let prev_history = state.cmd_history.clone();
    let prev_alt = state.alt_buffer;

    let next_storage = mgr.open_buffer(target_idx)?;
    let next_meta = next_storage.metadata();
    let mut next_state =
        ViewerState::from_metadata(next_meta, resolved.descriptor.defaults.as_ref());

    let next_alt = if target_idx != prev_buf {
        Some(prev_buf)
    } else {
        prev_alt
    };
    next_state.set_buffers(mgr.entries().to_vec(), target_idx, next_alt);

    next_state.scale.colormap = prev_scale.colormap;
    if prev_scale.locked {
        next_state.scale.locked = true;
        next_state.scale.vmin = prev_scale.vmin;
        next_state.scale.vmax = prev_scale.vmax;
    }
    next_state.aspect_mode = prev_aspect;
    next_state.coastline_mode = prev_coast;
    next_state.show_graticule = prev_grid;
    next_state.interp_method = prev_interp;
    next_state.point_size = prev_psize;
    next_state.step_diff_mode = prev_diff;
    next_state.playback_fps = prev_fps;
    next_state.layout = prev_layout;
    next_state.focused_pane = prev_focus;
    next_state.split_ratio = prev_split_ratio;
    next_state.cmd_history = prev_history;
    if matches!(
        next_state.layout.secondary(),
        Some(crate::vim_state::SecondaryPane::Text)
    ) {
        if let Some(panel) = prev_info_panel {
            if panel.title.starts_with("BUFFERS (:ls") {
                next_state.info_panel = Some(next_state.build_buffer_list_panel());
            } else {
                next_state.info_panel = Some(panel);
            }
            next_state.text_scroll_row = prev_text_row;
            next_state.text_scroll_col = prev_text_col;
        } else {
            next_state.close_split();
        }
    }

    match prev_field {
        ActiveField::Variable(ref name) => {
            if let Some(pos) = next_state.var_names.iter().position(|n| n == name) {
                next_state.var_index = pos;
                next_state.active_field = ActiveField::Variable(name.clone());
            }
        }
        ActiveField::Expression { ref source, ref ast } => {
            let all_exist = ast
                .referenced_vars()
                .iter()
                .all(|v| next_meta.variable(v).is_some_and(|m| m.is_plottable()));
            if all_exist {
                next_state.active_field = ActiveField::Expression {
                    source: source.clone(),
                    ast: ast.clone(),
                };
            }
        }
    }

    if let Some((lon, lat)) = prev_lonlat
        && let Some(pt) = next_meta.grid.nearest_point(lon, lat)
    {
        next_state.cursor = match pt {
            PointRef::Grid { i, j } => GridCursor { i, j },
            PointRef::Point(idx) => GridCursor { i: idx, j: 0 },
        };
    }

    if let Some(dt) = prev_dt
        && let Some(ti) = next_meta
            .t_axis
            .as_ref()
            .and_then(|a| a.nearest_index_for_datetime(dt))
    {
        next_state.t_index = ti;
    }

    if let Some(zv) = prev_z_val
        && let Some(zi) = next_meta
            .z_axis
            .as_ref()
            .and_then(|a| a.nearest_index(zv))
    {
        next_state.z_index = zi;
    }

    let lbl = mgr
        .entries()
        .get(target_idx)
        .map(|e| e.label.as_str())
        .unwrap_or("buffer");
    let dims = mgr
        .entries()
        .get(target_idx)
        .and_then(|e| e.dims_summary.as_deref())
        .unwrap_or("");
    next_state.set_status(
        StatusLevel::Info,
        format!(
            "Buffer {}/{}: {lbl} ({dims}) — :ls to list, :bn/:bp or )/( to switch",
            target_idx + 1,
            mgr.len()
        ),
    );

    *storage = next_storage;
    *state = next_state;
    Ok(())
}

pub fn edit_dataset_session(
    path_arg: Option<&str>,
    force: bool,
    buffer_manager: &mut Option<BufferManager>,
    storage: &mut Arc<CachedStorage>,
    state: &mut ViewerState,
    resolved: &ResolvedDescriptor,
    cache_slices: usize,
) -> Result<(), String> {
    let Some(raw) = path_arg else {
        if let Some(mgr) = buffer_manager.as_mut() {
            let cur = state.active_buffer;
            mgr.invalidate(cur);
            switch_buffer_session(mgr, cur, storage, state, resolved)?;
            let lbl = mgr
                .entries()
                .get(cur)
                .map(|e| e.label.as_str())
                .unwrap_or("buffer");
            state.set_status(StatusLevel::Info, format!("Reloaded '{lbl}' from disk"));
            return Ok(());
        }
        let paths = storage.all_source_paths();
        if paths.is_empty() {
            storage.clear_cache();
            state.set_status(
                StatusLevel::Info,
                "Cleared slice cache (in-memory demo dataset)",
            );
            return Ok(());
        }
        let backend = open_datasets(&paths, resolved)
            .map_err(|e| format!("failed to reload dataset: {e}"))?;
        let fresh = Arc::new(CachedStorage::new(backend, cache_slices));
        let mut next_state =
            ViewerState::from_metadata(fresh.metadata(), resolved.descriptor.defaults.as_ref());
        carry_over_view_state(state, &mut next_state, storage.metadata(), fresh.metadata());
        next_state.set_status(
            StatusLevel::Info,
            format!("Reloaded {} from disk", fresh.metadata().path.display()),
        );
        *storage = fresh;
        *state = next_state;
        return Ok(());
    };

    let expanded_str = expand_path_arg(raw, storage, state)?;
    let has_glob = expanded_str.contains(['*', '?', '[']);
    let resolved_input = if !has_glob && !Path::new(&expanded_str).exists() {
        if let Some(cur_file) = storage.source_path_at(state.t_index, state.e_index)
            && let Some(dir) = cur_file.parent()
            && dir.join(&expanded_str).exists()
        {
            dir.join(&expanded_str).to_string_lossy().into_owned()
        } else {
            expanded_str
        }
    } else {
        expanded_str
    };

    let paths = expand_file_patterns(&[resolved_input], None)
        .map_err(|e| format!(":e failed to resolve '{raw}': {e}"))?;
    if paths.is_empty() {
        return Err(format!(":e matched no files for '{raw}'"));
    }

    open_resolved_paths(&paths, force, buffer_manager, storage, state, resolved, cache_slices)
}

pub fn open_resolved_paths(
    paths: &[PathBuf],
    force: bool,
    buffer_manager: &mut Option<BufferManager>,
    storage: &mut Arc<CachedStorage>,
    state: &mut ViewerState,
    resolved: &ResolvedDescriptor,
    cache_slices: usize,
) -> Result<(), String> {
    let from_demo = storage.all_source_paths().is_empty();
    if paths.len() == 1
        && paths[0]
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
    {
        let resolver = crate::descriptor::DescriptorResolver::with_default_search_dirs();
        let toml_resolved = resolver
            .resolve(Some(&paths[0]), &crate::descriptor::CliOverrides::default())
            .map_err(|e| format!("failed to load TOML descriptor '{}': {e}", paths[0].display()))?;
        let files = toml_resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.files.as_ref())
            .filter(|f| !f.is_empty())
            .ok_or_else(|| {
                format!(
                    "TOML descriptor '{}' has no `[dataset].files` entries",
                    paths[0].display()
                )
            })?;
        let data_paths = expand_file_patterns(files, toml_resolved.descriptor_dir.as_deref())
            .map_err(|e| format!("failed to resolve `[dataset].files`: {e}"))?;
        let backend = open_datasets(&data_paths, &toml_resolved)
            .map_err(|e| format!("failed to open dataset from '{}': {e}", paths[0].display()))?;
        let fresh = Arc::new(CachedStorage::new(backend, cache_slices));
        let mut next_state = ViewerState::from_metadata(
            fresh.metadata(),
            toml_resolved.descriptor.defaults.as_ref(),
        );
        if !from_demo {
            carry_over_view_state(state, &mut next_state, storage.metadata(), fresh.metadata());
        }
        next_state.set_status(
            StatusLevel::Info,
            format!("Opened descriptor {}", paths[0].display()),
        );
        *buffer_manager = None;
        *storage = fresh;
        *state = next_state;
        return Ok(());
    }

    if paths.len() == 1 {
        let target_path = paths[0].clone();
        if from_demo {
            let mut mgr = BufferManager::new(vec![target_path], resolved.clone(), cache_slices);
            let next_storage = mgr.open_buffer(0)?;
            let mut next_state = ViewerState::from_metadata(
                next_storage.metadata(),
                resolved.descriptor.defaults.as_ref(),
            );
            next_state.set_buffers(mgr.entries().to_vec(), 0, None);
            *buffer_manager = Some(mgr);
            *storage = next_storage;
            *state = next_state;
            return Ok(());
        }
        if buffer_manager.is_none() {
            let cur_paths = storage.all_source_paths();
            if cur_paths.len() == 1 {
                let mut mgr = BufferManager::new(cur_paths, resolved.clone(), cache_slices);
                mgr.seed_open(0, Arc::clone(storage));
                state.set_buffers(mgr.entries().to_vec(), 0, None);
                *buffer_manager = Some(mgr);
            } else {
                let mgr = BufferManager::new(Vec::new(), resolved.clone(), cache_slices);
                *buffer_manager = Some(mgr);
            }
        }
        let mgr = buffer_manager.as_mut().expect("initialized");
        let target_idx = mgr.add_or_find_buffer(target_path);
        if force || target_idx == state.active_buffer {
            mgr.invalidate(target_idx);
        }
        switch_buffer_session(mgr, target_idx, storage, state, resolved)?;
        return Ok(());
    }

    match open_datasets(paths, resolved) {
        Ok(backend) => {
            let fresh = Arc::new(CachedStorage::new(backend, cache_slices));
            let mut next_state =
                ViewerState::from_metadata(fresh.metadata(), resolved.descriptor.defaults.as_ref());
            if !from_demo {
                carry_over_view_state(state, &mut next_state, storage.metadata(), fresh.metadata());
            }
            next_state.set_status(
                StatusLevel::Info,
                format!(
                    "Opened {} files ({})",
                    paths.len(),
                    fresh.metadata().path.display()
                ),
            );
            *buffer_manager = None;
            *storage = fresh;
            *state = next_state;
            Ok(())
        }
        Err(StorageError::GridMismatch(_)) => {
            let mut mgr = BufferManager::new(paths.to_vec(), resolved.clone(), cache_slices);
            switch_buffer_session(&mut mgr, 0, storage, state, resolved)?;
            *buffer_manager = Some(mgr);
            Ok(())
        }
        Err(err) => Err(format!("failed to open '{}': {err}", paths[0].display())),
    }
}

fn carry_over_view_state(
    prev: &ViewerState,
    next: &mut ViewerState,
    prev_meta: &DatasetMetadata,
    next_meta: &DatasetMetadata,
) {
    next.scale.colormap = prev.scale.colormap;
    if prev.scale.locked {
        next.scale.locked = true;
        next.scale.vmin = prev.scale.vmin;
        next.scale.vmax = prev.scale.vmax;
    }
    next.aspect_mode = prev.aspect_mode;
    next.coastline_mode = prev.coastline_mode;
    next.show_graticule = prev.show_graticule;
    next.interp_method = prev.interp_method;
    next.point_size = prev.point_size;
    next.step_diff_mode = prev.step_diff_mode;
    next.playback_fps = prev.playback_fps;
    next.cmd_history = prev.cmd_history.clone();

    if let ActiveField::Variable(ref v) = prev.active_field
        && let Some(pos) = next.var_names.iter().position(|n| n == v)
    {
        next.var_index = pos;
        next.active_field = ActiveField::Variable(v.clone());
    }
    let prev_pt = if prev.is_unstructured {
        PointRef::Point(prev.cursor.i)
    } else {
        PointRef::Grid {
            i: prev.cursor.i,
            j: prev.cursor.j,
        }
    };
    if let Some((lon, lat)) = prev_meta.grid.lon_lat_of(prev_pt)
        && let Some(pt) = next_meta.grid.nearest_point(lon, lat)
    {
        next.cursor = match pt {
            PointRef::Grid { i, j } => GridCursor { i, j },
            PointRef::Point(idx) => GridCursor { i: idx, j: 0 },
        };
    }
    if let Some(dt) = prev_meta
        .t_axis
        .as_ref()
        .and_then(|a| a.datetime_at(prev.t_index))
        && let Some(ti) = next_meta
            .t_axis
            .as_ref()
            .and_then(|a| a.nearest_index_for_datetime(dt))
    {
        next.t_index = ti;
    }
}
