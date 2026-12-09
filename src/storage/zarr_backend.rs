use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use zarrs::array::data_type::{
    Float32DataType, Float64DataType, Int8DataType, Int16DataType, Int32DataType, Int64DataType,
    UInt8DataType, UInt16DataType, UInt32DataType, UInt64DataType,
};
use zarrs::array::{Array, ArraySubset};
use zarrs::filesystem::FilesystemStore;
use zarrs::node::{Node, NodeMetadata};

use crate::descriptor::{
    CalendarKind, DatasetFormat, LogicalAxis, MetadataPriority, ResolvedDescriptor,
    VerticalDirection,
};

use super::{
    CfDateTime, CfGridAttr, CoordAxis, DatasetMetadata, HorizontalGrid, MapProjection, Slice2D,
    SliceRequest, StorageBackend, StorageError, VariableMeta, canonicalize_yx,
    coord_units_scale_to_meters, decode_numeric_coded_axis, is_1d_geographic_lonlat,
    is_coord_variable_name, resolve_grid_from_descriptor_or_proj, resolve_logical_axis,
    unpack_and_mask_f64, validate_explicit_dim_mappings,
};

pub struct ZarrBackend {
    store: Arc<FilesystemStore>,
    var_paths: HashMap<String, String>,
    metadata: DatasetMetadata,
}

impl ZarrBackend {
    pub fn open(path: &Path, resolved: &ResolvedDescriptor) -> Result<Self, StorageError> {
        let store = Arc::new(
            FilesystemStore::new(path).map_err(|e| StorageError::Backend(e.to_string()))?,
        );
        let root =
            Node::open(&store, "/").map_err(|e| StorageError::Backend(e.to_string()))?;

        let mut array_nodes: Vec<(String, String)> = Vec::new();
        collect_array_nodes(&root, &mut array_nodes);

        let mut diagnostics = resolved.diagnostics.clone();
        let mut var_paths = HashMap::new();
        let mut variables = Vec::new();

        let mut t_dim_info: Option<(String, usize)> = None;
        let mut z_dim_info: Option<(String, usize)> = None;
        let mut e_dim_info: Option<(String, usize)> = None;
        let mut x_dim_info: Option<(String, usize)> = None;
        let mut y_dim_info: Option<(String, usize)> = None;
        let mut p_dim_info: Option<(String, usize)> = None;

        for (name, node_path) in array_nodes {
            let array = Array::open(Arc::clone(&store), &node_path)
                .map_err(|e| StorageError::Backend(e.to_string()))?;

            let shape = array.shape();
            let dim_names = extract_zarr_dim_names(&array);
            let dims: Vec<(String, usize)> = shape
                .iter()
                .enumerate()
                .map(|(idx, &len)| {
                    let dname = dim_names
                        .get(idx)
                        .cloned()
                        .unwrap_or_else(|| format!("dim_{idx}"));
                    (dname, len as usize)
                })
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

            let attrs = array.attributes();
            let fill_value = var_override
                .and_then(|o| o.fill_value)
                .or_else(|| json_attr_f64(attrs, "_FillValue"));
            let missing_value = var_override
                .and_then(|o| o.missing_value)
                .or_else(|| json_attr_f64(attrs, "missing_value"));
            let scale_factor = var_override
                .and_then(|o| o.scale_factor)
                .or_else(|| json_attr_f64(attrs, "scale_factor"))
                .unwrap_or(1.0);
            let add_offset = var_override
                .and_then(|o| o.add_offset)
                .or_else(|| json_attr_f64(attrs, "add_offset"))
                .unwrap_or(0.0);

            let units = var_override
                .and_then(|o| o.units.clone())
                .or_else(|| json_attr_str(attrs, "units"))
                .or_else(|| json_attr_str(attrs, "unit"));
            let long_name = var_override
                .and_then(|o| o.long_name.clone())
                .or_else(|| json_attr_str(attrs, "long_name"))
                .or_else(|| json_attr_str(attrs, "standard_name"))
                .or_else(|| json_attr_str(attrs, "desc"))
                .or_else(|| json_attr_str(attrs, "description"));

            let is_coordinate = is_coord_variable_name(&name, resolved);
            var_paths.insert(name.clone(), node_path);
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

        let t_dim_name = t_dim_info.as_ref().map(|(n, _)| n.clone());
        let z_dim_name = z_dim_info.as_ref().map(|(n, _)| n.clone());
        let e_dim_name = e_dim_info.as_ref().map(|(n, _)| n.clone());
        let x_dim_name = x_dim_info.as_ref().map(|(n, _)| n.clone());
        let y_dim_name = y_dim_info.as_ref().map(|(n, _)| n.clone());
        let p_dim_name = p_dim_info.as_ref().map(|(n, _)| n.clone());

        let t_axis = t_dim_info.map(|(dim_name, len)| {
            let coord_name = resolved
                .descriptor
                .axes
                .as_ref()
                .and_then(|a| a.t.as_ref())
                .and_then(|t| t.coord.clone())
                .unwrap_or_else(|| dim_name.clone());
            let mut axis = read_zarr_coord_axis(&store, &var_paths, &coord_name, LogicalAxis::T, len);
            if let Some(t_spec) = resolved.descriptor.axes.as_ref().and_then(|a| a.t.as_ref()) {
                if let Some(cal) = t_spec.calendar {
                    axis.calendar = Some(cal);
                }
                if let Some(ref u) = t_spec.units {
                    axis.units = Some(u.clone());
                }
                if axis.dates.is_none() && axis.cf_time_spec().is_none() {
                    let fmt_hint = t_spec.time_format.clone().or_else(|| {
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
                    }
                }
            }
            axis
        });
        let z_axis = z_dim_info.map(|(dim_name, len)| {
            let coord_name = resolved
                .descriptor
                .axes
                .as_ref()
                .and_then(|a| a.z.as_ref())
                .and_then(|z| z.coord.clone())
                .unwrap_or_else(|| dim_name.clone());
            let mut axis = read_zarr_coord_axis(&store, &var_paths, &coord_name, LogicalAxis::Z, len);
            if let Some(z_spec) = resolved.descriptor.axes.as_ref().and_then(|a| a.z.as_ref()) {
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
            let coord_name = resolved
                .descriptor
                .axes
                .as_ref()
                .and_then(|a| a.e.as_ref())
                .and_then(|e| e.coord.clone())
                .unwrap_or_else(|| dim_name.clone());
            read_zarr_coord_axis(&store, &var_paths, &coord_name, LogicalAxis::E, len)
        });

        let mut all_dims: Vec<(String, usize)> = Vec::new();
        for v in &variables {
            for (dn, dl) in &v.dims {
                if !all_dims.iter().any(|(n, _)| n == dn) {
                    all_dims.push((dn.clone(), *dl));
                }
            }
        }
        validate_explicit_dim_mappings(&all_dims, resolved, &mut diagnostics);

        let (grid, grid_crs) = build_zarr_grid(
            &store,
            &var_paths,
            resolved,
            x_dim_info,
            y_dim_info,
            p_dim_info,
            &mut diagnostics,
        );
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
                Some("set [axes.t].units = \"hours since YYYY-MM-DD 00:00:00\" in a TOML descriptor".to_string()),
            );
        }
        if matches!(grid, HorizontalGrid::IndexOnly2D { .. }) {
            let (w, h) = grid.dims();
            diagnostics.record_unknown(
                "grid",
                format!(
                    "no 1D/2D lon/lat coordinates or map projection found (falling back to index-only {w}x{h})"
                ),
                Some("specify [grid].lon_var/[grid].lat_var, [grid].proj, or [grid].griddes_file in a TOML descriptor".to_string()),
            );
        }

        let proj4 = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.proj.clone());
        let lon_var = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lon_var.clone())
            .or_else(|| x_dim_name.clone());
        let lat_var = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lat_var.clone())
            .or_else(|| y_dim_name.clone());

        let title = resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.title.clone());

        let metadata = DatasetMetadata {
            path: path.to_path_buf(),
            format: DatasetFormat::Zarr,
            title,
            variables,
            grid,
            grid_crs,
            grid_provenance: super::GridProvenance {
                t_dim: t_dim_name,
                z_dim: z_dim_name,
                y_dim: y_dim_name,
                x_dim: x_dim_name,
                e_dim: e_dim_name,
                p_dim: p_dim_name,
                lon_var,
                lat_var,
                proj4,
                all_dims,
            },
            t_axis,
            z_axis,
            e_axis,
            diagnostics,
        };

        Ok(Self {
            store,
            var_paths,
            metadata,
        })
    }
}

impl StorageBackend for ZarrBackend {
    fn metadata(&self) -> &DatasetMetadata {
        &self.metadata
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError> {
        let var_meta = self
            .metadata
            .variable(&req.var)
            .ok_or_else(|| StorageError::VariableNotFound(req.var.clone()))?;
        let node_path = self
            .var_paths
            .get(&var_meta.name)
            .ok_or_else(|| StorageError::VariableNotFound(var_meta.name.clone()))?;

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

        let mut ranges: Vec<Range<u64>> = Vec::with_capacity(var_meta.dims.len());
        for (pos, (_, len)) in var_meta.dims.iter().enumerate() {
            match var_meta.logical_axes[pos] {
                Some(LogicalAxis::X) | Some(LogicalAxis::Y) => ranges.push(0..(*len as u64)),
                Some(LogicalAxis::T) => {
                    if req.t >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::T,
                            index: req.t,
                            len: *len,
                        });
                    }
                    ranges.push((req.t as u64)..((req.t + 1) as u64));
                }
                Some(LogicalAxis::Z) => {
                    if req.z >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::Z,
                            index: req.z,
                            len: *len,
                        });
                    }
                    ranges.push((req.z as u64)..((req.z + 1) as u64));
                }
                Some(LogicalAxis::E) => {
                    if req.e >= *len {
                        return Err(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::E,
                            index: req.e,
                            len: *len,
                        });
                    }
                    ranges.push((req.e as u64)..((req.e + 1) as u64));
                }
                Some(LogicalAxis::Point) => ranges.push(0..(*len as u64)),
                None => ranges.push(0..1.min(*len as u64)),
            }
        }

        let array = Array::open(Arc::clone(&self.store), node_path)
            .map_err(|e| StorageError::Backend(e.to_string()))?;
        let subset = ArraySubset::new_with_ranges(&ranges);

        let raw_f64 = retrieve_subset_as_f64(&array, &var_meta.name, &subset)?;
        let unpacked = unpack_and_mask_f64(&raw_f64, var_meta);
        Ok(canonicalize_yx(unpacked, nx, ny, y_before_x))
    }
}

fn collect_array_nodes(node: &Node, out: &mut Vec<(String, String)>) {
    match node.metadata() {
        NodeMetadata::Array(_) => {
            let name = node.name().as_str().to_string();
            let path = node.path().as_str().to_string();
            out.push((name, path));
        }
        NodeMetadata::Group(_) => {
            for child in node.children() {
                collect_array_nodes(child, out);
            }
        }
    }
}

fn extract_zarr_dim_names(array: &Array<FilesystemStore>) -> Vec<String> {
    if let Some(names) = array.dimension_names() {
        let resolved: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, opt)| opt.clone().unwrap_or_else(|| format!("dim_{i}")))
            .collect();
        if !resolved.is_empty() {
            return resolved;
        }
    }
    if let Some(Value::Array(arr)) = array.attributes().get("_ARRAY_DIMENSIONS") {
        let names: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str().map(ToString::to_string))
            .collect();
        if !names.is_empty() {
            return names;
        }
    }
    Vec::new()
}

fn read_zarr_coord_axis(
    store: &Arc<FilesystemStore>,
    var_paths: &HashMap<String, String>,
    name: &str,
    logical: LogicalAxis,
    len: usize,
) -> CoordAxis {
    let mut axis = CoordAxis::index_only(name, logical, len);
    if let Some(node_path) = var_paths.get(name)
        && let Ok(array) = Array::open(Arc::clone(store), node_path)
    {
        if array.shape().len() == 1 && (array.shape()[0] as usize) == len {
            let subset = array.subset_all();
            if let Ok(vals) = retrieve_subset_as_f64(&array, name, &subset) {
                axis.values = vals;
            }
        }
        axis.units = json_attr_str(array.attributes(), "units")
            .or_else(|| json_attr_str(array.attributes(), "unit"));
        axis.positive = json_attr_str(array.attributes(), "positive").and_then(|s| {
            match s.to_ascii_lowercase().as_str() {
                "up" => Some(VerticalDirection::Up),
                "down" => Some(VerticalDirection::Down),
                _ => None,
            }
        });
        axis.calendar = json_attr_str(array.attributes(), "calendar").and_then(|s| {
            match s.to_ascii_lowercase().as_str() {
                "standard" | "gregorian" => Some(CalendarKind::Standard),
                "proleptic_gregorian" => Some(CalendarKind::ProlepticGregorian),
                "noleap" | "365_day" => Some(CalendarKind::Noleap),
                "360_day" => Some(CalendarKind::Day360),
                "all_leap" | "366_day" => Some(CalendarKind::AllLeap),
                "julian" => Some(CalendarKind::Julian),
                _ => None,
            }
        });
    }
    axis
}

fn build_zarr_grid(
    store: &Arc<FilesystemStore>,
    var_paths: &HashMap<String, String>,
    resolved: &ResolvedDescriptor,
    x_dim_info: Option<(String, usize)>,
    y_dim_info: Option<(String, usize)>,
    p_dim_info: Option<(String, usize)>,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> (HorizontalGrid, Option<String>) {
    let explicit_lon = resolved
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
    let explicit_lat = resolved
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
    let lon_name = explicit_lon
        .clone()
        .or_else(|| x_dim_info.as_ref().map(|(n, _)| n.clone()));
    let lat_name = explicit_lat
        .clone()
        .or_else(|| y_dim_info.as_ref().map(|(n, _)| n.clone()));

    let file_1d_xy_named =
        read_zarr_1d_xy_named(store, var_paths, lon_name.as_deref(), lat_name.as_deref());
    let file_1d_xy = file_1d_xy_named
        .as_ref()
        .map(|(_, _, xs, x_s, ys, y_s)| (xs.clone(), *x_s, ys.clone(), *y_s));

    if let Some(res) = resolve_grid_from_descriptor_or_proj(resolved, file_1d_xy.clone(), diagnostics)
    {
        return res;
    }

    if (x_dim_info.is_none() || y_dim_info.is_none())
        && let Some((_, np)) = p_dim_info
    {
        let mut lon_candidates = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lon_var.clone())
            .into_iter()
            .chain(["lon", "longitude", "lonCell", "clon"].into_iter().map(String::from));
        let mut lat_candidates = resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.lat_var.clone())
            .into_iter()
            .chain(["lat", "latitude", "latCell", "clat"].into_iter().map(String::from));

        let lon_arr = lon_candidates.find_map(|n| {
            let p = var_paths.get(&n)?;
            let arr = Array::open(Arc::clone(store), p).ok()?;
            (arr.shape() == [np as u64]).then_some((n, arr))
        });
        let lat_arr = lat_candidates.find_map(|n| {
            let p = var_paths.get(&n)?;
            let arr = Array::open(Arc::clone(store), p).ok()?;
            (arr.shape() == [np as u64]).then_some((n, arr))
        });

        if let (Some((ln, la)), Some((an, aa))) = (lon_arr, lat_arr)
            && let (Ok(lon), Ok(lat)) = (
                retrieve_subset_as_f64(&la, &ln, &la.subset_all()),
                retrieve_subset_as_f64(&aa, &an, &aa.subset_all()),
            )
        {
            return (
                HorizontalGrid::Unstructured1D {
                    lon,
                    lat,
                    ids: None,
                },
                Some("longlat".to_string()),
            );
        }
        return (
            HorizontalGrid::IndexOnly2D {
                width: np,
                height: 1,
            },
            None,
        );
    }

    let cf_proj = detect_zarr_cf_projection(store, var_paths, resolved, diagnostics);

    if let (Some(lon_n), Some(lat_n)) = (lon_name.as_deref(), lat_name.as_deref())
        && let (Some(lon_p), Some(lat_p)) = (var_paths.get(lon_n), var_paths.get(lat_n))
        && let (Ok(lon_arr), Ok(lat_arr)) = (
            Array::open(Arc::clone(store), lon_p),
            Array::open(Arc::clone(store), lat_p),
        )
        && lon_arr.shape().len() == 2
        && lat_arr.shape().len() == 2
    {
        let height = lon_arr.shape()[0] as usize;
        let width = lon_arr.shape()[1] as usize;
        if let (Ok(lon), Ok(lat)) = (
            retrieve_subset_as_f64(&lon_arr, lon_n, &lon_arr.subset_all()),
            retrieve_subset_as_f64(&lat_arr, lat_n, &lat_arr.subset_all()),
        ) {
            return (
                HorizontalGrid::Curvilinear2D {
                    width,
                    height,
                    lon,
                    lat,
                },
                cf_proj.map(|p| p.summary().to_string()),
            );
        }
    }

    if let (Some(proj), Some((xs, x_scale, ys, y_scale))) = (cf_proj.as_ref(), file_1d_xy.as_ref())
        && !proj.is_geographic()
    {
        let grid = proj.materialize_grid(xs, ys, *x_scale, *y_scale);
        let crs = proj.summary().to_string();
        diagnostics.record(
            "grid.cf_grid_mapping",
            MetadataPriority::FileMetadata,
            format!("projected Zarr 1D (x, y) via {crs}"),
        );
        return (grid, Some(crs));
    }

    if let Some((xn, yn, lon, _, lat, _)) = file_1d_xy_named {
        let x_arr = var_paths
            .get(&xn)
            .and_then(|p| Array::open(Arc::clone(store), p).ok());
        let y_arr = var_paths
            .get(&yn)
            .and_then(|p| Array::open(Arc::clone(store), p).ok());
        let x_units = x_arr
            .as_ref()
            .and_then(|a| json_attr_str(a.attributes(), "units"));
        let y_units = y_arr
            .as_ref()
            .and_then(|a| json_attr_str(a.attributes(), "units"));
        let x_std = x_arr
            .as_ref()
            .and_then(|a| json_attr_str(a.attributes(), "standard_name"));
        let y_std = y_arr
            .as_ref()
            .and_then(|a| json_attr_str(a.attributes(), "standard_name"));
        let user_mapped = explicit_lon.is_some() || explicit_lat.is_some();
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
            return (
                HorizontalGrid::Regular2D { lon, lat },
                cf_proj
                    .map(|p| p.summary().to_string())
                    .or_else(|| Some("longlat".to_string())),
            );
        }
    }

    (
        HorizontalGrid::IndexOnly2D {
            width: x_dim_info.map_or(0, |(_, n)| n),
            height: y_dim_info.map_or(0, |(_, n)| n),
        },
        None,
    )
}

type Zarr1dXy = (String, String, Vec<f64>, f64, Vec<f64>, f64);

fn read_zarr_1d_xy_named(
    store: &Arc<FilesystemStore>,
    var_paths: &HashMap<String, String>,
    lon_name: Option<&str>,
    lat_name: Option<&str>,
) -> Option<Zarr1dXy> {
    let find_1d = |preferred: Option<&str>, fallbacks: &[&str]| -> Option<(String, Array<FilesystemStore>)> {
        preferred
            .into_iter()
            .chain(fallbacks.iter().copied())
            .find_map(|n| {
                let p = var_paths.get(n)?;
                let arr = Array::open(Arc::clone(store), p).ok()?;
                (arr.shape().len() == 1).then_some((n.to_string(), arr))
            })
    };
    let (xn, x_arr) = find_1d(lon_name, &["x", "xc", "lon", "longitude", "rlon"])?;
    let (yn, y_arr) = find_1d(lat_name, &["y", "yc", "lat", "latitude", "rlat"])?;
    let xs = retrieve_subset_as_f64(&x_arr, &xn, &x_arr.subset_all()).ok()?;
    let ys = retrieve_subset_as_f64(&y_arr, &yn, &y_arr.subset_all()).ok()?;
    let x_scale = coord_units_scale_to_meters(json_attr_str(x_arr.attributes(), "units").as_deref());
    let y_scale = coord_units_scale_to_meters(json_attr_str(y_arr.attributes(), "units").as_deref());
    Some((xn, yn, xs, x_scale, ys, y_scale))
}

fn detect_zarr_cf_projection(
    store: &Arc<FilesystemStore>,
    var_paths: &HashMap<String, String>,
    resolved: &ResolvedDescriptor,
    diagnostics: &mut crate::descriptor::MetadataDiagnostics,
) -> Option<MapProjection> {
    let mut gm_names: Vec<String> = Vec::new();
    if let Some(explicit_crs) = resolved
        .descriptor
        .grid
        .as_ref()
        .and_then(|g| g.crs_var.as_deref())
    {
        if !var_paths.contains_key(explicit_crs) {
            diagnostics.record_mismatch(
                "grid.crs_var",
                format!("mapped Zarr CRS/grid_mapping variable '{explicit_crs}' not found"),
                format!("grid.crs_var = \"{explicit_crs}\""),
                "no matching array in Zarr store".to_string(),
                Some("check spelling of [grid].crs_var or set [grid].proj directly".to_string()),
            );
        } else {
            gm_names.push(explicit_crs.to_string());
        }
    }
    for path in var_paths.values() {
        if let Ok(arr) = Array::open(Arc::clone(store), path)
            && let Some(gm_ref) = json_attr_str(arr.attributes(), "grid_mapping")
        {
            let name = gm_ref
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(':');
            if !name.is_empty() && !gm_names.iter().any(|n| n == name) {
                gm_names.push(name.to_string());
            }
        }
    }
    for fallback in [
        "crs",
        "spatial_ref",
        "projection",
        "lambert_conformal_conic",
        "polar_stereographic",
        "mercator",
        "transverse_mercator",
        "rotated_pole",
        "geostationary",
    ] {
        if !gm_names.iter().any(|n| n == fallback) {
            gm_names.push(fallback.to_string());
        }
    }

    for name in gm_names {
        let Some(path) = var_paths.get(&name) else {
            continue;
        };
        let Ok(arr) = Array::open(Arc::clone(store), path) else {
            continue;
        };
        let mut attrs: BTreeMap<String, CfGridAttr> = BTreeMap::new();
        for (k, v) in arr.attributes() {
            if let Some(cf) = json_to_cf_grid_attr(v) {
                attrs.insert(k.to_ascii_lowercase(), cf);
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
        match MapProjection::from_cf_grid_mapping(&gm_name, &attrs) {
            Ok(proj) => return Some(proj),
            Err(err) => {
                diagnostics.warn(format!("Zarr CF grid_mapping '{name}' ignored: {err}"));
            }
        }
    }
    None
}

fn json_to_cf_grid_attr(val: &Value) -> Option<CfGridAttr> {
    match val {
        Value::String(s) => Some(CfGridAttr::Str(s.clone())),
        Value::Number(n) => n.as_f64().map(CfGridAttr::Float),
        Value::Array(arr) => {
            let floats: Vec<f64> = arr.iter().filter_map(Value::as_f64).collect();
            (!floats.is_empty()).then_some(CfGridAttr::Floats(floats))
        }
        _ => None,
    }
}

fn retrieve_subset_as_f64(
    array: &Array<FilesystemStore>,
    var_name: &str,
    subset: &ArraySubset,
) -> Result<Vec<f64>, StorageError> {
    let dt = array.data_type();
    let map_err = |e: zarrs::array::ArrayError| StorageError::Backend(e.to_string());

    if dt.is::<Float32DataType>() {
        let vals: Vec<f32> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<Float64DataType>() {
        array.retrieve_array_subset::<Vec<f64>>(subset).map_err(map_err)
    } else if dt.is::<Int8DataType>() {
        let vals: Vec<i8> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<Int16DataType>() {
        let vals: Vec<i16> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<Int32DataType>() {
        let vals: Vec<i32> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<Int64DataType>() {
        let vals: Vec<i64> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(|v| v as f64).collect())
    } else if dt.is::<UInt8DataType>() {
        let vals: Vec<u8> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<UInt16DataType>() {
        let vals: Vec<u16> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<UInt32DataType>() {
        let vals: Vec<u32> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(f64::from).collect())
    } else if dt.is::<UInt64DataType>() {
        let vals: Vec<u64> = array.retrieve_array_subset(subset).map_err(map_err)?;
        Ok(vals.into_iter().map(|v| v as f64).collect())
    } else {
        Err(StorageError::UnsupportedDType {
            var: var_name.to_string(),
            dtype: format!("{dt:?}"),
        })
    }
}

fn json_attr_str(attrs: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    attrs.get(key).and_then(Value::as_str).map(ToString::to_string)
}

fn json_attr_f64(attrs: &serde_json::Map<String, Value>, key: &str) -> Option<f64> {
    attrs.get(key).and_then(Value::as_f64)
}
