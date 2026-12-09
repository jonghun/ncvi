use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::descriptor::{
    CalendarKind, ConcatAxis, DatasetFormat, DiagnosticFinding, DiagnosticSeverity,
    LonConvention, ResolvedDescriptor, UNKNOWN_SENTINEL, VerticalDirection,
};

use super::{
    DatasetMetadata, HorizontalGrid, SliceRequest, StorageBackend, VariableMeta,
};

#[derive(Debug, Clone)]
pub struct DiagnoseOptions {
    pub sample_slices: bool,
    pub max_sample_vars: usize,
    pub active_var: Option<String>,
    pub active_colormap: Option<String>,
    pub active_scale: Option<(f32, f32)>,
    pub source_paths: Vec<PathBuf>,
    pub concat_axis: Option<ConcatAxis>,
}

impl Default for DiagnoseOptions {
    fn default() -> Self {
        Self {
            sample_slices: true,
            max_sample_vars: 12,
            active_var: None,
            active_colormap: None,
            active_scale: None,
            source_paths: Vec::new(),
            concat_axis: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiagnosticCounts {
    pub recognized: usize,
    pub unknown: usize,
    pub mismatch: usize,
    pub warning: usize,
    pub info: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SampledSliceSummary {
    pub valid_count: usize,
    pub nan_count: usize,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_undeclared_fill: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_units: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariableDiagnosis {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    pub dims: Vec<(String, usize)>,
    pub logical_axes: Vec<Option<String>>,
    pub unmapped_dims: Vec<(String, usize)>,
    pub is_coordinate: bool,
    pub is_plottable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_value: Option<f64>,
    pub scale_factor: f64,
    pub add_offset: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampled: Option<SampledSliceSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AxisDiagnosis {
    pub logical: String,
    pub dim: Option<String>,
    pub coord: Option<String>,
    pub len: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positive: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range_summary: Option<String>,
    pub units_unknown: bool,
    pub positive_unknown: bool,
    pub calendar_unknown: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GridDiagnosis {
    pub kind: String,
    pub width: usize,
    pub height: usize,
    pub point_count: usize,
    pub y_descending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crs_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proj4: Option<String>,
    pub emit_proj_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crs_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon_bounds: Option<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat_bounds: Option<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon_convention: Option<String>,
    pub is_unknown: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatasetDiagnosis {
    pub dataset_label: String,
    pub sources: Vec<String>,
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concat_axis: Option<String>,
    pub dimensions: Vec<(String, usize)>,
    pub grid: GridDiagnosis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_axis: Option<AxisDiagnosis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub z_axis: Option<AxisDiagnosis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub e_axis: Option<AxisDiagnosis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_dim: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_dim: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p_dim: Option<String>,
    pub default_variable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_colormap: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_scale: Option<(f32, f32)>,
    pub variables: Vec<VariableDiagnosis>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub crs_candidates: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub string_time_candidates: Vec<(String, String)>,
    pub findings: Vec<DiagnosticFinding>,
    pub counts: DiagnosticCounts,
}

pub fn diagnose_dataset(
    backend: &dyn StorageBackend,
    resolved: &ResolvedDescriptor,
    opts: &DiagnoseOptions,
) -> DatasetDiagnosis {
    let meta = backend.metadata();
    let mut findings: Vec<DiagnosticFinding> = Vec::new();
    let push_unique = |list: &mut Vec<DiagnosticFinding>, f: DiagnosticFinding| {
        if !list.contains(&f) {
            list.push(f);
        }
    };

    for f in &meta.diagnostics.findings {
        push_unique(&mut findings, f.clone());
    }
    for w in &meta.diagnostics.warnings {
        if w.starts_with("[MISMATCH ") {
            continue;
        }
        push_unique(
            &mut findings,
            DiagnosticFinding {
                severity: DiagnosticSeverity::Warning,
                field: "diagnostics".to_string(),
                message: w.clone(),
                metadata_claim: None,
                data_observed: None,
                suggestion: None,
            },
        );
    }

    let sources: Vec<String> = if !opts.source_paths.is_empty() {
        opts.source_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect()
    } else {
        let backend_paths = backend.all_source_paths();
        if !backend_paths.is_empty() {
            backend_paths
                .iter()
                .map(|p| p.display().to_string())
                .collect()
        } else {
            vec![meta.path.display().to_string()]
        }
    };

    let format_str = match meta.format {
        DatasetFormat::Auto => "auto",
        DatasetFormat::Netcdf => "netcdf",
        DatasetFormat::Zarr => "zarr",
        DatasetFormat::Memory => "memory",
    }
    .to_string();

    let prov = &meta.grid_provenance;
    let dimensions = if !prov.all_dims.is_empty() {
        prov.all_dims.clone()
    } else {
        collect_dims_from_variables(&meta.variables)
    };

    let has_xy = prov.x_dim.is_some() && prov.y_dim.is_some();
    let has_p = prov.p_dim.is_some();
    if !has_xy && !has_p {
        let cand_dims = format_dim_candidates(&dimensions);
        if prov.x_dim.is_none() {
            push_unique(
                &mut findings,
                DiagnosticFinding {
                    severity: DiagnosticSeverity::Unknown,
                    field: "axes.x.dim".to_string(),
                    message: "could not identify horizontal X / longitude dimension".to_string(),
                    metadata_claim: None,
                    data_observed: Some(format!("available dimensions: {cand_dims}")),
                    suggestion: Some(
                        "set [axes.x].dim = \"<dim_name>\" (or [axes.p].dim for unstructured meshes)"
                            .to_string(),
                    ),
                },
            );
        }
        if prov.y_dim.is_none() {
            push_unique(
                &mut findings,
                DiagnosticFinding {
                    severity: DiagnosticSeverity::Unknown,
                    field: "axes.y.dim".to_string(),
                    message: "could not identify horizontal Y / latitude dimension".to_string(),
                    metadata_claim: None,
                    data_observed: Some(format!("available dimensions: {cand_dims}")),
                    suggestion: Some("set [axes.y].dim = \"<dim_name>\"".to_string()),
                },
            );
        }
    }

    let grid_diag = audit_horizontal_grid(meta, resolved, &mut findings);

    let t_diag = audit_time_axis(meta, &mut findings);

    let z_diag = audit_vertical_axis(meta, &mut findings);

    let e_diag = meta.e_axis.as_ref().map(|ea| {
        let range_summary = if let Some(ref labels) = ea.labels {
            let preview: Vec<&str> = labels.iter().take(4).map(String::as_str).collect();
            let more = if labels.len() > 4 {
                format!(" ... (+{} more)", labels.len() - 4)
            } else {
                String::new()
            };
            Some(format!("[{}{more}]", preview.join(", ")))
        } else {
            axis_numeric_range(&ea.values)
        };
        push_unique(
            &mut findings,
            DiagnosticFinding {
                severity: DiagnosticSeverity::Ok,
                field: "axes.e".to_string(),
                message: format!("ensemble axis '{}' (len={})", ea.name, ea.len),
                metadata_claim: None,
                data_observed: range_summary.clone(),
                suggestion: None,
            },
        );
        AxisDiagnosis {
            logical: "e".to_string(),
            dim: prov.e_dim.clone().or_else(|| Some(ea.name.clone())),
            coord: Some(ea.name.clone()),
            len: ea.len,
            units: ea.units.clone(),
            calendar: None,
            positive: None,
            range_summary,
            units_unknown: false,
            positive_unknown: false,
            calendar_unknown: false,
        }
    });

    let plottable_names = meta.plottable_variable_names();
    let default_variable = opts
        .active_var
        .as_deref()
        .and_then(|v| meta.variable(v))
        .filter(|v| v.is_plottable())
        .map(|v| v.name.clone())
        .or_else(|| {
            resolved
                .descriptor
                .defaults
                .as_ref()
                .and_then(|d| d.variable.as_deref())
                .and_then(|v| meta.variable(v))
                .filter(|v| v.is_plottable())
                .map(|v| v.name.clone())
        })
        .or_else(|| plottable_names.first().cloned());

    if plottable_names.is_empty() {
        let all_var_shapes: Vec<String> = meta
            .variables
            .iter()
            .take(10)
            .map(|v| {
                let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
                format!("{}[{}]", v.name, sh.join(","))
            })
            .collect();
        push_unique(
            &mut findings,
            DiagnosticFinding {
                severity: DiagnosticSeverity::Unknown,
                field: "defaults.variable".to_string(),
                message: "no plottable 2D (y, x) or unstructured (p) variables recognized"
                    .to_string(),
                metadata_claim: None,
                data_observed: Some(if all_var_shapes.is_empty() {
                    "dataset contains 0 variables".to_string()
                } else {
                    format!("variables in file: {}", all_var_shapes.join(", "))
                }),
                suggestion: Some(
                    "map horizontal dimensions under [axes.x]/[axes.y] (or [axes.p]), or set [variables.<name>].dims"
                        .to_string(),
                ),
            },
        );
    } else if let Some(ref dv) = default_variable {
        push_unique(
            &mut findings,
            DiagnosticFinding {
                severity: DiagnosticSeverity::Ok,
                field: "defaults.variable".to_string(),
                message: format!(
                    "{} plottable variable(s) found; primary '{}'",
                    plottable_names.len(),
                    dv
                ),
                metadata_claim: None,
                data_observed: None,
                suggestion: None,
            },
        );
    }

    let raw_nc_info = inspect_raw_netcdf_attrs(
        opts.source_paths
            .first()
            .map(PathBuf::as_path)
            .unwrap_or_else(|| meta.path.as_path()),
        meta,
        &mut findings,
    );

    let mut sample_order: Vec<String> = Vec::new();
    if opts.sample_slices && opts.max_sample_vars > 0 {
        if let Some(ref dv) = default_variable {
            sample_order.push(dv.clone());
        }
        for name in &plottable_names {
            if sample_order.len() >= opts.max_sample_vars {
                break;
            }
            if !sample_order.contains(name) {
                sample_order.push(name.clone());
            }
        }
    }

    let mut var_diags = Vec::with_capacity(meta.variables.len());
    for var in &meta.variables {
        let unmapped_dims: Vec<(String, usize)> = var
            .dims
            .iter()
            .zip(var.logical_axes.iter())
            .filter(|(_, ax)| ax.is_none())
            .map(|((dn, dl), _)| (dn.clone(), *dl))
            .collect();

        if var.is_plottable() && !unmapped_dims.is_empty() {
            let unmapped_str: Vec<String> = unmapped_dims
                .iter()
                .map(|(d, n)| format!("{d}({n})"))
                .collect();
            push_unique(
                &mut findings,
                DiagnosticFinding {
                    severity: DiagnosticSeverity::Unknown,
                    field: format!("variables.{}.dims", var.name),
                    message: format!(
                        "variable '{}' has unmapped dimension(s) [{}] — currently fixed at index 0",
                        var.name,
                        unmapped_str.join(", ")
                    ),
                    metadata_claim: None,
                    data_observed: Some(format!("shape: {:?}", var.dims)),
                    suggestion: Some(format!(
                        "map the dimension under [axes.*] or set [variables.{}].dims",
                        format_toml_key_segment(&var.name)
                    )),
                },
            );
        }

        if default_variable.as_deref() == Some(var.name.as_str()) && var.units.is_none() {
            push_unique(
                &mut findings,
                DiagnosticFinding {
                    severity: DiagnosticSeverity::Unknown,
                    field: format!("variables.{}.units", var.name),
                    message: format!(
                        "primary variable '{}' has no 'units' attribute",
                        var.name
                    ),
                    metadata_claim: None,
                    data_observed: None,
                    suggestion: Some(format!(
                        "set [variables.{}].units = \"<physical units>\"",
                        format_toml_key_segment(&var.name)
                    )),
                },
            );
        }

        let sampled = if sample_order.contains(&var.name) {
            sample_and_audit_variable(
                backend,
                var,
                raw_nc_info.var_valid_ranges.get(&var.name).copied(),
                &mut findings,
            )
        } else {
            None
        };

        var_diags.push(VariableDiagnosis {
            name: var.name.clone(),
            alias: var.alias.clone(),
            long_name: var.long_name.clone(),
            units: var.units.clone(),
            dims: var.dims.clone(),
            logical_axes: var
                .logical_axes
                .iter()
                .map(|a| a.map(|ax| ax.as_str().to_string()))
                .collect(),
            unmapped_dims,
            is_coordinate: var.is_coordinate,
            is_plottable: var.is_plottable(),
            fill_value: var.fill_value,
            missing_value: var.missing_value,
            scale_factor: var.scale_factor,
            add_offset: var.add_offset,
            sampled,
        });
    }

    let mut counts = DiagnosticCounts::default();
    for f in &findings {
        match f.severity {
            DiagnosticSeverity::Ok => counts.recognized += 1,
            DiagnosticSeverity::Unknown => counts.unknown += 1,
            DiagnosticSeverity::Mismatch => counts.mismatch += 1,
            DiagnosticSeverity::Warning => counts.warning += 1,
            DiagnosticSeverity::Info => counts.info += 1,
        }
    }

    let concat_axis = opts
        .concat_axis
        .or_else(|| {
            if sources.len() > 1 {
                if meta.e_axis.is_some() {
                    Some(ConcatAxis::Ensemble)
                } else {
                    Some(ConcatAxis::Time)
                }
            } else {
                None
            }
        })
        .map(|c| c.name().to_string());

    DatasetDiagnosis {
        dataset_label: meta.path.display().to_string(),
        sources,
        format: format_str,
        title: meta.title.clone(),
        concat_axis,
        dimensions,
        grid: grid_diag,
        t_axis: t_diag,
        z_axis: z_diag,
        e_axis: e_diag,
        x_dim: prov.x_dim.clone(),
        y_dim: prov.y_dim.clone(),
        p_dim: prov.p_dim.clone(),
        default_variable,
        active_colormap: opts.active_colormap.clone().or_else(|| {
            resolved
                .descriptor
                .defaults
                .as_ref()
                .and_then(|d| d.colormap.clone())
        }),
        active_scale: opts.active_scale.or_else(|| {
            resolved
                .descriptor
                .defaults
                .as_ref()
                .and_then(|d| d.vmin.zip(d.vmax))
        }),
        variables: var_diags,
        crs_candidates: raw_nc_info.crs_candidates,
        string_time_candidates: raw_nc_info.string_time_candidates,
        findings,
        counts,
    }
}

impl DatasetDiagnosis {
    pub fn render_text_report(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "Dataset:  {} ({})", self.dataset_label, self.format);
        if let Some(ref title) = self.title {
            let _ = writeln!(out, "Title:    {title}");
        }
        if self.sources.len() > 1 {
            let _ = writeln!(
                out,
                "Sources:  {} files (concat={})",
                self.sources.len(),
                self.concat_axis.as_deref().unwrap_or("auto")
            );
        }
        let dims_str: Vec<String> = self
            .dimensions
            .iter()
            .map(|(n, l)| format!("{n}={l}"))
            .collect();
        let _ = writeln!(out, "Dims:     {}", dims_str.join(", "));
        let _ = writeln!(
            out,
            "Summary:  {} OK | {} UNKNOWN | {} MISMATCH | {} WARN",
            self.counts.recognized,
            self.counts.unknown,
            self.counts.mismatch,
            self.counts.warning
        );

        let mismatches: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Mismatch)
            .collect();
        if !mismatches.is_empty() {
            let _ = writeln!(out, "\n[MISMATCH — Metadata vs Actual Data ({})]", mismatches.len());
            for f in mismatches {
                let _ = writeln!(out, "  ! {}: {}", f.field, f.message);
                if let Some(ref c) = f.metadata_claim {
                    let _ = writeln!(out, "      metadata: {c}");
                }
                if let Some(ref o) = f.data_observed {
                    let _ = writeln!(out, "      observed: {o}");
                }
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "      hint:     {s}");
                }
            }
        }

        let unknowns: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Unknown)
            .collect();
        if !unknowns.is_empty() {
            let _ = writeln!(
                out,
                "\n[UNKNOWN — Unresolved Required Fields ({})]",
                unknowns.len()
            );
            for f in unknowns {
                let _ = writeln!(out, "  ? {}: {}", f.field, f.message);
                if let Some(ref o) = f.data_observed {
                    let _ = writeln!(out, "      found:    {o}");
                }
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "      hint:     {s}");
                }
            }
        }

        let warnings: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Warning)
            .collect();
        if !warnings.is_empty() {
            let _ = writeln!(out, "\n[WARNINGS ({})]", warnings.len());
            for f in warnings {
                let _ = writeln!(out, "  * {}: {}", f.field, f.message);
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "      hint:     {s}");
                }
            }
        }

        let _ = writeln!(out, "\n[RECOGNIZED STRUCTURE]");
        let bounds_desc = match (self.grid.lon_bounds, self.grid.lat_bounds) {
            (Some((x0, x1)), Some((y0, y1))) => {
                format!("lon=[{x0:.3}..{x1:.3}] lat=[{y0:.3}..{y1:.3}]")
            }
            _ => "index-only (UNKNOWN coordinates)".to_string(),
        };
        let _ = writeln!(
            out,
            "  grid: {} ({}x{}, {} pts, y_desc={}) {}",
            self.grid.kind,
            self.grid.width,
            self.grid.height,
            self.grid.point_count,
            self.grid.y_descending,
            bounds_desc
        );
        if let Some(ref crs) = self.grid.crs_summary {
            let _ = writeln!(out, "  crs:  {crs}");
        }
        if let Some(ref ta) = self.t_axis {
            let _ = writeln!(
                out,
                "  t:    dim={} coord={} len={} units={} cal={} {}",
                ta.dim.as_deref().unwrap_or("-"),
                ta.coord.as_deref().unwrap_or("-"),
                ta.len,
                ta.units.as_deref().unwrap_or("unknown"),
                ta.calendar.as_deref().unwrap_or("-"),
                ta.range_summary.as_deref().unwrap_or("")
            );
        } else {
            let _ = writeln!(out, "  t:    none (static / single-snapshot)");
        }
        if let Some(ref za) = self.z_axis {
            let _ = writeln!(
                out,
                "  z:    dim={} coord={} len={} units={} positive={} {}",
                za.dim.as_deref().unwrap_or("-"),
                za.coord.as_deref().unwrap_or("-"),
                za.len,
                za.units.as_deref().unwrap_or("unknown"),
                za.positive.as_deref().unwrap_or("unknown"),
                za.range_summary.as_deref().unwrap_or("")
            );
        }
        if let Some(ref ea) = self.e_axis {
            let _ = writeln!(
                out,
                "  e:    dim={} len={} {}",
                ea.dim.as_deref().unwrap_or("-"),
                ea.len,
                ea.range_summary.as_deref().unwrap_or("")
            );
        }

        let plottable: Vec<&VariableDiagnosis> =
            self.variables.iter().filter(|v| v.is_plottable).collect();
        let _ = writeln!(out, "\n[PLOTTABLE VARIABLES ({})]", plottable.len());
        for v in plottable.iter().take(20) {
            let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
            let sample_str = match &v.sampled {
                Some(s) => match (s.min, s.max) {
                    (Some(lo), Some(hi)) => format!(
                        " sample=[{lo:.4}..{hi:.4}] nan={}",
                        s.nan_count
                    ),
                    _ => format!(" sample=ALL_NAN({})", s.nan_count),
                },
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "  {:<14} [{}] units={}{}",
                v.name,
                sh.join(","),
                v.units.as_deref().unwrap_or("unknown"),
                sample_str
            );
        }
        if plottable.len() > 20 {
            let _ = writeln!(out, "  ... (+{} more variables)", plottable.len() - 20);
        }

        if plottable.is_empty() || self.counts.unknown > 0 {
            let unmapped: Vec<&VariableDiagnosis> = self
                .variables
                .iter()
                .filter(|v| !v.is_plottable)
                .collect();
            if !unmapped.is_empty() || !self.crs_candidates.is_empty() {
                let _ = writeln!(
                    out,
                    "\n[FILE INVENTORY FOR TOML MAPPING (original file stays untouched)]"
                );
                for v in unmapped.iter().take(24) {
                    let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
                    let u = v
                        .units
                        .as_deref()
                        .map(|s| format!(" units={s}"))
                        .unwrap_or_default();
                    let ln = v
                        .long_name
                        .as_deref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default();
                    let _ = writeln!(out, "  {:<16} [{}]{u}{ln}", v.name, sh.join(","));
                }
                if unmapped.len() > 24 {
                    let _ = writeln!(out, "  ... (+{} more variables)", unmapped.len() - 24);
                }
                for (cname, cdesc) in &self.crs_candidates {
                    let _ = writeln!(out, "  CRS candidate:   {cname} ({cdesc}) -> [grid].crs_var");
                }
                for (tname, tshape) in &self.string_time_candidates {
                    let _ = writeln!(
                        out,
                        "  Time str cand:   {tname} [{tshape}] -> [axes.t].coord"
                    );
                }
            }
        }
        let _ = writeln!(
            out,
            "\nTip: run `ncvi --emit-toml <file> > fix.toml` (or `:export-toml fix.toml`) to generate an editable TOML descriptor."
        );
        out
    }

    pub fn render_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn render_executable_toml(&self) -> String {
        let mut out = String::new();
        let dims_summary = self
            .dimensions
            .iter()
            .map(|(n, l)| format!("{n}={l}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.emit_toml_header(&mut out, &dims_summary);
        self.emit_toml_dataset(&mut out, &dims_summary);
        self.emit_toml_axes(&mut out, &dims_summary);
        self.emit_toml_grid(&mut out);
        self.emit_toml_variables(&mut out);
        self.emit_toml_defaults(&mut out);
        out
    }

    fn emit_toml_header(&self, out: &mut String, dims_summary: &str) {
        let _ = writeln!(
            out,
            "# =============================================================================="
        );
        let _ = writeln!(out, "# ncvi Diagnostic Auxiliary Descriptor (v1)");
        let _ = writeln!(out, "# Source:  {}", self.dataset_label);
        let _ = writeln!(
            out,
            "# Summary: {} recognized | {} UNKNOWN | {} MISMATCH | {} WARN",
            self.counts.recognized,
            self.counts.unknown,
            self.counts.mismatch,
            self.counts.warning
        );
        let _ = writeln!(out, "#");
        let _ = writeln!(out, "# Usage:");
        let _ = writeln!(
            out,
            "#   ncvi <this.toml>                 # open directly using [dataset].files"
        );
        let _ = writeln!(
            out,
            "#   ncvi -d <this.toml> <other.nc>   # apply these rules to another file"
        );
        let _ = writeln!(out, "#");
        let _ = writeln!(
            out,
            "# Keys marked \"unknown\" are safe to open as-is (ncvi falls back cleanly and"
        );
        let _ = writeln!(
            out,
            "# warns in the status bar / :i @diag). Replace \"unknown\" to resolve them."
        );
        let _ = writeln!(
            out,
            "# =============================================================================="
        );

        let mismatches: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Mismatch)
            .collect();
        if !mismatches.is_empty() {
            let _ = writeln!(out, "#");
            let _ = writeln!(
                out,
                "# --- [MISMATCH] Metadata vs Actual Data ({}) ---",
                mismatches.len()
            );
            for f in &mismatches {
                let _ = writeln!(out, "# [MISMATCH] {}: {}", f.field, f.message);
                if let Some(ref c) = f.metadata_claim {
                    let _ = writeln!(out, "#   metadata: {c}");
                }
                if let Some(ref o) = f.data_observed {
                    let _ = writeln!(out, "#   observed: {o}");
                }
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "#   hint:     {s}");
                }
            }
        }

        let unknowns: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Unknown)
            .collect();
        if !unknowns.is_empty() {
            let _ = writeln!(out, "#");
            let _ = writeln!(
                out,
                "# --- [UNKNOWN] Unresolved Required Fields ({}) ---",
                unknowns.len()
            );
            for f in &unknowns {
                let _ = writeln!(out, "# [UNKNOWN] {}: {}", f.field, f.message);
                if let Some(ref o) = f.data_observed {
                    let _ = writeln!(out, "#   found:    {o}");
                }
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "#   hint:     {s}");
                }
            }
        }

        let warnings: Vec<&DiagnosticFinding> = self
            .findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Warning)
            .collect();
        if !warnings.is_empty() {
            let _ = writeln!(out, "#");
            let _ = writeln!(out, "# --- [WARN] Additional Notes ({}) ---", warnings.len());
            for f in &warnings {
                let _ = writeln!(out, "# [WARN] {}: {}", f.field, f.message);
            }
        }

        if self.counts.unknown > 0 || self.default_variable.is_none() {
            let _ = writeln!(out, "#");
            let _ = writeln!(
                out,
                "# --- File Inventory (copy exact names below to replace \"unknown\") ---"
            );
            let _ = writeln!(out, "# Dimensions: {dims_summary}");
            for v in self.variables.iter().take(24) {
                let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
                let u = v
                    .units
                    .as_deref()
                    .map(|s| format!(" units=\"{s}\""))
                    .unwrap_or_default();
                let tag = if v.is_plottable {
                    "data"
                } else if v.is_coordinate {
                    "coord"
                } else {
                    "var"
                };
                let _ = writeln!(out, "#   [{tag:<5}] {:<16} [{}]{u}", v.name, sh.join(", "));
            }
            if self.variables.len() > 24 {
                let _ = writeln!(out, "#   ... (+{} more variables)", self.variables.len() - 24);
            }
            for (cname, cdesc) in &self.crs_candidates {
                let _ = writeln!(out, "#   [crs  ] {cname} ({cdesc}) -> [grid].crs_var = \"{cname}\"");
            }
            for (tname, tshape) in &self.string_time_candidates {
                let _ = writeln!(
                    out,
                    "#   [time ] {tname} [{tshape}] -> [axes.t].coord = \"{tname}\""
                );
            }
        }

        let _ = writeln!(out);
        let _ = writeln!(out, "version = 1");
        let desc = format!("Diagnostic descriptor for {}", self.dataset_label);
        let _ = writeln!(out, "description = {}", toml_quote(&desc));
    }

    fn emit_toml_dataset(&self, out: &mut String, dims_summary: &str) {
        let _ = writeln!(out, "\n[dataset]");
        let _ = writeln!(out, "format = {}", toml_quote(&self.format));
        if let Some(ref title) = self.title {
            let _ = writeln!(out, "title = {}", toml_quote(title));
        }
        if !self.sources.is_empty() {
            let quoted: Vec<String> = self.sources.iter().map(|s| toml_quote(s)).collect();
            if quoted.len() == 1 {
                let _ = writeln!(out, "files = [{}]", quoted[0]);
            } else {
                let _ = writeln!(out, "files = [");
                for q in quoted {
                    let _ = writeln!(out, "  {q},");
                }
                let _ = writeln!(out, "]");
            }
        }
        if let Some(ref ca) = self.concat_axis {
            let _ = writeln!(out, "concat_axis = {}", toml_quote(ca));
        }
        let _ = writeln!(out, "# Discovered dimensions: {dims_summary}");
    }

    fn emit_toml_axes(&self, out: &mut String, dims_summary: &str) {
        if let Some(ref ta) = self.t_axis {
            let _ = writeln!(out, "\n[axes.t]");
            if let Some(ref d) = ta.dim {
                let _ = writeln!(out, "dim = {}", toml_quote(d));
            }
            if let Some(ref c) = ta.coord {
                let _ = writeln!(out, "coord = {}", toml_quote(c));
            }
            emit_field_findings(out, &self.findings, "axes.t");
            if ta.units_unknown {
                let _ = writeln!(
                    out,
                    "# [UNKNOWN] Replace with CF time units (\"hours since 2026-01-01 00:00:00\"),"
                );
                let _ = writeln!(
                    out,
                    "# or map a string/char coord (`coord = \"...\"`) or numeric `time_format = \"yyyymmdd\"`."
                );
                let _ = writeln!(out, "units = {}", toml_quote(UNKNOWN_SENTINEL));
                let _ = writeln!(out, "# time_format = \"yyyymmdd\"  # or yyyymmddhh / yyyymmddhhmm");
            } else if let Some(ref u) = ta.units {
                if let Some(coded_fmt) = u.strip_prefix("coded:") {
                    let _ = writeln!(out, "time_format = {}", toml_quote(coded_fmt));
                } else if u == "unified calendar date"
                    || u == "WRF Times"
                    || u.starts_with("string:")
                {
                    let _ = writeln!(out, "# units = {} (decoded natively)", toml_quote(u));
                } else {
                    let _ = writeln!(out, "units = {}", toml_quote(u));
                }
            }
            if ta.calendar_unknown {
                let _ = writeln!(
                    out,
                    "# [UNKNOWN] Valid calendars: standard | proleptic_gregorian | noleap | 360_day | all_leap | julian"
                );
                let _ = writeln!(out, "calendar = {}", toml_quote(UNKNOWN_SENTINEL));
            } else if let Some(ref cal) = ta.calendar {
                let _ = writeln!(out, "calendar = {}", toml_quote(cal));
            } else if !ta.units_unknown {
                let _ = writeln!(out, "# calendar = \"standard\"  # CF default");
            }
            if let Some(ref r) = ta.range_summary {
                let _ = writeln!(out, "# observed: len={} {r}", ta.len);
            }
        } else {
            let _ = writeln!(
                out,
                "\n# [axes.t]  # No time dimension recognized (uncomment to map a non-standard time dim/coord)"
            );
            let _ = writeln!(out, "# dim = \"time\"           # or dim = [\"rec\", \"nt\"]");
            if let Some((tname, _)) = self.string_time_candidates.first() {
                let _ = writeln!(out, "# coord = {}  # string/char time candidate", toml_quote(tname));
            } else {
                let _ = writeln!(out, "# coord = \"time\"         # numeric, 2D char, or 1D string variable");
            }
            let _ = writeln!(out, "# units = \"hours since YYYY-MM-DD 00:00:00\"");
            let _ = writeln!(out, "# time_format = \"yyyymmdd\"  # for integer/float coded dates");
        }

        if let Some(ref za) = self.z_axis {
            let _ = writeln!(out, "\n[axes.z]");
            if let Some(ref d) = za.dim {
                let _ = writeln!(out, "dim = {}", toml_quote(d));
            }
            if let Some(ref c) = za.coord {
                let _ = writeln!(out, "coord = {}", toml_quote(c));
            }
            emit_field_findings(out, &self.findings, "axes.z");
            if za.units_unknown {
                let _ = writeln!(
                    out,
                    "# [UNKNOWN] Specify vertical units (e.g. \"hPa\", \"Pa\", \"m\", \"sigma\")"
                );
                let _ = writeln!(out, "units = {}", toml_quote(UNKNOWN_SENTINEL));
            } else if let Some(ref u) = za.units {
                let _ = writeln!(out, "units = {}", toml_quote(u));
            }
            if za.positive_unknown {
                let _ = writeln!(
                    out,
                    "# [UNKNOWN] Specify \"up\" (height) or \"down\" (pressure/depth)"
                );
                let _ = writeln!(out, "positive = {}", toml_quote(UNKNOWN_SENTINEL));
            } else if let Some(ref p) = za.positive {
                let _ = writeln!(out, "positive = {}", toml_quote(p));
            }
            if let Some(ref r) = za.range_summary {
                let _ = writeln!(out, "# observed: len={} {r}", za.len);
            }
        }

        if self.p_dim.is_some() && (self.x_dim.is_none() || self.y_dim.is_none()) {
            let _ = writeln!(out, "\n[axes.p]");
            if let Some(ref pd) = self.p_dim {
                let _ = writeln!(out, "dim = {}", toml_quote(pd));
            }
        } else {
            let _ = writeln!(out, "\n[axes.y]");
            emit_field_findings(out, &self.findings, "axes.y");
            match &self.y_dim {
                Some(d) => {
                    let _ = writeln!(out, "dim = {}", toml_quote(d));
                }
                None => {
                    let _ = writeln!(
                        out,
                        "# [UNKNOWN] Choose latitude/row dimension from: {dims_summary}"
                    );
                    let _ = writeln!(out, "dim = {}", toml_quote(UNKNOWN_SENTINEL));
                }
            }

            let _ = writeln!(out, "\n[axes.x]");
            emit_field_findings(out, &self.findings, "axes.x");
            match &self.x_dim {
                Some(d) => {
                    let _ = writeln!(out, "dim = {}", toml_quote(d));
                }
                None => {
                    let _ = writeln!(
                        out,
                        "# [UNKNOWN] Choose longitude/column dimension from: {dims_summary}"
                    );
                    let _ = writeln!(out, "dim = {}", toml_quote(UNKNOWN_SENTINEL));
                }
            }
        }

        if let Some(ref ea) = self.e_axis {
            let _ = writeln!(out, "\n[axes.e]");
            if let Some(ref d) = ea.dim {
                let _ = writeln!(out, "dim = {}", toml_quote(d));
            }
            if let Some(ref r) = ea.range_summary {
                let _ = writeln!(out, "# observed: len={} {r}", ea.len);
            }
        }

    }

    fn emit_toml_grid(&self, out: &mut String) {
        let _ = writeln!(out, "\n[grid]");
        emit_field_findings(out, &self.findings, "grid");
        if self.grid.is_unknown {
            let _ = writeln!(
                out,
                "# [UNKNOWN] Choose: regular_lat_lon | projected | curvilinear | unstructured | point_cloud"
            );
            let _ = writeln!(out, "grid_type = {}", toml_quote(UNKNOWN_SENTINEL));
            let _ = writeln!(out, "lon_var = {}", toml_quote(UNKNOWN_SENTINEL));
            let _ = writeln!(out, "lat_var = {}", toml_quote(UNKNOWN_SENTINEL));
            let _ = writeln!(
                out,
                "# Or map a CRS variable in the file, PROJ4 string, or external CDO griddes file:"
            );
            if let Some((cname, cdesc)) = self.crs_candidates.first() {
                let _ = writeln!(
                    out,
                    "# crs_var = {}  # detected CRS var ({cdesc})",
                    toml_quote(cname)
                );
            } else {
                let _ = writeln!(out, "# crs_var = \"crs\"  # non-standard CF grid_mapping variable name");
            }
            let _ = writeln!(
                out,
                "# proj = \"+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +R=6371000\""
            );
            let _ = writeln!(out, "# griddes_file = \"grid.griddes\"");
            let _ = writeln!(out, "# id_var = \"station_id\"  # optional station ID var for unstructured points");
        } else {
            let grid_type_toml = match self.grid.kind.as_str() {
                "regular_2d" => "regular_lat_lon",
                "unstructured_1d" => "unstructured",
                "curvilinear_2d" => {
                    if self.grid.proj4.is_some()
                        || self
                            .grid
                            .crs_summary
                            .as_deref()
                            .is_some_and(|c| c != "longlat")
                    {
                        "projected"
                    } else {
                        "curvilinear"
                    }
                }
                _ => UNKNOWN_SENTINEL,
            };
            let _ = writeln!(out, "grid_type = {}", toml_quote(grid_type_toml));
            if let Some(ref lv) = self.grid.lon_var {
                let _ = writeln!(out, "lon_var = {}", toml_quote(lv));
            }
            if let Some(ref av) = self.grid.lat_var {
                let _ = writeln!(out, "lat_var = {}", toml_quote(av));
            }
            if let Some(ref cv) = self.grid.crs_var {
                let _ = writeln!(out, "crs_var = {}", toml_quote(cv));
            }
            if let Some(ref iv) = self.grid.id_var {
                let _ = writeln!(out, "id_var = {}", toml_quote(iv));
            }
            if let Some(ref proj4) = self.grid.proj4 {
                if self.grid.emit_proj_active {
                    let _ = writeln!(out, "proj = {}", toml_quote(proj4));
                } else {
                    let _ = writeln!(
                        out,
                        "# Detected CF grid_mapping PROJ (uncomment only to override file CRS):"
                    );
                    let _ = writeln!(out, "# proj = {}", toml_quote(proj4));
                }
            } else if let Some(ref crs) = self.grid.crs_summary {
                let _ = writeln!(out, "# detected_crs = {}", toml_quote(crs));
            }
            if let Some(ref conv) = self.grid.lon_convention {
                let _ = writeln!(out, "lon_convention = {}", toml_quote(conv));
            }
            if let (Some((x0, x1)), Some((y0, y1))) = (self.grid.lon_bounds, self.grid.lat_bounds) {
                let _ = writeln!(
                    out,
                    "# observed bounds: lon=[{x0:.3}..{x1:.3}] lat=[{y0:.3}..{y1:.3}] ({}x{}, y_desc={})",
                    self.grid.width, self.grid.height, self.grid.y_descending
                );
            }
        }

    }

    fn emit_toml_variables(&self, out: &mut String) {
        for var in &self.variables {
            if !var.is_plottable {
                continue;
            }
            let prefix = format!("variables.{}", var.name);
            let var_findings: Vec<&DiagnosticFinding> = self
                .findings
                .iter()
                .filter(|f| {
                    f.field == prefix || f.field.starts_with(&format!("{prefix}."))
                })
                .collect();
            let is_primary = self.default_variable.as_deref() == Some(var.name.as_str());
            let has_actionable = var_findings.iter().any(|f| {
                matches!(
                    f.severity,
                    DiagnosticSeverity::Unknown
                        | DiagnosticSeverity::Mismatch
                        | DiagnosticSeverity::Warning
                )
            });
            if !is_primary && !has_actionable && var.alias.is_none() {
                continue;
            }

            let _ = writeln!(out, "\n[variables.{}]", format_toml_key_segment(&var.name));
            let sh: Vec<String> = var.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
            let _ = writeln!(out, "# shape = [{}]", sh.join(", "));
            if let Some(ref ln) = var.long_name {
                let _ = writeln!(out, "# long_name = {}", toml_quote(ln));
            }
            for f in &var_findings {
                let _ = writeln!(out, "# [{}] {}: {}", f.severity.tag(), f.field, f.message);
                if let Some(ref c) = f.metadata_claim {
                    let _ = writeln!(out, "#   metadata: {c}");
                }
                if let Some(ref o) = f.data_observed {
                    let _ = writeln!(out, "#   observed: {o}");
                }
                if let Some(ref s) = f.suggestion {
                    let _ = writeln!(out, "#   hint:     {s}");
                }
            }
            if let Some(ref alias) = var.alias {
                let _ = writeln!(out, "alias = {}", toml_quote(alias));
            }
            match &var.units {
                Some(u) => {
                    let _ = writeln!(out, "units = {}", toml_quote(u));
                }
                None if is_primary => {
                    let _ = writeln!(out, "units = {}", toml_quote(UNKNOWN_SENTINEL));
                }
                None => {}
            }
            if let Some(fv) = var.fill_value {
                let _ = writeln!(out, "fill_value = {}", format_toml_f64(fv));
            } else if let Some(ref s) = var.sampled
                && let Some(det) = s.detected_undeclared_fill
            {
                let _ = writeln!(
                    out,
                    "# Suggested fix for undeclared fill value detected in slice (uncomment to mask):"
                );
                let _ = writeln!(out, "# fill_value = {}", format_toml_f64(det));
            }
            if let Some(mv) = var.missing_value {
                let _ = writeln!(out, "missing_value = {}", format_toml_f64(mv));
            }
            if (var.scale_factor - 1.0).abs() > 1e-12 {
                let _ = writeln!(out, "scale_factor = {}", format_toml_f64(var.scale_factor));
            }
            if var.add_offset.abs() > 1e-12 {
                let _ = writeln!(out, "add_offset = {}", format_toml_f64(var.add_offset));
            }
            if let Some(ref s) = var.sampled
                && let (Some(lo), Some(hi)) = (s.min, s.max)
            {
                let _ = writeln!(
                    out,
                    "# sampled slice (t=0, z=0): min={lo:.4} max={hi:.4} valid={} nan={}",
                    s.valid_count, s.nan_count
                );
            }
        }

    }

    fn emit_toml_defaults(&self, out: &mut String) {
        let _ = writeln!(out, "\n[defaults]");
        match &self.default_variable {
            Some(v) => {
                let _ = writeln!(out, "variable = {}", toml_quote(v));
            }
            None => {
                let _ = writeln!(out, "# [UNKNOWN] No plottable variable recognized yet");
                let _ = writeln!(out, "variable = {}", toml_quote(UNKNOWN_SENTINEL));
            }
        }
        if let Some(ref cmap) = self.active_colormap {
            let _ = writeln!(out, "colormap = {}", toml_quote(cmap));
        }
        if let Some((vmin, vmax)) = self.active_scale {
            let _ = writeln!(out, "vmin = {}", format_toml_f64(f64::from(vmin)));
            let _ = writeln!(out, "vmax = {}", format_toml_f64(f64::from(vmax)));
        }
    }
}

fn emit_field_findings(out: &mut String, findings: &[DiagnosticFinding], prefix: &str) {
    let dot_prefix = format!("{prefix}.");
    for f in findings {
        if !matches!(
            f.severity,
            DiagnosticSeverity::Mismatch | DiagnosticSeverity::Unknown | DiagnosticSeverity::Warning
        ) {
            continue;
        }
        if f.field == prefix || f.field.starts_with(&dot_prefix) {
            let _ = writeln!(out, "# [{}] {}: {}", f.severity.tag(), f.field, f.message);
            if let Some(ref c) = f.metadata_claim {
                let _ = writeln!(out, "#   metadata: {c}");
            }
            if let Some(ref o) = f.data_observed {
                let _ = writeln!(out, "#   observed: {o}");
            }
            if let Some(ref s) = f.suggestion {
                let _ = writeln!(out, "#   hint:     {s}");
            }
        }
    }
}

fn audit_horizontal_grid(
    meta: &DatasetMetadata,
    resolved: &ResolvedDescriptor,
    findings: &mut Vec<DiagnosticFinding>,
) -> GridDiagnosis {
    let (width, height) = meta.grid.dims();
    let prov = &meta.grid_provenance;
    let is_unknown = matches!(meta.grid, HorizontalGrid::IndexOnly2D { .. });

    let bounds = meta.grid.coordinate_bounds();
    let lon_bounds = bounds.map(|(lo, _)| lo);
    let lat_bounds = bounds.map(|(_, la)| la);

    let lon_convention = lon_bounds.map(|(lo_min, lo_max)| {
        if lo_max > 180.5 && lo_min >= -0.5 {
            "0_360".to_string()
        } else {
            "pm180".to_string()
        }
    });

    let used_cf_gm = meta
        .diagnostics
        .applied_sources
        .iter()
        .any(|(f, _, _)| f == "grid.cf_grid_mapping");
    let emit_proj_active = prov.proj4.is_some() && !used_cf_gm;

    if is_unknown {
        let cand_vars: Vec<String> = meta
            .variables
            .iter()
            .filter(|v| matches!(v.dims.len(), 1 | 2))
            .take(8)
            .map(|v| {
                let sh: Vec<String> = v.dims.iter().map(|(d, n)| format!("{d}:{n}")).collect();
                format!("{}[{}]", v.name, sh.join(","))
            })
            .collect();
        if !findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Unknown && f.field == "grid")
        {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Unknown,
                field: "grid".to_string(),
                message: format!(
                    "no 1D/2D lon/lat coordinates or map projection found (falling back to index-only {width}x{height})"
                ),
                metadata_claim: None,
                data_observed: (!cand_vars.is_empty())
                    .then(|| format!("1D/2D variables in file: {}", cand_vars.join(", "))),
                suggestion: Some(
                    "set [grid].lon_var/[grid].lat_var, [grid].proj, or [grid].griddes_file"
                        .to_string(),
                ),
            });
        }
    } else {
        let (lons, lats): (&[f64], &[f64]) = match &meta.grid {
            HorizontalGrid::Regular2D { lon, lat }
            | HorizontalGrid::Curvilinear2D { lon, lat, .. }
            | HorizontalGrid::Unstructured1D { lon, lat, .. } => (lon, lat),
            HorizontalGrid::IndexOnly2D { .. } => (&[], &[]),
        };
        let bad_lon = lons.iter().filter(|v| !v.is_finite()).count();
        let bad_lat = lats.iter().filter(|v| !v.is_finite()).count();
        if bad_lon > 0 || bad_lat > 0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "grid".to_string(),
                message: format!(
                    "horizontal coordinate arrays contain non-finite values (lon: {bad_lon}, lat: {bad_lat})"
                ),
                metadata_claim: Some("valid finite geographic coordinates".to_string()),
                data_observed: Some(format!(
                    "{bad_lon}/{} lon and {bad_lat}/{} lat cells are NaN/Inf",
                    lons.len(),
                    lats.len()
                )),
                suggestion: Some(
                    "check coordinate variable masking or supply [grid].griddes_file / [grid].proj"
                        .to_string(),
                ),
            });
        }

        if let Some((la_min, la_max)) = lat_bounds
            && (la_min < -90.5 || la_max > 90.5)
        {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "grid".to_string(),
                message: format!(
                    "latitude values [{la_min:.3}..{la_max:.3}] fall outside geographic [-90, 90] degrees"
                ),
                metadata_claim: Some("interpreted as geographic latitude in degrees".to_string()),
                data_observed: Some(format!("lat range = [{la_min:.3} .. {la_max:.3}]")),
                suggestion: Some(
                    "values look like projected meters/km or swapped axes — set [grid].proj = \"+proj=...\" or [grid].griddes_file"
                        .to_string(),
                ),
            });
        }
        if let Some((lo_min, lo_max)) = lon_bounds
            && (lo_min < -360.5 || lo_max > 360.5)
        {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "grid".to_string(),
                message: format!(
                    "longitude values [{lo_min:.3}..{lo_max:.3}] fall outside geographic [-360, 360] degrees"
                ),
                metadata_claim: Some("interpreted as geographic longitude in degrees".to_string()),
                data_observed: Some(format!("lon range = [{lo_min:.3} .. {lo_max:.3}]")),
                suggestion: Some(
                    "values look like projected meters/km — set [grid].proj = \"+proj=...\" or [grid].griddes_file"
                        .to_string(),
                ),
            });
        }

        if let (Some(spec_conv), Some((lo_min, lo_max))) = (
            resolved
                .descriptor
                .grid
                .as_ref()
                .and_then(|g| g.lon_convention),
            lon_bounds,
        ) {
            match spec_conv {
                LonConvention::Pm180 if lo_max > 180.5 => {
                    findings.push(DiagnosticFinding {
                        severity: DiagnosticSeverity::Mismatch,
                        field: "grid.lon_convention".to_string(),
                        message: format!(
                            "descriptor specifies pm180 [-180, 180), but observed longitudes reach {lo_max:.3}°"
                        ),
                        metadata_claim: Some("lon_convention = \"pm180\"".to_string()),
                        data_observed: Some(format!("lon range = [{lo_min:.3}..{lo_max:.3}]")),
                        suggestion: Some("set [grid].lon_convention = \"0_360\"".to_string()),
                    });
                }
                LonConvention::ZeroTo360 if lo_min < -0.5 => {
                    findings.push(DiagnosticFinding {
                        severity: DiagnosticSeverity::Mismatch,
                        field: "grid.lon_convention".to_string(),
                        message: format!(
                            "descriptor specifies 0_360 [0, 360), but observed longitudes start at {lo_min:.3}°"
                        ),
                        metadata_claim: Some("lon_convention = \"0_360\"".to_string()),
                        data_observed: Some(format!("lon range = [{lo_min:.3}..{lo_max:.3}]")),
                        suggestion: Some("set [grid].lon_convention = \"pm180\"".to_string()),
                    });
                }
                _ => {}
            }
        }

        if let HorizontalGrid::Regular2D { lon, lat } = &meta.grid {
            check_1d_monotonicity(lon, "axes.x.coord", true, findings);
            check_1d_monotonicity(lat, "axes.y.coord", false, findings);
        }

        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Ok,
            field: "grid".to_string(),
            message: format!(
                "recognized {} horizontal domain ({}x{}, {} pts)",
                meta.grid.kind_name(),
                width,
                height,
                meta.grid.point_count()
            ),
            metadata_claim: None,
            data_observed: bounds
                .map(|((x0, x1), (y0, y1))| format!("lon=[{x0:.3}..{x1:.3}] lat=[{y0:.3}..{y1:.3}]")),
            suggestion: None,
        });
    }

    GridDiagnosis {
        kind: meta.grid.kind_name().to_string(),
        width,
        height,
        point_count: meta.grid.point_count(),
        y_descending: meta.grid.y_is_descending(),
        crs_summary: meta.grid_crs.clone(),
        proj4: prov.proj4.clone(),
        emit_proj_active,
        lon_var: prov.lon_var.clone(),
        lat_var: prov.lat_var.clone(),
        crs_var: resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.crs_var.clone()),
        id_var: resolved
            .descriptor
            .grid
            .as_ref()
            .and_then(|g| g.id_var.clone()),
        lon_bounds,
        lat_bounds,
        lon_convention,
        is_unknown,
    }
}

fn check_1d_monotonicity(
    vals: &[f64],
    field: &str,
    allow_lon_seam: bool,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if vals.len() < 3 {
        return;
    }
    let mut inc = 0_usize;
    let mut dec = 0_usize;
    let mut eq = 0_usize;
    for w in vals.windows(2) {
        if !w[0].is_finite() || !w[1].is_finite() {
            continue;
        }
        let d = w[1] - w[0];
        if d.abs() < 1e-12 {
            eq += 1;
        } else if d > 0.0 {
            if !(allow_lon_seam && d > 180.0) {
                inc += 1;
            }
        } else if !(allow_lon_seam && d < -180.0) {
            dec += 1;
        }
    }
    if inc > 0 && dec > 0 {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: field.to_string(),
            message: format!(
                "1D coordinate array is non-monotonic ({inc} increasing, {dec} decreasing steps)"
            ),
            metadata_claim: Some("monotonic 1D axis coordinates".to_string()),
            data_observed: Some(format!("inc={inc}, dec={dec}, dup={eq}")),
            suggestion: Some(
                "verify axis sorting or treat as curvilinear / unstructured in TOML".to_string(),
            ),
        });
    } else if eq > 0 {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Warning,
            field: field.to_string(),
            message: format!("1D coordinate array contains {eq} duplicate adjacent value(s)"),
            metadata_claim: None,
            data_observed: None,
            suggestion: None,
        });
    }
}

fn audit_time_axis(
    meta: &DatasetMetadata,
    findings: &mut Vec<DiagnosticFinding>,
) -> Option<AxisDiagnosis> {
    let ta = meta.t_axis.as_ref()?;
    let decoded = ta.cf_time_spec().is_some() || ta.dates.is_some();
    let units_unknown = !decoded;
    let calendar_unknown = units_unknown && ta.calendar.is_none();

    if units_unknown
        && !findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Unknown && f.field == "axes.t.units")
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Unknown,
            field: "axes.t.units".to_string(),
            message: format!(
                "time axis '{}' lacks parseable CF '<unit> since <origin>' units (falling back to numeric/index stepping)",
                ta.name
            ),
            metadata_claim: ta.units.clone().map(|u| format!("units = '{u}'")),
            data_observed: axis_numeric_range(&ta.values),
            suggestion: Some(
                "set [axes.t].units = \"hours since YYYY-MM-DD 00:00:00\"".to_string(),
            ),
        });
    }

    let bad_t = ta.values.iter().filter(|v| !v.is_finite()).count();
    if bad_t > 0 {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: "axes.t.coord".to_string(),
            message: format!("time coordinate '{}' contains {bad_t} NaN/Inf value(s)", ta.name),
            metadata_claim: Some("finite time coordinates".to_string()),
            data_observed: Some(format!("{bad_t}/{} entries are non-finite", ta.len)),
            suggestion: Some("inspect time coordinate variable for fill values".to_string()),
        });
    }
    if ta.values.len() >= 2 {
        let mut reversals = 0_usize;
        let mut dups = 0_usize;
        for w in ta.values.windows(2) {
            if w[0].is_finite() && w[1].is_finite() {
                if w[1] < w[0] {
                    reversals += 1;
                } else if (w[1] - w[0]).abs() < 1e-12 {
                    dups += 1;
                }
            }
        }
        if reversals > 0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "axes.t.coord".to_string(),
                message: format!(
                    "time coordinate '{}' is non-monotonic ({reversals} backward step(s))",
                    ta.name
                ),
                metadata_claim: Some("chronologically ordered time axis".to_string()),
                data_observed: Some(format!("{reversals} reversal(s) across {} steps", ta.len)),
                suggestion: Some("check time sorting or multi-file ordering".to_string()),
            });
        } else if dups > 0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Warning,
                field: "axes.t.coord".to_string(),
                message: format!(
                    "time coordinate '{}' contains {dups} duplicate timestamp(s)",
                    ta.name
                ),
                metadata_claim: None,
                data_observed: None,
                suggestion: None,
            });
        }
    }

    let range_summary = if decoded && ta.len > 0 {
        let first = ta.datetime_at(0);
        let last = ta.datetime_at(ta.len - 1);
        for (label, dt) in [("first", first), ("last", last)] {
            if let Some(d) = dt
                && (d.year < 1800 || d.year > 2300)
            {
                findings.push(DiagnosticFinding {
                    severity: DiagnosticSeverity::Mismatch,
                    field: "axes.t.units".to_string(),
                    message: format!(
                        "decoded {label} timestamp year ({}) is outside typical [1800..2300] range — check time unit/origin",
                        d.year
                    ),
                    metadata_claim: ta.units.clone(),
                    data_observed: Some(format!(
                        "{label} decoded = {} (raw value = {:?})",
                        d.format_compact(),
                        if label == "first" {
                            ta.values.first()
                        } else {
                            ta.values.last()
                        }
                    )),
                    suggestion: Some(
                        "verify [axes.t].units ('seconds' vs 'hours' vs 'days since ...')"
                            .to_string(),
                    ),
                });
            }
        }
        match (first, last) {
            (Some(a), Some(b)) if ta.len > 1 => {
                Some(format!("[{} .. {}]", a.format_compact(), b.format_compact()))
            }
            (Some(a), _) => Some(format!("[{}]", a.format_compact())),
            _ => axis_numeric_range(&ta.values),
        }
    } else {
        axis_numeric_range(&ta.values)
    };

    if decoded {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Ok,
            field: "axes.t".to_string(),
            message: format!("time axis '{}' decoded cleanly (len={})", ta.name, ta.len),
            metadata_claim: None,
            data_observed: range_summary.clone(),
            suggestion: None,
        });
    }

    Some(AxisDiagnosis {
        logical: "t".to_string(),
        dim: meta.grid_provenance.t_dim.clone(),
        coord: meta.grid_provenance.t_dim.as_ref().map(|_| ta.name.clone()),
        len: ta.len,
        units: ta.units.clone(),
        calendar: ta.calendar.map(calendar_name),
        positive: None,
        range_summary,
        units_unknown,
        positive_unknown: false,
        calendar_unknown,
    })
}

fn audit_vertical_axis(
    meta: &DatasetMetadata,
    findings: &mut Vec<DiagnosticFinding>,
) -> Option<AxisDiagnosis> {
    let za = meta.z_axis.as_ref()?;
    let units_l = za
        .units
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let is_hpa = matches!(units_l.as_str(), "hpa" | "mb" | "mbar" | "millibar" | "millibars");
    let is_pa = matches!(units_l.as_str(), "pa" | "pascal" | "pascals");
    let is_pressure = is_hpa || is_pa;
    let is_height = matches!(
        units_l.as_str(),
        "m" | "km" | "meter" | "meters" | "metre" | "metres" | "gpm"
    );

    let (z_min, z_max) = finite_min_max(&za.values);
    let range_summary = axis_numeric_range(&za.values);

    let units_unknown = za.units.is_none();
    if units_unknown {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Unknown,
            field: "axes.z.units".to_string(),
            message: format!("vertical axis '{}' has no 'units' attribute", za.name),
            metadata_claim: None,
            data_observed: range_summary.clone(),
            suggestion: Some(
                "set [axes.z].units (e.g. \"hPa\", \"Pa\", \"m\", or \"sigma\")".to_string(),
            ),
        });
    }

    let inferred_positive = if let Some(p) = za.positive {
        Some(p)
    } else if is_pressure {
        Some(VerticalDirection::Down)
    } else if is_height {
        Some(VerticalDirection::Up)
    } else {
        None
    };
    let positive_unknown = inferred_positive.is_none();
    if positive_unknown {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Unknown,
            field: "axes.z.positive".to_string(),
            message: format!(
                "vertical direction (up/down) for '{}' is unspecified and cannot be inferred from units",
                za.name
            ),
            metadata_claim: None,
            data_observed: range_summary.clone(),
            suggestion: Some("set [axes.z].positive = \"up\" or \"down\"".to_string()),
        });
    }

    if is_pressure && za.positive == Some(VerticalDirection::Up) {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: "axes.z.positive".to_string(),
            message: format!(
                "vertical axis '{}' declares pressure units '{}' together with positive = \"up\"",
                za.name,
                za.units.as_deref().unwrap_or("")
            ),
            metadata_claim: Some(format!(
                "units = '{}', positive = 'up'",
                za.units.as_deref().unwrap_or("")
            )),
            data_observed: Some("atmospheric pressure decreases upward (positive='down')".to_string()),
            suggestion: Some("set [axes.z].positive = \"down\"".to_string()),
        });
    }

    if let (Some(lo), Some(hi)) = (z_min, z_max) {
        if is_hpa && hi > 2_000.0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "axes.z.units".to_string(),
                message: format!(
                    "vertical axis '{}' declares units='hPa' but values [{lo:.1}..{hi:.1}] look like Pascals (Pa)",
                    za.name
                ),
                metadata_claim: Some(format!("units = '{}'", za.units.as_deref().unwrap_or("hPa"))),
                data_observed: Some(format!("values = [{lo:.1} .. {hi:.1}]")),
                suggestion: Some("set [axes.z].units = \"Pa\"".to_string()),
            });
        } else if is_hpa && lo >= 0.0 && hi <= 1.2 && za.len >= 3 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "axes.z.units".to_string(),
                message: format!(
                    "vertical axis '{}' declares units='hPa' but values [{lo:.3}..{hi:.3}] look like dimensionless sigma/eta coordinates",
                    za.name
                ),
                metadata_claim: Some(format!("units = '{}'", za.units.as_deref().unwrap_or("hPa"))),
                data_observed: Some(format!("values = [{lo:.3} .. {hi:.3}]")),
                suggestion: Some("set [axes.z].units = \"sigma\" (or \"1\")".to_string()),
            });
        } else if is_pa && lo >= 0.01 && hi <= 1_150.0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "axes.z.units".to_string(),
                message: format!(
                    "vertical axis '{}' declares units='Pa' but values [{lo:.1}..{hi:.1}] look like hPa",
                    za.name
                ),
                metadata_claim: Some(format!("units = '{}'", za.units.as_deref().unwrap_or("Pa"))),
                data_observed: Some(format!("values = [{lo:.1} .. {hi:.1}]")),
                suggestion: Some("set [axes.z].units = \"hPa\"".to_string()),
            });
        }
    }

    check_1d_monotonicity(&za.values, "axes.z.coord", false, findings);

    if !units_unknown && !positive_unknown {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Ok,
            field: "axes.z".to_string(),
            message: format!(
                "vertical axis '{}' (len={}, units={}, positive={})",
                za.name,
                za.len,
                za.units.as_deref().unwrap_or("-"),
                inferred_positive
                    .map(vertical_dir_name)
                    .unwrap_or("unknown")
            ),
            metadata_claim: None,
            data_observed: range_summary.clone(),
            suggestion: None,
        });
    }

    Some(AxisDiagnosis {
        logical: "z".to_string(),
        dim: meta
            .grid_provenance
            .z_dim
            .clone()
            .or_else(|| Some(za.name.clone())),
        coord: Some(za.name.clone()),
        len: za.len,
        units: za.units.clone(),
        calendar: None,
        positive: inferred_positive.map(|d| vertical_dir_name(d).to_string()),
        range_summary,
        units_unknown,
        positive_unknown,
        calendar_unknown: false,
    })
}

fn sample_and_audit_variable(
    backend: &dyn StorageBackend,
    var: &VariableMeta,
    raw_valid_range: Option<(Option<f64>, Option<f64>)>,
    findings: &mut Vec<DiagnosticFinding>,
) -> Option<SampledSliceSummary> {
    let slice = match backend.read_slice_2d(&SliceRequest::new(var.name.clone(), 0, 0, 0)) {
        Ok(s) => s,
        Err(err) => {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Warning,
                field: format!("variables.{}", var.name),
                message: format!("failed to sample slice (t=0, z=0) for '{}': {err}", var.name),
                metadata_claim: None,
                data_observed: None,
                suggestion: None,
            });
            return None;
        }
    };

    let stats = slice.stats;
    if stats.valid_count == 0 {
        if stats.nan_count > 0 {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Warning,
                field: format!("variables.{}", var.name),
                message: format!(
                    "sampled slice (t=0, z=0) of '{}' is 100% NaN/masked ({} cells)",
                    var.name, stats.nan_count
                ),
                metadata_claim: Some(format!(
                    "_FillValue={:?}, missing_value={:?}",
                    var.fill_value, var.missing_value
                )),
                data_observed: Some("0 finite cells at t=0, z=0".to_string()),
                suggestion: Some(
                    "check whether t=0 is empty (e.g. accumulated precip) or fill/valid_range masked all values"
                        .to_string(),
                ),
            });
        }
        return Some(SampledSliceSummary {
            valid_count: 0,
            nan_count: stats.nan_count,
            min: None,
            max: None,
            mean: None,
            detected_undeclared_fill: None,
            suggested_units: None,
        });
    }

    let (detected_fill, clean_min, clean_max) =
        detect_undeclared_fill_sentinel(&slice.data, var, findings);

    let suggested_units =
        audit_units_vs_range(var, clean_min, clean_max, findings);

    if let Some((vmin_attr, vmax_attr)) = raw_valid_range {
        let mut outside = 0_usize;
        let mut checked = 0_usize;
        for &v in &slice.data {
            if !v.is_finite() {
                continue;
            }
            let vf = f64::from(v);
            if let Some(df) = detected_fill
                && (vf - df).abs() <= df.abs().max(1.0) * 1e-5
            {
                continue;
            }
            checked += 1;
            if vmin_attr.is_some_and(|lo| vf < lo) || vmax_attr.is_some_and(|hi| vf > hi) {
                outside += 1;
            }
        }
        if checked > 0 && outside * 20 >= checked {
            let pct = (outside as f64) * 100.0 / (checked as f64);
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: format!("variables.{}.valid_range", var.name),
                message: format!(
                    "{pct:.1}% of finite values in '{}' fall outside declared valid_min/valid_max",
                    var.name
                ),
                metadata_claim: Some(format!(
                    "valid_min={:?}, valid_max={:?}",
                    vmin_attr, vmax_attr
                )),
                data_observed: Some(format!(
                    "observed clean range = [{clean_min:.4} .. {clean_max:.4}] ({outside}/{checked} outside)"
                )),
                suggestion: Some(format!(
                    "inspect packing/units or override [variables.{}].valid_min / valid_max",
                    format_toml_key_segment(&var.name)
                )),
            });
        }
    }

    Some(SampledSliceSummary {
        valid_count: stats.valid_count,
        nan_count: stats.nan_count,
        min: Some(f64::from(stats.min)),
        max: Some(f64::from(stats.max)),
        mean: Some(f64::from(stats.mean)),
        detected_undeclared_fill: detected_fill,
        suggested_units,
    })
}

fn detect_undeclared_fill_sentinel(
    data: &[f32],
    var: &VariableMeta,
    findings: &mut Vec<DiagnosticFinding>,
) -> (Option<f64>, f64, f64) {
    let mut raw_min = f64::INFINITY;
    let mut raw_max = f64::NEG_INFINITY;
    let mut extreme_sentinel: Option<(f64, usize)> = None;

    for &v in data {
        if !v.is_finite() {
            continue;
        }
        let vf = f64::from(v);
        raw_min = raw_min.min(vf);
        raw_max = raw_max.max(vf);
        if vf.abs() >= 1.0e19 {
            match extreme_sentinel {
                None => extreme_sentinel = Some((vf, 1)),
                Some((s, c)) if (vf - s).abs() <= s.abs() * 1e-4 => {
                    extreme_sentinel = Some((s, c + 1))
                }
                Some((s, c)) => extreme_sentinel = Some((s, c + 1)),
            }
        }
    }

    if let Some((sentinel, count)) = extreme_sentinel {
        let (cmin, cmax) = clean_bounds_excluding(data, sentinel);
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.fill_value", var.name),
            message: format!(
                "'{}' contains {count} unmasked extreme sentinel cell(s) (~{sentinel:.3e}) not covered by _FillValue/missing_value",
                var.name
            ),
            metadata_claim: Some(format!(
                "_FillValue={:?}, missing_value={:?}",
                var.fill_value, var.missing_value
            )),
            data_observed: Some(if cmin.is_finite() && cmax.is_finite() {
                format!(
                    "{count} cells near {sentinel:.3e}; remaining data spans [{cmin:.4} .. {cmax:.4}]"
                )
            } else {
                format!("{count} cells near {sentinel:.3e}")
            }),
            suggestion: Some(format!(
                "set [variables.{}].fill_value = {sentinel:.6e}",
                format_toml_key_segment(&var.name)
            )),
        });
        return (
            Some(sentinel),
            if cmin.is_finite() { cmin } else { raw_min },
            if cmax.is_finite() { cmax } else { raw_max },
        );
    }

    const COMMON_SENTINELS: [f64; 8] = [
        -9999.0, -999.0, -999.9, -32768.0, -32767.0, 9999.0, 99999.0, 32767.0,
    ];
    for &cand in &COMMON_SENTINELS {
        let tol = cand.abs().max(1.0) * 1e-5;
        let matches_endpoint =
            (raw_min - cand).abs() <= tol || (raw_max - cand).abs() <= tol;
        if !matches_endpoint {
            continue;
        }
        let mut count = 0_usize;
        let mut cmin = f64::INFINITY;
        let mut cmax = f64::NEG_INFINITY;
        for &v in data {
            if !v.is_finite() {
                continue;
            }
            let vf = f64::from(v);
            if (vf - cand).abs() <= tol {
                count += 1;
            } else {
                cmin = cmin.min(vf);
                cmax = cmax.max(vf);
            }
        }
        if count > 0 && cmin.is_finite() && cmax.is_finite() {
            let span = (cmax - cmin).abs().max(1.0);
            let gap = if cand < cmin {
                cmin - cand
            } else if cand > cmax {
                cand - cmax
            } else {
                0.0
            };
            if gap > 200.0 && gap > 20.0 * span {
                findings.push(DiagnosticFinding {
                    severity: DiagnosticSeverity::Mismatch,
                    field: format!("variables.{}.fill_value", var.name),
                    message: format!(
                        "'{}' contains {count} unmasked outlier cell(s) at {cand} far outside bulk range [{cmin:.3}..{cmax:.3}]",
                        var.name
                    ),
                    metadata_claim: Some(format!(
                        "_FillValue={:?}, missing_value={:?}",
                        var.fill_value, var.missing_value
                    )),
                    data_observed: Some(format!(
                        "{count} cells == {cand}; bulk data = [{cmin:.4} .. {cmax:.4}] (gap={gap:.1})"
                    )),
                    suggestion: Some(format!(
                        "set [variables.{}].fill_value = {cand}",
                        format_toml_key_segment(&var.name)
                    )),
                });
                return (Some(cand), cmin, cmax);
            }
        }
    }

    (None, raw_min, raw_max)
}

fn clean_bounds_excluding(data: &[f32], sentinel: f64) -> (f64, f64) {
    let tol = sentinel.abs().max(1.0) * 1e-4;
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in data {
        if !v.is_finite() {
            continue;
        }
        let vf = f64::from(v);
        if (vf - sentinel).abs() <= tol || vf.abs() >= 1.0e19 {
            continue;
        }
        lo = lo.min(vf);
        hi = hi.max(vf);
    }
    (lo, hi)
}

fn audit_units_vs_range(
    var: &VariableMeta,
    min: f64,
    max: f64,
    findings: &mut Vec<DiagnosticFinding>,
) -> Option<String> {
    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    if min.abs() < 1e-9 && max.abs() < 1e-9 {
        return None;
    }
    let units = var.units.as_deref()?.trim();
    if units.is_empty() {
        return None;
    }
    let ul = units.to_ascii_lowercase();
    let name_l = var.name.to_ascii_lowercase();
    let long_l = var
        .long_name
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_perturbation_or_diff = name_l == "t"
        || name_l.contains("anom")
        || name_l.contains("diff")
        || name_l.contains("err")
        || name_l.contains("std")
        || name_l.contains("pert")
        || long_l.contains("perturbation")
        || long_l.contains("anomaly")
        || long_l.contains("difference");

    if !is_perturbation_or_diff
        && matches!(ul.as_str(), "k" | "kelvin" | "degk" | "deg_k" | "degrees_k")
        && min >= -95.0
        && max <= 70.0
        && max > -80.0
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.units", var.name),
            message: format!(
                "'{}' declares units='{units}' (Kelvin), but observed values [{min:.2}..{max:.2}] match °C",
                var.name
            ),
            metadata_claim: Some(format!("units = '{units}' (expected ~180..340 K)")),
            data_observed: Some(format!("sampled slice range = [{min:.3} .. {max:.3}]")),
            suggestion: Some(format!(
                "set [variables.{}].units = \"degC\" (or verify add_offset = 273.15)",
                format_toml_key_segment(&var.name)
            )),
        });
        return Some("degC".to_string());
    }

    if matches!(
        ul.as_str(),
        "c" | "degc" | "deg_c" | "degrees_c" | "degree_c" | "celsius" | "°c"
    ) && min >= 170.0
        && max <= 350.0
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.units", var.name),
            message: format!(
                "'{}' declares units='{units}' (Celsius), but observed values [{min:.2}..{max:.2}] match Kelvin (K)",
                var.name
            ),
            metadata_claim: Some(format!("units = '{units}' (expected ~-90..60 °C)")),
            data_observed: Some(format!("sampled slice range = [{min:.3} .. {max:.3}]")),
            suggestion: Some(format!(
                "set [variables.{}].units = \"K\" or add_offset = -273.15",
                format_toml_key_segment(&var.name)
            )),
        });
        return Some("K".to_string());
    }

    let looks_like_pct_var = name_l.contains("rh")
        || name_l.contains("hur")
        || name_l.contains("clt")
        || name_l.contains("cld")
        || name_l.contains("cloud")
        || long_l.contains("humidity")
        || long_l.contains("cloud");
    if looks_like_pct_var
        && matches!(ul.as_str(), "%" | "percent" | "pct")
        && min >= -0.01
        && max > 0.0
        && max <= 1.05
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.units", var.name),
            message: format!(
                "'{}' declares units='{units}', but observed values [{min:.3}..{max:.3}] look like a [0..1] fraction",
                var.name
            ),
            metadata_claim: Some(format!("units = '{units}' (0..100%)")),
            data_observed: Some(format!("sampled slice range = [{min:.4} .. {max:.4}]")),
            suggestion: Some(format!(
                "set [variables.{}].units = \"1\" or scale_factor = 100.0",
                format_toml_key_segment(&var.name)
            )),
        });
        return Some("1".to_string());
    }

    if matches!(ul.as_str(), "hpa" | "mb" | "mbar" | "millibar")
        && min >= 40_000.0
        && max <= 120_000.0
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.units", var.name),
            message: format!(
                "'{}' declares units='{units}', but observed values [{min:.1}..{max:.1}] match Pascals (Pa)",
                var.name
            ),
            metadata_claim: Some(format!("units = '{units}'")),
            data_observed: Some(format!("sampled slice range = [{min:.1} .. {max:.1}]")),
            suggestion: Some(format!(
                "set [variables.{}].units = \"Pa\" or scale_factor = 0.01",
                format_toml_key_segment(&var.name)
            )),
        });
        return Some("Pa".to_string());
    }

    let looks_like_pressure = name_l.contains("pres")
        || name_l.contains("psl")
        || name_l.contains("msl")
        || name_l.contains("slp")
        || name_l == "ps"
        || name_l == "psfc"
        || long_l.contains("pressure");
    if looks_like_pressure
        && matches!(ul.as_str(), "pa" | "pascal" | "pascals")
        && min >= 50.0
        && max <= 1_150.0
    {
        findings.push(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: format!("variables.{}.units", var.name),
            message: format!(
                "'{}' declares units='{units}', but observed values [{min:.1}..{max:.1}] match hPa",
                var.name
            ),
            metadata_claim: Some(format!("units = '{units}'")),
            data_observed: Some(format!("sampled slice range = [{min:.1} .. {max:.1}]")),
            suggestion: Some(format!(
                "set [variables.{}].units = \"hPa\" or scale_factor = 100.0",
                format_toml_key_segment(&var.name)
            )),
        });
        return Some("hPa".to_string());
    }

    None
}

#[derive(Default)]
struct RawNetCdfAuditInfo {
    var_valid_ranges: BTreeMap<String, (Option<f64>, Option<f64>)>,
    crs_candidates: Vec<(String, String)>,
    string_time_candidates: Vec<(String, String)>,
}

#[cfg(feature = "netcdf-backend")]
fn inspect_raw_netcdf_attrs(
    path: &Path,
    meta: &DatasetMetadata,
    findings: &mut Vec<DiagnosticFinding>,
) -> RawNetCdfAuditInfo {
    use netcdf::AttributeValue;
    use netcdf::types::NcVariableType;

    let mut info = RawNetCdfAuditInfo::default();
    if meta.format != DatasetFormat::Netcdf || !path.is_file() {
        return info;
    }

    let _ffi = super::NETCDF_FFI_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Ok(file) = netcdf::open(path) else {
        return info;
    };

    let attr_f64 = |v: &netcdf::Variable<'_>, key: &str| -> Option<f64> {
        match v.attribute_value(key)?.ok()? {
            AttributeValue::Float(x) => Some(f64::from(x)),
            AttributeValue::Double(x) => Some(x),
            AttributeValue::Short(x) => Some(f64::from(x)),
            AttributeValue::Int(x) => Some(f64::from(x)),
            AttributeValue::Longlong(x) => Some(x as f64),
            _ => None,
        }
    };
    let attr_str = |v: &netcdf::Variable<'_>, key: &str| -> Option<String> {
        match v.attribute_value(key)?.ok()? {
            AttributeValue::Str(s) => Some(s),
            AttributeValue::Strs(mut v) => v.drain(..).next(),
            _ => None,
        }
    };

    for coord_name in [
        meta.grid_provenance.lon_var.as_deref(),
        meta.grid_provenance.lat_var.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(cv) = file.variable(coord_name)
            && let Some(u) = attr_str(&cv, "units")
            && u.to_ascii_lowercase().contains("rad")
        {
            findings.push(DiagnosticFinding {
                severity: DiagnosticSeverity::Mismatch,
                field: "grid".to_string(),
                message: format!(
                    "coordinate variable '{coord_name}' declares radian units ('{u}'); ncvi expects degrees"
                ),
                metadata_claim: Some(format!("{coord_name}:units = '{u}'")),
                data_observed: Some("geographic degrees expected for lon/lat".to_string()),
                suggestion: Some(
                    "convert coordinate variable to degrees or supply a degree-based [grid].griddes_file"
                        .to_string(),
                ),
            });
        }
    }

    for var in file.variables() {
        let gm_name = attr_str(&var, "grid_mapping_name");
        let proj_attr = attr_str(&var, "proj4string")
            .or_else(|| attr_str(&var, "proj4_params"))
            .or_else(|| attr_str(&var, "proj_params"))
            .or_else(|| attr_str(&var, "proj4"));
        if gm_name.is_some() || proj_attr.is_some() {
            let desc = match (gm_name, proj_attr) {
                (Some(g), Some(_)) => format!("grid_mapping_name=\"{g}\" + proj4"),
                (Some(g), None) => format!("grid_mapping_name=\"{g}\""),
                (None, Some(p)) => format!("proj4=\"{p}\""),
                (None, None) => unreachable!(),
            };
            info.crs_candidates.push((var.name(), desc));
        }

        let dims = var.dimensions();
        if (matches!(var.vartype(), NcVariableType::Char) && dims.len() == 2 && dims[1].len() >= 8)
            || (matches!(var.vartype(), NcVariableType::String) && dims.len() == 1)
        {
            let sh: Vec<String> = dims
                .iter()
                .map(|d| format!("{}:{}", d.name(), d.len()))
                .collect();
            info.string_time_candidates.push((var.name(), sh.join(",")));
        }

        let mut vmin = attr_f64(&var, "valid_min");
        let mut vmax = attr_f64(&var, "valid_max");
        if let Some(Ok(val)) = var.attribute_value("valid_range") {
            let pair = match val {
                AttributeValue::Floats(xs) if xs.len() >= 2 => {
                    Some((f64::from(xs[0]), f64::from(xs[1])))
                }
                AttributeValue::Doubles(xs) if xs.len() >= 2 => Some((xs[0], xs[1])),
                AttributeValue::Ints(xs) if xs.len() >= 2 => {
                    Some((f64::from(xs[0]), f64::from(xs[1])))
                }
                AttributeValue::Shorts(xs) if xs.len() >= 2 => {
                    Some((f64::from(xs[0]), f64::from(xs[1])))
                }
                _ => None,
            };
            if let Some((lo, hi)) = pair {
                vmin = vmin.or(Some(lo));
                vmax = vmax.or(Some(hi));
            }
        }
        if vmin.is_some() || vmax.is_some() {
            info.var_valid_ranges.insert(var.name(), (vmin, vmax));
        }
    }

    info
}

#[cfg(not(feature = "netcdf-backend"))]
fn inspect_raw_netcdf_attrs(
    _path: &Path,
    _meta: &DatasetMetadata,
    _findings: &mut Vec<DiagnosticFinding>,
) -> RawNetCdfAuditInfo {
    RawNetCdfAuditInfo::default()
}

fn collect_dims_from_variables(vars: &[VariableMeta]) -> Vec<(String, usize)> {
    let mut dims: Vec<(String, usize)> = Vec::new();
    for v in vars {
        for (dn, dl) in &v.dims {
            if !dims.iter().any(|(n, _)| n == dn) {
                dims.push((dn.clone(), *dl));
            }
        }
    }
    dims
}

fn format_dim_candidates(dims: &[(String, usize)]) -> String {
    if dims.is_empty() {
        "none".to_string()
    } else {
        dims.iter()
            .map(|(n, l)| format!("{n}({l})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn finite_min_max(vals: &[f64]) -> (Option<f64>, Option<f64>) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in vals {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if lo.is_finite() && hi.is_finite() {
        (Some(lo), Some(hi))
    } else {
        (None, None)
    }
}

fn axis_numeric_range(vals: &[f64]) -> Option<String> {
    let (lo, hi) = finite_min_max(vals);
    match (lo, hi) {
        (Some(a), Some(b)) if (b - a).abs() > 1e-12 => Some(format!("[{a:.3} .. {b:.3}]")),
        (Some(a), _) => Some(format!("[{a:.3}]")),
        _ => None,
    }
}

fn calendar_name(c: CalendarKind) -> String {
    match c {
        CalendarKind::Standard => "standard",
        CalendarKind::ProlepticGregorian => "proleptic_gregorian",
        CalendarKind::Noleap => "noleap",
        CalendarKind::Day360 => "360_day",
        CalendarKind::AllLeap => "all_leap",
        CalendarKind::Julian => "julian",
    }
    .to_string()
}

fn vertical_dir_name(d: VerticalDirection) -> &'static str {
    match d {
        VerticalDirection::Up => "up",
        VerticalDirection::Down => "down",
    }
}

fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_toml_key_segment(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        key.to_string()
    } else {
        toml_quote(key)
    }
}

fn format_toml_f64(v: f64) -> String {
    if !v.is_finite() {
        toml_quote(UNKNOWN_SENTINEL)
    } else if v.abs() >= 1e12 || (v != 0.0 && v.abs() < 1e-6) {
        format!("{v:.6e}")
    } else if (v.fract()).abs() < 1e-12 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}
