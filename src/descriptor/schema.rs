use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const UNKNOWN_SENTINEL: &str = "unknown";

pub fn is_unknown_sentinel(raw: &str) -> bool {
    let t = raw.trim();
    t.eq_ignore_ascii_case(UNKNOWN_SENTINEL) || t == "?"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogicalAxis {
    T,
    Z,
    Y,
    X,
    E,
    #[serde(rename = "p", alias = "point")]
    Point,
}

impl LogicalAxis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::T => "t",
            Self::Z => "z",
            Self::Y => "y",
            Self::X => "x",
            Self::E => "e",
            Self::Point => "p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatasetFormat {
    Auto,
    Netcdf,
    Zarr,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarKind {
    Standard,
    ProlepticGregorian,
    Noleap,
    #[serde(rename = "360_day")]
    Day360,
    AllLeap,
    Julian,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerticalDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LonConvention {
    #[serde(rename = "0_360")]
    ZeroTo360,
    Pm180,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GridType {
    RegularLatLon,
    Projected,
    Curvilinear,
    Unstructured,
    PointCloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaggerKind {
    None,
    HalfCell,
    ArakawaC,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ExtendsSpec {
    Single(String),
    Multiple(Vec<String>),
}

impl ExtendsSpec {
    pub fn refs(&self) -> Vec<&str> {
        match self {
            Self::Single(s) => vec![s.as_str()],
            Self::Multiple(list) => list.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DatasetDescriptor {
    pub version: Option<u32>,
    pub description: Option<String>,
    pub extends: Option<ExtendsSpec>,
    pub dataset: Option<DatasetSection>,
    pub axes: Option<AxesSection>,
    pub grid: Option<GridSection>,
    #[serde(default)]
    pub variables: BTreeMap<String, VariableOverride>,
    pub defaults: Option<DisplayDefaults>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DuplicateTimePolicy {
    #[default]
    Last,
    First,
    Keep,
    Error,
}

impl DuplicateTimePolicy {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "last" | "newer" => Some(Self::Last),
            "first" | "older" => Some(Self::First),
            "keep" | "all" => Some(Self::Keep),
            "error" | "strict" => Some(Self::Error),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Last => "last",
            Self::First => "first",
            Self::Keep => "keep",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConcatAxis {
    #[default]
    Auto,
    #[serde(alias = "t")]
    Time,
    #[serde(alias = "e", alias = "ens", alias = "member")]
    Ensemble,
    #[serde(alias = "buf", alias = "buffer")]
    Buffers,
}

impl ConcatAxis {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "t" | "time" => Some(Self::Time),
            "e" | "ens" | "ensemble" | "member" => Some(Self::Ensemble),
            "b" | "buf" | "buffer" | "buffers" => Some(Self::Buffers),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Time => "time",
            Self::Ensemble => "ensemble",
            Self::Buffers => "buffers",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DatasetSection {
    pub format: Option<DatasetFormat>,
    pub title: Option<String>,
    pub files: Option<Vec<String>>,
    pub concat_axis: Option<ConcatAxis>,
    pub duplicate_time: Option<DuplicateTimePolicy>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AxesSection {
    pub t: Option<TimeAxisSpec>,
    pub z: Option<VerticalAxisSpec>,
    pub y: Option<SpatialAxisSpec>,
    pub x: Option<SpatialAxisSpec>,
    pub e: Option<EnsembleAxisSpec>,
    pub p: Option<SpatialAxisSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DimSpec {
    Single(String),
    Multiple(Vec<String>),
}

impl DimSpec {
    pub fn matches(&self, dim_name: &str) -> bool {
        match self {
            Self::Single(s) => s == dim_name,
            Self::Multiple(list) => list.iter().any(|s| s == dim_name),
        }
    }

    pub fn primary(&self) -> Option<&str> {
        match self {
            Self::Single(s) => Some(s.as_str()),
            Self::Multiple(list) => list.first().map(String::as_str),
        }
    }

    pub fn names(&self) -> Vec<&str> {
        match self {
            Self::Single(s) => vec![s.as_str()],
            Self::Multiple(list) => list.iter().map(String::as_str).collect(),
        }
    }
}

impl From<String> for DimSpec {
    fn from(value: String) -> Self {
        Self::Single(value)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeAxisSpec {
    pub dim: Option<DimSpec>,
    pub coord: Option<String>,
    pub calendar: Option<CalendarKind>,
    pub units: Option<String>,
    pub time_format: Option<String>,
    pub init_time: Option<String>,
    pub lead_time_dim: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VerticalAxisSpec {
    pub dim: Option<DimSpec>,
    pub coord: Option<String>,
    pub positive: Option<VerticalDirection>,
    pub units: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SpatialAxisSpec {
    pub dim: Option<DimSpec>,
    pub coord: Option<String>,
    pub stagger: Option<StaggerKind>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EnsembleAxisSpec {
    pub dim: Option<DimSpec>,
    pub coord: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GridSection {
    pub grid_type: Option<GridType>,
    pub proj: Option<String>,
    #[serde(alias = "grid_mapping_var")]
    pub crs_var: Option<String>,
    pub griddes_file: Option<PathBuf>,
    pub lon_var: Option<String>,
    pub lat_var: Option<String>,
    #[serde(alias = "station_var")]
    pub id_var: Option<String>,
    pub lon_convention: Option<LonConvention>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VariableOverride {
    pub alias: Option<String>,
    pub long_name: Option<String>,
    pub units: Option<String>,
    pub is_coordinate: Option<bool>,
    pub missing_value: Option<f64>,
    pub fill_value: Option<f64>,
    pub scale_factor: Option<f64>,
    pub add_offset: Option<f64>,
    pub valid_min: Option<f64>,
    pub valid_max: Option<f64>,
    pub stagger_axis: Option<LogicalAxis>,
    pub dims: Option<Vec<LogicalAxis>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayDefaults {
    pub variable: Option<String>,
    pub colormap: Option<String>,
    pub vmin: Option<f32>,
    pub vmax: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub profile: Option<String>,
    pub format: Option<DatasetFormat>,
    pub variable: Option<String>,
    pub colormap: Option<String>,
    pub vmin: Option<f32>,
    pub vmax: Option<f32>,
    pub t_dim: Option<String>,
    pub z_dim: Option<String>,
    pub y_dim: Option<String>,
    pub x_dim: Option<String>,
    pub e_dim: Option<String>,
    pub griddes_file: Option<PathBuf>,
    pub proj: Option<String>,
    pub concat_axis: Option<ConcatAxis>,
    pub duplicate_time: Option<DuplicateTimePolicy>,
}
