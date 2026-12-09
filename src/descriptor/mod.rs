// Layer 1 (descriptor): zero dependencies on higher internal layers.

pub mod griddes;
pub mod merge;
pub mod profiles;
pub mod schema;

use std::path::PathBuf;
use thiserror::Error;

pub use griddes::GriddesSpec;
pub use merge::{
    DescriptorResolver, DiagnosticFinding, DiagnosticSeverity, MetadataDiagnostics,
    MetadataPriority, PartialOverlay, ResolvedDescriptor,
};
pub use profiles::{
    BUILTIN_PROFILES, BuiltinProfile, ProfileCatalogEntry, builtin_profiles,
    default_profile_search_dirs, find_builtin_profile, list_available_profiles,
};
pub use schema::{
    AxesSection, CalendarKind, CliOverrides, ConcatAxis, DatasetDescriptor, DatasetFormat,
    DatasetSection, DimSpec, DisplayDefaults, DuplicateTimePolicy, EnsembleAxisSpec, ExtendsSpec,
    GridSection, GridType, LogicalAxis, LonConvention, SpatialAxisSpec, StaggerKind, TimeAxisSpec,
    UNKNOWN_SENTINEL, VariableOverride, VerticalAxisSpec, VerticalDirection, is_unknown_sentinel,
};

#[derive(Debug, Error)]
pub enum DescriptorError {
    #[error("failed to read descriptor file '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse TOML descriptor '{path}': {source}")]
    TomlParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("profile '{profile}' referenced by '{from}' was not found")]
    ProfileNotFound { profile: String, from: PathBuf },

    #[error("cyclic profile inheritance detected at '{path}'")]
    ProfileCycle { path: PathBuf },

    #[error("invalid CDO griddes file (line {line}): {message}")]
    InvalidGriddes { line: usize, message: String },
}
