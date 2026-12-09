//! Minimal persistent launcher history (`recent_files` and `recent_commands`) stored in
//! `%APPDATA%\ncvi\launcher_history.toml` on Windows (or `$XDG_CONFIG_HOME/ncvi/launcher_history.toml`
//! on Unix) strictly for populating launcher dropdown suggestions.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_RECENT_FILES: usize = 12;
pub const MAX_RECENT_COMMANDS: usize = 20;

fn default_history_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LauncherHistory {
    #[serde(default = "default_history_version")]
    pub version: u32,
    #[serde(default)]
    pub recent_files: Vec<String>,
    #[serde(default)]
    pub recent_commands: Vec<String>,
}

impl Default for LauncherHistory {
    fn default() -> Self {
        Self {
            version: default_history_version(),
            recent_files: Vec::new(),
            recent_commands: Vec::new(),
        }
    }
}

impl LauncherHistory {
    pub fn load_default() -> Self {
        let Some(path) = default_history_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn save_default(&self) -> Result<(), String> {
        let Some(path) = default_history_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut parsed: Self = toml::from_str(&raw).unwrap_or_default();
        parsed.version = 1;
        parsed.recent_files.truncate(MAX_RECENT_FILES);
        parsed.recent_commands.truncate(MAX_RECENT_COMMANDS);
        parsed
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "failed to create launcher history directory '{}': {e}",
                    parent.display()
                )
            })?;
        }
        let body = toml::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize launcher history: {e}"))?;
        fs::write(path, body).map_err(|e| {
            format!(
                "failed to write launcher history '{}': {e}",
                path.display()
            )
        })
    }

    pub fn record_files(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let entry = format_dataset_input_paths(paths);
        if entry.is_empty() {
            return;
        }
        push_mru(&mut self.recent_files, entry, MAX_RECENT_FILES);
    }

    pub fn record_command(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        push_mru(
            &mut self.recent_commands,
            trimmed.to_string(),
            MAX_RECENT_COMMANDS,
        );
    }
}

fn push_mru(list: &mut Vec<String>, item: String, limit: usize) {
    list.retain(|existing| existing != &item);
    list.insert(0, item);
    list.truncate(limit);
}

/// Format one or more dataset paths into a single launcher text field value.
pub fn format_dataset_input_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// Split a dataset text field value (supporting `;` separators and optional surrounding quotes)
/// into individual dataset path strings/patterns.
pub fn split_dataset_input_paths(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in raw.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            ';' | '\n' | '\r' => {
                let t = current.trim();
                if !t.is_empty() {
                    out.push(t.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }

    let t = current.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    out
}

pub fn default_history_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(appdata).join("ncvi").join("launcher_history.toml"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(profile)
                    .join(".config")
                    .join("ncvi")
                    .join("launcher_history.toml"),
            );
        }
        None
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("ncvi").join("launcher_history.toml"));
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join(".config").join("ncvi").join("launcher_history.toml"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_history_deduplicates_caps_and_roundtrips_toml() {
        let dir = std::env::temp_dir().join(format!(
            "ncvi_hist_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("launcher_history.toml");

        let mut hist = LauncherHistory::default();
        for i in 0..15 {
            hist.record_files(&[PathBuf::from(format!(r"C:\Data\f_{i:02}.nc"))]);
        }
        hist.record_files(&[PathBuf::from(r"C:\Data\f_05.nc")]);
        assert_eq!(hist.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(hist.recent_files[0], r"C:\Data\f_05.nc");

        for i in 0..25 {
            hist.record_command(&format!("sel t={i} | zoom"));
        }
        hist.record_command("sel t=03 | zoom");
        hist.record_command("   ");
        assert_eq!(hist.recent_commands.len(), MAX_RECENT_COMMANDS);
        assert_eq!(hist.recent_commands[0], "sel t=03 | zoom");

        hist.save_to(&path).expect("save history");
        let reloaded = LauncherHistory::load_from(&path);
        assert_eq!(reloaded, hist);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dataset_input_splits_multiple_paths_with_spaces_and_korean() {
        let joined = format_dataset_input_paths(&[
            PathBuf::from(r"C:\Users\홍길동\내 드라이브\era5_01.nc"),
            PathBuf::from(r"C:\Users\홍길동\내 드라이브\era5_02.nc"),
        ]);
        let parts = split_dataset_input_paths(&joined);
        assert_eq!(
            parts,
            vec![
                r"C:\Users\홍길동\내 드라이브\era5_01.nc",
                r"C:\Users\홍길동\내 드라이브\era5_02.nc"
            ]
        );
    }
}
