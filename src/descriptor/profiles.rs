use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::schema::DatasetDescriptor;

#[derive(Debug, Clone, Copy)]
pub struct BuiltinProfile {
    pub name: &'static str,
    pub description: &'static str,
    pub toml_source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileCatalogEntry {
    pub name: String,
    pub source_label: String,
    pub description: String,
}

pub const BUILTIN_PROFILES: &[BuiltinProfile] = &[
    BuiltinProfile {
        name: "era5",
        description: "Sample profile: ECMWF ERA5 / ERA5-Land reanalysis (valid_time/time, pressure_level/level)",
        toml_source: include_str!("../../profiles/era5.toml"),
    },
    BuiltinProfile {
        name: "cmip6",
        description: "Sample profile: CMIP6 multi-model archives (1e20 fill, auto-ensemble/buffers, mixed-calendar safe)",
        toml_source: include_str!("../../profiles/cmip6.toml"),
    },
];

pub fn builtin_profiles() -> &'static [BuiltinProfile] {
    BUILTIN_PROFILES
}

pub fn find_builtin_profile(raw: &str) -> Option<&'static BuiltinProfile> {
    let norm = raw
        .trim()
        .strip_prefix("builtin:")
        .unwrap_or(raw.trim())
        .trim_start_matches("./")
        .strip_prefix("profiles/")
        .unwrap_or_else(|| {
            raw.trim()
                .strip_prefix("builtin:")
                .unwrap_or(raw.trim())
                .trim_start_matches("./")
        });
    let stem = norm
        .strip_suffix(".toml")
        .or_else(|| norm.strip_suffix(".TOML"))
        .unwrap_or(norm);
    BUILTIN_PROFILES
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(stem))
}

pub fn default_profile_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_if_new = |p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if !dirs
            .iter()
            .any(|d: &PathBuf| fs::canonicalize(d).unwrap_or_else(|_| d.clone()) == canon)
        {
            dirs.push(p);
        }
    };

    if let Ok(env_dirs) = std::env::var("NCVI_PROFILE_DIR") {
        for part in std::env::split_paths(&env_dirs) {
            if !part.as_os_str().is_empty() {
                push_if_new(part);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            push_if_new(PathBuf::from(appdata).join("ncvi").join("profiles"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            push_if_new(
                PathBuf::from(profile)
                    .join(".config")
                    .join("ncvi")
                    .join("profiles"),
            );
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            push_if_new(PathBuf::from(xdg).join("ncvi").join("profiles"));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            push_if_new(PathBuf::from(home).join(".config").join("ncvi").join("profiles"));
        }
    }

    if let Ok(raw_exe) = std::env::current_exe() {
        let exe = fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
        if let Some(exe_dir) = exe.parent() {
            push_if_new(exe_dir.join("profiles"));
            if let Some(parent) = exe_dir.parent() {
                push_if_new(parent.join("Resources/profiles"));
                push_if_new(parent.join("profiles"));
                if let Some(grand) = parent.parent() {
                    push_if_new(grand.join("profiles"));
                }
            }
        }
    }

    push_if_new(PathBuf::from("profiles"));
    dirs
}

pub fn list_available_profiles(search_dirs: &[PathBuf]) -> Vec<ProfileCatalogEntry> {
    let mut catalog: BTreeMap<String, ProfileCatalogEntry> = BTreeMap::new();

    for bp in BUILTIN_PROFILES {
        catalog.insert(
            bp.name.to_string(),
            ProfileCatalogEntry {
                name: bp.name.to_string(),
                source_label: format!("builtin:{}", bp.name),
                description: bp.description.to_string(),
            },
        );
    }

    for dir in search_dirs.iter().rev() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let desc = read_profile_description(&path).unwrap_or_else(|| {
                catalog
                    .get(stem)
                    .map(|c| c.description.clone())
                    .unwrap_or_else(|| "(custom TOML profile)".to_string())
            });
            catalog.insert(
                stem.to_string(),
                ProfileCatalogEntry {
                    name: stem.to_string(),
                    source_label: path.display().to_string(),
                    description: desc,
                },
            );
        }
    }

    catalog.into_values().collect()
}

fn read_profile_description(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let doc: DatasetDescriptor = toml::from_str(&text).ok()?;
    doc.description
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_profiles_parse_cleanly_as_valid_descriptors() {
        assert_eq!(BUILTIN_PROFILES.len(), 2);
        for bp in BUILTIN_PROFILES {
            let doc: DatasetDescriptor = toml::from_str(bp.toml_source)
                .unwrap_or_else(|e| panic!("built-in profile '{}' failed to parse: {e}", bp.name));
            assert_eq!(doc.version, Some(1), "profile '{}' version", bp.name);
            assert!(
                doc.description.as_deref().is_some_and(|d| !d.is_empty()),
                "profile '{}' missing description",
                bp.name
            );
        }
        assert!(find_builtin_profile("era5").is_some());
        assert!(find_builtin_profile("ERA5.toml").is_some());
        assert!(find_builtin_profile("profiles/era5.toml").is_some());
        assert!(find_builtin_profile("builtin:cmip6").is_some());
        assert!(find_builtin_profile("wrf").is_none());
    }
}
