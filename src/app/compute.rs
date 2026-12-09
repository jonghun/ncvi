use std::sync::Arc;

use crate::descriptor::{LogicalAxis, VerticalDirection};
use crate::expr::{StorageSliceProvider, eval_expr};
use crate::storage::{
    CachedStorage, CoordAxis, DatasetMetadata, InterpMethod, PointRef, Slice2D, SliceRequest,
    haversine_km,
};
use crate::vim_state::{
    ActiveField, TimeSeriesData, ValueSpec, ViewerState, XSecData, XSecPreset, XSecSpec,
    XSecXAxisKind, resolve_axis_name,
};

pub fn compute_active_slice(
    storage: &CachedStorage,
    state: &ViewerState,
) -> Result<Arc<Slice2D>, String> {
    eval_field_at_tz_with_diff(storage, state, state.t_index, state.z_index)
}

pub fn compute_time_series(
    storage: &CachedStorage,
    state: &ViewerState,
) -> Result<TimeSeriesData, String> {
    if state.t_len == 0 && state.e_len == 0 {
        return Err("dataset has no time or ensemble dimension".to_string());
    }
    let meta = storage.metadata();
    let use_ensemble = state.t_len <= 1 && state.e_len > 1;
    let axis = if use_ensemble {
        LogicalAxis::E
    } else {
        LogicalAxis::T
    };
    let n_steps = if use_ensemble {
        state.e_len
    } else {
        state.t_len
    };
    let t_coords: Vec<f64> = if use_ensemble {
        meta.e_axis
            .as_ref()
            .map(|a| a.values.clone())
            .filter(|v| v.len() == n_steps)
            .unwrap_or_else(|| (0..n_steps).map(|i| i as f64).collect())
    } else {
        meta.t_axis
            .as_ref()
            .map(|a| a.values.clone())
            .filter(|v| v.len() == n_steps)
            .unwrap_or_else(|| (0..n_steps).map(|i| i as f64).collect())
    };
    let t_labels: Vec<String> = if use_ensemble {
        (0..n_steps)
            .map(|e| {
                meta.e_axis
                    .as_ref()
                    .and_then(|a| a.label_at(e).map(ToString::to_string))
                    .unwrap_or_else(|| format!("e#{e}"))
            })
            .collect()
    } else {
        (0..n_steps)
            .map(|t| {
                meta.t_axis
                    .as_ref()
                    .and_then(|a| {
                        a.label_at(t)
                            .map(ToString::to_string)
                            .or_else(|| a.format_time_at(t))
                    })
                    .unwrap_or_else(|| format!("#{t}"))
            })
            .collect()
    };
    let units = match &state.active_field {
        ActiveField::Variable(name) => meta.variable(name).and_then(|v| v.units.clone()),
        ActiveField::Expression { .. } => None,
    };
    let z_label = match meta.z_axis.as_ref() {
        Some(a) => match (a.value_at(state.z_index), a.units.as_deref()) {
            (Some(v), Some(u)) => format!("{v:.0}{u}"),
            (Some(v), None) => format!("{v:.1}"),
            _ => format!("#{}", state.z_index),
        },
        None => format!("#{}", state.z_index),
    };
    let ctx_suffix = if use_ensemble {
        let t_lbl = format_t_short(meta, state.t_index);
        if state.z_len > 1 {
            format!("t={t_lbl} z={z_label}")
        } else {
            format!("t={t_lbl}")
        }
    } else {
        format!("z={z_label}")
    };
    let diff_tag = if state.step_diff_mode { " [DIFF]" } else { "" };
    let heading = if use_ensemble {
        "ENSEMBLE"
    } else {
        "TIME SERIES"
    };
    let title = format!("{heading} — {}{diff_tag}", state.active_field.display_label());

    let mut mean = Vec::with_capacity(n_steps);
    let (point_count, band_min, band_max, subtitle) = if let Some(ref sel) = state.selection {
        let count = sel.count().max(1);
        let mut bmin = Vec::with_capacity(n_steps);
        let mut bmax = Vec::with_capacity(n_steps);
        for step in 0..n_steps {
            let slice = if use_ensemble {
                eval_field_at_tze_with_diff(storage, state, state.t_index, state.z_index, step)?
            } else {
                eval_field_at_tz_with_diff(storage, state, step, state.z_index)?
            };
            let st = sel.compute_stats(&slice);
            mean.push(st.mean);
            bmin.push(st.min);
            bmax.push(st.max);
        }
        let sub = if count > 1 {
            format!(
                "{} ({count} pts, mean ± range) | {ctx_suffix}",
                sel.summary_label()
            )
        } else {
            format!("{} (1 pt) | {ctx_suffix}", sel.summary_label())
        };
        if count > 1 {
            (count, Some(bmin), Some(bmax), sub)
        } else {
            (count, None, None, sub)
        }
    } else {
        for step in 0..n_steps {
            let slice = if use_ensemble {
                eval_field_at_tze_with_diff(storage, state, state.t_index, state.z_index, step)?
            } else {
                eval_field_at_tz_with_diff(storage, state, step, state.z_index)?
            };
            mean.push(slice.get(state.cursor.i, state.cursor.j).unwrap_or(f32::NAN));
        }
        let pt_ref = if state.is_unstructured {
            PointRef::Point(state.cursor.i)
        } else {
            PointRef::Grid {
                i: state.cursor.i,
                j: state.cursor.j,
            }
        };
        let pt_id = if state.is_unstructured {
            match meta.grid.point_id_of(pt_ref) {
                Some(id) => format!("p={}[{id}]", state.cursor.i),
                None => format!("p={}", state.cursor.i),
            }
        } else {
            format!("({},{})", state.cursor.i, state.cursor.j)
        };
        let geo_str = meta
            .grid
            .lon_lat_of(pt_ref)
            .map(|(lo, la)| {
                let ld = if lo >= 0.0 { "E" } else { "W" };
                let ad = if la >= 0.0 { "N" } else { "S" };
                format!(" {:.2}°{ld},{:.2}°{ad}", lo.abs(), la.abs())
            })
            .unwrap_or_default();
        (1, None, None, format!("{pt_id}{geo_str} | {ctx_suffix}"))
    };

    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    let mut sum = 0.0_f64;
    let mut valid_n = 0_usize;
    for &v in &mean {
        if v.is_finite() {
            y_min = y_min.min(v);
            y_max = y_max.max(v);
            sum += v as f64;
            valid_n += 1;
        }
    }
    if let (Some(bmin), Some(bmax)) = (&band_min, &band_max) {
        for &v in bmin.iter().chain(bmax.iter()) {
            if v.is_finite() {
                y_min = y_min.min(v);
                y_max = y_max.max(v);
            }
        }
    }
    let overall_mean = if valid_n > 0 {
        (sum / valid_n as f64) as f32
    } else {
        f32::NAN
    };
    if !y_min.is_finite() || !y_max.is_finite() {
        y_min = -0.5;
        y_max = 0.5;
    } else if (y_max - y_min).abs() < 1e-12 {
        y_min -= 0.5;
        y_max += 0.5;
    } else {
        let pad = (y_max - y_min) * 0.06;
        y_min -= pad;
        y_max += pad;
    }

    Ok(TimeSeriesData {
        axis,
        title,
        subtitle,
        units,
        point_count,
        t_coords,
        t_labels,
        mean,
        band_min,
        band_max,
        y_min,
        y_max,
        overall_mean,
    })
}

pub fn compute_xsec(
    storage: &CachedStorage,
    state: &ViewerState,
    spec: &XSecSpec,
) -> Result<XSecData, String> {
    let meta = storage.metadata();
    let interp = spec.interp.unwrap_or(state.interp_method);
    let max_dist = spec.max_dist_deg();

    let vertical_axis = match spec.vertical_axis.as_deref() {
        Some(raw) => resolve_axis_name(raw, meta)?,
        None if state.z_len < 2 && state.e_len >= 2 => LogicalAxis::E,
        None => LogicalAxis::Z,
    };
    if !matches!(
        vertical_axis,
        LogicalAxis::Z | LogicalAxis::T | LogicalAxis::E
    ) {
        return Err(format!(
            "unsupported vertical axis {:?} for :xsec (expected z/lev, t/time, or e/ens)",
            vertical_axis
        ));
    }

    let mut x_spec: Option<&ValueSpec> = None;
    let mut y_spec: Option<&ValueSpec> = None;
    let mut t_spec: Option<&ValueSpec> = None;
    let mut e_spec: Option<&ValueSpec> = None;
    for item in &spec.axes {
        let axis = resolve_axis_name(&item.axis, meta)?;
        match axis {
            LogicalAxis::X => x_spec = Some(&item.spec),
            LogicalAxis::Y => y_spec = Some(&item.spec),
            LogicalAxis::T => t_spec = Some(&item.spec),
            LogicalAxis::E => e_spec = Some(&item.spec),
            LogicalAxis::Z => {
            }
            LogicalAxis::Point => {
                return Err(
                    "unstructured point axis 'p' is index-addressed; specify continuous coordinates e.g. ':xsec lon=125..131 lat=34..38'"
                        .to_string(),
                );
            }
        }
    }

    let units = match &state.active_field {
        ActiveField::Variable(name) => meta.variable(name).and_then(|v| v.units.clone()),
        ActiveField::Expression { .. } => None,
    };
    let diff_tag = if state.step_diff_mode { " [DIFF]" } else { "" };

    let x_is_range = matches!(x_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));
    let y_is_range = matches!(y_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));
    let t_is_range = matches!(t_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));
    let e_is_range = matches!(e_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));

    if vertical_axis == LogicalAxis::T {
        return compute_hovmoller_xsec(
            storage, state, spec, x_spec, y_spec, interp, max_dist, units, diff_tag,
        );
    }
    if vertical_axis == LogicalAxis::E {
        return compute_ensemble_transect_xsec(
            storage, state, spec, x_spec, y_spec, interp, max_dist, units, diff_tag,
        );
    }

    if state.z_len < 2 {
        return Err(
            "cannot extract vertical cross-section: dataset has only 1 vertical level (try ':xsec v=t ...' for a Hovmöller time section)"
                .to_string(),
        );
    }
    let nz = state.z_len;
    let z_coords: Vec<f64> = meta
        .z_axis
        .as_ref()
        .map(|a| a.values.clone())
        .filter(|v| v.len() == nz)
        .unwrap_or_else(|| (0..nz).map(|z| z as f64).collect());
    let z_units = meta.z_axis.as_ref().and_then(|a| a.units.clone());
    let flip_z = compute_xsec_flip_z(&z_coords, meta.z_axis.as_ref());

    let is_time_height =
        (spec.preset == XSecPreset::TimeHeight || t_is_range) && !x_is_range && !y_is_range;
    if is_time_height {
        if state.t_len < 2 {
            return Err(
                "cannot extract time-height curtain: dataset has only 1 time step".to_string(),
            );
        }
        let t_indices = resolve_directed_time_indices(t_spec, state.t_len, meta.t_axis.as_ref())?;
        let width = t_indices.len();
        let x_coords: Vec<f64> = t_indices
            .iter()
            .map(|&ti| {
                meta.t_axis
                    .as_ref()
                    .and_then(|a| a.value_at(ti))
                    .unwrap_or(ti as f64)
            })
            .collect();
        let x_labels: Vec<String> = t_indices
            .iter()
            .map(|&ti| {
                meta.t_axis
                    .as_ref()
                    .and_then(|a| a.format_time_at(ti))
                    .unwrap_or_else(|| format!("#{ti}"))
            })
            .collect();

        let explicit_xy = x_spec.is_some() || y_spec.is_some();
        let mut data = Vec::with_capacity(width * nz);
        let (loc_desc, interp_label) = if !explicit_xy && let Some(ref sel) = state.selection {
            for z in 0..nz {
                for &ti in &t_indices {
                    let slice = eval_field_at_tze_with_diff(storage, state, ti, z, state.e_index)?;
                    data.push(sel.compute_stats(&slice).mean);
                }
            }
            (
                format!("{} ({} pts mean)", sel.summary_label(), sel.count()),
                "mean".to_string(),
            )
        } else {
            let (lon, lat) = resolve_single_xy(x_spec, y_spec, state, meta)?;
            let stencil = meta.grid.build_sample_stencil(lon, lat, interp, max_dist);
            for z in 0..nz {
                for &ti in &t_indices {
                    let slice = eval_field_at_tze_with_diff(storage, state, ti, z, state.e_index)?;
                    data.push(stencil.evaluate(&slice));
                }
            }
            (format_lon_lat_compact(lon, lat), interp.name().to_string())
        };

        let active_x_index = t_indices.iter().position(|&ti| ti == state.t_index);
        return Ok(XSecData {
            title: format!(
                "XSEC [{interp_label}] — {}{diff_tag}",
                state.active_field.display_label()
            ),
            subtitle: format!("time-height @ {loc_desc} ({width} steps)"),
            units,
            vertical_axis: LogicalAxis::Z,
            fixed_axis: LogicalAxis::T,
            interp_label,
            slice: Slice2D::new(width, nz, data),
            x_coords,
            x_axis_kind: XSecXAxisKind::Time,
            x_axis_label: "time".to_string(),
            x_labels: Some(x_labels),
            z_coords,
            z_units,
            y_labels: None,
            flip_z,
            active_x_index,
            transect_geo_line: None,
            transect_geo_coords: None,
            transect_refs: None,
            time_indices: Some(t_indices),
        });
    }

    let is_ens_height =
        (spec.preset == XSecPreset::EnsembleHeight || e_is_range) && !x_is_range && !y_is_range;
    if is_ens_height {
        if state.e_len < 2 {
            return Err(
                "cannot extract ensemble section: dataset has only 1 ensemble member".to_string(),
            );
        }
        let e_indices = resolve_directed_axis_indices(e_spec, state.e_len, meta.e_axis.as_ref())?;
        let width = e_indices.len();
        let (lon, lat) = resolve_single_xy(x_spec, y_spec, state, meta)?;
        let stencil = meta.grid.build_sample_stencil(lon, lat, interp, max_dist);
        let mut data = Vec::with_capacity(width * nz);
        for z in 0..nz {
            for &ei in &e_indices {
                let slice = eval_field_at_tze_with_diff(storage, state, state.t_index, z, ei)?;
                data.push(stencil.evaluate(&slice));
            }
        }
        let x_coords: Vec<f64> = e_indices.iter().map(|&e| e as f64).collect();
        let x_labels: Option<Vec<String>> = meta.e_axis.as_ref().and_then(|a| {
            a.labels.as_ref().map(|_| {
                e_indices
                    .iter()
                    .map(|&ei| a.label_at(ei).unwrap_or("").to_string())
                    .collect()
            })
        });
        let active_x_index = e_indices.iter().position(|&e| e == state.e_index);
        let t_lbl = format_t_short(meta, state.t_index);
        return Ok(XSecData {
            title: format!(
                "XSEC [{}] — {}{diff_tag}",
                interp.name(),
                state.active_field.display_label()
            ),
            subtitle: format!(
                "ens-height @ {} ({width} members) | t={t_lbl}",
                format_lon_lat_compact(lon, lat)
            ),
            units,
            vertical_axis: LogicalAxis::Z,
            fixed_axis: LogicalAxis::E,
            interp_label: interp.name().to_string(),
            slice: Slice2D::new(width, nz, data),
            x_coords,
            x_axis_kind: XSecXAxisKind::Ensemble,
            x_axis_label: "ens".to_string(),
            x_labels,
            z_coords,
            z_units,
            y_labels: None,
            flip_z,
            active_x_index,
            transect_geo_line: None,
            transect_geo_coords: None,
            transect_refs: None,
            time_indices: None,
        });
    }

    let single_t = match t_spec {
        Some(ValueSpec::Single(raw)) => meta
            .t_axis
            .as_ref()
            .ok_or_else(|| "dataset lacks time coordinate axis".to_string())?
            .nearest_index_for_query(raw)?,
        _ => state.t_index,
    };

    let use_fast_grid_rowcol = !state.is_unstructured
        && spec.axes.is_empty()
        && spec.samples.is_none()
        && spec.interp.is_none()
        && !t_is_range
        && matches!(
            spec.preset,
            XSecPreset::Auto | XSecPreset::Zonal | XSecPreset::Meridional
        );

    if use_fast_grid_rowcol {
        let mut z_slices = Vec::with_capacity(nz);
        for z in 0..nz {
            z_slices.push(eval_field_at_tze_with_diff(
                storage,
                state,
                single_t,
                z,
                state.e_index,
            )?);
        }
        let nx = z_slices[0].width;
        let ny = z_slices[0].height;
        let has_geo = meta.grid.lon_lat_at(0, 0).is_some();
        let t_lbl = format_t_short(meta, single_t);
        let title = format!(
            "XSEC [grid] — {}{diff_tag}",
            state.active_field.display_label()
        );

        if spec.preset == XSecPreset::Meridional {
            let i = state.cursor.i.min(nx.saturating_sub(1));
            let rev = state.y_descending;
            let j_order: Vec<usize> = if rev {
                (0..ny).rev().collect()
            } else {
                (0..ny).collect()
            };
            let mut data = Vec::with_capacity(ny * nz);
            for slice in &z_slices {
                for &j in &j_order {
                    data.push(slice.get(i, j).unwrap_or(f32::NAN));
                }
            }
            let geo_coords: Vec<(f64, f64)> = j_order
                .iter()
                .map(|&j| meta.grid.lon_lat_at(i, j).unwrap_or((i as f64, j as f64)))
                .collect();
            let x_coords: Vec<f64> = geo_coords.iter().map(|&(_, la)| la).collect();
            let refs: Vec<Option<PointRef>> = j_order
                .iter()
                .map(|&j| Some(PointRef::Grid { i, j }))
                .collect();
            let line = geo_coords.first().copied().zip(geo_coords.last().copied());
            let cur_j = state.cursor.j.min(ny.saturating_sub(1));
            let active_x_index = Some(if rev {
                ny.saturating_sub(1).saturating_sub(cur_j)
            } else {
                cur_j
            });
            let lon_desc = meta
                .grid
                .lon_lat_at(i, cur_j)
                .map(|(lo, _)| {
                    let ld = if lo >= 0.0 { "E" } else { "W" };
                    format!(" ({:.2}°{ld})", lo.abs())
                })
                .unwrap_or_default();
            return Ok(XSecData {
                title,
                subtitle: format!("meridional i={i}{lon_desc} | t={t_lbl}"),
                units,
                vertical_axis: LogicalAxis::Z,
                fixed_axis: LogicalAxis::X,
                interp_label: "grid".to_string(),
                slice: Slice2D::new(ny, nz, data),
                x_coords,
                x_axis_kind: if has_geo {
                    XSecXAxisKind::Lat
                } else {
                    XSecXAxisKind::Index
                },
                x_axis_label: if has_geo { "lat" } else { "y" }.to_string(),
                x_labels: None,
                z_coords,
                z_units,
                y_labels: None,
                flip_z,
                active_x_index,
                transect_geo_line: line,
                transect_geo_coords: has_geo.then_some(geo_coords),
                transect_refs: Some(refs),
                time_indices: None,
            });
        } else {
            let j = state.cursor.j.min(ny.saturating_sub(1));
            let mut data = Vec::with_capacity(nx * nz);
            for slice in &z_slices {
                for i in 0..nx {
                    data.push(slice.get(i, j).unwrap_or(f32::NAN));
                }
            }
            let geo_coords: Vec<(f64, f64)> = (0..nx)
                .map(|i| meta.grid.lon_lat_at(i, j).unwrap_or((i as f64, j as f64)))
                .collect();
            let x_coords: Vec<f64> = geo_coords.iter().map(|&(lo, _)| lo).collect();
            let refs: Vec<Option<PointRef>> = (0..nx)
                .map(|i| Some(PointRef::Grid { i, j }))
                .collect();
            let line = geo_coords.first().copied().zip(geo_coords.last().copied());
            let cur_i = state.cursor.i.min(nx.saturating_sub(1));
            let lat_desc = meta
                .grid
                .lon_lat_at(cur_i, j)
                .map(|(_, la)| {
                    let ad = if la >= 0.0 { "N" } else { "S" };
                    format!(" ({:.2}°{ad})", la.abs())
                })
                .unwrap_or_default();
            return Ok(XSecData {
                title,
                subtitle: format!("zonal j={j}{lat_desc} | t={t_lbl}"),
                units,
                vertical_axis: LogicalAxis::Z,
                fixed_axis: LogicalAxis::Y,
                interp_label: "grid".to_string(),
                slice: Slice2D::new(nx, nz, data),
                x_coords,
                x_axis_kind: if has_geo {
                    XSecXAxisKind::Lon
                } else {
                    XSecXAxisKind::Index
                },
                x_axis_label: if has_geo { "lon" } else { "x" }.to_string(),
                x_labels: None,
                z_coords,
                z_units,
                y_labels: None,
                flip_z,
                active_x_index: Some(cur_i),
                transect_geo_line: line,
                transect_geo_coords: has_geo.then_some(geo_coords),
                transect_refs: Some(refs),
                time_indices: None,
            });
        }
    }

    let built = build_spatial_transect_path(spec, x_spec, y_spec, state, meta)?;
    let width = built.path.len();
    let stencils = meta
        .grid
        .build_transect_stencils(&built.path, interp, max_dist);

    let (data, time_indices, track_tag) = if t_is_range {
        let t_path = resolve_directed_time_indices(t_spec, state.t_len, meta.t_axis.as_ref())?;
        let col_t: Vec<usize> = (0..width)
            .map(|k| {
                let frac = if width <= 1 {
                    0.0
                } else {
                    (k as f64) / ((width - 1) as f64)
                };
                let idx = (frac * ((t_path.len() - 1) as f64)).round() as usize;
                t_path[idx.min(t_path.len() - 1)]
            })
            .collect();
        let mut buf = Vec::with_capacity(width * nz);
        for z in 0..nz {
            for (k, &ti) in col_t.iter().enumerate() {
                let slice = eval_field_at_tze_with_diff(storage, state, ti, z, state.e_index)?;
                buf.push(stencils[k].evaluate(&slice));
            }
        }
        let t0 = format_t_short(meta, *t_path.first().unwrap_or(&0));
        let t1 = format_t_short(meta, *t_path.last().unwrap_or(&0));
        (buf, Some(col_t), format!(" | track t={t0}..{t1}"))
    } else {
        let mut buf = Vec::with_capacity(width * nz);
        for z in 0..nz {
            let slice = eval_field_at_tze_with_diff(storage, state, single_t, z, state.e_index)?;
            for st in &stencils {
                buf.push(st.evaluate(&slice));
            }
        }
        let t_lbl = format_t_short(meta, single_t);
        (buf, None, format!(" | t={t_lbl}"))
    };

    let refs: Vec<Option<PointRef>> = stencils.iter().map(|s| s.nearest).collect();
    let active_x_index = find_closest_transect_col(&built.path, state, meta);

    Ok(XSecData {
        title: format!(
            "XSEC [{}] — {}{diff_tag}",
            interp.name(),
            state.active_field.display_label()
        ),
        subtitle: format!("{}{track_tag}", built.subtitle),
        units,
        vertical_axis: LogicalAxis::Z,
        fixed_axis: built.fixed_axis,
        interp_label: interp.name().to_string(),
        slice: Slice2D::new(width, nz, data),
        x_coords: built.x_coords,
        x_axis_kind: built.x_axis_kind,
        x_axis_label: built.x_axis_label,
        x_labels: None,
        z_coords,
        z_units,
        y_labels: None,
        flip_z,
        active_x_index,
        transect_geo_line: Some((built.start, built.end)),
        transect_geo_coords: built.has_geo.then_some(built.path),
        transect_refs: Some(refs),
        time_indices,
    })
}

#[allow(clippy::too_many_arguments)]
fn compute_hovmoller_xsec(
    storage: &CachedStorage,
    state: &ViewerState,
    spec: &XSecSpec,
    x_spec: Option<&ValueSpec>,
    y_spec: Option<&ValueSpec>,
    interp: InterpMethod,
    max_dist: Option<f64>,
    units: Option<String>,
    diff_tag: &str,
) -> Result<XSecData, String> {
    if state.t_len < 2 {
        return Err("cannot extract Hovmöller section: dataset has only 1 time step".to_string());
    }
    let meta = storage.metadata();
    let built = build_spatial_transect_path(spec, x_spec, y_spec, state, meta)?;
    let width = built.path.len();
    let nt = state.t_len;
    let stencils = meta
        .grid
        .build_transect_stencils(&built.path, interp, max_dist);

    let mut data = Vec::with_capacity(width * nt);
    for t in 0..nt {
        let slice = eval_field_at_tze_with_diff(storage, state, t, state.z_index, state.e_index)?;
        for st in &stencils {
            data.push(st.evaluate(&slice));
        }
    }
    let t_coords: Vec<f64> = meta
        .t_axis
        .as_ref()
        .map(|a| a.values.clone())
        .filter(|v| v.len() == nt)
        .unwrap_or_else(|| (0..nt).map(|t| t as f64).collect());
    let y_labels: Vec<String> = (0..nt).map(|t| format_t_short(meta, t)).collect();
    let z_lbl = meta
        .z_axis
        .as_ref()
        .and_then(|a| {
            a.value_at(state.z_index)
                .map(|v| format!("{v:.0}{}", a.units.as_deref().unwrap_or("")))
        })
        .unwrap_or_else(|| format!("#{}", state.z_index));
    let refs: Vec<Option<PointRef>> = stencils.iter().map(|s| s.nearest).collect();
    let active_x_index = find_closest_transect_col(&built.path, state, meta);

    Ok(XSecData {
        title: format!(
            "HOVMÖLLER [{}] — {}{diff_tag}",
            interp.name(),
            state.active_field.display_label()
        ),
        subtitle: format!("{} | z={z_lbl}", built.subtitle),
        units,
        vertical_axis: LogicalAxis::T,
        fixed_axis: built.fixed_axis,
        interp_label: interp.name().to_string(),
        slice: Slice2D::new(width, nt, data),
        x_coords: built.x_coords,
        x_axis_kind: built.x_axis_kind,
        x_axis_label: built.x_axis_label,
        x_labels: None,
        z_coords: t_coords,
        z_units: None,
        y_labels: Some(y_labels),
        flip_z: false,
        active_x_index,
        transect_geo_line: Some((built.start, built.end)),
        transect_geo_coords: built.has_geo.then_some(built.path),
        transect_refs: Some(refs),
        time_indices: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn compute_ensemble_transect_xsec(
    storage: &CachedStorage,
    state: &ViewerState,
    spec: &XSecSpec,
    x_spec: Option<&ValueSpec>,
    y_spec: Option<&ValueSpec>,
    interp: InterpMethod,
    max_dist: Option<f64>,
    units: Option<String>,
    diff_tag: &str,
) -> Result<XSecData, String> {
    if state.e_len < 2 {
        return Err(
            "cannot extract ensemble section: dataset has only 1 ensemble member".to_string(),
        );
    }
    let meta = storage.metadata();
    let built = build_spatial_transect_path(spec, x_spec, y_spec, state, meta)?;
    let width = built.path.len();
    let ne = state.e_len;
    let stencils = meta
        .grid
        .build_transect_stencils(&built.path, interp, max_dist);

    let mut data = Vec::with_capacity(width * ne);
    for e in 0..ne {
        let slice = eval_field_at_tze_with_diff(storage, state, state.t_index, state.z_index, e)?;
        for st in &stencils {
            data.push(st.evaluate(&slice));
        }
    }
    let e_coords: Vec<f64> = meta
        .e_axis
        .as_ref()
        .map(|a| a.values.clone())
        .filter(|v| v.len() == ne)
        .unwrap_or_else(|| (0..ne).map(|e| e as f64).collect());
    let y_labels: Vec<String> = (0..ne)
        .map(|e| {
            meta.e_axis
                .as_ref()
                .and_then(|a| a.label_at(e).map(ToString::to_string))
                .unwrap_or_else(|| format!("e#{e}"))
        })
        .collect();
    let t_lbl = format_t_short(meta, state.t_index);
    let refs: Vec<Option<PointRef>> = stencils.iter().map(|s| s.nearest).collect();
    let active_x_index = find_closest_transect_col(&built.path, state, meta);

    Ok(XSecData {
        title: format!(
            "ENSEMBLE XSEC [{}] — {}{diff_tag}",
            interp.name(),
            state.active_field.display_label()
        ),
        subtitle: format!("{} ({ne} members) | t={t_lbl}", built.subtitle),
        units,
        vertical_axis: LogicalAxis::E,
        fixed_axis: built.fixed_axis,
        interp_label: interp.name().to_string(),
        slice: Slice2D::new(width, ne, data),
        x_coords: built.x_coords,
        x_axis_kind: built.x_axis_kind,
        x_axis_label: built.x_axis_label,
        x_labels: None,
        z_coords: e_coords,
        z_units: None,
        y_labels: Some(y_labels),
        flip_z: false,
        active_x_index,
        transect_geo_line: Some((built.start, built.end)),
        transect_geo_coords: built.has_geo.then_some(built.path),
        transect_refs: Some(refs),
        time_indices: None,
    })
}

struct BuiltSpatialPath {
    start: (f64, f64),
    end: (f64, f64),
    path: Vec<(f64, f64)>,
    x_coords: Vec<f64>,
    x_axis_kind: XSecXAxisKind,
    x_axis_label: String,
    fixed_axis: LogicalAxis,
    has_geo: bool,
    subtitle: String,
}

fn build_spatial_transect_path(
    spec: &XSecSpec,
    x_spec: Option<&ValueSpec>,
    y_spec: Option<&ValueSpec>,
    state: &ViewerState,
    meta: &DatasetMetadata,
) -> Result<BuiltSpatialPath, String> {
    let has_geo = meta.grid.coordinate_bounds().is_some();
    let ((dom_x0, dom_x1), (dom_y0, dom_y1)) = if state.is_unstructured {
        if let Some(vp) = state.geo_viewport.or(state.full_geo_bounds) {
            ((vp.lon_min, vp.lon_max), (vp.lat_min, vp.lat_max))
        } else {
            meta.grid
                .coordinate_bounds()
                .unwrap_or(((0.0, 1.0), (0.0, 1.0)))
        }
    } else {
        meta.grid.coordinate_bounds().unwrap_or((
            (0.0, state.grid_width.saturating_sub(1) as f64),
            (0.0, state.grid_height.saturating_sub(1) as f64),
        ))
    };

    let cur_pt = if state.is_unstructured {
        PointRef::Point(state.cursor.i)
    } else {
        PointRef::Grid {
            i: state.cursor.i,
            j: state.cursor.j,
        }
    };
    let (cur_x, cur_y) = meta
        .grid
        .lon_lat_of(cur_pt)
        .unwrap_or((state.cursor.i as f64, state.cursor.j as f64));

    let resolve_axis_endpoints =
        |ax: Option<&ValueSpec>, cur: f64, lo: f64, hi: f64, default_span: bool, name: &str|
         -> Result<(f64, f64, bool), String> {
            match ax {
                Some(ValueSpec::All) => Ok((lo, hi, true)),
                Some(ValueSpec::Single(s)) => {
                    let v = s
                        .parse::<f64>()
                        .map_err(|_| format!("invalid {name} coordinate '{s}'"))?;
                    Ok((v, v, false))
                }
                Some(ValueSpec::Range { start, end }) => {
                    let a = match start {
                        Some(s) => s
                            .parse::<f64>()
                            .map_err(|_| format!("invalid {name} start '{s}'"))?,
                        None => lo,
                    };
                    let b = match end {
                        Some(s) => s
                            .parse::<f64>()
                            .map_err(|_| format!("invalid {name} end '{s}'"))?,
                        None => hi,
                    };
                    Ok((a, b, (b - a).abs() > 1e-9))
                }
                None => {
                    if default_span {
                        Ok((lo, hi, true))
                    } else {
                        Ok((cur, cur, false))
                    }
                }
            }
        };

    let x_explicit_range = matches!(x_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));
    let y_explicit_range = matches!(y_spec, Some(ValueSpec::All | ValueSpec::Range { .. }));
    let default_span_x = !(x_explicit_range
        || y_explicit_range
        || spec.preset == XSecPreset::Meridional
        || (x_spec.is_some() && y_spec.is_none()));
    let default_span_y = !(x_explicit_range || y_explicit_range) && !default_span_x;

    let (x0, x1, x_varies) =
        resolve_axis_endpoints(x_spec, cur_x, dom_x0, dom_x1, default_span_x, "lon/x")?;
    let (y0, y1, y_varies) =
        resolve_axis_endpoints(y_spec, cur_y, dom_y0, dom_y1, default_span_y, "lat/y")?;

    let default_n = if state.is_unstructured {
        96
    } else if x_varies && y_varies {
        128
    } else if x_varies {
        state.grid_width.clamp(32, 256)
    } else {
        state.grid_height.clamp(32, 256)
    };
    let n_samples = spec.samples.unwrap_or(default_n).clamp(2, 2048);

    let mut path = Vec::with_capacity(n_samples);
    for k in 0..n_samples {
        let f = (k as f64) / ((n_samples - 1) as f64);
        path.push((x0 + f * (x1 - x0), y0 + f * (y1 - y0)));
    }

    let (x_coords, x_axis_kind, x_axis_label, fixed_axis, subtitle) = if x_varies && y_varies {
        let mut dists = Vec::with_capacity(n_samples);
        for &(lo, la) in &path {
            let d = if has_geo {
                haversine_km(x0, y0, lo, la)
            } else {
                ((lo - x0).powi(2) + (la - y0).powi(2)).sqrt()
            };
            dists.push(d);
        }
        let total = *dists.last().unwrap_or(&0.0);
        let sub = if has_geo {
            format!(
                "{} -> {} ({total:.0} km, {n_samples} pts)",
                format_lon_lat_compact(x0, y0),
                format_lon_lat_compact(x1, y1),
            )
        } else {
            format!("({x0:.1},{y0:.1}) -> ({x1:.1},{y1:.1}) ({n_samples} pts)")
        };
        (
            dists,
            if has_geo {
                XSecXAxisKind::DistanceKm
            } else {
                XSecXAxisKind::Index
            },
            if has_geo { "km" } else { "dist" }.to_string(),
            LogicalAxis::Point,
            sub,
        )
    } else if y_varies {
        let coords: Vec<f64> = path.iter().map(|&(_, la)| la).collect();
        let sub = if has_geo {
            let ld = if x0 >= 0.0 { "E" } else { "W" };
            format!(
                "meridional {:.2}°{ld} [{:.1}°..{:.1}°]",
                x0.abs(),
                y0,
                y1
            )
        } else {
            format!("meridional x={x0:.1} [{y0:.1}..{y1:.1}]")
        };
        (
            coords,
            if has_geo {
                XSecXAxisKind::Lat
            } else {
                XSecXAxisKind::Index
            },
            if has_geo { "lat" } else { "y" }.to_string(),
            LogicalAxis::X,
            sub,
        )
    } else {
        let coords: Vec<f64> = path.iter().map(|&(lo, _)| lo).collect();
        let sub = if has_geo {
            let ad = if y0 >= 0.0 { "N" } else { "S" };
            format!("zonal {:.2}°{ad} [{:.1}°..{:.1}°]", y0.abs(), x0, x1)
        } else {
            format!("zonal y={y0:.1} [{x0:.1}..{x1:.1}]")
        };
        (
            coords,
            if has_geo {
                XSecXAxisKind::Lon
            } else {
                XSecXAxisKind::Index
            },
            if has_geo { "lon" } else { "x" }.to_string(),
            LogicalAxis::Y,
            sub,
        )
    };

    Ok(BuiltSpatialPath {
        start: (x0, y0),
        end: (x1, y1),
        path,
        x_coords,
        x_axis_kind,
        x_axis_label,
        fixed_axis,
        has_geo,
        subtitle,
    })
}

fn resolve_single_xy(
    x_spec: Option<&ValueSpec>,
    y_spec: Option<&ValueSpec>,
    state: &ViewerState,
    meta: &DatasetMetadata,
) -> Result<(f64, f64), String> {
    let cur_pt = if state.is_unstructured {
        PointRef::Point(state.cursor.i)
    } else {
        PointRef::Grid {
            i: state.cursor.i,
            j: state.cursor.j,
        }
    };
    let (cur_x, cur_y) = meta
        .grid
        .lon_lat_of(cur_pt)
        .unwrap_or((state.cursor.i as f64, state.cursor.j as f64));
    let x = match x_spec {
        Some(ValueSpec::Single(s)) => s
            .parse::<f64>()
            .map_err(|_| format!("invalid lon/x value '{s}'"))?,
        _ => cur_x,
    };
    let y = match y_spec {
        Some(ValueSpec::Single(s)) => s
            .parse::<f64>()
            .map_err(|_| format!("invalid lat/y value '{s}'"))?,
        _ => cur_y,
    };
    Ok((x, y))
}

fn resolve_directed_time_indices(
    spec: Option<&ValueSpec>,
    t_len: usize,
    t_axis: Option<&CoordAxis>,
) -> Result<Vec<usize>, String> {
    if t_len == 0 {
        return Err("dataset has empty time axis".to_string());
    }
    let (a, b) = match spec {
        None | Some(ValueSpec::All) => (0, t_len - 1),
        Some(ValueSpec::Single(raw)) => {
            let idx = resolve_t_token(raw, t_len, t_axis)?;
            (idx, idx)
        }
        Some(ValueSpec::Range { start, end }) => {
            let s = match start {
                Some(raw) => resolve_t_token(raw, t_len, t_axis)?,
                None => 0,
            };
            let e = match end {
                Some(raw) => resolve_t_token(raw, t_len, t_axis)?,
                None => t_len - 1,
            };
            (s, e)
        }
    };
    Ok(if a <= b {
        (a..=b).collect()
    } else {
        (b..=a).rev().collect()
    })
}

fn resolve_t_token(raw: &str, t_len: usize, t_axis: Option<&CoordAxis>) -> Result<usize, String> {
    if let Some(ax) = t_axis {
        return ax.nearest_index_for_query(raw);
    }
    let idx = raw
        .parse::<usize>()
        .map_err(|_| format!("invalid time coordinate '{raw}'"))?;
    Ok(idx.min(t_len.saturating_sub(1)))
}

fn resolve_directed_axis_indices(
    spec: Option<&ValueSpec>,
    len: usize,
    axis: Option<&CoordAxis>,
) -> Result<Vec<usize>, String> {
    if len == 0 {
        return Err("dataset has empty axis".to_string());
    }
    let (a, b) = match spec {
        None | Some(ValueSpec::All) => (0, len - 1),
        Some(ValueSpec::Single(raw)) => {
            let idx = match axis {
                Some(ax) => ax.nearest_index_for_query(raw)?,
                None => raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid axis value '{raw}'"))?
                    .min(len - 1),
            };
            (idx, idx)
        }
        Some(ValueSpec::Range { start, end }) => {
            let s = match start {
                Some(raw) => match axis {
                    Some(ax) => ax.nearest_index_for_query(raw)?,
                    None => raw
                        .parse::<usize>()
                        .map_err(|_| format!("invalid start '{raw}'"))?
                        .min(len - 1),
                },
                None => 0,
            };
            let e = match end {
                Some(raw) => match axis {
                    Some(ax) => ax.nearest_index_for_query(raw)?,
                    None => raw
                        .parse::<usize>()
                        .map_err(|_| format!("invalid end '{raw}'"))?
                        .min(len - 1),
                },
                None => len - 1,
            };
            (s, e)
        }
    };
    Ok(if a <= b {
        (a..=b).collect()
    } else {
        (b..=a).rev().collect()
    })
}

fn find_closest_transect_col(
    path: &[(f64, f64)],
    state: &ViewerState,
    meta: &DatasetMetadata,
) -> Option<usize> {
    if path.is_empty() {
        return None;
    }
    let pt = if state.is_unstructured {
        PointRef::Point(state.cursor.i)
    } else {
        PointRef::Grid {
            i: state.cursor.i,
            j: state.cursor.j,
        }
    };
    let (cx, cy) = meta
        .grid
        .lon_lat_of(pt)
        .unwrap_or((state.cursor.i as f64, state.cursor.j as f64));
    path.iter()
        .enumerate()
        .min_by(|(_, (ax, ay)), (_, (bx, by))| {
            let da = (ax - cx).powi(2) + (ay - cy).powi(2);
            let db = (bx - cx).powi(2) + (by - cy).powi(2);
            da.total_cmp(&db)
        })
        .map(|(idx, _)| idx)
}

fn format_lon_lat_compact(lon: f64, lat: f64) -> String {
    let ld = if lon >= 0.0 { "E" } else { "W" };
    let ad = if lat >= 0.0 { "N" } else { "S" };
    format!("{:.2}°{ld},{:.2}°{ad}", lon.abs(), lat.abs())
}

fn format_t_short(meta: &DatasetMetadata, t_index: usize) -> String {
    meta.t_axis
        .as_ref()
        .and_then(|a| a.format_time_at(t_index))
        .unwrap_or_else(|| format!("#{t_index}"))
}

fn compute_xsec_flip_z(z_coords: &[f64], z_axis: Option<&CoordAxis>) -> bool {
    if z_coords.len() < 2 {
        return false;
    }
    let first = z_coords[0];
    let last = *z_coords.last().unwrap_or(&first);
    if !first.is_finite() || !last.is_finite() || (first - last).abs() < 1e-12 {
        return false;
    }
    let positive_down = match z_axis.and_then(|a| a.positive) {
        Some(VerticalDirection::Down) => true,
        Some(VerticalDirection::Up) => false,
        None => z_axis.and_then(|a| a.units.as_deref()).is_some_and(|u| {
            let ul = u.to_ascii_lowercase();
            ul.contains("pa") || ul.contains("mb") || ul.contains("bar")
        }),
    };
    if positive_down {
        first < last
    } else {
        first > last
    }
}

fn eval_field_at_tz_with_diff(
    storage: &CachedStorage,
    state: &ViewerState,
    t: usize,
    z: usize,
) -> Result<Arc<Slice2D>, String> {
    eval_field_at_tze_with_diff(storage, state, t, z, state.e_index)
}

fn eval_field_at_tze_with_diff(
    storage: &CachedStorage,
    state: &ViewerState,
    t: usize,
    z: usize,
    e: usize,
) -> Result<Arc<Slice2D>, String> {
    let base = eval_field_at_tze(storage, state, t, z, e)?;
    if !state.step_diff_mode {
        return Ok(base);
    }
    if t == 0 {
        return Ok(Arc::new(Slice2D::new(
            base.width,
            base.height,
            vec![f32::NAN; base.data.len()],
        )));
    }
    let prev = eval_field_at_tze(storage, state, t - 1, z, e)?;
    let diff_data: Vec<f32> = base
        .data
        .iter()
        .zip(prev.data.iter())
        .map(|(&c, &p)| c - p)
        .collect();
    Ok(Arc::new(Slice2D::new(base.width, base.height, diff_data)))
}

fn eval_field_at_tze(
    storage: &CachedStorage,
    state: &ViewerState,
    t: usize,
    z: usize,
    e: usize,
) -> Result<Arc<Slice2D>, String> {
    match &state.active_field {
        ActiveField::Variable(name) => storage
            .get_slice_2d(&SliceRequest::new(name.clone(), t, z, e))
            .map_err(|e| e.to_string()),
        ActiveField::Expression { ast, .. } => {
            let expr_key = format!("expr:{ast}:t={t}:z={z}:e={e}");
            if let Some(cached) = storage.get_derived(&expr_key) {
                return Ok(cached);
            }
            let provider = StorageSliceProvider::new(storage, t, z, e);
            let slice = Arc::new(eval_expr(ast, &provider).map_err(|e| e.to_string())?);
            storage.put_derived(expr_key, Arc::clone(&slice));
            Ok(slice)
        }
    }
}
