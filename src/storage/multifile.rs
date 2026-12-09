use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use lru::LruCache;

use crate::descriptor::{
    CalendarKind, ConcatAxis, DuplicateTimePolicy, LogicalAxis, MetadataPriority,
    ResolvedDescriptor,
};

use super::time::{CfDateTime, CfTimeSpec, TimeUnit};
use super::{
    CoordAxis, DatasetMetadata, Slice2D, SliceRequest, StorageBackend, StorageError, open_dataset,
};

const MAX_OPEN_FILE_HANDLES: usize = 16;

#[derive(Debug, Clone, Copy)]
struct TimeSlot {
    file_idx: usize,
    local_t: usize,
    canonical_val: f64,
    datetime: Option<CfDateTime>,
}

#[derive(Debug, Clone, Copy)]
struct EnsembleSlot {
    file_idx: usize,
    local_e: usize,
    file_t_len: usize,
}

enum ConcatLayout {
    Time {
        time_map: Vec<TimeSlot>,
    },
    Ensemble {
        member_map: Vec<EnsembleSlot>,
        max_t_len: usize,
        file_time_maps: Option<Vec<Vec<u32>>>,
    },
}

pub struct MultiFileBackend {
    metadata: DatasetMetadata,
    resolved: ResolvedDescriptor,
    file_paths: Vec<PathBuf>,
    layout: ConcatLayout,
    open_handles: Mutex<LruCache<usize, Arc<dyn StorageBackend>>>,
}

impl MultiFileBackend {
    pub fn open(
        paths: Vec<PathBuf>,
        resolved: &ResolvedDescriptor,
    ) -> Result<Self, StorageError> {
        if paths.is_empty() {
            return Err(StorageError::Backend(
                "multi-file dataset requires at least one file".to_string(),
            ));
        }

        let explicit_concat = resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.concat_axis);
        let explicit_dup = resolved
            .descriptor
            .dataset
            .as_ref()
            .and_then(|d| d.duplicate_time);
        let dup_policy = explicit_dup.unwrap_or_default();

        let cap = NonZeroUsize::new(MAX_OPEN_FILE_HANDLES).expect("cap >= 1");
        let mut handle_pool: LruCache<usize, Arc<dyn StorageBackend>> = LruCache::new(cap);

        let mut per_file_metas: Vec<DatasetMetadata> = Vec::with_capacity(paths.len());
        for (idx, path) in paths.iter().enumerate() {
            let boxed = open_dataset(path, resolved)?;
            let meta = boxed.metadata().clone();
            per_file_metas.push(meta);
            if idx < MAX_OPEN_FILE_HANDLES {
                let arc_backend: Arc<dyn StorageBackend> = Arc::from(boxed);
                handle_pool.put(idx, arc_backend);
            }
        }

        let mut merged_meta = per_file_metas[0].clone();
        let ref_dims = merged_meta.grid.dims();
        let ref_unstructured = merged_meta.grid.is_unstructured();
        let ref_z_len = merged_meta.z_axis.as_ref().map_or(1, |a| a.len.max(1));

        let mut common_vars: HashSet<String> = merged_meta
            .plottable_variable_names()
            .into_iter()
            .collect();

        for (idx, meta) in per_file_metas.iter().enumerate().skip(1) {
            let dims = meta.grid.dims();
            if dims != ref_dims || meta.grid.is_unstructured() != ref_unstructured {
                return Err(StorageError::GridMismatch(format!(
                    "'{}' ({}x{}, unstructured={}) vs '{}' ({}x{}, unstructured={})",
                    paths[idx].display(),
                    dims.0,
                    dims.1,
                    meta.grid.is_unstructured(),
                    paths[0].display(),
                    ref_dims.0,
                    ref_dims.1,
                    ref_unstructured,
                )));
            }
            let z_len = meta.z_axis.as_ref().map_or(1, |a| a.len.max(1));
            if z_len != ref_z_len {
                return Err(StorageError::Backend(format!(
                    "multi-file vertical level mismatch at '{}' (z={z_len}) vs '{}' (z={ref_z_len})",
                    paths[idx].display(),
                    paths[0].display(),
                )));
            }
            let file_vars: HashSet<String> = meta.plottable_variable_names().into_iter().collect();
            for missing in common_vars.difference(&file_vars).cloned().collect::<Vec<_>>() {
                merged_meta.diagnostics.warn(format!(
                    "multi-file: variable '{missing}' missing from '{}' — excluded from virtual dataset",
                    paths[idx].display()
                ));
                common_vars.remove(&missing);
            }
        }

        if common_vars.is_empty() {
            return Err(StorageError::Backend(
                "multi-file dataset has no common plottable variables across input files"
                    .to_string(),
            ));
        }
        merged_meta
            .variables
            .retain(|v| v.is_coordinate || common_vars.contains(&v.name));

        let inferred_file_dts: Option<Vec<CfDateTime>> =
            if per_file_metas.iter().all(|m| m.t_axis.is_none()) {
                let parsed: Option<Vec<CfDateTime>> =
                    paths.iter().map(|p| infer_filename_datetime(p)).collect();
                parsed.filter(|v| v.len() == paths.len())
            } else {
                None
            };

        let inferred_cf_spec: Option<(CfTimeSpec, String)> = inferred_file_dts.as_ref().map(|dts| {
            let origin = dts.iter().copied().min().expect("non-empty paths");
            let unit = if dts.iter().any(|d| d.second != 0) {
                TimeUnit::Seconds
            } else if dts.iter().any(|d| d.minute != 0) {
                TimeUnit::Minutes
            } else if dts.iter().any(|d| d.hour != 0) {
                TimeUnit::Hours
            } else {
                TimeUnit::Days
            };
            let unit_word = match unit {
                TimeUnit::Seconds => "seconds",
                TimeUnit::Minutes => "minutes",
                TimeUnit::Hours => "hours",
                TimeUnit::Days => "days",
            };
            let units_str = format!(
                "{unit_word} since {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                origin.year, origin.month, origin.day, origin.hour, origin.minute, origin.second
            );
            (
                CfTimeSpec {
                    unit,
                    origin,
                    calendar: CalendarKind::Standard,
                },
                units_str,
            )
        });

        let base_cf_spec: Option<CfTimeSpec> = per_file_metas
            .iter()
            .find_map(|m| m.t_axis.as_ref().and_then(CoordAxis::cf_time_spec))
            .or_else(|| inferred_cf_spec.as_ref().map(|(spec, _)| *spec));

        if let Some(ref dts) = inferred_file_dts {
            let first = dts.iter().copied().min().map(CfDateTime::format_compact).unwrap_or_default();
            let last = dts.iter().copied().max().map(CfDateTime::format_compact).unwrap_or_default();
            merged_meta.diagnostics.record(
                "dataset.time_inferred",
                MetadataPriority::MinimalInference,
                format!(
                    "inferred {} snapshot timestamps from filenames ({first} .. {last})",
                    dts.len()
                ),
            );
        }

        let mut raw_slots: Vec<TimeSlot> = Vec::new();
        let mut all_have_cf_dates = base_cf_spec.is_some();
        let mut all_encode_to_base = base_cf_spec.is_some();
        let mut comparable_numeric = true;
        let mut synthetic_counter = 0_usize;

        for (file_idx, meta) in per_file_metas.iter().enumerate() {
            let t_axis_opt = meta.t_axis.as_ref();
            let t_len = t_axis_opt.map_or(1, |a| a.len.max(1));
            let file_cf_spec = t_axis_opt.and_then(CoordAxis::cf_time_spec);

            for local_t in 0..t_len {
                let raw_val = t_axis_opt.and_then(|a| a.value_at(local_t));
                let decoded_dt = match (file_cf_spec, raw_val) {
                    (Some(fspec), Some(v)) => fspec.decode(v),
                    _ => inferred_file_dts.as_ref().and_then(|dts| dts.get(file_idx).copied()),
                };
                if decoded_dt.is_none() {
                    all_have_cf_dates = false;
                }
                let canonical_val = match (base_cf_spec, decoded_dt, raw_val) {
                    (Some(base), Some(dt), _) => {
                        if let Some(enc) = base.encode(dt) {
                            enc
                        } else {
                            all_encode_to_base = false;
                            dt.approx_days()
                        }
                    }
                    (None, None, Some(v)) if v.is_finite() => {
                        all_encode_to_base = false;
                        v
                    }
                    _ => {
                        all_encode_to_base = false;
                        comparable_numeric = false;
                        synthetic_counter as f64
                    }
                };
                raw_slots.push(TimeSlot {
                    file_idx,
                    local_t,
                    canonical_val,
                    datetime: decoded_dt,
                });
                synthetic_counter += 1;
            }
        }

        let comparable_time = all_have_cf_dates || comparable_numeric;
        let dup_eps = if all_encode_to_base {
            base_cf_spec.map_or(1e-6, |spec| 1.0 / spec.unit.seconds_per_unit())
        } else {
            1e-6
        };

        let requested_axis = explicit_concat.unwrap_or(ConcatAxis::Auto);
        let (use_ensemble, auto_reason) = match requested_axis {
            ConcatAxis::Time => (false, None),
            ConcatAxis::Ensemble => (true, None),
            ConcatAxis::Buffers => {
                return Err(StorageError::Backend(
                    "ConcatAxis::Buffers must be opened via the multi-buffer manager".to_string(),
                ));
            }
            ConcatAxis::Auto => {
                if explicit_dup.is_some() || !comparable_time || paths.len() < 2 {
                    (false, None)
                } else {
                    let max_overlap_frac = compute_cross_file_overlap_ratio(
                        &raw_slots,
                        all_have_cf_dates,
                        dup_eps,
                    );
                    if max_overlap_frac >= 0.5 {
                        let pct = (max_overlap_frac * 100.0).round() as usize;
                        (
                            true,
                            Some(format!(
                                "auto -> ensemble ({} files share {pct}% overlapping timestamps; pass --concat-axis t to join along time)",
                                paths.len()
                            )),
                        )
                    } else {
                        (false, None)
                    }
                }
            }
        };

        let short_file_labels = extract_short_file_labels(&paths);

        let layout = if use_ensemble {
            let mut member_map: Vec<EnsembleSlot> = Vec::new();
            let mut member_labels: Vec<String> = Vec::new();
            let mut max_t_len = 1_usize;
            let mut min_t_len = usize::MAX;
            let mut longest_t_file = 0_usize;

            for (file_idx, meta) in per_file_metas.iter().enumerate() {
                let file_t_len = meta.t_axis.as_ref().map_or(1, |a| a.len.max(1));
                let file_e_len = meta.e_axis.as_ref().map_or(1, |a| a.len.max(1));
                if file_t_len > max_t_len {
                    max_t_len = file_t_len;
                    longest_t_file = file_idx;
                }
                min_t_len = min_t_len.min(file_t_len);

                let base_lbl = &short_file_labels[file_idx];
                for local_e in 0..file_e_len {
                    let lbl = if file_e_len == 1 {
                        base_lbl.clone()
                    } else if let Some(inner) = meta.e_axis.as_ref().and_then(|a| a.label_at(local_e))
                    {
                        format!("{base_lbl}/{inner}")
                    } else {
                        format!("{base_lbl}#{local_e}")
                    };
                    member_map.push(EnsembleSlot {
                        file_idx,
                        local_e,
                        file_t_len,
                    });
                    member_labels.push(lbl);
                }
            }

            let total_e = member_map.len();

            let needs_date_alignment = max_t_len > 1 && all_have_cf_dates && {
                let first_start = raw_slots
                    .iter()
                    .find(|s| s.file_idx == 0)
                    .and_then(|s| s.datetime);
                let first_end = raw_slots
                    .iter()
                    .rev()
                    .find(|s| s.file_idx == 0)
                    .and_then(|s| s.datetime);
                let mut diff = min_t_len != max_t_len || !all_encode_to_base;
                if !diff {
                    for f in 1..paths.len() {
                        let fs = raw_slots
                            .iter()
                            .find(|s| s.file_idx == f)
                            .and_then(|s| s.datetime);
                        let fe = raw_slots
                            .iter()
                            .rev()
                            .find(|s| s.file_idx == f)
                            .and_then(|s| s.datetime);
                        if fs != first_start || fe != first_end {
                            diff = true;
                            break;
                        }
                    }
                }
                diff
            };

            let file_time_maps = if needs_date_alignment {
                let mut union_dates: Vec<CfDateTime> = raw_slots
                    .iter()
                    .filter_map(|s| s.datetime)
                    .collect();
                union_dates.sort_unstable();
                union_dates.dedup();

                let date_to_global: HashMap<CfDateTime, usize> = union_dates
                    .iter()
                    .enumerate()
                    .map(|(gi, &dt)| (dt, gi))
                    .collect();
                let mut maps: Vec<Vec<u32>> = vec![vec![u32::MAX; union_dates.len()]; paths.len()];
                for s in &raw_slots {
                    if let Some(dt) = s.datetime
                        && let Some(&gi) = date_to_global.get(&dt)
                    {
                        maps[s.file_idx][gi] = s.local_t as u32;
                    }
                }

                max_t_len = union_dates.len();
                let first_dt = union_dates.first().map(|d| d.format_compact()).unwrap_or_default();
                let last_dt = union_dates.last().map(|d| d.format_compact()).unwrap_or_default();
                merged_meta.diagnostics.record(
                    "dataset.time_alignment",
                    MetadataPriority::MinimalInference,
                    format!(
                        "aligned {} members by calendar date ({first_dt} .. {last_dt}, {max_t_len} dates; out-of-range dates show NaN)",
                        paths.len()
                    ),
                );
                let approx_vals: Vec<f64> = union_dates.iter().map(|d| d.approx_days()).collect();
                let t_name = per_file_metas[longest_t_file]
                    .t_axis
                    .as_ref()
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| "time".to_string());
                merged_meta.t_axis = Some(CoordAxis {
                    name: t_name,
                    logical: LogicalAxis::T,
                    len: max_t_len,
                    values: approx_vals,
                    labels: None,
                    dates: Some(union_dates),
                    units: Some("unified calendar date".to_string()),
                    positive: None,
                    calendar: None,
                });
                Some(maps)
            } else {
                if min_t_len < max_t_len {
                    merged_meta.diagnostics.warn(format!(
                        "multi-file ensemble: member time lengths vary ({min_t_len}..{max_t_len} steps); shorter members return NaN past their end"
                    ));
                }
                merged_meta.t_axis = per_file_metas[longest_t_file].t_axis.clone();
                None
            };

            merged_meta.e_axis = Some(CoordAxis {
                name: "member".to_string(),
                logical: LogicalAxis::E,
                len: total_e,
                values: (0..total_e).map(|i| i as f64).collect(),
                labels: Some(member_labels.clone()),
                dates: None,
                units: None,
                positive: None,
                calendar: None,
            });

            for var in &mut merged_meta.variables {
                if !var.is_plottable() {
                    continue;
                }
                if let Some((pos, _)) = var.axis_position(LogicalAxis::E) {
                    var.dims[pos].1 = total_e;
                } else {
                    var.dims.insert(0, ("member".to_string(), total_e));
                    var.logical_axes.insert(0, Some(LogicalAxis::E));
                }
                if let Some((t_pos, _)) = var.axis_position(LogicalAxis::T) {
                    var.dims[t_pos].1 = max_t_len;
                }
            }

            let first_lbl = member_labels.first().map(String::as_str).unwrap_or("e0");
            let last_lbl = member_labels.last().map(String::as_str).unwrap_or("eN");
            merged_meta.path = PathBuf::from(format!(
                "{first_lbl}..{last_lbl} ({total_e} members)"
            ));

            merged_meta.diagnostics.record(
                "dataset.concat_axis",
                if auto_reason.is_some() {
                    MetadataPriority::MinimalInference
                } else {
                    MetadataPriority::OverlayDescriptor
                },
                auto_reason.unwrap_or_else(|| {
                    format!("ensemble ({} files -> {total_e} members)", paths.len())
                }),
            );
            for (idx, (p, lbl)) in paths.iter().zip(short_file_labels.iter()).enumerate() {
                merged_meta.diagnostics.record(
                    format!("dataset.member[{idx}]"),
                    MetadataPriority::FileMetadata,
                    format!("{lbl} ({})", p.display()),
                );
            }

            ConcatLayout::Ensemble {
                member_map,
                max_t_len,
                file_time_maps,
            }
        } else {
            let ref_e_len = merged_meta.e_axis.as_ref().map_or(1, |a| a.len.max(1));
            for (idx, meta) in per_file_metas.iter().enumerate().skip(1) {
                let e_len = meta.e_axis.as_ref().map_or(1, |a| a.len.max(1));
                if e_len != ref_e_len {
                    return Err(StorageError::Backend(format!(
                        "multi-file ensemble length mismatch at '{}' (e={e_len}) vs '{}' (e={ref_e_len})",
                        paths[idx].display(),
                        paths[0].display(),
                    )));
                }
            }

            let mixed_cal_cf = all_have_cf_dates && !all_encode_to_base;
            if mixed_cal_cf {
                for slot in &mut raw_slots {
                    if let Some(dt) = slot.datetime {
                        slot.canonical_val = dt.approx_days();
                    }
                }
                raw_slots.sort_by(|a, b| {
                    a.datetime
                        .cmp(&b.datetime)
                        .then_with(|| a.file_idx.cmp(&b.file_idx))
                        .then_with(|| a.local_t.cmp(&b.local_t))
                });
            } else if !comparable_time {
                for (seq, slot) in raw_slots.iter_mut().enumerate() {
                    slot.canonical_val = seq as f64;
                }
                merged_meta.diagnostics.warn(
                    "multi-file: source files lack uniform CF time coordinates; concatenated in input order",
                );
            } else {
                raw_slots.sort_by(|a, b| {
                    a.canonical_val
                        .total_cmp(&b.canonical_val)
                        .then_with(|| a.file_idx.cmp(&b.file_idx))
                        .then_with(|| a.local_t.cmp(&b.local_t))
                });
            }

            let mut time_map: Vec<TimeSlot> = Vec::with_capacity(raw_slots.len());
            let mut dup_count = 0_usize;
            let mut dup_examples: Vec<String> = Vec::new();

            if comparable_time {
                for slot in raw_slots {
                    let is_dup = if let Some(prev) = time_map.last() {
                        if mixed_cal_cf {
                            slot.datetime.is_some() && slot.datetime == prev.datetime
                        } else {
                            (slot.canonical_val - prev.canonical_val).abs() <= dup_eps
                        }
                    } else {
                        false
                    };
                    if is_dup {
                        let prev = time_map.last_mut().expect("non-empty");
                        dup_count += 1;
                        let ts_lbl = slot
                            .datetime
                            .map(CfDateTime::format_compact)
                            .unwrap_or_else(|| format_canonical_time(slot.canonical_val, base_cf_spec));
                        if dup_examples.len() < 3 {
                            dup_examples.push(ts_lbl.clone());
                        }
                        match dup_policy {
                            DuplicateTimePolicy::Error => {
                                return Err(StorageError::Backend(format!(
                                    "duplicate timestamp {ts_lbl} between '{}' and '{}' (set duplicate_time = \"last\" or \"first\" to resolve)",
                                    paths[prev.file_idx].display(),
                                    paths[slot.file_idx].display(),
                                )));
                            }
                            DuplicateTimePolicy::Last => {
                                *prev = slot;
                            }
                            DuplicateTimePolicy::First => {}
                            DuplicateTimePolicy::Keep => {
                                time_map.push(slot);
                            }
                        }
                    } else {
                        time_map.push(slot);
                    }
                }
            } else {
                time_map = raw_slots;
            }

            if dup_count > 0 {
                merged_meta.diagnostics.warn(format!(
                    "multi-file: detected {dup_count} overlapping timestamp(s) (policy={}): {}",
                    dup_policy.name(),
                    dup_examples.join(", ")
                ));
            }

            if comparable_time && time_map.len() >= 3 {
                let mut pos_diffs: Vec<f64> = time_map
                    .windows(2)
                    .map(|w| w[1].canonical_val - w[0].canonical_val)
                    .filter(|&d| d > dup_eps)
                    .collect();
                if pos_diffs.len() >= 2 {
                    pos_diffs.sort_by(f64::total_cmp);
                    let dt_med = pos_diffs[pos_diffs.len() / 2];
                    let gap_thresh = dt_med * 1.5 + dup_eps;
                    let mut gap_count = 0_usize;
                    let mut gap_examples: Vec<String> = Vec::new();
                    for w in time_map.windows(2) {
                        let dt = w[1].canonical_val - w[0].canonical_val;
                        if dt > gap_thresh {
                            gap_count += 1;
                            if gap_examples.len() < 3 {
                                let t0 = w[0]
                                    .datetime
                                    .map(CfDateTime::format_compact)
                                    .unwrap_or_else(|| {
                                        format_canonical_time(w[0].canonical_val, base_cf_spec)
                                    });
                                let t1 = w[1]
                                    .datetime
                                    .map(CfDateTime::format_compact)
                                    .unwrap_or_else(|| {
                                        format_canonical_time(w[1].canonical_val, base_cf_spec)
                                    });
                                gap_examples.push(format!("{t0} -> {t1} (dt={dt:.2})"));
                            }
                        }
                    }
                    if gap_count > 0 {
                        merged_meta.diagnostics.warn(format!(
                            "multi-file: detected {gap_count} time gap(s) (expected step ~{dt_med:.2}): {}",
                            gap_examples.join("; ")
                        ));
                    }
                }
            }

            let total_t = time_map.len();
            let merged_t_values: Vec<f64> = time_map.iter().map(|s| s.canonical_val).collect();
            let merged_dates: Option<Vec<CfDateTime>> = if mixed_cal_cf {
                Some(time_map.iter().filter_map(|s| s.datetime).collect())
            } else {
                None
            };
            let t_labels = if (dup_count > 0 && dup_policy == DuplicateTimePolicy::Keep)
                || !comparable_time
            {
                Some(
                    time_map
                        .iter()
                        .map(|s| short_file_labels[s.file_idx].clone())
                        .collect(),
                )
            } else {
                None
            };
            let base_t_axis = per_file_metas
                .iter()
                .find_map(|m| {
                    m.t_axis
                        .as_ref()
                        .filter(|a| a.cf_time_spec().is_some())
                        .cloned()
                })
                .or_else(|| per_file_metas.iter().find_map(|m| m.t_axis.clone()));
            let merged_t_axis = match base_t_axis {
                Some(mut ax) => {
                    ax.len = total_t;
                    ax.values = merged_t_values;
                    ax.labels = t_labels;
                    ax.dates = merged_dates;
                    if mixed_cal_cf {
                        ax.units = Some("unified calendar date".to_string());
                        ax.calendar = None;
                    } else if let Some(spec) = base_cf_spec {
                        ax.calendar = Some(spec.calendar);
                    }
                    ax
                }
                None => CoordAxis {
                    name: "time".to_string(),
                    logical: LogicalAxis::T,
                    len: total_t,
                    values: merged_t_values,
                    labels: t_labels,
                    dates: merged_dates,
                    units: inferred_cf_spec.as_ref().map(|(_, u)| u.clone()),
                    positive: None,
                    calendar: inferred_cf_spec.as_ref().map(|(s, _)| s.calendar),
                },
            };
            if merged_t_axis.cf_time_spec().is_some() || merged_t_axis.dates.is_some() {
                merged_meta.diagnostics.resolve_unknown("axes.t.units");
            }
            merged_meta.t_axis = Some(merged_t_axis);

            for var in &mut merged_meta.variables {
                if !var.is_plottable() {
                    continue;
                }
                if let Some((pos, _)) = var.axis_position(LogicalAxis::T) {
                    var.dims[pos].1 = total_t;
                } else {
                    var.dims.insert(0, ("time".to_string(), total_t));
                    var.logical_axes.insert(0, Some(LogicalAxis::T));
                }
            }

            let first_idx = time_map.first().map_or(0, |s| s.file_idx);
            let last_idx = time_map.last().map_or(paths.len() - 1, |s| s.file_idx);
            let first_name = paths[first_idx]
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file0");
            let last_name = paths[last_idx]
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("fileN");
            merged_meta.path = PathBuf::from(format!(
                "{first_name}..{last_name} ({} files)",
                paths.len()
            ));

            merged_meta.diagnostics.record(
                "dataset.files",
                MetadataPriority::OverlayDescriptor,
                format!(
                    "{} files concatenated along time -> {total_t} time steps (dup_policy={})",
                    paths.len(),
                    dup_policy.name()
                ),
            );
            for (idx, p) in paths.iter().enumerate() {
                merged_meta.diagnostics.record(
                    format!("dataset.file[{idx}]"),
                    MetadataPriority::FileMetadata,
                    p.display().to_string(),
                );
            }

            ConcatLayout::Time { time_map }
        };

        if handle_pool.get(&0).is_none() {
            let b0 = open_dataset(&paths[0], resolved)?;
            handle_pool.put(0, Arc::from(b0));
        }

        Ok(Self {
            metadata: merged_meta,
            resolved: resolved.clone(),
            file_paths: paths,
            layout,
            open_handles: Mutex::new(handle_pool),
        })
    }

    pub fn file_count(&self) -> usize {
        self.file_paths.len()
    }

    fn backend_for_file(&self, file_idx: usize) -> Result<Arc<dyn StorageBackend>, StorageError> {
        if let Ok(mut guard) = self.open_handles.lock()
            && let Some(cached) = guard.get(&file_idx)
        {
            return Ok(Arc::clone(cached));
        }

        let path = self
            .file_paths
            .get(file_idx)
            .ok_or_else(|| StorageError::Backend(format!("invalid file index {file_idx}")))?;
        let opened: Arc<dyn StorageBackend> = Arc::from(open_dataset(path, &self.resolved)?);
        if let Ok(mut guard) = self.open_handles.lock() {
            guard.put(file_idx, Arc::clone(&opened));
        }
        Ok(opened)
    }
}

impl StorageBackend for MultiFileBackend {
    fn metadata(&self) -> &DatasetMetadata {
        &self.metadata
    }

    fn source_path_at(&self, t: usize, e: usize) -> Option<PathBuf> {
        match &self.layout {
            ConcatLayout::Time { time_map } => {
                let idx = time_map
                    .get(t)
                    .or_else(|| time_map.first())
                    .map(|s| s.file_idx)?;
                self.file_paths.get(idx).cloned()
            }
            ConcatLayout::Ensemble { member_map, .. } => {
                let idx = member_map
                    .get(e)
                    .or_else(|| member_map.first())
                    .map(|s| s.file_idx)?;
                self.file_paths.get(idx).cloned()
            }
        }
    }

    fn all_source_paths(&self) -> Vec<PathBuf> {
        self.file_paths.clone()
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError> {
        match &self.layout {
            ConcatLayout::Time { time_map } => {
                let slot = time_map
                    .get(req.t)
                    .copied()
                    .ok_or(StorageError::IndexOutOfBounds {
                        axis: LogicalAxis::T,
                        index: req.t,
                        len: time_map.len(),
                    })?;
                let backend = self.backend_for_file(slot.file_idx)?;
                let local_req = SliceRequest::new(req.var.clone(), slot.local_t, req.z, req.e);
                backend.read_slice_2d(&local_req)
            }
            ConcatLayout::Ensemble {
                member_map,
                max_t_len,
                file_time_maps,
            } => {
                let slot =
                    member_map
                        .get(req.e)
                        .copied()
                        .ok_or(StorageError::IndexOutOfBounds {
                            axis: LogicalAxis::E,
                            index: req.e,
                            len: member_map.len(),
                        })?;
                if req.t >= *max_t_len {
                    return Err(StorageError::IndexOutOfBounds {
                        axis: LogicalAxis::T,
                        index: req.t,
                        len: *max_t_len,
                    });
                }
                let local_t = if let Some(maps) = file_time_maps {
                    let mapped = maps[slot.file_idx]
                        .get(req.t)
                        .copied()
                        .unwrap_or(u32::MAX);
                    if mapped == u32::MAX {
                        let (nx, ny) = self.metadata.grid.dims();
                        return Ok(Slice2D::new(nx, ny, vec![f32::NAN; nx.saturating_mul(ny)]));
                    }
                    mapped as usize
                } else {
                    if req.t >= slot.file_t_len {
                        let (nx, ny) = self.metadata.grid.dims();
                        return Ok(Slice2D::new(nx, ny, vec![f32::NAN; nx.saturating_mul(ny)]));
                    }
                    req.t
                };
                let backend = self.backend_for_file(slot.file_idx)?;
                let local_req = SliceRequest::new(req.var.clone(), local_t, req.z, slot.local_e);
                backend.read_slice_2d(&local_req)
            }
        }
    }
}

fn compute_cross_file_overlap_ratio(
    slots: &[TimeSlot],
    all_have_cf_dates: bool,
    dup_eps: f64,
) -> f64 {
    if all_have_cf_dates {
        let mut seen: HashSet<CfDateTime> = HashSet::new();
        let mut total_ov = 0_usize;
        let mut total_later = 0_usize;
        let mut max_sym_ratio = 0.0_f64;

        let mut i = 0;
        while i < slots.len() {
            let f = slots[i].file_idx;
            let start = i;
            while i < slots.len() && slots[i].file_idx == f {
                i += 1;
            }
            let file_slice = &slots[start..i];
            if f > 0 && !seen.is_empty() {
                let mut file_ov = 0_usize;
                for s in file_slice {
                    if let Some(dt) = s.datetime
                        && seen.contains(&dt)
                    {
                        file_ov += 1;
                    }
                }
                total_ov += file_ov;
                total_later += file_slice.len();
                let sym_denom = file_slice.len().min(seen.len()).max(1);
                max_sym_ratio = max_sym_ratio.max(file_ov as f64 / sym_denom as f64);
            }
            for s in file_slice {
                if let Some(dt) = s.datetime {
                    seen.insert(dt);
                }
            }
        }
        let global_ratio = if total_later > 0 {
            total_ov as f64 / total_later as f64
        } else {
            0.0
        };
        return global_ratio.max(max_sym_ratio);
    }

    let mut seen_sorted: Vec<f64> = Vec::new();
    let mut total_ov = 0_usize;
    let mut total_later = 0_usize;
    let mut max_sym_ratio = 0.0_f64;
    let mut i = 0;
    while i < slots.len() {
        let f = slots[i].file_idx;
        let start = i;
        while i < slots.len() && slots[i].file_idx == f {
            i += 1;
        }
        let file_slice = &slots[start..i];
        if f > 0 && !seen_sorted.is_empty() {
            let mut file_ov = 0_usize;
            for s in file_slice {
                let idx = seen_sorted.partition_point(|&v| v < s.canonical_val - dup_eps);
                if let Some(&cand) = seen_sorted.get(idx)
                    && (cand - s.canonical_val).abs() <= dup_eps
                {
                    file_ov += 1;
                }
            }
            total_ov += file_ov;
            total_later += file_slice.len();
            let sym_denom = file_slice.len().min(seen_sorted.len()).max(1);
            max_sym_ratio = max_sym_ratio.max(file_ov as f64 / sym_denom as f64);
        }
        seen_sorted.extend(file_slice.iter().map(|s| s.canonical_val));
        seen_sorted.sort_by(f64::total_cmp);
    }
    let global_ratio = if total_later > 0 {
        total_ov as f64 / total_later as f64
    } else {
        0.0
    };
    global_ratio.max(max_sym_ratio)
}

pub fn extract_short_file_labels(paths: &[PathBuf]) -> Vec<String> {
    let stems: Vec<String> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("file{i}"))
        })
        .collect();

    if stems.len() <= 1 {
        return stems;
    }

    let tokenized: Vec<Vec<&str>> = stems.iter().map(|s| s.split('_').collect()).collect();
    let n_cols = tokenized[0].len();
    if n_cols >= 2 && tokenized.iter().all(|t| t.len() == n_cols) {
        let varying_cols: Vec<usize> = (0..n_cols)
            .filter(|&c| {
                let first = tokenized[0][c];
                tokenized.iter().any(|t| t[c] != first)
            })
            .collect();

        if !varying_cols.is_empty() {
            let first_col = varying_cols[0];
            let single_candidates: Vec<String> =
                tokenized.iter().map(|t| t[first_col].to_string()).collect();
            let unique_single: HashSet<&str> =
                single_candidates.iter().map(String::as_str).collect();
            if unique_single.len() == stems.len()
                && single_candidates.iter().all(|s| !s.is_empty())
            {
                return single_candidates;
            }

            let joined: Vec<String> = tokenized
                .iter()
                .map(|t| {
                    varying_cols
                        .iter()
                        .map(|&c| t[c])
                        .collect::<Vec<_>>()
                        .join("_")
                })
                .collect();
            let unique_joined: HashSet<&str> = joined.iter().map(String::as_str).collect();
            if unique_joined.len() == stems.len() && joined.iter().all(|s| !s.is_empty()) {
                return joined;
            }
        }
    }

    let char_vecs: Vec<Vec<char>> = stems.iter().map(|s| s.chars().collect()).collect();
    let min_len = char_vecs.iter().map(Vec::len).min().unwrap_or(0);
    let mut prefix = 0_usize;
    while prefix < min_len && char_vecs.iter().all(|v| v[prefix] == char_vecs[0][prefix]) {
        prefix += 1;
    }
    while prefix > 0 && !matches!(char_vecs[0][prefix - 1], '_' | '-' | '.') {
        prefix -= 1;
    }

    let mut suffix = 0_usize;
    while suffix < min_len.saturating_sub(prefix)
        && char_vecs
            .iter()
            .all(|v| v[v.len() - 1 - suffix] == char_vecs[0][char_vecs[0].len() - 1 - suffix])
    {
        suffix += 1;
    }
    while suffix > 0
        && !matches!(
            char_vecs[0][char_vecs[0].len() - suffix],
            '_' | '-' | '.'
        )
    {
        suffix -= 1;
    }

    let trimmed: Vec<String> = char_vecs
        .iter()
        .map(|v| {
            let end = v.len().saturating_sub(suffix);
            if prefix < end {
                v[prefix..end].iter().collect()
            } else {
                v.iter().collect()
            }
        })
        .collect();
    let unique_trimmed: HashSet<&str> = trimmed.iter().map(String::as_str).collect();
    if unique_trimmed.len() == stems.len() && trimmed.iter().all(|s| !s.is_empty()) {
        return trimmed;
    }

    stems
}

fn format_canonical_time(val: f64, spec: Option<CfTimeSpec>) -> String {
    if let Some(s) = spec
        && let Some(dt) = s.decode(val)
    {
        return dt.format_compact();
    }
    format!("{val:.3}")
}

/// Strip Windows extended-length UNC verbatim prefixes (`\\?\` / `\\?\UNC\`) so display
/// paths and C FFI `nc_open` calls receive clean standard Windows paths.
pub fn strip_windows_verbatim_str(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

pub fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_verbatim_str(&raw);
    if stripped.len() == raw.len() {
        path
    } else {
        PathBuf::from(stripped)
    }
}

pub fn expand_file_patterns(
    patterns: &[String],
    base_dir: Option<&Path>,
) -> Result<Vec<PathBuf>, StorageError> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for raw in patterns {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let pat_path = PathBuf::from(trimmed);
        let full_pat = if pat_path.is_absolute() {
            pat_path
        } else if let Some(base) = base_dir {
            base.join(pat_path)
        } else {
            pat_path
        };
        let full_str = full_pat.to_string_lossy();
        let has_glob = full_str.contains('*') || full_str.contains('?') || full_str.contains('[');

        if full_pat.exists() || !has_glob {
            if !full_pat.exists() {
                return Err(StorageError::PathNotFound(full_pat));
            }
            let key = strip_windows_verbatim_prefix(
                std::fs::canonicalize(&full_pat).unwrap_or_else(|_| full_pat.clone()),
            );
            if seen.insert(key) {
                out.push(strip_windows_verbatim_prefix(full_pat));
            }
            continue;
        }

        let mut matches = expand_single_glob(&full_pat)?;
        if matches.is_empty() {
            return Err(StorageError::Backend(format!(
                "file pattern '{}' matched no files or zarr stores",
                full_pat.display()
            )));
        }
        matches.sort();
        for m in matches {
            let key = strip_windows_verbatim_prefix(
                std::fs::canonicalize(&m).unwrap_or_else(|_| m.clone()),
            );
            if seen.insert(key) {
                out.push(strip_windows_verbatim_prefix(m));
            }
        }
    }

    if out.is_empty() {
        return Err(StorageError::Backend(
            "no dataset files specified".to_string(),
        ));
    }
    Ok(out)
}

fn expand_single_glob(pattern: &Path) -> Result<Vec<PathBuf>, StorageError> {
    let mut current: Vec<PathBuf> = Vec::new();
    let mut comps = pattern.components().peekable();

    match comps.peek() {
        Some(Component::RootDir) => {
            comps.next();
            current.push(PathBuf::from(std::path::MAIN_SEPARATOR_STR));
        }
        Some(Component::Prefix(p)) => {
            let prefix = p.as_os_str().to_os_string();
            comps.next();
            let mut pb = PathBuf::from(prefix);
            if matches!(comps.peek(), Some(Component::RootDir)) {
                comps.next();
                pb.push(std::path::MAIN_SEPARATOR_STR);
            }
            current.push(pb);
        }
        _ => {
            current.push(PathBuf::from("."));
        }
    }

    for comp in comps {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                for p in &mut current {
                    p.push("..");
                }
            }
            Component::Normal(seg) => {
                let seg_str = seg.to_string_lossy();
                let is_wild =
                    seg_str.contains('*') || seg_str.contains('?') || seg_str.contains('[');
                let mut next = Vec::new();
                if !is_wild {
                    for dir in &current {
                        let cand = dir.join(seg);
                        if cand.exists() {
                            next.push(cand);
                        }
                    }
                } else {
                    for dir in &current {
                        let Ok(entries) = std::fs::read_dir(dir) else {
                            continue;
                        };
                        for entry in entries.flatten() {
                            let name = entry.file_name();
                            let name_str = name.to_string_lossy();
                            if name_str.starts_with('.') && !seg_str.starts_with('.') {
                                continue;
                            }
                            if glob_match(&seg_str, &name_str) {
                                next.push(entry.path());
                            }
                        }
                    }
                }
                current = next;
                if current.is_empty() {
                    break;
                }
            }
            Component::RootDir | Component::Prefix(_) => {}
        }
    }

    let cleaned = current
        .into_iter()
        .map(|p| p.strip_prefix(".").map_or(p.clone(), Path::to_path_buf))
        .collect();
    Ok(cleaned)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

fn glob_match_slice(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0_usize, 0_usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0_usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == '?' {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '[' {
            if let Some((matched, next_pi)) = match_char_class(&p[pi..], t[ti]) {
                if matched {
                    pi += next_pi;
                    ti += 1;
                    continue;
                }
            } else if p[pi] == t[ti] {
                pi += 1;
                ti += 1;
                continue;
            }
            if let Some(sp) = star_pi {
                star_ti += 1;
                ti = star_ti;
                pi = sp + 1;
            } else {
                return false;
            }
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_char_class(p: &[char], ch: char) -> Option<(bool, usize)> {
    let close = p.iter().skip(1).position(|&c| c == ']')? + 1;
    let inner = &p[1..close];
    if inner.is_empty() {
        return None;
    }
    let (negated, body) = if inner[0] == '!' || inner[0] == '^' {
        (true, &inner[1..])
    } else {
        (false, inner)
    };
    let mut matched = false;
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == '-' {
            if ch >= body[i] && ch <= body[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if ch == body[i] {
                matched = true;
            }
            i += 1;
        }
    }
    Some((if negated { !matched } else { matched }, close + 1))
}

pub fn infer_filename_datetime(path: &Path) -> Option<CfDateTime> {
    let stem = path.file_stem()?.to_str()?;

    let bytes = stem.as_bytes();
    if bytes.len() >= 10 {
        for start in (0..=bytes.len() - 10).rev() {
            if bytes[start + 4] == b'-'
                && bytes[start + 7] == b'-'
                && bytes[start..start + 4].iter().all(u8::is_ascii_digit)
                && bytes[start + 5..start + 7].iter().all(u8::is_ascii_digit)
                && bytes[start + 8..start + 10].iter().all(u8::is_ascii_digit)
            {
                let prev_digit = start > 0 && bytes[start - 1].is_ascii_digit();
                if prev_digit {
                    continue;
                }
                let y: i32 = stem[start..start + 4].parse().ok()?;
                let mo: u8 = stem[start + 5..start + 7].parse().ok()?;
                let d: u8 = stem[start + 8..start + 10].parse().ok()?;
                let mut h = 0_u8;
                let mut mi = 0_u8;
                let mut s = 0_u8;
                let rest = &stem[start + 10..];
                if let Some(after_sep) = rest.strip_prefix(['T', 't', '_', ' ', '-']) {
                    let t_bytes = after_sep.as_bytes();
                    if t_bytes.len() >= 8
                        && t_bytes[2] == b':'
                        && t_bytes[5] == b':'
                        && t_bytes[0..2].iter().all(u8::is_ascii_digit)
                        && t_bytes[3..5].iter().all(u8::is_ascii_digit)
                        && t_bytes[6..8].iter().all(u8::is_ascii_digit)
                    {
                        h = after_sep[0..2].parse().ok()?;
                        mi = after_sep[3..5].parse().ok()?;
                        s = after_sep[6..8].parse().ok()?;
                    } else if t_bytes.len() >= 5
                        && t_bytes[2] == b':'
                        && t_bytes[0..2].iter().all(u8::is_ascii_digit)
                        && t_bytes[3..5].iter().all(u8::is_ascii_digit)
                    {
                        h = after_sep[0..2].parse().ok()?;
                        mi = after_sep[3..5].parse().ok()?;
                    } else {
                        let dlen = t_bytes.iter().take_while(|b| b.is_ascii_digit()).count();
                        if dlen == 6 {
                            h = after_sep[0..2].parse().ok()?;
                            mi = after_sep[2..4].parse().ok()?;
                            s = after_sep[4..6].parse().ok()?;
                        } else if dlen == 4 {
                            h = after_sep[0..2].parse().ok()?;
                            mi = after_sep[2..4].parse().ok()?;
                        } else if dlen == 2 {
                            h = after_sep[0..2].parse().ok()?;
                        }
                    }
                }
                if let Some(dt) = validate_plausible_datetime(y, mo, d, h, mi, s) {
                    return Some(dt);
                }
            }
        }
    }

    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx].is_ascii_digit() {
            let start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            runs.push((start, idx));
        } else {
            idx += 1;
        }
    }

    if runs.len() >= 2 {
        for w in (0..runs.len() - 1).rev() {
            let (s1, e1) = runs[w];
            let (s2, e2) = runs[w + 1];
            if e1 - s1 == 8 && s2 == e1 + 1 && matches!(bytes[e1], b'_' | b'-' | b'T' | b't' | b'.')
            {
                let d2 = e2 - s2;
                if matches!(d2, 2 | 4 | 6) {
                    let y: i32 = stem[s1..s1 + 4].parse().ok()?;
                    let mo: u8 = stem[s1 + 4..s1 + 6].parse().ok()?;
                    let d: u8 = stem[s1 + 6..s1 + 8].parse().ok()?;
                    let h: u8 = stem[s2..s2 + 2].parse().ok()?;
                    let mi: u8 = if d2 >= 4 { stem[s2 + 2..s2 + 4].parse().ok()? } else { 0 };
                    let s: u8 = if d2 == 6 { stem[s2 + 4..s2 + 6].parse().ok()? } else { 0 };
                    if let Some(dt) = validate_plausible_datetime(y, mo, d, h, mi, s) {
                        return Some(dt);
                    }
                }
            }
        }
    }

    for &(start, end) in runs.iter().rev() {
        let len = end - start;
        if !matches!(len, 8 | 10 | 12 | 14) {
            continue;
        }
        let tok = &stem[start..end];
        let y: i32 = tok[0..4].parse().ok()?;
        let mo: u8 = tok[4..6].parse().ok()?;
        let d: u8 = tok[6..8].parse().ok()?;
        let h: u8 = if len >= 10 { tok[8..10].parse().ok()? } else { 0 };
        let mi: u8 = if len >= 12 { tok[10..12].parse().ok()? } else { 0 };
        let s: u8 = if len == 14 { tok[12..14].parse().ok()? } else { 0 };
        if let Some(dt) = validate_plausible_datetime(y, mo, d, h, mi, s) {
            return Some(dt);
        }
    }

    None
}

fn validate_plausible_datetime(
    year: i32,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
) -> Option<CfDateTime> {
    if !(1800..=2200).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if leap { 29 } else { 28 },
        _ => return None,
    };
    if day > max_day {
        return None;
    }
    Some(CfDateTime::new(year, month, day, hour, minute, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matcher_handles_wildcards_and_classes() {
        assert!(glob_match("era5_202607*.nc", "era5_20260701.nc"));
        assert!(glob_match("era5_202607??.nc", "era5_20260702.nc"));
        assert!(!glob_match("era5_202607??.nc", "era5_202607100.nc"));
        assert!(glob_match("day_[1-3].zarr", "day_2.zarr"));
        assert!(!glob_match("day_[1-3].zarr", "day_4.zarr"));
        assert!(glob_match("day_[!0].nc", "day_5.nc"));
        assert!(!glob_match("day_[!0].nc", "day_0.nc"));
    }

    #[test]
    fn short_file_labels_extract_cmip6_models_and_preserve_multi_token_uniqueness() {
        let cmip6 = vec![
            PathBuf::from("/vol/timmean_adj_tasmin_ACCESS-CM2_historical_r1i1p1f1_gn_19910101-20131231.nc"),
            PathBuf::from("/vol/timmean_adj_tasmin_KACE-1-0-G_historical_r1i1p1f1_gr_19910101-20131231.nc"),
            PathBuf::from("/vol/timmean_adj_tasmin_UKESM1-0-LL_historical_r1i1p1f2_gn_19910101-20131231.nc"),
        ];
        assert_eq!(
            extract_short_file_labels(&cmip6),
            vec!["ACCESS-CM2", "KACE-1-0-G", "UKESM1-0-LL"]
        );

        let multi_scen = vec![
            PathBuf::from("tasmin_ACCESS-CM2_ssp245_2050.nc"),
            PathBuf::from("tasmin_ACCESS-CM2_ssp585_2050.nc"),
            PathBuf::from("tasmin_CanESM5_ssp245_2050.nc"),
            PathBuf::from("tasmin_CanESM5_ssp585_2050.nc"),
        ];
        assert_eq!(
            extract_short_file_labels(&multi_scen),
            vec![
                "ACCESS-CM2_ssp245",
                "ACCESS-CM2_ssp585",
                "CanESM5_ssp245",
                "CanESM5_ssp585"
            ]
        );
    }

    #[test]
    fn filename_datetime_inference_parses_operational_patterns() {
        assert_eq!(
            infer_filename_datetime(Path::new("rawm_modl_wind_d3_202106020010.nc")),
            Some(CfDateTime::new(2021, 6, 2, 0, 10, 0))
        );
        assert_eq!(
            infer_filename_datetime(Path::new("radar_20210602001530.nc")),
            Some(CfDateTime::new(2021, 6, 2, 0, 15, 30))
        );
        assert_eq!(
            infer_filename_datetime(Path::new("ldaps_20210602_0600.nc")),
            Some(CfDateTime::new(2021, 6, 2, 6, 0, 0))
        );
        assert_eq!(
            infer_filename_datetime(Path::new("wrfout_d01_2021-06-02_00:30:00.nc")),
            Some(CfDateTime::new(2021, 6, 2, 0, 30, 0))
        );
        assert_eq!(
            infer_filename_datetime(Path::new("era5_daily_20210602.nc")),
            Some(CfDateTime::new(2021, 6, 2, 0, 0, 0))
        );
        assert_eq!(infer_filename_datetime(Path::new("plain_snapshot_a.nc")), None);
        assert_eq!(infer_filename_datetime(Path::new("bad_202102300000.nc")), None);
    }

    #[test]
    fn strip_windows_verbatim_handles_drive_and_unc_paths() {
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\C:\Users\홍길동\data.nc"),
            r"C:\Users\홍길동\data.nc"
        );
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\UNC\fileserver\share\era5.nc"),
            r"\\fileserver\share\era5.nc"
        );
        assert_eq!(
            strip_windows_verbatim_str("/Users/alice/data.nc"),
            "/Users/alice/data.nc"
        );
    }
}
