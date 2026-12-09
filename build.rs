// Cargo executes dependency build scripts (netcdf-sys) before this crate's build.rs.
// Source scripts/macos-env.sh for dynamic Homebrew linking or build with --features netcdf-static;
// this script embeds matching LC_RPATH entries and warns on Homebrew/Conda ABI mixing.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=NETCDF_DIR");
    println!("cargo:rerun-if-env-changed=HDF5_DIR");
    println!("cargo:rerun-if-env-changed=CONDA_PREFIX");
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rerun-if-env-changed=NCVI_BUILD_VERSION");

    let effective_version = env::var("NCVI_BUILD_VERSION")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.3.0".to_string()));
    println!("cargo:rustc-env=NCVI_DISPLAY_VERSION={effective_version}");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let netcdf_enabled = env::var_os("CARGO_FEATURE_NETCDF_BACKEND").is_some();
    let netcdf_static = env::var_os("CARGO_FEATURE_NETCDF_STATIC").is_some();

    if target_os == "macos" && netcdf_enabled && !netcdf_static {
        configure_macos_netcdf(&target_arch);
    } else if target_os == "windows" {
        configure_windows_build(&effective_version, netcdf_enabled && !netcdf_static);
    }
}

fn configure_macos_netcdf(target_arch: &str) {
    let brew_root = if target_arch == "aarch64" {
        Path::new("/opt/homebrew")
    } else {
        Path::new("/usr/local")
    };

    let explicit_nc = env::var_os("NETCDF_DIR").map(PathBuf::from);
    let explicit_h5 = env::var_os("HDF5_DIR").map(PathBuf::from);
    let conda_prefix = env::var_os("CONDA_PREFIX").map(PathBuf::from);

    if let (Some(nc), Some(h5)) = (&explicit_nc, &explicit_h5) {
        let nc_is_brew = nc.starts_with(brew_root);
        let h5_is_brew = h5.starts_with(brew_root);
        if nc_is_brew != h5_is_brew {
            println!(
                "cargo:warning=NETCDF_DIR ({}) and HDF5_DIR ({}) point to different ecosystems; \
                 mixing Homebrew and Conda HDF5/NetCDF libraries can cause runtime ABI crashes.",
                nc.display(),
                h5.display()
            );
        }
    }

    let nc_prefix = resolve_prefix(
        explicit_nc.as_deref(),
        conda_prefix.as_deref(),
        &[brew_root.join("opt/netcdf"), brew_root.to_path_buf()],
        "libnetcdf.dylib",
    );

    let h5_prefix = resolve_prefix(
        explicit_h5.as_deref(),
        conda_prefix.as_deref(),
        &[brew_root.join("opt/hdf5"), brew_root.to_path_buf()],
        "libhdf5.dylib",
    );

    match nc_prefix {
        Some(prefix) => {
            let lib_dir = prefix.join("lib");
            emit_macos_lib_dir(&lib_dir);

            if let Some(conda) = &conda_prefix
                && prefix.starts_with(brew_root)
                && conda.join("lib/libhdf5.dylib").exists()
            {
                println!(
                    "cargo:warning=Active CONDA_PREFIX ({}) contains libhdf5 while linking \
                     Homebrew NetCDF ({}). If you hit HDF5 version mismatch errors, either \
                     `conda deactivate` or set NETCDF_DIR & HDF5_DIR to the same prefix.",
                    conda.display(),
                    prefix.display()
                );
            }
        }
        None => {
            println!(
                "cargo:warning=Could not locate libnetcdf.dylib on macOS ({target_arch}). \
                 Install via `brew install netcdf hdf5`, source `scripts/macos-env.sh`, \
                 or build with `cargo build --features netcdf-static`."
            );
        }
    }

    if let Some(prefix) = h5_prefix {
        let lib_dir = prefix.join("lib");
        emit_macos_lib_dir(&lib_dir);
    }
}

fn resolve_prefix(
    explicit: Option<&Path>,
    conda: Option<&Path>,
    fallbacks: &[PathBuf],
    dylib_name: &str,
) -> Option<PathBuf> {
    if let Some(dir) = explicit
        && dir.join("lib").join(dylib_name).exists()
    {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = conda
        && dir.join("lib").join(dylib_name).exists()
    {
        return Some(dir.to_path_buf());
    }
    for candidate in fallbacks {
        if candidate.join("lib").join(dylib_name).exists() {
            return Some(candidate.clone());
        }
    }
    None
}

fn emit_macos_lib_dir(lib_dir: &Path) {
    if lib_dir.is_dir() {
        println!("cargo:rustc-link-search=native={}", lib_dir.display());
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
    }
}

fn configure_windows_build(effective_version: &str, link_netcdf: bool) {
    println!("cargo:rerun-if-changed=packaging/windows/ncvi.ico");
    println!("cargo:rerun-if-changed=packaging/windows/ncvi.manifest");
    println!("cargo:rerun-if-env-changed=VCPKG_ROOT");
    println!("cargo:rerun-if-env-changed=RC");

    if link_netcdf {
        let explicit_nc = env::var_os("NETCDF_DIR").map(PathBuf::from);
        let explicit_h5 = env::var_os("HDF5_DIR").map(PathBuf::from);
        let conda_lib = env::var_os("CONDA_PREFIX")
            .map(PathBuf::from)
            .map(|p| p.join("Library"));
        let mut fallbacks = Vec::new();
        if let Some(vcpkg_root) = env::var_os("VCPKG_ROOT").map(PathBuf::from) {
            fallbacks.push(vcpkg_root.join("installed").join("x64-windows"));
            fallbacks.push(vcpkg_root.join("installed").join("x64-windows-static-md"));
        }
        fallbacks.push(PathBuf::from(r"C:\vcpkg\installed\x64-windows"));

        if let Some(nc_prefix) = resolve_prefix(
            explicit_nc.as_deref(),
            conda_lib.as_deref(),
            &fallbacks,
            "netcdf.lib",
        ) {
            let lib_dir = nc_prefix.join("lib");
            if lib_dir.is_dir() {
                println!("cargo:rustc-link-search=native={}", lib_dir.display());
            }
        }
        if let Some(h5_prefix) = resolve_prefix(
            explicit_h5.as_deref(),
            conda_lib.as_deref(),
            &fallbacks,
            "hdf5.lib",
        ) {
            let lib_dir = h5_prefix.join("lib");
            if lib_dir.is_dir() {
                println!("cargo:rustc-link-search=native={}", lib_dir.display());
            }
        }
    }

    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let out_dir = match env::var_os("OUT_DIR").map(PathBuf::from) {
        Some(p) => p,
        None => return,
    };

    let ico_path = manifest_dir.join("packaging").join("windows").join("ncvi.ico");
    let man_path = manifest_dir
        .join("packaging")
        .join("windows")
        .join("ncvi.manifest");
    if !ico_path.is_file() || !man_path.is_file() {
        return;
    }

    let (maj, min, pat) = parse_semver_triplet(effective_version);
    let ico_rc = escape_rc_path(&ico_path);
    let man_rc = escape_rc_path(&man_path);
    let rc_content = format!(
        "1 ICON \"{ico_rc}\"\n\
         1 24 \"{man_rc}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {maj},{min},{pat},0\n\
         PRODUCTVERSION {maj},{min},{pat},0\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904b0\"\n\
             BEGIN\n\
               VALUE \"CompanyName\", \"Jonghun Jin\"\n\
               VALUE \"FileDescription\", \"ncvi (NetCDF Visualizer) - Native GPU NetCDF and Zarr Visualizer\"\n\
               VALUE \"FileVersion\", \"{effective_version}\"\n\
               VALUE \"InternalName\", \"ncvi.exe\"\n\
               VALUE \"LegalCopyright\", \"Copyright (C) 2026 Jonghun Jin (GPL-3.0-only)\"\n\
               VALUE \"OriginalFilename\", \"ncvi.exe\"\n\
               VALUE \"ProductName\", \"ncvi\"\n\
               VALUE \"ProductVersion\", \"{effective_version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x0409, 1200\n\
           END\n\
         END\n"
    );

    let rc_path = out_dir.join("ncvi.rc");
    let res_path = out_dir.join("ncvi.res");
    if fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    let Some(rc_bin) = find_windows_rc_compiler() else {
        // Expected when cross-checking x86_64-pc-windows-msvc from macOS/Linux without rc.exe.
        return;
    };
    let status = Command::new(&rc_bin)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status();

    match status {
        Ok(st) if st.success() && res_path.is_file() => {
            println!("cargo:rustc-link-arg-bin=ncvi=/MANIFEST:NO");
            println!("cargo:rustc-link-arg-bin=ncvi={}", res_path.display());
            println!("cargo:rustc-link-arg-tests=/MANIFEST:NO");
            println!("cargo:rustc-link-arg-tests={}", res_path.display());
        }
        Ok(st) => {
            println!(
                "cargo:warning=Windows resource compiler {:?} exited with status {st}; \
                 continuing without embedded .ico/manifest",
                rc_bin
            );
        }
        Err(_) => {}
    }
}

fn find_windows_rc_compiler() -> Option<PathBuf> {
    if let Some(rc) = env::var_os("RC").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(rc));
    }
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Some(pf) = env::var_os(env_key).filter(|v| !v.is_empty()) else {
            continue;
        };
        let sdk_bin = PathBuf::from(pf)
            .join("Windows Kits")
            .join("10")
            .join("bin");
        let Ok(entries) = fs::read_dir(&sdk_bin) else {
            continue;
        };
        let mut candidates: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let ver = entry.file_name().to_string_lossy().into_owned();
                let rc = entry.path().join("x64").join("rc.exe");
                rc.is_file().then_some((ver, rc))
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, best)) = candidates.pop() {
            return Some(best);
        }
    }
    None
}

fn parse_semver_triplet(raw: &str) -> (u32, u32, u32) {
    let core = raw.split(['-', '+']).next().unwrap_or(raw);
    let mut parts = core.split('.');
    let maj = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let min = parts.next().and_then(|s| s.parse().ok()).unwrap_or(3);
    let pat = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (maj, min, pat)
}

fn escape_rc_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}
