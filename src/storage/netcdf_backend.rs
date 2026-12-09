use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;

use netcdf::types::{FloatType, IntType, NcVariableType};
use netcdf::{AttributeValue, File, NcTypeDescriptor, Variable};

#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NcChar(pub u8);

unsafe impl NcTypeDescriptor for NcChar {
    fn type_descriptor() -> NcVariableType {
        NcVariableType::Char
    }
}

use crate::descriptor::{
    CalendarKind, DatasetFormat, LogicalAxis, MetadataPriority, ResolvedDescriptor,
    VerticalDirection,
};

use super::{
    CfDateTime, CfGridAttr, CfTimeSpec, CoordAxis, DatasetMetadata, GridProvenance, HorizontalGrid,
    MapProjection, Slice2D, SliceRequest, StorageBackend, StorageError, TimeUnit, VariableMeta,
    build_wrf_projection_grid, canonicalize_yx, coord_units_scale_to_meters,
    decode_numeric_coded_axis, has_direct_overlay_only, is_1d_geographic_lonlat,
    is_coord_variable_name, resolve_grid_from_descriptor_or_proj, resolve_logical_axis,
    transpose_2d_f64, unpack_and_mask_f64, validate_explicit_dim_mappings,
};

// Serializes all libnetcdf/libhdf5 C FFI calls; libhdf5 is not thread-safe across handles.
pub static NETCDF_FFI_LOCK: Mutex<()> = Mutex::new(());

pub struct NetCdfBackend {
    file: Mutex<Option<File>>,
    metadata: DatasetMetadata,
}

impl NetCdfBackend {
    pub fn open(path: &Path, resolved: &ResolvedDescriptor) -> Result<Self, StorageError> {
        let _ffi = NETCDF_FFI_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let file = netcdf::open(path).map_err(|e| StorageError::Backend(e.to_string()))?;
        let metadata = build_netcdf_metadata(path, &file, resolved)?;
        Ok(Self {
            file: Mutex::new(Some(file)),
            metadata,
        })
    }
}

impl Drop for NetCdfBackend {
    fn drop(&mut self) {
        let _ffi = NETCDF_FFI_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Ok(mut guard) = self.file.lock() {
            drop(guard.take());
        }
    }
}

impl StorageBackend for NetCdfBackend {
    fn metadata(&self) -> &DatasetMetadata {
        &self.metadata
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError> {
        let var_meta = self
            .metadata
            .variable(&req.var)
            .ok_or_else(|| StorageError::VariableNotFound(req.var.clone()))?;

        let is_unstructured = var_meta.is_plottable_unstructured() && !var_meta.is_plottable_2d();
        let (nx, ny, y_before_x) = if is_unstructured {
            let (_, np) = var_meta
                .axis_position(LogicalAxis::Point)
                .ok_or_else(|| StorageError::Not2DVariable {
                    var: var_meta.name.clone(),
                })?;
            (np, 1, true)
        } else {
            let (x_pos, nx) = var_meta
                .axis_position(LogicalAxis::X)
                .ok_or_else(|| StorageError::Not2DVariable {
                    var: var_meta.name.clone(),
                })?;
            let (y_pos, ny) = var_meta
                .axis_position(LogicalAxis::Y)
                .ok_or_else(|| StorageError::Not2DVariable {
                    var: var_meta.name.clone(),
                })?;
            (nx, ny, y_pos < x_pos)
        };

        let mut extents: Vec<Range<usize>> = Vec::with_capacity(var_meta.dims.len());
        for (pos, (_, len)) in var_meta.dims.iter().enumerate() {
            match var_meta.logical_axes[pos] {
                Some(LogicalAxis::X) | Some(LogicalAxis::Y) => extents.push(0..*len),
                Some(LogicalAxis::T) => {
                    if req.t >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::T,
                            index: req.t,
                            len: *len,
                        });
                    }
                    extents.push(req.t..(req.t + 1));
                }
                Some(LogicalAxis::Z) => {
                    if req.z >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::Z,
                            index: req.z,
                            len: *len,
                        });
                    }
                    extents.push(req.z..(req.z + 1));
                }
                Some(LogicalAxis::E) => {
                    if req.e >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::E,
                            index: req.e,
                            len: *len,
                        });
                    }
                    extents.push(req.e..(req.e + 1));
                }
                Some(LogicalAxis::Point) => extents.push(0..*len),
                None => extents.push(0..1.min(*len)),
            }
        }

        let _ffi = NETCDF_FFI_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let guard = self
            .file
            .lock()
            .map_err(|_| StorageError::Backend("netcdf file mutex poisoned".to_string()))?;
        let file = guard
            .as_ref()
            .ok_or_else(|| StorageError::Backend("netcdf file already closed".to_string()))?;
        let var = file
            .variable(&var_meta.name)
            .ok_or_else(|| StorageError::VariableNotFound(var_meta.name.clone()))?;

        let raw_f64 = read_var_extents_as_f64(&var, &extents)?;
        let unpacked = unpack_and_mask_f64(&raw_f64, var_meta);
        Ok(canonicalize_yx(unpacked, nx, ny, y_before_x))
    }
}

fn build_netcdf_metadata(
    path: &Path,
    file: &File,
    resolved: &ResolvedDescriptor,
) -> Result<DatasetMetadata, StorageError> {
    let mut diagnostics = resolved.diagnostics.clone();

    let title = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.title.clone())
        .or_else(|| {
            file.attribute("title")
                .or_else(|| file.attribute("TITLE"))
                .and_then(|a| a.value().ok())
                .and_then(attr_to_string)
        });

    let mut variables = Vec::new();
    let mut t_dim_info: Option<(String, usize)> = None;
    let mut z_dim_info: Option<(String, usize)> = None;
    let mut e_dim_info: Option<(String, usize)> = None;
    let mut x_dim_info: Option<(String, usize)> = None;
    let mut y_dim_info: Option<(String, usize)> = None;
    let mut p_dim_info: Option<(String, usize)> = None;

    for var in file.variables() {
        let name = var.name();
        let dims: Vec<(String, usize)> = var
            .dimensions()
            .iter()
            .map(|d| (d.name(), d.len()))
            .collect();

        let var_override = resolved.descriptor.variables.get(&name);

        let logical_axes: Vec<Option<LogicalAxis>> = if let Some(explicit_dims) =
            var_override.and_then(|o| o.dims.as_ref())
            && explicit_dims.len() == dims.len()
        {
            explicit_dims.iter().copied().map(Some).collect()
        } else {
            dims.iter()
                .map(|(dim_name, _)| resolve_logical_axis(dim_name, resolved, &mut diagnostics))
                .collect()
        };

        for ((dim_name, dim_len), axis) in dims.iter().zip(logical_axes.iter()) {
            match axis {
                Some(LogicalAxis::T) if t_dim_info.is_none() => {
                    t_dim_info = Some((dim_name.clone(), *dim_len))
                }
                Some(LogicalAxis::Z) if z_dim_info.is_none() => {
                    z_dim_info = Some((dim_name.clone(), *dim_len))
                }
                Some(LogicalAxis::E) if e_dim_info.is_none() => {
                    e_dim_info = Some((dim_name.clone(), *dim_len))
                }
                Some(LogicalAxis::X) if x_dim_info.is_none() => {
                    x_dim_info = Some((dim_name.clone(), *dim_len))
                }
                Some(LogicalAxis::Y) if y_dim_info.is_none() => {
                    y_dim_info = Some((dim_name.clone(), *dim_len))
                }
                Some(LogicalAxis::Point) if p_dim_info.is_none() => {
                    p_dim_info = Some((dim_name.clone(), *dim_len))
                }
                _ => {}
            }
        }

        let fill_value = var_override
            .and_then(|o| o.fill_value)
            .or_else(|| read_attr_f64(&var, "_FillValue"));
        let missing_value = var_override
            .and_then(|o| o.missing_value)
            .or_else(|| read_attr_f64(&var, "missing_value"));
        let scale_factor = var_override
            .and_then(|o| o.scale_factor)
            .or_else(|| read_attr_f64(&var, "scale_factor"))
            .unwrap_or(1.0);
        let add_offset = var_override
            .and_then(|o| o.add_offset)
            .or_else(|| read_attr_f64(&var, "add_offset"))
            .unwrap_or(0.0);

        let units = var_override
            .and_then(|o| o.units.clone())
            .or_else(|| read_attr_string(&var, "units"))
            .or_else(|| read_attr_string(&var, "unit"));
        let long_name = var_override
            .and_then(|o| o.long_name.clone())
            .or_else(|| read_attr_string(&var, "long_name"))
            .or_else(|| read_attr_string(&var, "standard_name"))
            .or_else(|| read_attr_string(&var, "desc"))
            .or_else(|| read_attr_string(&var, "description"));

        let is_coordinate = is_coord_variable_name(&name, resolved);
        variables.push(VariableMeta {
            name,
            alias: var_override.and_then(|o| o.alias.clone()),
            long_name,
            units,
            dims,
            logical_axes,
            is_coordinate,
            fill_value,
            missing_value,
            scale_factor,
            add_offset,
            valid_min: var_override.and_then(|o| o.valid_min),
            valid_max: var_override.and_then(|o| o.valid_max),
            stagger_axis: var_override.and_then(|o| o.stagger_axis),
        });
    }

    let mut provenance = GridProvenance {
        t_dim: t_dim_info.as_ref().map(|(n, _)| n.clone()),
        z_dim: z_dim_info.as_ref().map(|(n, _)| n.clone()),
        y_dim: y_dim_info.as_ref().map(|(n, _)| n.clone()),
        x_dim: x_dim_info.as_ref().map(|(n, _)| n.clone()),
        e_dim: e_dim_info.as_ref().map(|(n, _)| n.clone()),
        p_dim: p_dim_info.as_ref().map(|(n, _)| n.clone()),
        all_dims: file.dimensions().map(|d| (d.name(), d.len())).collect(),
        ..Default::default()
    };
    validate_explicit_dim_mappings(&provenance.all_dims, resolved, &mut diagnostics);

    let t_axis = t_dim_info.map(|(dim_name, len)| {
        let t_spec = resolved.descriptor.axes.as_ref().and_then(|a| a.t.as_ref());
        let explicit_coord = t_spec.and_then(|t| t.coord.as_deref());
        let coord_name = explicit_coord.unwrap_or(&dim_name);
        let time_fmt = t_spec.and_then(|t| t.time_format.as_deref());
        let mut axis = read_1d_coord_axis(
            file,
            coord_name,
            explicit_coord,
            &dim_name,
            LogicalAxis::T,
            len,
            time_fmt,
            resolved,
            &mut diagnostics,
        );
        if let Some(t_spec) = t_spec {
            if let Some(cal) = t_spec.calendar {
                axis.calendar = Some(cal);
            }
            if let Some(ref u) = t_spec.units {
                axis.units = Some(u.clone());
            }
        }
        if axis.dates.is_none() && axis.cf_time_spec().is_none() {
            let fmt_hint = time_fmt.map(ToString::to_string).or_else(|| {
                axis.units
                    .as_deref()
                    .filter(|u| CfDateTime::is_coded_time_format(u))
                    .map(ToString::to_string)
            });
            if let Some(ref fmt) = fmt_hint
                && let Some(dts) = decode_numeric_coded_axis(&axis.values, fmt)
            {
                axis.values = dts.iter().map(|d| d.approx_days()).collect();
                axis.dates = Some(dts);
                if axis.units.is_none() {
                    axis.units = Some(format!("coded:{fmt}"));
                }
                diagnostics.record(
                    "axis.t",
                    MetadataPriority::OverlayDescriptor,
                    format!("decoded numeric timestamps via format '{fmt}'"),
                );
            }
        }
        axis
    })
    .or_else(|| read_global_snapshot_time_axis(file, &mut diagnostics));

    if let Some(ref ta) = t_axis
        && ta.cf_time_spec().is_none()
        && ta.dates.is_none()
    {
        diagnostics.record_unknown(
            "axes.t.units",
            format!(
                "time axis '{}' has no parseable CF '<unit> since <origin>' units (falling back to numeric/index stepping)",
                ta.name
            ),
            Some("set [axes.t].units = \"hours since YYYY-MM-DD 00:00:00\" or [axes.t].time_format = \"yyyymmdd\" in a TOML descriptor".to_string()),
        );
    }

    let z_axis = z_dim_info.map(|(dim_name, len)| {
        let z_spec = resolved.descriptor.axes.as_ref().and_then(|a| a.z.as_ref());
        let explicit_coord = z_spec.and_then(|z| z.coord.as_deref());
        let coord_name = explicit_coord.unwrap_or(&dim_name);
        let mut axis = read_1d_coord_axis(
            file,
            coord_name,
            explicit_coord,
            &dim_name,
            LogicalAxis::Z,
            len,
            None,
            resolved,
            &mut diagnostics,
        );
        if let Some(z_spec) = z_spec {
            if let Some(pos) = z_spec.positive {
                axis.positive = Some(pos);
            }
            if let Some(ref u) = z_spec.units {
                axis.units = Some(u.clone());
            }
        }
        axis
    });

    let e_axis = e_dim_info.map(|(dim_name, len)| {
        let e_spec = resolved.descriptor.axes.as_ref().and_then(|a| a.e.as_ref());
        let explicit_coord = e_spec.and_then(|e| e.coord.as_deref());
        let coord_name = explicit_coord.unwrap_or(&dim_name);
        read_1d_coord_axis(
            file,
            coord_name,
            explicit_coord,
            &dim_name,
            LogicalAxis::E,
            len,
            None,
            resolved,
            &mut diagnostics,
        )
    });

    let (grid, grid_crs) = build_horizontal_grid(
        file,
        resolved,
        x_dim_info,
        y_dim_info,
        p_dim_info,
        &mut provenance,
        &mut diagnostics,
    );

    Ok(DatasetMetadata {
        path: path.to_path_buf(),
        format: DatasetFormat::Netcdf,
        title,
        variables,
        grid,
        grid_crs,
        grid_provenance: provenance,
        t_axis,
        z_axis,
        e_axis,
        diagnostics,
    })
}

fn build_horizontal_grid(
    file: &File,
    resolved: &ResolvedDescriptor,
    x_dim_info: Option<(String, usize)>,
    y_dim_info: Option<(String, usize)>,
    p_dim_info: Option<(String, usize)>,
    provenance: &mut GridProvenance,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> (HorizontalGrid, Option<String>) {
    let explicit_lon_var = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.lon_var.clone())
        .or_else(|| {
            resolved
                .descriptor
                .axes
                .as_ref()
                .and_then(|a| a.x.as_ref())
                .and_then(|x| x.coord.clone())
        });
    let explicit_lat_var = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.lat_var.clone())
        .or_else(|| {
            resolved
                .descriptor
                .axes
                .as_ref()
                .and_then(|a| a.y.as_ref())
                .and_then(|y| y.coord.clone())
        });

    if has_direct_overlay_only(resolved) {
        for (field, var_opt) in [
            ("grid.lon_var", explicit_lon_var.as_deref()),
            ("grid.lat_var", explicit_lat_var.as_deref()),
        ] {
            if let Some(vn) = var_opt
                && file.variable(vn).is_none()
            {
                let cands: Vec<String> = file
                    .variables()
                    .filter(|v| matches!(v.dimensions().len(), 1..=3))
                    .take(10)
                    .map(|v| v.name())
                    .collect();
                diagnostics.record_mismatch(
                    field,
                    format!("mapped coordinate variable '{vn}' not found in NetCDF file"),
                    format!("{field} = \"{vn}\""),
                    format!("candidate variables: [{}]", cands.join(", ")),
                    Some(format!("update {field} to match an actual coordinate variable name")),
                );
            }
        }
    }

    let lon_var_name = explicit_lon_var
        .clone()
        .or_else(|| x_dim_info.as_ref().map(|(n, _)| n.clone()));

    let lat_var_name = explicit_lat_var
        .clone()
        .or_else(|| y_dim_info.as_ref().map(|(n, _)| n.clone()));

    let explicit_is_multidim = explicit_lon_var
        .as_deref()
        .and_then(|n| file.variable(n))
        .is_some_and(|v| v.dimensions().len() >= 2)
        || explicit_lat_var
            .as_deref()
            .and_then(|n| file.variable(n))
            .is_some_and(|v| v.dimensions().len() >= 2);

    let file_1d_xy_named = if explicit_is_multidim {
        None
    } else {
        read_netcdf_1d_xy_named(
            file,
            lon_var_name.as_deref(),
            lat_var_name.as_deref(),
            x_dim_info.as_ref().map(|(_, n)| *n),
            y_dim_info.as_ref().map(|(_, n)| *n),
        )
    };
    let file_1d_xy = file_1d_xy_named
        .as_ref()
        .map(|(_, _, xs, x_scale, ys, y_scale)| (xs.clone(), *x_scale, ys.clone(), *y_scale));

    let explicit_proj = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.proj.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if resolved.griddes.is_none()
        && file_1d_xy.is_none()
        && let Some(ps) = explicit_proj
        && let (Some((_, nx)), Some((_, ny))) = (x_dim_info.as_ref(), y_dim_info.as_ref())
        && let Some((proj, grid, raw_proj)) =
            try_global_proj_grid(file, *nx, *ny, Some(ps), diagnostics)
    {
        let crs = proj.summary().to_string();
        provenance.proj4 = Some(raw_proj);
        diagnostics.record(
            "grid.proj",
            MetadataPriority::OverlayDescriptor,
            format!("projected spacing-synthesized grid via {crs}"),
        );
        return (grid, Some(crs));
    }
    if let Some(res) = resolve_grid_from_descriptor_or_proj(resolved, file_1d_xy.clone(), diagnostics)
    {
        if let Some(ps) = explicit_proj {
            provenance.proj4 = Some(ps.to_string());
        }
        if let Some((ref xn, ref yn, ..)) = file_1d_xy_named {
            provenance.lon_var = Some(xn.clone());
            provenance.lat_var = Some(yn.clone());
        }
        return res;
    }

    if (x_dim_info.is_none() || y_dim_info.is_none())
        && let Some((_, np)) = p_dim_info
    {
        let lon_candidates = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lon_var.clone())
            .into_iter()
            .chain(["lon", "longitude", "lonCell", "clon", "XLONG"].into_iter().map(String::from));
        let lat_candidates = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lat_var.clone())
            .into_iter()
            .chain(["lat", "latitude", "latCell", "clat", "XLAT"].into_iter().map(String::from));

        let lon_var = lon_candidates.filter_map(|n| file.variable(&n)).find(|v| {
            v.dimensions().len() == 1 && v.dimensions()[0].len() == np
        });
        let lat_var = lat_candidates.filter_map(|n| file.variable(&n)).find(|v| {
            v.dimensions().len() == 1 && v.dimensions()[0].len() == np
        });

        if let (Some(lv), Some(av)) = (lon_var, lat_var)
            && let (Ok(lon), Ok(lat)) = (read_var_1d_as_f64(&lv, np), read_var_1d_as_f64(&av, np))
        {
            provenance.lon_var = Some(lv.name());
            provenance.lat_var = Some(av.name());
            let ids = read_netcdf_unstructured_ids(file, resolved, np, diagnostics);
            return (
                HorizontalGrid::Unstructured1D { lon, lat, ids },
                Some("longlat".to_string()),
            );
        }
        diagnostics.record_unknown(
            "grid",
            "unstructured point dimension found, but no 1D lon/lat coordinate variables matched (falling back to index-only)",
            Some("set [grid].lon_var and [grid].lat_var in a TOML descriptor".to_string()),
        );
        return (
            HorizontalGrid::IndexOnly2D {
                width: np,
                height: 1,
            },
            None,
        );
    }

    let (cf_proj, cf_first_pt, cf_raw_proj4) =
        match detect_netcdf_cf_projection(file, resolved, diagnostics) {
            Some((p, pt, raw)) => (Some(p), pt, raw),
            None => (None, None, None),
        };

    let curv_lon_candidates = lon_var_name
        .iter()
        .cloned()
        .chain(["XLONG", "lon", "longitude", "nav_lon"].into_iter().map(String::from));
    let curv_lat_candidates = lat_var_name
        .iter()
        .cloned()
        .chain(["XLAT", "lat", "latitude", "nav_lat"].into_iter().map(String::from));

    if let (Some(lon_var), Some(lat_var)) = (
        curv_lon_candidates
            .filter_map(|n| file.variable(&n))
            .find(|v| matches!(v.dimensions().len(), 2 | 3)),
        curv_lat_candidates
            .filter_map(|n| file.variable(&n))
            .find(|v| matches!(v.dimensions().len(), 2 | 3)),
    ) {
        let lon_ndims = lon_var.dimensions().len();
        let lat_ndims = lat_var.dimensions().len();
        if lon_ndims == 2 && lat_ndims == 2 {
            let d0 = lon_var.dimensions()[0].name();
            let d1 = lon_var.dimensions()[1].name();
            let n0 = lon_var.dimensions()[0].len();
            let n1 = lon_var.dimensions()[1].len();
            let y_before_x = !is_xy_transposed(
                &d0,
                &d1,
                n0,
                n1,
                x_dim_info.as_ref(),
                y_dim_info.as_ref(),
                resolved,
            );
            if let (Ok(raw_lon), Ok(raw_lat)) = (
                read_var_extents_as_f64(&lon_var, &[0..n0, 0..n1]),
                read_var_extents_as_f64(&lat_var, &[0..n0, 0..n1]),
            ) {
                let (nx, ny, lon, lat) = if y_before_x {
                    (n1, n0, raw_lon, raw_lat)
                } else {
                    diagnostics.record(
                        "grid",
                        MetadataPriority::FileMetadata,
                        format!(
                            "transposed [x, y] curvilinear coordinates ({}/{}) into canonical [y, x] ({n0}x{n1})",
                            lon_var.name(),
                            lat_var.name()
                        ),
                    );
                    (
                        n0,
                        n1,
                        transpose_2d_f64(raw_lon, n0, n1),
                        transpose_2d_f64(raw_lat, n0, n1),
                    )
                };
                provenance.lon_var = Some(lon_var.name());
                provenance.lat_var = Some(lat_var.name());
                provenance.proj4 = cf_raw_proj4.clone();
                let crs = cf_proj
                    .map(|p| p.summary().to_string())
                    .or_else(|| {
                        try_wrf_global_projection(file, 1, 1)
                            .map(|(p, _)| p.summary().to_string())
                    });
                return (
                    HorizontalGrid::Curvilinear2D {
                        width: nx,
                        height: ny,
                        lon,
                        lat,
                    },
                    crs,
                );
            }
        } else if lon_ndims == 3 && lat_ndims == 3 {
            let d1 = lon_var.dimensions()[1].name();
            let d2 = lon_var.dimensions()[2].name();
            let n1 = lon_var.dimensions()[1].len();
            let n2 = lon_var.dimensions()[2].len();
            let y_before_x = !is_xy_transposed(
                &d1,
                &d2,
                n1,
                n2,
                x_dim_info.as_ref(),
                y_dim_info.as_ref(),
                resolved,
            );
            if let (Ok(raw_lon), Ok(raw_lat)) = (
                read_var_extents_as_f64(&lon_var, &[0..1, 0..n1, 0..n2]),
                read_var_extents_as_f64(&lat_var, &[0..1, 0..n1, 0..n2]),
            ) {
                let (nx, ny, lon, lat) = if y_before_x {
                    (n2, n1, raw_lon, raw_lat)
                } else {
                    (
                        n1,
                        n2,
                        transpose_2d_f64(raw_lon, n1, n2),
                        transpose_2d_f64(raw_lat, n1, n2),
                    )
                };
                provenance.lon_var = Some(lon_var.name());
                provenance.lat_var = Some(lat_var.name());
                provenance.proj4 = cf_raw_proj4.clone();
                let crs = cf_proj
                    .map(|p| p.summary().to_string())
                    .or_else(|| {
                        try_wrf_global_projection(file, 1, 1)
                            .map(|(p, _)| p.summary().to_string())
                    });
                diagnostics.record(
                    "grid",
                    MetadataPriority::FileMetadata,
                    format!(
                        "3D curvilinear {}x{} slice t=0 ({}/{})",
                        nx,
                        ny,
                        lon_var.name(),
                        lat_var.name()
                    ),
                );
                return (
                    HorizontalGrid::Curvilinear2D {
                        width: nx,
                        height: ny,
                        lon,
                        lat,
                    },
                    crs,
                );
            }
        }
    }

    if let (Some(proj), Some((xs, x_scale, ys, y_scale))) = (cf_proj.as_ref(), file_1d_xy.as_ref())
        && !proj.is_geographic()
    {
        if let Some((ref xn, ref yn, ..)) = file_1d_xy_named {
            provenance.lon_var = Some(xn.clone());
            provenance.lat_var = Some(yn.clone());
        }
        provenance.proj4 = cf_raw_proj4.clone();
        let grid = if let Some((lo1, la1)) = cf_first_pt
            && !xs.is_empty()
            && !ys.is_empty()
            && let Some((x_exp, y_exp)) = proj.forward(lo1, la1)
        {
            let x0_cur = xs[0] * *x_scale;
            let y0_cur = ys[0] * *y_scale;
            let dx_step = xs
                .windows(2)
                .next()
                .map_or(1000.0, |w| ((w[1] - w[0]) * *x_scale).abs())
                .max(1.0);
            let dy_step = ys
                .windows(2)
                .next()
                .map_or(1000.0, |w| ((w[1] - w[0]) * *y_scale).abs())
                .max(1.0);
            let dx_shift = x_exp - x0_cur;
            let dy_shift = y_exp - y0_cur;
            if dx_shift.abs() > 2.0 * dx_step || dy_shift.abs() > 2.0 * dy_step {
                let xs_adj: Vec<f64> = xs.iter().map(|&v| v * *x_scale + dx_shift).collect();
                let ys_adj: Vec<f64> = ys.iter().map(|&v| v * *y_scale + dy_shift).collect();
                let dx_km = dx_shift * proj.proj_to_meter() / 1000.0;
                let dy_km = dy_shift * proj.proj_to_meter() / 1000.0;
                let inv_raw = proj
                    .inverse(x0_cur, y0_cur)
                    .map(|(lo, la)| format!("({lo:.3}°E, {la:.3}°N)"))
                    .unwrap_or_else(|| format!("x[0]={x0_cur:.1}, y[0]={y0_cur:.1}"));
                diagnostics.record_mismatch(
                    "grid.proj",
                    format!(
                        "CF grid_mapping first grid point ({lo1:.3}°E, {la1:.3}°N) disagrees with x[0]/y[0] by ({dx_km:+.1} km, {dy_km:+.1} km) — re-anchored projected (x, y) to grid_mapping first point"
                    ),
                    format!("grid_mapping first point = ({lo1:.3}°E, {la1:.3}°N)"),
                    format!("proj(x[0], y[0]) = {inv_raw} (shift {dx_km:+.1} km, {dy_km:+.1} km)"),
                    Some("re-anchored automatically; verify domain bounds or override [grid].proj / griddes_file if parent-grid coordinates were intended".to_string()),
                );
                proj.materialize_grid(&xs_adj, &ys_adj, 1.0, 1.0)
            } else {
                proj.materialize_grid(xs, ys, *x_scale, *y_scale)
            }
        } else {
            proj.materialize_grid(xs, ys, *x_scale, *y_scale)
        };
        let crs = proj.summary().to_string();
        diagnostics.record(
            "grid.cf_grid_mapping",
            MetadataPriority::FileMetadata,
            format!("projected 1D (x, y) via {crs}"),
        );
        return (grid, Some(crs));
    }

    if let Some((xn, yn, lon, _, lat, _)) = file_1d_xy_named {
        let x_units = file
            .variable(&xn)
            .and_then(|v| read_attr_string(&v, "units"));
        let y_units = file
            .variable(&yn)
            .and_then(|v| read_attr_string(&v, "units"));
        let x_std = file
            .variable(&xn)
            .and_then(|v| read_attr_string(&v, "standard_name"));
        let y_std = file
            .variable(&yn)
            .and_then(|v| read_attr_string(&v, "standard_name"));
        let user_mapped = explicit_lon_var.is_some() || explicit_lat_var.is_some();
        let has_geo_crs = cf_proj.as_ref().is_some_and(|p| p.is_geographic());
        if is_1d_geographic_lonlat(
            &xn,
            &yn,
            x_units.as_deref(),
            y_units.as_deref(),
            x_std.as_deref(),
            y_std.as_deref(),
            &lon,
            &lat,
            user_mapped,
            has_geo_crs,
        ) {
            provenance.lon_var = Some(xn);
            provenance.lat_var = Some(yn);
            return (
                HorizontalGrid::Regular2D { lon, lat },
                cf_proj
                    .map(|p| p.summary().to_string())
                    .or_else(|| Some("longlat".to_string())),
            );
        }
    }

    if let (Some((_, nx)), Some((_, ny))) = (x_dim_info.as_ref(), y_dim_info.as_ref())
        && let Some((proj, grid)) = try_wrf_global_projection(file, *nx, *ny)
    {
        let crs = proj.summary().to_string();
        diagnostics.record(
            "grid.wrf_attrs",
            MetadataPriority::FileMetadata,
            format!("synthesized WRF projected grid via {crs}"),
        );
        return (grid, Some(crs));
    }

    if let (Some((_, nx)), Some((_, ny))) = (x_dim_info.as_ref(), y_dim_info.as_ref())
        && let Some((proj, grid, raw_proj)) =
            try_global_proj_grid(file, *nx, *ny, None, diagnostics)
    {
        let crs = proj.summary().to_string();
        provenance.proj4 = Some(raw_proj);
        diagnostics.record(
            "grid.global_proj",
            MetadataPriority::FileMetadata,
            format!("synthesized projected grid from global attributes via {crs}"),
        );
        return (grid, Some(crs));
    }

    let width = x_dim_info.map_or(0, |(_, n)| n);
    let height = y_dim_info.map_or(0, |(_, n)| n);
    diagnostics.record_unknown(
        "grid",
        format!("no 1D/2D lon/lat coordinates or map projection found (falling back to index-only {width}x{height})"),
        Some("specify [grid].lon_var/[grid].lat_var, [grid].proj, or [grid].griddes_file in a TOML descriptor".to_string()),
    );
    (HorizontalGrid::IndexOnly2D { width, height }, None)
}

type Netcdf1dXy = (String, String, Vec<f64>, f64, Vec<f64>, f64);

fn read_netcdf_1d_xy_named(
    file: &File,
    lon_name: Option<&str>,
    lat_name: Option<&str>,
    expected_nx: Option<usize>,
    expected_ny: Option<usize>,
) -> Option<Netcdf1dXy> {
    let x_var = lon_name
        .into_iter()
        .chain(["x", "xc", "lon", "longitude", "rlon"])
        .filter_map(|n| file.variable(n))
        .find(|v| {
            v.dimensions().len() == 1
                && expected_nx.is_none_or(|nx| v.dimensions()[0].len() == nx)
        })?;
    let y_var = lat_name
        .into_iter()
        .chain(["y", "yc", "lat", "latitude", "rlat"])
        .filter_map(|n| file.variable(n))
        .find(|v| {
            v.dimensions().len() == 1
                && expected_ny.is_none_or(|ny| v.dimensions()[0].len() == ny)
        })?;
    let nx = x_var.dimensions()[0].len();
    let ny = y_var.dimensions()[0].len();
    let xs = read_var_1d_as_f64(&x_var, nx).ok()?;
    let ys = read_var_1d_as_f64(&y_var, ny).ok()?;
    let x_scale = coord_units_scale_to_meters(read_attr_string(&x_var, "units").as_deref());
    let y_scale = coord_units_scale_to_meters(read_attr_string(&y_var, "units").as_deref());
    Some((x_var.name(), y_var.name(), xs, x_scale, ys, y_scale))
}

fn is_xy_transposed(
    d0: &str,
    d1: &str,
    n0: usize,
    n1: usize,
    x_dim_info: Option<&(String, usize)>,
    y_dim_info: Option<&(String, usize)>,
    resolved: &ResolvedDescriptor,
) -> bool {
    let mut dummy = crate::descriptor::MetadataDiagnostics::default();
    let a0 = resolve_logical_axis(d0, resolved, &mut dummy);
    let a1 = resolve_logical_axis(d1, resolved, &mut dummy);
    if a0 == Some(LogicalAxis::X) && a1 == Some(LogicalAxis::Y) {
        return true;
    }
    if a0 == Some(LogicalAxis::Y) && a1 == Some(LogicalAxis::X) {
        return false;
    }
    if let (Some((xd, nx)), Some((yd, ny))) = (x_dim_info, y_dim_info) {
        if d0 == xd && d1 == yd {
            return true;
        }
        if d0 == yd && d1 == xd {
            return false;
        }
        if *nx != *ny && n0 == *nx && n1 == *ny {
            return true;
        }
    }
    false
}

fn read_netcdf_unstructured_ids(
    file: &File,
    resolved: &ResolvedDescriptor,
    np: usize,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> Option<Vec<String>> {
    let explicit_id = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.id_var.as_deref());

    if let Some(id_name) = explicit_id
        && file.variable(id_name).is_none()
    {
        diagnostics.record_mismatch(
            "grid.id_var",
            format!("mapped station/point ID variable '{id_name}' not found in NetCDF file"),
            format!("grid.id_var = \"{id_name}\""),
            "no matching variable in dataset".to_string(),
            Some("check spelling of [grid].id_var against variables in the file".to_string()),
        );
        return None;
    }

    let candidates = explicit_id
        .into_iter()
        .chain(["station_id", "station_name", "stn_id", "stn_name", "site_id"]);
    for name in candidates {
        let Some(var) = file.variable(name) else {
            continue;
        };
        if let Some(ids) = read_string_or_id_vec(&var, np) {
            if explicit_id == Some(name) {
                diagnostics.record(
                    "grid.id_var",
                    MetadataPriority::OverlayDescriptor,
                    format!("loaded {np} station/point IDs from '{name}'"),
                );
            }
            return Some(ids);
        }
    }
    None
}

fn read_string_or_id_vec(var: &Variable<'_>, expected_len: usize) -> Option<Vec<String>> {
    let dims = var.dimensions();
    match var.vartype() {
        NcVariableType::Char if dims.len() == 2 && dims[0].len() == expected_len => {
            let slen = dims[1].len();
            let chars = var.get_values::<NcChar, _>(vec![0..expected_len, 0..slen]).ok()?;
            let bytes: Vec<u8> = chars.into_iter().map(|c| c.0).collect();
            Some(
                bytes
                    .chunks_exact(slen)
                    .map(|row| {
                        std::str::from_utf8(row)
                            .unwrap_or("")
                            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                            .to_string()
                    })
                    .collect(),
            )
        }
        NcVariableType::String if dims.len() == 1 && dims[0].len() == expected_len => {
            let mut out = Vec::with_capacity(expected_len);
            for i in 0..expected_len {
                let s = var.get_string(i).ok()?;
                out.push(s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string());
            }
            Some(out)
        }
        _ if dims.len() == 1 && dims[0].len() == expected_len => {
            let nums = read_var_1d_as_f64(var, expected_len).ok()?;
            Some(
                nums.into_iter()
                    .map(|v| {
                        if v.fract().abs() < 1e-9 {
                            format!("{}", v.round() as i64)
                        } else {
                            format!("{v}")
                        }
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

type DetectedCfProjection = (MapProjection, Option<(f64, f64)>, Option<String>);

fn detect_netcdf_cf_projection(
    file: &File,
    resolved: &ResolvedDescriptor,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> Option<DetectedCfProjection> {
    let mut gm_var_names: Vec<String> = Vec::new();
    let explicit_crs_var = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.crs_var.as_deref());
    if let Some(name) = explicit_crs_var {
        if file.variable(name).is_none() {
            diagnostics.record_mismatch(
                "grid.crs_var",
                format!("mapped CRS/grid_mapping variable '{name}' not found in NetCDF file"),
                format!("grid.crs_var = \"{name}\""),
                "no matching variable in dataset".to_string(),
                Some("check spelling of [grid].crs_var or specify [grid].proj directly".to_string()),
            );
        } else {
            gm_var_names.push(name.to_string());
        }
    }
    for var in file.variables() {
        if let Some(gm_ref) = read_attr_string(&var, "grid_mapping") {
            let name = gm_ref
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(':');
            if !name.is_empty() && !gm_var_names.iter().any(|n| n == name) {
                gm_var_names.push(name.to_string());
            }
        }
    }
    for fallback in [
        "crs",
        "spatial_ref",
        "projection",
        "grid_mapping",
        "lambert_conformal_conic",
        "polar_stereographic",
        "mercator",
        "transverse_mercator",
        "rotated_pole",
        "geostationary",
    ] {
        if !gm_var_names.iter().any(|n| n == fallback) {
            gm_var_names.push(fallback.to_string());
        }
    }

    for name in gm_var_names {
        let Some(crs_var) = file.variable(&name) else {
            continue;
        };
        let mut attrs: BTreeMap<String, CfGridAttr> = BTreeMap::new();
        for attr in crs_var.attributes() {
            if let Ok(val) = attr.value()
                && let Some(cf_val) = attr_to_cf_grid_attr(val)
            {
                attrs.insert(attr.name().to_ascii_lowercase(), cf_val);
            }
        }
        let gm_name = attrs
            .get("grid_mapping_name")
            .and_then(|v| match v {
                CfGridAttr::Str(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();
        if gm_name.is_empty()
            && !attrs.contains_key("proj4_params")
            && !attrs.contains_key("proj_params")
            && !attrs.contains_key("proj4text")
            && !attrs.contains_key("proj4string")
            && !attrs.contains_key("proj4")
        {
            continue;
        }
        let first_pt = match (
            attrs
                .get("longitudeoffirstgridpointindegrees")
                .or_else(|| attrs.get("lo1"))
                .and_then(|v| match v {
                    CfGridAttr::Float(f) if f.is_finite() => Some(*f),
                    _ => None,
                }),
            attrs
                .get("latitudeoffirstgridpointindegrees")
                .or_else(|| attrs.get("la1"))
                .and_then(|v| match v {
                    CfGridAttr::Float(f) if f.is_finite() => Some(*f),
                    _ => None,
                }),
        ) {
            (Some(lo1), Some(la1)) => Some((lo1, la1)),
            _ => None,
        };
        let raw_proj4 = ["proj4string", "proj4", "proj4_params", "proj_params", "proj4text"]
            .into_iter()
            .find_map(|k| match attrs.get(k) {
                Some(CfGridAttr::Str(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
                _ => None,
            });
        match MapProjection::from_cf_grid_mapping(&gm_name, &attrs) {
            Ok(proj) => return Some((proj, first_pt, raw_proj4)),
            Err(err) => {
                diagnostics.warn(format!("CF grid_mapping '{name}' ignored: {err}"));
            }
        }
    }
    None
}

fn read_global_snapshot_time_axis(
    file: &File,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> Option<CoordAxis> {
    let g_str = |k: &str| file.attribute(k)?.value().ok().and_then(attr_to_string);
    let g_f64 = |k: &str| file.attribute(k)?.value().ok().and_then(attr_to_f64);

    let (attr_used, dt) = if let Some((k, dt)) = [
        "forecast_time",
        "valid_time",
        "valid_datetime",
        "date_time",
        "time_coverage_start",
        "timestamp",
    ]
    .into_iter()
    .find_map(|k| g_str(k).and_then(|s| CfDateTime::parse_iso(&s).map(|dt| (k, dt))))
    {
        (k, dt)
    } else {
        let init_dt = g_str("initial_time").and_then(|s| CfDateTime::parse_iso(&s))?;
        if let Some(step) = g_f64("step").filter(|v| v.is_finite() && *v != 0.0) {
            let unit = match g_str("step_units")
                .unwrap_or_else(|| "hours".to_string())
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "s" | "sec" | "secs" | "second" | "seconds" => TimeUnit::Seconds,
                "m" | "min" | "mins" | "minute" | "minutes" => TimeUnit::Minutes,
                "d" | "day" | "days" => TimeUnit::Days,
                _ => TimeUnit::Hours,
            };
            let spec = CfTimeSpec {
                unit,
                origin: init_dt,
                calendar: CalendarKind::Standard,
            };
            let valid = spec.decode(step).unwrap_or(init_dt);
            ("initial_time+step", valid)
        } else {
            ("initial_time", init_dt)
        }
    };

    let unit_word = if dt.second != 0 {
        "seconds"
    } else if dt.minute != 0 {
        "minutes"
    } else {
        "hours"
    };
    let units_str = format!(
        "{unit_word} since {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
    );
    diagnostics.record(
        "axis.t",
        MetadataPriority::FileMetadata,
        format!("parsed global :{attr_used} = {}", dt.format_compact()),
    );
    Some(CoordAxis {
        name: "time".to_string(),
        logical: LogicalAxis::T,
        len: 1,
        values: vec![0.0],
        labels: None,
        dates: None,
        units: Some(units_str),
        positive: None,
        calendar: Some(CalendarKind::Standard),
    })
}

fn try_wrf_global_projection(
    file: &File,
    nx: usize,
    ny: usize,
) -> Option<(MapProjection, HorizontalGrid)> {
    let g_f64 = |k: &str| file.attribute(k)?.value().ok().and_then(attr_to_f64);
    let map_proj = g_f64("MAP_PROJ")? as i32;
    let truelat1 = g_f64("TRUELAT1")?;
    let truelat2 = g_f64("TRUELAT2").unwrap_or(truelat1);
    let stand_lon = g_f64("STAND_LON")?;
    let cen_lat = g_f64("CEN_LAT")?;
    let cen_lon = g_f64("CEN_LON").unwrap_or(stand_lon);
    let dx = g_f64("DX")?;
    let dy = g_f64("DY").unwrap_or(dx);
    build_wrf_projection_grid(
        map_proj, truelat1, truelat2, stand_lon, cen_lat, cen_lon, dx, dy, nx, ny,
    )
    .ok()
}

fn try_global_proj_grid(
    file: &File,
    nx: usize,
    ny: usize,
    explicit_proj: Option<&str>,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> Option<(MapProjection, HorizontalGrid, String)> {
    if nx == 0 || ny == 0 {
        return None;
    }
    let g_str = |k: &str| file.attribute(k)?.value().ok().and_then(attr_to_string);
    let g_f64 = |k: &str| file.attribute(k)?.value().ok().and_then(attr_to_f64);

    let proj_str = explicit_proj.map(ToString::to_string).or_else(|| {
        [
            "grid_proj",
            "proj4",
            "proj_params",
            "proj4_params",
            "crs_proj4",
            "proj",
        ]
        .into_iter()
        .find_map(g_str)
    })?;

    let proj = match MapProjection::parse_proj4(&proj_str) {
        Ok(p) if !p.is_geographic() => p,
        Ok(_) => return None,
        Err(err) => {
            diagnostics.warn(format!("global PROJ attribute ignored: {err}"));
            return None;
        }
    };

    let (raw_dx, raw_dy, from_grid_size) = if let Some(dx) = g_f64("dx")
        .or_else(|| g_f64("DX"))
        .or_else(|| g_f64("grid_dx"))
        .or_else(|| g_f64("dxy"))
    {
        let dy = g_f64("dy")
            .or_else(|| g_f64("DY"))
            .or_else(|| g_f64("grid_dy"))
            .unwrap_or(dx);
        (dx, dy, false)
    } else {
        let gs = g_f64("grid_size").or_else(|| g_f64("resolution"))?;
        (gs, gs, true)
    };

    if !raw_dx.is_finite() || !raw_dy.is_finite() || raw_dx <= 0.0 || raw_dy <= 0.0 {
        return None;
    }

    let (x0, y0) = proj.false_easting_northing();
    let map_sx = g_f64("map_sx").or_else(|| g_f64("sx"));
    let map_sy = g_f64("map_sy").or_else(|| g_f64("sy"));

    let step_unit_m = if let Some(sx) = map_sx
        && sx > 0.0
        && x0 > 0.0
    {
        let err_km = (x0 - sx * raw_dx * 1000.0).abs();
        let err_m = (x0 - sx * raw_dx).abs();
        if err_km < err_m && err_km <= x0 * 0.05 {
            1000.0
        } else if err_m <= x0 * 0.05 {
            1.0
        } else if from_grid_size && raw_dx < 100.0 {
            1000.0
        } else {
            1.0
        }
    } else if let Some(sy) = map_sy
        && sy > 0.0
        && y0 > 0.0
    {
        let err_km = (y0 - sy * raw_dy * 1000.0).abs();
        let err_m = (y0 - sy * raw_dy).abs();
        if err_km < err_m && err_km <= y0 * 0.05 {
            1000.0
        } else if err_m <= y0 * 0.05 {
            1.0
        } else if from_grid_size && raw_dy < 100.0 {
            1000.0
        } else {
            1.0
        }
    } else if from_grid_size && raw_dx < 100.0 {
        1000.0
    } else {
        1.0
    };

    let dx_m = raw_dx * step_unit_m;
    let dy_m = raw_dy * step_unit_m;

    let (x_start_m, y_start_m) = if x0.abs() > 1e-6 || y0.abs() > 1e-6 {
        (0.0, 0.0)
    } else if let (Some(sx), Some(sy)) = (map_sx, map_sy) {
        (-sx * dx_m, -sy * dy_m)
    } else {
        (
            -0.5 * (nx.saturating_sub(1) as f64) * dx_m,
            -0.5 * (ny.saturating_sub(1) as f64) * dy_m,
        )
    };

    let xs: Vec<f64> = (0..nx).map(|i| x_start_m + (i as f64) * dx_m).collect();
    let ys: Vec<f64> = (0..ny).map(|j| y_start_m + (j as f64) * dy_m).collect();
    let scale = 1.0 / proj.proj_to_meter().max(1e-12);
    let grid = proj.materialize_grid(&xs, &ys, scale, scale);
    Some((proj, grid, proj_str))
}

#[allow(clippy::too_many_arguments)]
fn read_1d_coord_axis(
    file: &File,
    preferred_name: &str,
    explicit_coord: Option<&str>,
    dim_name: &str,
    logical: LogicalAxis,
    len: usize,
    time_format: Option<&str>,
    resolved: &ResolvedDescriptor,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> CoordAxis {
    let mut axis = CoordAxis::index_only(preferred_name, logical, len);

    if logical == LogicalAxis::T
        && let Some(raw_var) = file.variable(preferred_name)
        && matches!(
            raw_var.vartype(),
            NcVariableType::Char | NcVariableType::String
        )
        && let Some(dts) = read_string_time_var(&raw_var, len)
    {
        axis.name = raw_var.name();
        axis.values = dts.iter().map(|d| d.approx_days()).collect();
        axis.dates = Some(dts);
        axis.units = Some(format!("string:{}", raw_var.name()));
        diagnostics.record(
            "axis.t",
            if explicit_coord.is_some() {
                MetadataPriority::OverlayDescriptor
            } else {
                MetadataPriority::FileMetadata
            },
            format!("parsed string/char time variable '{}' (len={len})", raw_var.name()),
        );
        return axis;
    }

    let direct_var = file
        .variable(preferred_name)
        .filter(|v| v.dimensions().len() == 1 && v.dimensions()[0].len() == len);

    if has_direct_overlay_only(resolved)
        && let Some(req_coord) = explicit_coord
        && direct_var.is_none()
    {
        let cands: Vec<String> = file
            .variables()
            .filter(|v| {
                (v.dimensions().len() == 1 && v.dimensions()[0].len() == len)
                    || (logical == LogicalAxis::T
                        && v.dimensions().len() == 2
                        && v.dimensions()[0].len() == len
                        && matches!(v.vartype(), NcVariableType::Char))
            })
            .take(8)
            .map(|v| v.name())
            .collect();
        let detail = if let Some(v) = file.variable(req_coord) {
            let sh: Vec<String> = v
                .dimensions()
                .iter()
                .map(|d| format!("{}:{}", d.name(), d.len()))
                .collect();
            format!("variable '{req_coord}' exists with shape [{}] (expected length {len})", sh.join(","))
        } else {
            format!("variable '{req_coord}' not found in NetCDF file")
        };
        diagnostics.record_mismatch(
            format!("axes.{}.coord", logical.as_str()),
            detail,
            format!("axes.{}.coord = \"{req_coord}\"", logical.as_str()),
            format!("matching length-{len} candidates: [{}]", cands.join(", ")),
            Some(format!(
                "update [axes.{}].coord to a valid coordinate variable",
                logical.as_str()
            )),
        );
    }

    let chosen_var = direct_var.or_else(|| {
        let mut best: Option<(u8, Variable<'_>)> = None;
        let mut fallback_count = 0_usize;
        let mut fallback_var: Option<Variable<'_>> = None;

        for var in file.variables() {
            let dims = var.dimensions();
            if dims.len() != 1 || dims[0].len() != len || dims[0].name() != dim_name {
                continue;
            }
            if matches!(
                var.vartype(),
                NcVariableType::Char | NcVariableType::String | NcVariableType::Opaque(_)
            ) {
                continue;
            }
            let lower = var.name().to_ascii_lowercase();
            let units_l = read_attr_string(&var, "units")
                .or_else(|| read_attr_string(&var, "unit"))
                .unwrap_or_default()
                .to_ascii_lowercase();

            let score: u8 = match logical {
                LogicalAxis::T => {
                    if units_l.contains(" since ") {
                        3
                    } else if matches!(
                        lower.as_str(),
                        "xtime" | "time" | "valid_time" | "t" | "step" | "forecast_time"
                    ) {
                        2
                    } else {
                        0
                    }
                }
                LogicalAxis::Z => {
                    if matches!(
                        lower.as_str(),
                        "plev"
                            | "lev"
                            | "level"
                            | "pressure"
                            | "pres"
                            | "height"
                            | "alt"
                            | "altitude"
                            | "depth"
                            | "znu"
                            | "znw"
                            | "z"
                            | "sigma"
                            | "eta"
                    ) {
                        3
                    } else if units_l.contains("pa")
                        || units_l.contains("mb")
                        || units_l == "m"
                        || units_l == "km"
                    {
                        2
                    } else {
                        0
                    }
                }
                LogicalAxis::E => {
                    if matches!(
                        lower.as_str(),
                        "member" | "ensemble" | "ens" | "number" | "realization" | "e"
                    ) {
                        2
                    } else {
                        0
                    }
                }
                _ => 0,
            };

            if score > 0 {
                if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best = Some((score, var));
                }
            } else {
                fallback_count += 1;
                fallback_var = Some(var);
            }
        }

        best.map(|(_, v)| v)
            .or(fallback_var.filter(|_| fallback_count == 1))
    });

    if let Some(var) = chosen_var {
        let vname = var.name();
        if vname != preferred_name {
            axis.name = vname.clone();
            diagnostics.record(
                format!("axis.{}", logical.as_str()),
                MetadataPriority::FileMetadata,
                format!("resolved 1D coordinate variable '{vname}' for dim '{dim_name}'"),
            );
        }
        if let Ok(vals) = read_var_1d_as_f64(&var, len) {
            axis.values = vals;
        }
        axis.units = read_attr_string(&var, "units").or_else(|| read_attr_string(&var, "unit"));
        axis.positive =
            read_attr_string(&var, "positive").and_then(|s| match s.to_ascii_lowercase().as_str() {
                "up" => Some(VerticalDirection::Up),
                "down" => Some(VerticalDirection::Down),
                _ => None,
            });
        axis.calendar = read_attr_string(&var, "calendar").and_then(|s| parse_calendar(&s));
    }

    if logical == LogicalAxis::T && axis.cf_time_spec().is_none() && axis.dates.is_none() {
        let fmt_hint = time_format.map(ToString::to_string).or_else(|| {
            axis.units
                .as_deref()
                .filter(|u| CfDateTime::is_coded_time_format(u))
                .map(ToString::to_string)
        });
        if let Some(ref fmt) = fmt_hint
            && let Some(dts) = decode_numeric_coded_axis(&axis.values, fmt)
        {
            axis.values = dts.iter().map(|d| d.approx_days()).collect();
            axis.dates = Some(dts);
            if axis.units.is_none() {
                axis.units = Some(format!("coded:{fmt}"));
            }
            diagnostics.record(
                "axis.t",
                if time_format.is_some() {
                    MetadataPriority::OverlayDescriptor
                } else {
                    MetadataPriority::FileMetadata
                },
                format!("decoded numeric timestamps via '{fmt}'"),
            );
        }
    }

    if logical == LogicalAxis::T
        && axis.cf_time_spec().is_none()
        && axis.dates.is_none()
        && let Some(times_var) = file.variable("Times")
        && let Some(dts) = read_string_time_var(&times_var, len)
    {
        axis.values = dts.iter().map(|d| d.approx_days()).collect();
        axis.dates = Some(dts);
        axis.units = Some("WRF Times".to_string());
        diagnostics.record(
            "axis.t",
            MetadataPriority::FileMetadata,
            "parsed WRF char Times(Time, DateStrLen) timestamps",
        );
    }

    axis
}

fn read_string_time_var(var: &Variable<'_>, len: usize) -> Option<Vec<CfDateTime>> {
    let dims = var.dimensions();
    match var.vartype() {
        NcVariableType::Char if dims.len() == 2 && dims[0].len() == len && dims[1].len() >= 8 => {
            let slen = dims[1].len();
            let chars = var.get_values::<NcChar, _>(vec![0..len, 0..slen]).ok()?;
            let bytes: Vec<u8> = chars.into_iter().map(|c| c.0).collect();
            bytes
                .chunks_exact(slen)
                .map(|row| {
                    let s = std::str::from_utf8(row).ok()?;
                    CfDateTime::parse_flexible(s)
                })
                .collect()
        }
        NcVariableType::String if dims.len() == 1 && dims[0].len() == len => {
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let s = var.get_string(i).ok()?;
                out.push(CfDateTime::parse_flexible(&s)?);
            }
            Some(out)
        }
        _ => None,
    }
}

fn parse_calendar(raw: &str) -> Option<CalendarKind> {
    match raw.to_ascii_lowercase().as_str() {
        "standard" | "gregorian" => Some(CalendarKind::Standard),
        "proleptic_gregorian" => Some(CalendarKind::ProlepticGregorian),
        "noleap" | "365_day" => Some(CalendarKind::Noleap),
        "360_day" => Some(CalendarKind::Day360),
        "all_leap" | "366_day" => Some(CalendarKind::AllLeap),
        "julian" => Some(CalendarKind::Julian),
        _ => None,
    }
}

fn read_var_1d_as_f64(var: &Variable<'_>, len: usize) -> Result<Vec<f64>, StorageError> {
    read_var_extents_as_f64(var, std::slice::from_ref(&(0..len)))
}

fn read_var_extents_as_f64(
    var: &Variable<'_>,
    extents: &[Range<usize>],
) -> Result<Vec<f64>, StorageError> {
    let extents = extents.to_vec();
    let map_err = |e: netcdf::Error| StorageError::Backend(e.to_string());
    match var.vartype() {
        NcVariableType::Float(FloatType::F32) => Ok(var
            .get_values::<f32, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Float(FloatType::F64) => var.get_values::<f64, _>(extents).map_err(map_err),
        NcVariableType::Int(IntType::I8) => Ok(var
            .get_values::<i8, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::I16) => Ok(var
            .get_values::<i16, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::I32) => Ok(var
            .get_values::<i32, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::I64) => Ok(var
            .get_values::<i64, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(|v| v as f64)
            .collect()),
        NcVariableType::Int(IntType::U8) => Ok(var
            .get_values::<u8, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::U16) => Ok(var
            .get_values::<u16, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::U32) => Ok(var
            .get_values::<u32, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(f64::from)
            .collect()),
        NcVariableType::Int(IntType::U64) => Ok(var
            .get_values::<u64, _>(extents)
            .map_err(map_err)?
            .into_iter()
            .map(|v| v as f64)
            .collect()),
        other => Err(StorageError::UnsupportedDType {
            var: var.name(),
            dtype: format!("{other:?}"),
        }),
    }
}

fn read_attr_string(var: &Variable<'_>, name: &str) -> Option<String> {
    var.attribute_value(name)
        .and_then(|res| res.ok())
        .and_then(attr_to_string)
}

fn read_attr_f64(var: &Variable<'_>, name: &str) -> Option<f64> {
    var.attribute_value(name)
        .and_then(|res| res.ok())
        .and_then(attr_to_f64)
}

fn attr_to_string(val: AttributeValue) -> Option<String> {
    match val {
        AttributeValue::Str(s) => Some(s),
        AttributeValue::Strs(mut v) => v.drain(..).next(),
        _ => None,
    }
}

fn attr_to_cf_grid_attr(val: AttributeValue) -> Option<CfGridAttr> {
    match val {
        AttributeValue::Str(s) => Some(CfGridAttr::Str(s)),
        AttributeValue::Strs(mut v) => v.drain(..).next().map(CfGridAttr::Str),
        AttributeValue::Float(v) => Some(CfGridAttr::Float(f64::from(v))),
        AttributeValue::Double(v) => Some(CfGridAttr::Float(v)),
        AttributeValue::Short(v) => Some(CfGridAttr::Float(f64::from(v))),
        AttributeValue::Int(v) => Some(CfGridAttr::Float(f64::from(v))),
        AttributeValue::Longlong(v) => Some(CfGridAttr::Float(v as f64)),
        AttributeValue::Floats(vs) => Some(CfGridAttr::Floats(
            vs.into_iter().map(f64::from).collect(),
        )),
        AttributeValue::Doubles(vs) => Some(CfGridAttr::Floats(vs)),
        AttributeValue::Ints(vs) => Some(CfGridAttr::Floats(
            vs.into_iter().map(f64::from).collect(),
        )),
        AttributeValue::Shorts(vs) => Some(CfGridAttr::Floats(
            vs.into_iter().map(f64::from).collect(),
        )),
        _ => None,
    }
}

fn attr_to_f64(val: AttributeValue) -> Option<f64> {
    match val {
        AttributeValue::Float(v) => Some(f64::from(v)),
        AttributeValue::Double(v) => Some(v),
        AttributeValue::Short(v) => Some(f64::from(v)),
        AttributeValue::Int(v) => Some(f64::from(v)),
        AttributeValue::Longlong(v) => Some(v as f64),
        AttributeValue::Ushort(v) => Some(f64::from(v)),
        AttributeValue::Uint(v) => Some(f64::from(v)),
        AttributeValue::Ulonglong(v) => Some(v as f64),
        AttributeValue::Schar(v) => Some(f64::from(v)),
        AttributeValue::Uchar(v) => Some(f64::from(v)),
        _ => None,
    }
}
