use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::DescriptorError;
use super::griddes::GriddesSpec;
use super::profiles::{BuiltinProfile, default_profile_search_dirs, find_builtin_profile};
use super::schema::{
    AxesSection, CliOverrides, DatasetDescriptor, DatasetSection, DimSpec, DisplayDefaults,
    EnsembleAxisSpec, GridSection, SpatialAxisSpec, TimeAxisSpec, VariableOverride,
    VerticalAxisSpec, is_unknown_sentinel,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataPriority {
    Cli = 1,
    OverlayDescriptor = 2,
    InheritedProfile = 3,
    FileMetadata = 4,
    MinimalInference = 5,
}

impl MetadataPriority {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::OverlayDescriptor => "overlay",
            Self::InheritedProfile => "profile",
            Self::FileMetadata => "file",
            Self::MinimalInference => "inferred",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Ok,
    Info,
    Unknown,
    Mismatch,
    Warning,
}

impl DiagnosticSeverity {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Info => "INFO",
            Self::Unknown => "UNKNOWN",
            Self::Mismatch => "MISMATCH",
            Self::Warning => "WARN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticFinding {
    pub severity: DiagnosticSeverity,
    pub field: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_claim: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_observed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MetadataDiagnostics {
    pub applied_sources: Vec<(String, MetadataPriority, String)>,
    pub warnings: Vec<String>,
    pub findings: Vec<DiagnosticFinding>,
}

impl MetadataDiagnostics {
    pub fn record(&mut self, field: impl Into<String>, source: MetadataPriority, detail: impl Into<String>) {
        let entry = (field.into(), source, detail.into());
        if !self.applied_sources.contains(&entry) {
            self.applied_sources.push(entry);
        }
    }

    pub fn warn(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        if !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }

    pub fn add_finding(&mut self, finding: DiagnosticFinding) {
        if !self.findings.contains(&finding) {
            self.findings.push(finding);
        }
    }

    pub fn record_unknown(
        &mut self,
        field: impl Into<String>,
        message: impl Into<String>,
        suggestion: Option<String>,
    ) {
        self.add_finding(DiagnosticFinding {
            severity: DiagnosticSeverity::Unknown,
            field: field.into(),
            message: message.into(),
            metadata_claim: None,
            data_observed: None,
            suggestion,
        });
    }

    pub fn record_mismatch(
        &mut self,
        field: impl Into<String>,
        message: impl Into<String>,
        metadata_claim: impl Into<String>,
        data_observed: impl Into<String>,
        suggestion: Option<String>,
    ) {
        let field_s = field.into();
        let msg_s = message.into();
        self.warn(format!("[MISMATCH {field_s}] {msg_s}"));
        self.add_finding(DiagnosticFinding {
            severity: DiagnosticSeverity::Mismatch,
            field: field_s,
            message: msg_s,
            metadata_claim: Some(metadata_claim.into()),
            data_observed: Some(data_observed.into()),
            suggestion,
        });
    }

    pub fn resolve_unknown(&mut self, field: &str) {
        self.findings
            .retain(|f| !(f.severity == DiagnosticSeverity::Unknown && f.field == field));
    }

    pub fn unknown_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Unknown)
            .count()
    }

    pub fn mismatch_count(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == DiagnosticSeverity::Mismatch)
            .count()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedDescriptor {
    pub descriptor: DatasetDescriptor,
    pub griddes: Option<GriddesSpec>,
    pub descriptor_dir: Option<PathBuf>,
    pub profile_chain: Vec<PathBuf>,
    pub diagnostics: MetadataDiagnostics,
}

pub trait PartialOverlay {
    fn fill_missing_from(&mut self, fallback: &Self);
}

fn fill_opt<T: Clone>(dst: &mut Option<T>, src: &Option<T>) {
    if dst.is_none() {
        *dst = src.clone();
    }
}

fn merge_nested<T: PartialOverlay + Clone>(dst: &mut Option<T>, src: &Option<T>) {
    match (dst, src) {
        (Some(d), Some(s)) => d.fill_missing_from(s),
        (d @ None, Some(s)) => *d = Some(s.clone()),
        _ => {}
    }
}

impl PartialOverlay for DatasetSection {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.format, &fallback.format);
        fill_opt(&mut self.title, &fallback.title);
        fill_opt(&mut self.files, &fallback.files);
        fill_opt(&mut self.concat_axis, &fallback.concat_axis);
        fill_opt(&mut self.duplicate_time, &fallback.duplicate_time);
    }
}

impl PartialOverlay for TimeAxisSpec {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.dim, &fallback.dim);
        fill_opt(&mut self.coord, &fallback.coord);
        fill_opt(&mut self.calendar, &fallback.calendar);
        fill_opt(&mut self.units, &fallback.units);
        fill_opt(&mut self.time_format, &fallback.time_format);
        fill_opt(&mut self.init_time, &fallback.init_time);
        fill_opt(&mut self.lead_time_dim, &fallback.lead_time_dim);
    }
}

impl PartialOverlay for VerticalAxisSpec {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.dim, &fallback.dim);
        fill_opt(&mut self.coord, &fallback.coord);
        fill_opt(&mut self.positive, &fallback.positive);
        fill_opt(&mut self.units, &fallback.units);
    }
}

impl PartialOverlay for SpatialAxisSpec {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.dim, &fallback.dim);
        fill_opt(&mut self.coord, &fallback.coord);
        fill_opt(&mut self.stagger, &fallback.stagger);
    }
}

impl PartialOverlay for EnsembleAxisSpec {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.dim, &fallback.dim);
        fill_opt(&mut self.coord, &fallback.coord);
    }
}

impl PartialOverlay for AxesSection {
    fn fill_missing_from(&mut self, fallback: &Self) {
        merge_nested(&mut self.t, &fallback.t);
        merge_nested(&mut self.z, &fallback.z);
        merge_nested(&mut self.y, &fallback.y);
        merge_nested(&mut self.x, &fallback.x);
        merge_nested(&mut self.e, &fallback.e);
        merge_nested(&mut self.p, &fallback.p);
    }
}

impl PartialOverlay for GridSection {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.grid_type, &fallback.grid_type);
        fill_opt(&mut self.proj, &fallback.proj);
        fill_opt(&mut self.crs_var, &fallback.crs_var);
        fill_opt(&mut self.griddes_file, &fallback.griddes_file);
        fill_opt(&mut self.lon_var, &fallback.lon_var);
        fill_opt(&mut self.lat_var, &fallback.lat_var);
        fill_opt(&mut self.id_var, &fallback.id_var);
        fill_opt(&mut self.lon_convention, &fallback.lon_convention);
    }
}

impl PartialOverlay for VariableOverride {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.alias, &fallback.alias);
        fill_opt(&mut self.long_name, &fallback.long_name);
        fill_opt(&mut self.units, &fallback.units);
        fill_opt(&mut self.is_coordinate, &fallback.is_coordinate);
        fill_opt(&mut self.missing_value, &fallback.missing_value);
        fill_opt(&mut self.fill_value, &fallback.fill_value);
        fill_opt(&mut self.scale_factor, &fallback.scale_factor);
        fill_opt(&mut self.add_offset, &fallback.add_offset);
        fill_opt(&mut self.valid_min, &fallback.valid_min);
        fill_opt(&mut self.valid_max, &fallback.valid_max);
        fill_opt(&mut self.stagger_axis, &fallback.stagger_axis);
        fill_opt(&mut self.dims, &fallback.dims);
    }
}

impl PartialOverlay for DisplayDefaults {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.variable, &fallback.variable);
        fill_opt(&mut self.colormap, &fallback.colormap);
        fill_opt(&mut self.vmin, &fallback.vmin);
        fill_opt(&mut self.vmax, &fallback.vmax);
    }
}

impl PartialOverlay for DatasetDescriptor {
    fn fill_missing_from(&mut self, fallback: &Self) {
        fill_opt(&mut self.version, &fallback.version);
        fill_opt(&mut self.description, &fallback.description);
        merge_nested(&mut self.dataset, &fallback.dataset);
        merge_nested(&mut self.axes, &fallback.axes);
        merge_nested(&mut self.grid, &fallback.grid);
        merge_nested(&mut self.defaults, &fallback.defaults);

        for (var_name, base_override) in &fallback.variables {
            self.variables
                .entry(var_name.clone())
                .and_modify(|existing| existing.fill_missing_from(base_override))
                .or_insert_with(|| base_override.clone());
        }
    }
}

#[derive(Default)]
pub struct DescriptorResolver {
    profile_search_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
enum ProfileSource {
    File(PathBuf),
    Builtin(&'static BuiltinProfile),
}

impl DescriptorResolver {
    pub fn new(profile_search_dirs: Vec<PathBuf>) -> Self {
        Self {
            profile_search_dirs,
        }
    }

    pub fn with_default_search_dirs() -> Self {
        Self::new(default_profile_search_dirs())
    }

    pub fn search_dirs(&self) -> &[PathBuf] {
        &self.profile_search_dirs
    }

    pub fn resolve(
        &self,
        descriptor_path: Option<&Path>,
        cli: &CliOverrides,
    ) -> Result<ResolvedDescriptor, DescriptorError> {
        let mut diagnostics = MetadataDiagnostics::default();
        let mut profile_chain = Vec::new();
        let mut merged = DatasetDescriptor::default();
        let mut base_dir: Option<PathBuf> = None;

        if let Some(path) = descriptor_path {
            let mut visited = HashSet::new();
            let (doc, chain) = self.load_source(
                ProfileSource::File(path.to_path_buf()),
                MetadataPriority::OverlayDescriptor,
                &mut visited,
                &mut diagnostics,
            )?;
            merged = doc;
            profile_chain = chain;
            base_dir = path.parent().map(Path::to_path_buf);
        }

        if let Some(ref profile_ref) = cli.profile {
            let source = self.resolve_profile_source(descriptor_path, profile_ref)?;
            let mut visited = HashSet::new();
            let (prof_doc, prof_chain) = self.load_source(
                source.clone(),
                MetadataPriority::InheritedProfile,
                &mut visited,
                &mut diagnostics,
            )?;
            if descriptor_path.is_some() {
                merged.fill_missing_from(&prof_doc);
            } else {
                merged = prof_doc;
                if let ProfileSource::File(ref p) = source {
                    base_dir = p.parent().map(Path::to_path_buf);
                }
            }
            for p in prof_chain {
                if !profile_chain.contains(&p) {
                    profile_chain.push(p);
                }
            }
        }

        apply_cli_overrides(&mut merged, cli, &mut diagnostics);

        let griddes = if let Some(ref griddes_path) = cli.griddes_file {
            diagnostics.record(
                "grid.griddes_file",
                MetadataPriority::Cli,
                griddes_path.display().to_string(),
            );
            Some(GriddesSpec::load(griddes_path)?)
        } else if let Some(ref rel_or_abs) = merged.grid.as_ref().and_then(|g| g.griddes_file.clone())
        {
            let resolved_path = if rel_or_abs.is_absolute() {
                rel_or_abs.clone()
            } else if let Some(ref dir) = base_dir {
                dir.join(rel_or_abs)
            } else {
                rel_or_abs.clone()
            };
            diagnostics.record(
                "grid.griddes_file",
                MetadataPriority::OverlayDescriptor,
                resolved_path.display().to_string(),
            );
            Some(GriddesSpec::load(&resolved_path)?)
        } else {
            None
        };

        Ok(ResolvedDescriptor {
            descriptor: merged,
            griddes,
            descriptor_dir: base_dir,
            profile_chain,
            diagnostics,
        })
    }

    fn load_source(
        &self,
        source: ProfileSource,
        priority: MetadataPriority,
        visited: &mut HashSet<PathBuf>,
        diagnostics: &mut MetadataDiagnostics,
    ) -> Result<(DatasetDescriptor, Vec<PathBuf>), DescriptorError> {
        let (canonical, display_label, referring_file, content) = match source {
            ProfileSource::File(ref path) => {
                let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                if !visited.insert(canonical.clone()) {
                    return Err(DescriptorError::ProfileCycle { path: canonical });
                }
                let content = fs::read_to_string(path).map_err(|source| DescriptorError::Io {
                    path: path.clone(),
                    source,
                })?;
                (
                    canonical,
                    path.display().to_string(),
                    Some(path.clone()),
                    content,
                )
            }
            ProfileSource::Builtin(bp) => {
                let tag = PathBuf::from(format!("builtin:{}", bp.name));
                if !visited.insert(tag.clone()) {
                    return Err(DescriptorError::ProfileCycle { path: tag });
                }
                (
                    tag,
                    format!("builtin:{}", bp.name),
                    None,
                    bp.toml_source.to_string(),
                )
            }
        };

        let mut raw_toml: toml::Value =
            toml::from_str(&content).map_err(|source| DescriptorError::TomlParse {
                path: canonical.clone(),
                source,
            })?;
        let mut unknown_fields = Vec::new();
        strip_unknown_sentinels(&mut raw_toml, "", &mut unknown_fields);

        let mut current: DatasetDescriptor =
            raw_toml.try_into().map_err(|source| DescriptorError::TomlParse {
                path: canonical.clone(),
                source,
            })?;

        diagnostics.record("descriptor", priority, display_label.clone());
        for field in unknown_fields {
            diagnostics.record_unknown(
                field,
                format!("marked \"unknown\" in descriptor ({display_label}) — using safe fallback"),
                Some("edit this key in the TOML descriptor to override the fallback".to_string()),
            );
        }

        let mut chain = vec![canonical];
        if let Some(extends_spec) = current.extends.clone() {
            for extends_ref in extends_spec.refs() {
                let parent_src =
                    self.resolve_profile_source(referring_file.as_deref(), extends_ref)?;
                let (parent_doc, parent_chain) = self.load_source(
                    parent_src,
                    MetadataPriority::InheritedProfile,
                    visited,
                    diagnostics,
                )?;
                current.fill_missing_from(&parent_doc);
                chain.extend(parent_chain);
            }
        }

        Ok((current, chain))
    }

    fn resolve_profile_source(
        &self,
        referring_file: Option<&Path>,
        profile_ref: &str,
    ) -> Result<ProfileSource, DescriptorError> {
        let candidate = Path::new(profile_ref);
        if candidate.exists() && candidate.is_file() {
            return Ok(ProfileSource::File(candidate.to_path_buf()));
        }
        if let Some(parent_dir) = referring_file.and_then(Path::parent) {
            let relative = parent_dir.join(candidate);
            if relative.is_file() {
                return Ok(ProfileSource::File(relative));
            }
            let with_ext = parent_dir.join(format!("{profile_ref}.toml"));
            if with_ext.is_file() {
                return Ok(ProfileSource::File(with_ext));
            }
        }
        for dir in &self.profile_search_dirs {
            let in_dir = dir.join(candidate);
            if in_dir.is_file() {
                return Ok(ProfileSource::File(in_dir));
            }
            let with_ext = dir.join(format!("{profile_ref}.toml"));
            if with_ext.is_file() {
                return Ok(ProfileSource::File(with_ext));
            }
        }
        if let Some(bp) = find_builtin_profile(profile_ref) {
            return Ok(ProfileSource::Builtin(bp));
        }
        Err(DescriptorError::ProfileNotFound {
            profile: profile_ref.to_string(),
            from: referring_file
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("<cli --profile>")),
        })
    }
}

fn apply_cli_overrides(
    doc: &mut DatasetDescriptor,
    cli: &CliOverrides,
    diagnostics: &mut MetadataDiagnostics,
) {
    if let Some(fmt) = cli.format {
        doc.dataset.get_or_insert_with(Default::default).format = Some(fmt);
        diagnostics.record("dataset.format", MetadataPriority::Cli, format!("{fmt:?}"));
    }
    if let Some(axis) = cli.concat_axis {
        doc.dataset
            .get_or_insert_with(Default::default)
            .concat_axis = Some(axis);
        diagnostics.record("dataset.concat_axis", MetadataPriority::Cli, axis.name());
    }
    if let Some(dup) = cli.duplicate_time {
        doc.dataset
            .get_or_insert_with(Default::default)
            .duplicate_time = Some(dup);
        diagnostics.record("dataset.duplicate_time", MetadataPriority::Cli, dup.name());
    }
    if let Some(ref proj) = cli.proj {
        doc.grid.get_or_insert_with(Default::default).proj = Some(proj.clone());
        diagnostics.resolve_unknown("grid.proj");
        diagnostics.record("grid.proj", MetadataPriority::Cli, proj.clone());
    }
    if let Some(ref var) = cli.variable {
        doc.defaults.get_or_insert_with(Default::default).variable = Some(var.clone());
        diagnostics.resolve_unknown("defaults.variable");
        diagnostics.record("defaults.variable", MetadataPriority::Cli, var.clone());
    }
    if let Some(ref cmap) = cli.colormap {
        doc.defaults.get_or_insert_with(Default::default).colormap = Some(cmap.clone());
        diagnostics.resolve_unknown("defaults.colormap");
        diagnostics.record("defaults.colormap", MetadataPriority::Cli, cmap.clone());
    }
    if let Some(vmin) = cli.vmin {
        doc.defaults.get_or_insert_with(Default::default).vmin = Some(vmin);
        diagnostics.record("defaults.vmin", MetadataPriority::Cli, vmin.to_string());
    }
    if let Some(vmax) = cli.vmax {
        doc.defaults.get_or_insert_with(Default::default).vmax = Some(vmax);
        diagnostics.record("defaults.vmax", MetadataPriority::Cli, vmax.to_string());
    }

    if cli.t_dim.is_some()
        || cli.z_dim.is_some()
        || cli.y_dim.is_some()
        || cli.x_dim.is_some()
        || cli.e_dim.is_some()
    {
        let axes = doc.axes.get_or_insert_with(Default::default);
        if let Some(ref d) = cli.t_dim {
            axes.t.get_or_insert_with(Default::default).dim = Some(DimSpec::Single(d.clone()));
            diagnostics.resolve_unknown("axes.t.dim");
            diagnostics.record("axes.t.dim", MetadataPriority::Cli, d.clone());
        }
        if let Some(ref d) = cli.z_dim {
            axes.z.get_or_insert_with(Default::default).dim = Some(DimSpec::Single(d.clone()));
            diagnostics.resolve_unknown("axes.z.dim");
            diagnostics.record("axes.z.dim", MetadataPriority::Cli, d.clone());
        }
        if let Some(ref d) = cli.y_dim {
            axes.y.get_or_insert_with(Default::default).dim = Some(DimSpec::Single(d.clone()));
            diagnostics.resolve_unknown("axes.y.dim");
            diagnostics.record("axes.y.dim", MetadataPriority::Cli, d.clone());
        }
        if let Some(ref d) = cli.x_dim {
            axes.x.get_or_insert_with(Default::default).dim = Some(DimSpec::Single(d.clone()));
            diagnostics.resolve_unknown("axes.x.dim");
            diagnostics.record("axes.x.dim", MetadataPriority::Cli, d.clone());
        }
        if let Some(ref d) = cli.e_dim {
            axes.e.get_or_insert_with(Default::default).dim = Some(DimSpec::Single(d.clone()));
            diagnostics.resolve_unknown("axes.e.dim");
            diagnostics.record("axes.e.dim", MetadataPriority::Cli, d.clone());
        }
    }
}

fn strip_unknown_sentinels(value: &mut toml::Value, prefix: &str, out: &mut Vec<String>) {
    let toml::Value::Table(map) = value else {
        return;
    };
    let mut to_remove = Vec::new();
    for (k, v) in map.iter_mut() {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::String(s) if is_unknown_sentinel(s) => {
                out.push(path);
                to_remove.push(k.clone());
            }
            toml::Value::Array(arr)
                if !arr.is_empty()
                    && arr.iter().all(|el| {
                        matches!(el, toml::Value::String(s) if is_unknown_sentinel(s))
                    }) =>
            {
                out.push(path);
                to_remove.push(k.clone());
            }
            toml::Value::Table(_) => {
                strip_unknown_sentinels(v, &path, out);
            }
            _ => {}
        }
    }
    for k in to_remove {
        map.remove(&k);
    }
}
