// Layer 2 (storage): depends only on crate::descriptor.

pub mod cache;
pub mod diagnose;
pub mod domain;
pub mod memory_backend;
pub mod multifile;
#[cfg(feature = "netcdf-backend")]
pub mod netcdf_backend;
pub mod prefetch;
pub mod proj;
pub mod time;
#[cfg(feature = "zarr-backend")]
pub mod zarr_backend;

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::descriptor::{
    CalendarKind, DatasetFormat, LogicalAxis, MetadataDiagnostics, MetadataPriority,
    ResolvedDescriptor, VerticalDirection,
};

pub use cache::{CacheMetrics, CachedStorage};
pub use diagnose::{
    AxisDiagnosis, DatasetDiagnosis, DiagnoseOptions, DiagnosticCounts, GridDiagnosis,
    SampledSliceSummary, VariableDiagnosis, diagnose_dataset,
};
pub use domain::{
    CompassDir, GeoJumpTarget, HorizontalGrid, InterpMethod, PointRef, SampleKernel,
    SpatialDomain, TransectSample, haversine_km,
};
pub use memory_backend::{InMemoryBackend, InMemoryPointsBackend};
pub use multifile::{
    MultiFileBackend, expand_file_patterns, extract_short_file_labels,
    strip_windows_verbatim_prefix, strip_windows_verbatim_str,
};
#[cfg(feature = "netcdf-backend")]
pub use netcdf_backend::{NETCDF_FFI_LOCK, NetCdfBackend};
pub use prefetch::SlicePrefetcher;
pub use proj::{CfGridAttr, Ellipsoid, MapProjection, build_wrf_projection_grid};
pub use time::{CfDateTime, CfTimeSpec, TimeUnit};
#[cfg(feature = "zarr-backend")]
pub use zarr_backend::ZarrBackend;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("dataset path does not exist: '{0}'")]
    PathNotFound(PathBuf),

    #[error("unsupported or unrecognized dataset format for '{0}'")]
    UnsupportedFormat(PathBuf),

    #[error("backend feature '{feature}' is disabled at compile time")]
    BackendDisabled { feature: &'static str },

    #[error("variable '{0}' not found in dataset")]
    VariableNotFound(String),

    #[error("variable '{var}' does not have horizontal (y, x) dimensions for 2D slicing")]
    Not2DVariable { var: String },

    #[error("index {index} out of bounds for axis {axis:?} (length {len})")]
    IndexOutOfBounds {
        axis: LogicalAxis,
        index: usize,
        len: usize,
    },

    #[error("unsupported data type '{dtype}' for variable '{var}'")]
    UnsupportedDType { var: String, dtype: String },

    #[error("multi-file grid mismatch: {0}")]
    GridMismatch(String),

    #[error("backend I/O error: {0}")]
    Backend(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SliceKey {
    pub var: String,
    pub t: usize,
    pub z: usize,
    pub e: usize,
}

impl SliceKey {
    pub fn new(var: impl Into<String>, t: usize, z: usize, e: usize) -> Self {
        Self {
            var: var.into(),
            t,
            z,
            e,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceStats {
    pub min: f32,
    pub max: f32,
    pub mean: f32,
    pub valid_count: usize,
    pub nan_count: usize,
}

impl SliceStats {
    pub fn from_slice(data: &[f32]) -> Self {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0_f64;
        let mut valid_count = 0_usize;
        let mut nan_count = 0_usize;

        for &v in data {
            if v.is_finite() {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
                sum += f64::from(v);
                valid_count += 1;
            } else {
                nan_count += 1;
            }
        }

        if valid_count == 0 {
            Self {
                min: f32::NAN,
                max: f32::NAN,
                mean: f32::NAN,
                valid_count: 0,
                nan_count,
            }
        } else {
            Self {
                min,
                max,
                mean: (sum / (valid_count as f64)) as f32,
                valid_count,
                nan_count,
            }
        }
    }

    pub fn nan_percent(&self) -> f32 {
        let total = self.valid_count + self.nan_count;
        if total == 0 {
            0.0
        } else {
            (self.nan_count as f32) * 100.0 / (total as f32)
        }
    }
}

#[derive(Debug, Clone)]
pub struct Slice2D {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
    pub stats: SliceStats,
}

impl Slice2D {
    pub fn new(width: usize, height: usize, data: Vec<f32>) -> Self {
        debug_assert_eq!(data.len(), width * height);
        let stats = SliceStats::from_slice(&data);
        Self {
            width,
            height,
            data,
            stats,
        }
    }

    #[inline]
    pub fn get(&self, i: usize, j: usize) -> Option<f32> {
        if i < self.width && j < self.height {
            self.data.get(j * self.width + i).copied()
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct Profile1D {
    pub axis: LogicalAxis,
    pub coords: Vec<f64>,
    pub values: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct CoordAxis {
    pub name: String,
    pub logical: LogicalAxis,
    pub len: usize,
    pub values: Vec<f64>,
    pub labels: Option<Vec<String>>,
    pub dates: Option<Vec<CfDateTime>>,
    pub units: Option<String>,
    pub positive: Option<VerticalDirection>,
    pub calendar: Option<CalendarKind>,
}

impl CoordAxis {
    pub fn index_only(name: impl Into<String>, logical: LogicalAxis, len: usize) -> Self {
        Self {
            name: name.into(),
            logical,
            len,
            values: (0..len).map(|i| i as f64).collect(),
            labels: None,
            dates: None,
            units: None,
            positive: None,
            calendar: None,
        }
    }

    pub fn label_at(&self, index: usize) -> Option<&str> {
        self.labels.as_ref()?.get(index).map(String::as_str)
    }

    pub fn datetime_at(&self, index: usize) -> Option<CfDateTime> {
        if let Some(ref dates) = self.dates {
            return dates.get(index).copied();
        }
        let val = self.value_at(index)?;
        let spec = self.cf_time_spec()?;
        spec.decode(val)
    }

    pub fn nearest_index_for_datetime(&self, dt: CfDateTime) -> Option<usize> {
        if let Some(ref dates) = self.dates {
            if dates.is_empty() {
                return None;
            }
            let target = dt.ordinal_seconds();
            let pos = dates.partition_point(|d| d.ordinal_seconds() < target);
            let cand_a = pos.saturating_sub(1);
            let cand_b = pos.min(dates.len() - 1);
            let da = (dates[cand_a].ordinal_seconds() - target).abs();
            let db = (dates[cand_b].ordinal_seconds() - target).abs();
            return Some(if db <= da { cand_b } else { cand_a });
        }
        let spec = self.cf_time_spec()?;
        let target_val = spec.encode_clamped(dt)?;
        let mut best: Option<(usize, f64, f64)> = None;
        for (idx, &v) in self.values.iter().enumerate() {
            if !v.is_finite() {
                continue;
            }
            let dist = (v - target_val).abs();
            let replace = match best {
                None => true,
                Some((_, best_dist, best_v)) => {
                    let eps = best_dist.max(1.0) * 1e-9;
                    if dist + eps < best_dist {
                        true
                    } else if (dist - best_dist).abs() <= eps {
                        v >= target_val && best_v < target_val
                    } else {
                        false
                    }
                }
            };
            if replace {
                best = Some((idx, dist, v));
            }
        }
        best.map(|(idx, _, _)| idx)
    }

    pub fn nearest_index(&self, target: f64) -> Option<usize> {
        self.values
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .min_by(|(_, a), (_, b)| {
                let da = (*a - target).abs();
                let db = (*b - target).abs();
                da.total_cmp(&db)
            })
            .map(|(idx, _)| idx)
    }

    pub fn value_at(&self, index: usize) -> Option<f64> {
        self.values.get(index).copied()
    }

    pub fn cf_time_spec(&self) -> Option<CfTimeSpec> {
        if self.logical != LogicalAxis::T {
            return None;
        }
        let units = self.units.as_deref()?;
        CfTimeSpec::parse(units, self.calendar)
    }

    pub fn format_time_at(&self, index: usize) -> Option<String> {
        self.datetime_at(index).map(CfDateTime::format_compact)
    }

    pub fn nearest_index_for_query(&self, raw: &str) -> Result<usize, String> {
        let q_lower = raw.trim().to_ascii_lowercase();
        if let Some(ref labels) = self.labels
            && let Some(idx) = labels
                .iter()
                .position(|l| l.to_ascii_lowercase() == q_lower)
        {
            return Ok(idx);
        }
        if let Ok(num) = raw.parse::<f64>() {
            return self
                .nearest_index(num)
                .ok_or_else(|| format!("axis '{}' contains no finite values", self.name));
        }
        if self.logical == LogicalAxis::T
            && let Some(dt) = CfDateTime::parse_iso(raw)
        {
            if let Some(mut idx) = self.nearest_index_for_datetime(dt) {
                let date_only = !raw.trim().contains(['T', 't', ' ', ':', '_']);
                if date_only
                    && let Some(cur_dt) = self.datetime_at(idx)
                    && (cur_dt.year, cur_dt.month, cur_dt.day) != (dt.year, dt.month, dt.day)
                    && idx + 1 < self.len
                    && let Some(next_dt) = self.datetime_at(idx + 1)
                    && (next_dt.year, next_dt.month, next_dt.day) == (dt.year, dt.month, dt.day)
                {
                    idx += 1;
                }
                return Ok(idx);
            }
            return Err(format!(
                "cannot parse ISO timestamp '{raw}': time axis '{}' lacks CF 'since' units \
                 (specify `[axes.t].units` in a TOML descriptor or use '#<idx>')",
                self.name
            ));
        }
        if let Some(ref labels) = self.labels {
            if let Some(idx) = labels
                .iter()
                .position(|l| l.to_ascii_lowercase().starts_with(&q_lower))
            {
                return Ok(idx);
            }
            if let Some(idx) = labels
                .iter()
                .position(|l| l.to_ascii_lowercase().contains(&q_lower))
            {
                return Ok(idx);
            }
        }
        Err(format!(
            "invalid physical target '{raw}' for axis '{}' (use '#<idx>', numeric value, member label, or ISO YYYY-MM-DD[THH:MM])",
            self.name
        ))
    }
}

#[derive(Debug, Clone)]
pub struct VariableMeta {
    pub name: String,
    pub alias: Option<String>,
    pub long_name: Option<String>,
    pub units: Option<String>,
    pub dims: Vec<(String, usize)>,
    pub logical_axes: Vec<Option<LogicalAxis>>,
    pub is_coordinate: bool,
    pub fill_value: Option<f64>,
    pub missing_value: Option<f64>,
    pub scale_factor: f64,
    pub add_offset: f64,
    pub valid_min: Option<f64>,
    pub valid_max: Option<f64>,
    pub stagger_axis: Option<LogicalAxis>,
}

impl VariableMeta {
    pub fn axis_position(&self, axis: LogicalAxis) -> Option<(usize, usize)> {
        self.logical_axes
            .iter()
            .enumerate()
            .find_map(|(pos, a)| (*a == Some(axis)).then_some((pos, self.dims[pos].1)))
    }

    pub fn is_plottable_2d(&self) -> bool {
        !self.is_coordinate
            && self.axis_position(LogicalAxis::X).is_some()
            && self.axis_position(LogicalAxis::Y).is_some()
    }

    pub fn is_plottable_unstructured(&self) -> bool {
        !self.is_coordinate && self.axis_position(LogicalAxis::Point).is_some()
    }

    pub fn is_plottable(&self) -> bool {
        self.is_plottable_2d() || self.is_plottable_unstructured()
    }

    pub fn horizontal_dims(&self) -> Option<(usize, usize)> {
        if let (Some((_, nx)), Some((_, ny))) = (
            self.axis_position(LogicalAxis::X),
            self.axis_position(LogicalAxis::Y),
        ) {
            return Some((nx, ny));
        }
        if let Some((_, np)) = self.axis_position(LogicalAxis::Point) {
            return Some((np, 1));
        }
        None
    }

    pub fn matches_query(&self, query_lower: &str) -> bool {
        if self.name.to_ascii_lowercase().contains(query_lower) {
            return true;
        }
        if let Some(ref alias) = self.alias
            && alias.to_ascii_lowercase().contains(query_lower)
        {
            return true;
        }
        if let Some(ref long_name) = self.long_name
            && long_name.to_ascii_lowercase().contains(query_lower)
        {
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct GridProvenance {
    pub t_dim: Option<String>,
    pub z_dim: Option<String>,
    pub y_dim: Option<String>,
    pub x_dim: Option<String>,
    pub e_dim: Option<String>,
    pub p_dim: Option<String>,
    pub lon_var: Option<String>,
    pub lat_var: Option<String>,
    pub proj4: Option<String>,
    pub all_dims: Vec<(String, usize)>,
}

#[derive(Debug, Clone)]
pub struct DatasetMetadata {
    pub path: PathBuf,
    pub format: DatasetFormat,
    pub title: Option<String>,
    pub variables: Vec<VariableMeta>,
    pub grid: HorizontalGrid,
    pub grid_crs: Option<String>,
    pub grid_provenance: GridProvenance,
    pub t_axis: Option<CoordAxis>,
    pub z_axis: Option<CoordAxis>,
    pub e_axis: Option<CoordAxis>,
    pub diagnostics: MetadataDiagnostics,
}

impl DatasetMetadata {
    pub fn variable(&self, name_or_alias: &str) -> Option<&VariableMeta> {
        self.variables
            .iter()
            .find(|v| v.name == name_or_alias || v.alias.as_deref() == Some(name_or_alias))
    }

    pub fn plottable_variable_names(&self) -> Vec<String> {
        self.variables
            .iter()
            .filter(|v| v.is_plottable())
            .map(|v| v.name.clone())
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct SliceRequest {
    pub var: String,
    pub t: usize,
    pub z: usize,
    pub e: usize,
}

impl SliceRequest {
    pub fn new(var: impl Into<String>, t: usize, z: usize, e: usize) -> Self {
        Self {
            var: var.into(),
            t,
            z,
            e,
        }
    }

    pub fn to_key(&self) -> SliceKey {
        SliceKey::new(self.var.clone(), self.t, self.z, self.e)
    }
}

#[derive(Debug, Clone)]
pub struct TimeSeriesRequest {
    pub var: String,
    pub z: usize,
    pub e: usize,
    pub i: usize,
    pub j: usize,
}

#[derive(Debug, Clone)]
pub struct XSecRequest {
    pub var: String,
    pub t: usize,
    pub e: usize,
    pub fixed_axis: LogicalAxis,
    pub fixed_index: usize,
}

pub trait StorageBackend: Send + Sync {
    fn metadata(&self) -> &DatasetMetadata;

    fn source_path_at(&self, _t: usize, _e: usize) -> Option<PathBuf> {
        let p = &self.metadata().path;
        p.exists().then(|| p.clone())
    }

    fn all_source_paths(&self) -> Vec<PathBuf> {
        self.source_path_at(0, 0).into_iter().collect()
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError>;

    fn read_time_series(&self, req: &TimeSeriesRequest) -> Result<Profile1D, StorageError> {
        let meta = self.metadata();
        let t_len = meta.t_axis.as_ref().map_or(1, |a| a.len);
        let coords = meta
            .t_axis
            .as_ref()
            .map_or_else(|| vec![0.0], |a| a.values.clone());
        let mut values = Vec::with_capacity(t_len);
        for t in 0..t_len {
            let slice = self.read_slice_2d(&SliceRequest::new(req.var.clone(), t, req.z, req.e))?;
            values.push(slice.get(req.i, req.j).unwrap_or(f32::NAN));
        }
        Ok(Profile1D {
            axis: LogicalAxis::T,
            coords,
            values,
        })
    }

    fn read_xsec(&self, req: &XSecRequest) -> Result<Slice2D, StorageError> {
        let meta = self.metadata();
        let z_len = meta.z_axis.as_ref().map_or(1, |a| a.len);
        let var_meta = meta
            .variable(&req.var)
            .ok_or_else(|| StorageError::VariableNotFound(req.var.clone()))?;
        let (nx, ny) = var_meta
            .horizontal_dims()
            .ok_or_else(|| StorageError::Not2DVariable {
                var: req.var.clone(),
            })?;

        let width = match req.fixed_axis {
            LogicalAxis::Y => nx,
            LogicalAxis::X => ny,
            other => {
                return Err(StorageError::Backend(format!(
                    "cross-section fixed_axis must be X or Y, got {other:?}"
                )));
            }
        };

        let mut data = Vec::with_capacity(z_len * width);
        for z in 0..z_len {
            let slice = self.read_slice_2d(&SliceRequest::new(req.var.clone(), req.t, z, req.e))?;
            match req.fixed_axis {
                LogicalAxis::Y => {
                    for i in 0..nx {
                        data.push(slice.get(i, req.fixed_index).unwrap_or(f32::NAN));
                    }
                }
                LogicalAxis::X => {
                    for j in 0..ny {
                        data.push(slice.get(req.fixed_index, j).unwrap_or(f32::NAN));
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(Slice2D::new(width, z_len, data))
    }
}

pub fn open_datasets(
    paths: &[PathBuf],
    resolved: &ResolvedDescriptor,
) -> Result<Box<dyn StorageBackend>, StorageError> {
    match paths {
        [] => Err(StorageError::Backend(
            "no dataset path provided".to_string(),
        )),
        [single] => open_dataset(single, resolved),
        many => {
            let multi = MultiFileBackend::open(many.to_vec(), resolved)?;
            Ok(Box::new(multi))
        }
    }
}

pub fn open_dataset(
    path: &Path,
    resolved: &ResolvedDescriptor,
) -> Result<Box<dyn StorageBackend>, StorageError> {
    if !path.exists() {
        return Err(StorageError::PathNotFound(path.to_path_buf()));
    }

    let format = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.format)
        .filter(|f| *f != DatasetFormat::Auto)
        .unwrap_or_else(|| detect_format(path));

    match format {
        DatasetFormat::Netcdf => {
            #[cfg(feature = "netcdf-backend")]
            {
                let backend = NetCdfBackend::open(path, resolved)?;
                Ok(Box::new(backend))
            }
            #[cfg(not(feature = "netcdf-backend"))]
            {
                Err(StorageError::BackendDisabled {
                    feature: "netcdf-backend",
                })
            }
        }
        DatasetFormat::Zarr => {
            #[cfg(feature = "zarr-backend")]
            {
                let backend = ZarrBackend::open(path, resolved)?;
                Ok(Box::new(backend))
            }
            #[cfg(not(feature = "zarr-backend"))]
            {
                Err(StorageError::BackendDisabled {
                    feature: "zarr-backend",
                })
            }
        }
        DatasetFormat::Memory => Ok(Box::new(InMemoryBackend::demo())),
        DatasetFormat::Auto => Err(StorageError::UnsupportedFormat(path.to_path_buf())),
    }
}

fn detect_format(path: &Path) -> DatasetFormat {
    if path.is_dir()
        && (path.join("zarr.json").exists()
            || path.join(".zgroup").exists()
            || path.join(".zmetadata").exists()
            || path.join(".zarray").exists()
            || path.extension().and_then(|e| e.to_str()) == Some("zarr"))
    {
        return DatasetFormat::Zarr;
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("nc" | "nc4" | "nc3" | "cdf" | "h5" | "hdf5") => DatasetFormat::Netcdf,
        Some("zarr") => DatasetFormat::Zarr,
        _ => DatasetFormat::Auto,
    }
}

pub(crate) fn resolve_logical_axis(
    dim_name: &str,
    resolved: &ResolvedDescriptor,
    diagnostics: &mut MetadataDiagnostics,
) -> Option<LogicalAxis> {
    if let Some(ref axes) = resolved.descriptor.axes {
        let explicit = if axes.t.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::T)
        } else if axes.z.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::Z)
        } else if axes.y.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::Y)
        } else if axes.x.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::X)
        } else if axes.e.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::E)
        } else if axes.p.as_ref().and_then(|a| a.dim.as_ref()).is_some_and(|d| d.matches(dim_name)) {
            Some(LogicalAxis::Point)
        } else {
            None
        };
        if let Some(axis) = explicit {
            diagnostics.record(
                format!("dim.{dim_name}"),
                MetadataPriority::OverlayDescriptor,
                format!("mapped to logical axis {} via TOML descriptor", axis.as_str()),
            );
            return Some(axis);
        }
    }

    let lower = dim_name.to_ascii_lowercase();
    let inferred = match lower.as_str() {
        "t" | "nt" | "time" | "valid_time" | "step" | "forecast_time" => Some(LogicalAxis::T),
        "z" | "nz" | "lev" | "level" | "plev" | "isobaricinhpa" | "bottom_top"
        | "bottom_top_stag" | "height" | "depth" | "pressure" => Some(LogicalAxis::Z),
        "y" | "ny" | "yc" | "lat" | "latitude" | "south_north" | "south_north_stag" | "rlat"
        | "nj" => Some(LogicalAxis::Y),
        "x" | "nx" | "xc" | "lon" | "longitude" | "west_east" | "west_east_stag" | "rlon"
        | "ni" => Some(LogicalAxis::X),
        "e" | "ens" | "ensemble" | "member" | "number" | "realization" => Some(LogicalAxis::E),
        "p" | "point" | "points" | "ncol" | "ncells" | "ncell" | "station" | "stations" | "obs" => {
            Some(LogicalAxis::Point)
        }
        _ => None,
    };

    if let Some(axis) = inferred {
        diagnostics.record(
            format!("dim.{dim_name}"),
            MetadataPriority::MinimalInference,
            format!("mapped to logical axis {}", axis.as_str()),
        );
    }
    inferred
}

pub(crate) fn is_coord_variable_name(name: &str, resolved: &ResolvedDescriptor) -> bool {
    if let Some(explicit) = resolved
        .descriptor
        .variables
        .get(name)
        .and_then(|v| v.is_coordinate)
    {
        return explicit;
    }
    if let Some(ref g) = resolved.descriptor.grid
        && (g.lon_var.as_deref() == Some(name)
            || g.lat_var.as_deref() == Some(name)
            || g.crs_var.as_deref() == Some(name)
            || g.id_var.as_deref() == Some(name))
    {
        return true;
    }
    if let Some(ref a) = resolved.descriptor.axes
        && (a.t.as_ref().and_then(|s| s.coord.as_deref()) == Some(name)
            || a.z.as_ref().and_then(|s| s.coord.as_deref()) == Some(name)
            || a.y.as_ref().and_then(|s| s.coord.as_deref()) == Some(name)
            || a.x.as_ref().and_then(|s| s.coord.as_deref()) == Some(name)
            || a.e.as_ref().and_then(|s| s.coord.as_deref()) == Some(name)
            || a.p.as_ref().and_then(|s| s.coord.as_deref()) == Some(name))
    {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "lon"
            | "longitude"
            | "lat"
            | "latitude"
            | "loncell"
            | "latcell"
            | "clon"
            | "clat"
            | "xlong"
            | "xlat"
            | "nav_lon"
            | "nav_lat"
            | "station_id"
            | "station_name"
            | "stn_id"
            | "stn_name"
    )
}

pub(crate) fn validate_explicit_dim_mappings(
    all_dims: &[(String, usize)],
    resolved: &ResolvedDescriptor,
    diagnostics: &mut MetadataDiagnostics,
) {
    let has_direct_overlay = resolved
        .diagnostics
        .applied_sources
        .iter()
        .any(|(f, p, _)| f == "descriptor" && *p == MetadataPriority::OverlayDescriptor)
        || resolved
            .diagnostics
            .applied_sources
            .iter()
            .any(|(f, p, _)| f.starts_with("axes.") && *p == MetadataPriority::Cli);
    if !has_direct_overlay {
        return;
    }
    let Some(ref axes) = resolved.descriptor.axes else {
        return;
    };
    let dim_list: String = all_dims
        .iter()
        .map(|(n, l)| format!("{n}({l})"))
        .collect::<Vec<_>>()
        .join(", ");

    let has_inherited_profile = resolved
        .diagnostics
        .applied_sources
        .iter()
        .any(|(f, p, _)| f == "descriptor" && *p == MetadataPriority::InheritedProfile);

    let checks: [(&str, Option<&crate::descriptor::DimSpec>, bool); 6] = [
        ("axes.t.dim", axes.t.as_ref().and_then(|a| a.dim.as_ref()), false),
        ("axes.z.dim", axes.z.as_ref().and_then(|a| a.dim.as_ref()), false),
        ("axes.y.dim", axes.y.as_ref().and_then(|a| a.dim.as_ref()), true),
        ("axes.x.dim", axes.x.as_ref().and_then(|a| a.dim.as_ref()), true),
        ("axes.e.dim", axes.e.as_ref().and_then(|a| a.dim.as_ref()), false),
        ("axes.p.dim", axes.p.as_ref().and_then(|a| a.dim.as_ref()), true),
    ];
    for (field, spec_opt, is_horizontal) in checks {
        if has_inherited_profile && !is_horizontal {
            continue;
        }
        let Some(spec) = spec_opt else {
            continue;
        };
        let any_matched = spec
            .names()
            .iter()
            .any(|d| all_dims.iter().any(|(fnm, _)| fnm == d));
        if !any_matched && !all_dims.is_empty() {
            let requested = spec.names().join(", ");
            diagnostics.record_mismatch(
                field,
                format!("mapped dimension '{requested}' not found in dataset"),
                format!("{field} = \"{requested}\""),
                format!("available dimensions: [{dim_list}]"),
                Some(format!(
                    "update {field} to match an actual dimension name from [{dim_list}]"
                )),
            );
        }
    }
}

pub(crate) fn has_direct_overlay_only(resolved: &ResolvedDescriptor) -> bool {
    let has_direct = resolved
        .diagnostics
        .applied_sources
        .iter()
        .any(|(f, p, _)| f == "descriptor" && *p == MetadataPriority::OverlayDescriptor);
    let has_inherited = resolved
        .diagnostics
        .applied_sources
        .iter()
        .any(|(f, p, _)| f == "descriptor" && *p == MetadataPriority::InheritedProfile);
    has_direct && !has_inherited
}

pub(crate) fn decode_numeric_coded_axis(vals: &[f64], fmt: &str) -> Option<Vec<CfDateTime>> {
    if vals.is_empty() {
        return None;
    }
    vals.iter()
        .map(|&v| CfDateTime::parse_numeric_coded(v, fmt))
        .collect()
}

pub(crate) fn transpose_2d_f64(values: Vec<f64>, nx: usize, ny: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; nx * ny];
    for i in 0..nx {
        for j in 0..ny {
            out[j * nx + i] = values[i * ny + j];
        }
    }
    out
}

pub(crate) fn unpack_and_mask_f64(raw: &[f64], meta: &VariableMeta) -> Vec<f32> {
    let mut out = Vec::with_capacity(raw.len());
    for &v in raw {
        if !v.is_finite() {
            out.push(f32::NAN);
            continue;
        }
        if let Some(fv) = meta.fill_value
            && is_missing_match(v, fv)
        {
            out.push(f32::NAN);
            continue;
        }
        if let Some(mv) = meta.missing_value
            && is_missing_match(v, mv)
        {
            out.push(f32::NAN);
            continue;
        }
        let unpacked = v * meta.scale_factor + meta.add_offset;
        if let Some(vmin) = meta.valid_min
            && unpacked < vmin
        {
            out.push(f32::NAN);
            continue;
        }
        if let Some(vmax) = meta.valid_max
            && unpacked > vmax
        {
            out.push(f32::NAN);
            continue;
        }
        out.push(unpacked as f32);
    }
    out
}

#[inline]
fn is_missing_match(val: f64, sentinel: f64) -> bool {
    if sentinel.is_nan() {
        val.is_nan()
    } else {
        (val - sentinel).abs() <= sentinel.abs().max(1.0) * 1e-6
    }
}

pub(crate) fn resolve_grid_from_descriptor_or_proj(
    resolved: &ResolvedDescriptor,
    file_1d_xy: Option<(Vec<f64>, f64, Vec<f64>, f64)>,
    diagnostics: &mut MetadataDiagnostics,
) -> Option<(HorizontalGrid, Option<String>)> {
    let explicit_proj = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.proj.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(ref griddes) = resolved.griddes {
        if let Some((width, height, lon, lat)) = griddes.curvilinear_lon_lat() {
            diagnostics.record(
                "grid",
                MetadataPriority::OverlayDescriptor,
                format!("curvilinear {width}x{height} lon/lat from griddes"),
            );
            return Some((
                HorizontalGrid::Curvilinear2D {
                    width,
                    height,
                    lon,
                    lat,
                },
                None,
            ));
        }
        if let Some((lon, lat)) = griddes.unstructured_lon_lat() {
            diagnostics.record(
                "grid",
                MetadataPriority::OverlayDescriptor,
                format!("unstructured {} pts lon/lat from griddes", lon.len()),
            );
            return Some((
                HorizontalGrid::Unstructured1D {
                    lon,
                    lat,
                    ids: None,
                },
                None,
            ));
        }

        let proj_str = explicit_proj
            .map(ToString::to_string)
            .or_else(|| griddes.effective_proj_string());

        if (griddes.is_projected() || explicit_proj.is_some())
            && let Some(ref ps) = proj_str
        {
            match MapProjection::parse_proj4(ps) {
                Ok(proj) => {
                    let xy_src = griddes
                        .axis_coords_1d()
                        .map(|(xs, ys)| {
                            (xs, griddes.x_scale_to_meters(), ys, griddes.y_scale_to_meters())
                        })
                        .or(file_1d_xy);
                    if let Some((xs, x_scale, ys, y_scale)) = xy_src {
                        let grid = proj.materialize_grid(&xs, &ys, x_scale, y_scale);
                        let crs = proj.summary().to_string();
                        diagnostics.record(
                            "grid.proj",
                            MetadataPriority::OverlayDescriptor,
                            format!("projected via {crs}"),
                        );
                        return Some((grid, Some(crs)));
                    }
                    diagnostics.warn(format!(
                        "grid.proj '{ps}' specified, but neither griddes nor file provided 1D (x, y) axis coordinates"
                    ));
                }
                Err(err) => {
                    diagnostics.warn(format!("invalid griddes/grid PROJ '{ps}': {err}"));
                }
            }
        }

        if let Some((lon, lat)) = griddes.regular_lon_lat() {
            diagnostics.record(
                "grid",
                MetadataPriority::OverlayDescriptor,
                "regular lon/lat from griddes",
            );
            return Some((HorizontalGrid::Regular2D { lon, lat }, Some("longlat".to_string())));
        }
    } else if let Some(ps) = explicit_proj {
        match MapProjection::parse_proj4(ps) {
            Ok(proj) => {
                if let Some((xs, x_scale, ys, y_scale)) = file_1d_xy {
                    let grid = proj.materialize_grid(&xs, &ys, x_scale, y_scale);
                    let crs = proj.summary().to_string();
                    diagnostics.record(
                        "grid.proj",
                        MetadataPriority::OverlayDescriptor,
                        format!("projected file 1D (x, y) via {crs}"),
                    );
                    return Some((grid, Some(crs)));
                }
                diagnostics.warn(format!(
                    "grid.proj '{ps}' specified, but dataset lacks 1D projected (x, y) coordinate arrays"
                ));
            }
            Err(err) => {
                diagnostics.warn(format!("invalid grid.proj '{ps}': {err}"));
            }
        }
    }

    None
}

pub(crate) fn coord_units_scale_to_meters(units: Option<&str>) -> f64 {
    let Some(u) = units else {
        return 1.0;
    };
    let ul = u.trim().to_ascii_lowercase();
    if ul == "km" || ul.starts_with("kilometer") || ul.starts_with("kilometre") {
        1000.0
    } else {
        1.0
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn is_1d_geographic_lonlat(
    x_name: &str,
    y_name: &str,
    x_units: Option<&str>,
    y_units: Option<&str>,
    x_std_name: Option<&str>,
    y_std_name: Option<&str>,
    xs: &[f64],
    ys: &[f64],
    explicit_user_mapped: bool,
    has_geographic_crs: bool,
) -> bool {
    if xs.len() < 2 || ys.len() < 2 {
        return false;
    }
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut x_fin = 0usize;
    for &v in xs {
        if v.is_finite() {
            if !(-720.0..=720.0).contains(&v) {
                return false;
            }
            x_min = x_min.min(v);
            x_max = x_max.max(v);
            x_fin += 1;
        }
    }
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut y_fin = 0usize;
    for &v in ys {
        if v.is_finite() {
            if !(-90.05..=90.05).contains(&v) {
                return false;
            }
            y_min = y_min.min(v);
            y_max = y_max.max(v);
            y_fin += 1;
        }
    }
    if x_fin < 2 || y_fin < 2 || (x_max - x_min) > 365.0 {
        return false;
    }
    if has_geographic_crs || explicit_user_mapped {
        return true;
    }

    for sn in [x_std_name, y_std_name].into_iter().flatten() {
        let sl = sn.trim().to_ascii_lowercase();
        if sl.contains("projection_")
            || sl == "grid_longitude"
            || sl == "grid_latitude"
            || sl == "grid_x_coordinate"
            || sl == "grid_y_coordinate"
        {
            return false;
        }
    }
    for u in [x_units, y_units].into_iter().flatten() {
        let ul = u.trim().to_ascii_lowercase();
        if !ul.is_empty() && !ul.contains("deg") {
            return false;
        }
    }

    let xl = x_name.trim().to_ascii_lowercase();
    let yl = y_name.trim().to_ascii_lowercase();
    if xl == "rlon" || yl == "rlat" {
        return false;
    }

    let x_name_geo = matches!(xl.as_str(), "lon" | "longitude" | "lons" | "xlon" | "nav_lon")
        || xl.starts_with("lon_")
        || xl.ends_with("_lon");
    let y_name_geo = matches!(yl.as_str(), "lat" | "latitude" | "lats" | "ylat" | "nav_lat")
        || yl.starts_with("lat_")
        || yl.ends_with("_lat");
    let x_attr_geo = x_units.is_some_and(|u| u.to_ascii_lowercase().contains("deg"))
        || x_std_name.is_some_and(|s| s.trim().eq_ignore_ascii_case("longitude"));
    let y_attr_geo = y_units.is_some_and(|u| u.to_ascii_lowercase().contains("deg"))
        || y_std_name.is_some_and(|s| s.trim().eq_ignore_ascii_case("latitude"));

    (x_name_geo || x_attr_geo) && (y_name_geo || y_attr_geo)
}

pub(crate) fn canonicalize_yx(
    values: Vec<f32>,
    nx: usize,
    ny: usize,
    y_before_x: bool,
) -> Slice2D {
    if y_before_x {
        Slice2D::new(nx, ny, values)
    } else {
        let mut transposed = vec![f32::NAN; nx * ny];
        for i in 0..nx {
            for j in 0..ny {
                transposed[j * nx + i] = values[i * ny + j];
            }
        }
        Slice2D::new(nx, ny, transposed)
    }
}
