# Building and Packaging on Windows

> **End users:** For portable `.zip` usage, SmartScreen guidance, Win32 Session Launcher instructions, and troubleshooting, see [Windows User Guide (`USER_GUIDE.md`)](USER_GUIDE.md) and [Windows Reference Manual (`manual.html`)](manual.html). This document is a **source-repository build guide** and is excluded from binary release archives.

`ncvi` for MS Windows (`x86_64-pc-windows-msvc`, Windows 10 1903+ / Windows 11) builds as a pure GUI subsystem executable (`ncvi.exe`, DirectX 12 with automatic WARP software rendering fallback). It embeds `DejaVuSansMono.ttf`, multi-resolution Natural Earth coastlines (`assets/coastlines.bin`), and an application manifest (`packaging/windows/ncvi.manifest`) declaring UTF-8 active code page and `PerMonitorV2` DPI awareness. Native C libraries (`netcdf` and `hdf5`) are supplied via `vcpkg` and bundled into the portable `.zip` archive alongside MSVC CRT redistributable DLLs.

---

## 1. Prerequisites

- Visual Studio 2022 Build Tools (**Desktop development with C++**, providing MSVC, Windows SDK `rc.exe`, and `dumpbin.exe`)
- Rust 1.91 or newer (`rustup`, `x86_64-pc-windows-msvc` toolchain, Edition 2024)
- `vcpkg` with `netcdf-c:x64-windows` and `hdf5:x64-windows`
- PowerShell 7+ (`pwsh`)
- Python 3 (only needed when regenerating `packaging/windows/ncvi.ico`, `ncvi-icon-32.rgba`, or `assets/coastlines.bin`)

---

## 2. Build, Test, and Package Locally (`vcpkg`)

Run inside an **x64 Native Tools Command Prompt for VS 2022** (or any PowerShell session with MSVC environment initialized via `vcvars64.bat` / `ilammy/msvc-dev-cmd`):

```powershell
C:\vcpkg\vcpkg.exe install netcdf-c:x64-windows hdf5:x64-windows

$env:VCPKG_ROOT = "C:\vcpkg"
$env:NETCDF_DIR = "C:\vcpkg\installed\x64-windows"
$env:HDF5_DIR = "C:\vcpkg\installed\x64-windows"
$env:HDF5_USE_FILE_LOCKING = "FALSE"
$env:PATH = "$env:NETCDF_DIR\bin;$env:PATH"

cargo clippy --all-targets -- -D warnings
cargo test
pwsh -File scripts/package-windows.ps1
```

### What `build.rs` and `scripts/package-windows.ps1` Do

- `build.rs` locates Windows SDK `rc.exe`, compiles `ncvi.rc` (icon `packaging/windows/ncvi.ico`, version metadata, and `packaging/windows/ncvi.manifest`), and links the compiled `.res` into both `ncvi.exe` and test binaries (`cargo:rustc-link-arg-bin` / `cargo:rustc-link-arg-tests`) with `/MANIFEST:NO` so UTF-8 code-page tests (including Korean file paths) pass cleanly.
- `scripts/package-windows.ps1` builds `target\release\ncvi.exe`, inspects non-system DLL dependencies via `dumpbin /dependents`, collects required `vcpkg` DLLs and MSVC CRT DLLs (`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`), stages an explicit allowlist of Windows end-user documentation (`README.md`, `LICENSE`, `THIRD_PARTY_NOTICES`, `CITATION.cff`, `profiles/*`, `docs/windows/USER_GUIDE.md`, `docs/windows/manual.html`, `docs/windows/ko/*`, `docs/ko/*` — excluding internal design docs, `BUILD.md`, and macOS docs), and writes:
  - `dist\ncvi-<version>-windows-x86_64.zip`
  - `dist\SHA256SUMS-windows.txt`

### Independent Windows Release Version Override

To package with an independent Windows release version string without editing `Cargo.toml`:

```powershell
$env:NCVI_BUILD_VERSION = "0.3.1"
pwsh -File scripts/package-windows.ps1
```

### Pure-Rust Build (Zarr Only)

To compile and test the Zarr backend, projection engine, and GUI/Vim core without `vcpkg` or NetCDF C libraries:

```powershell
cargo test --no-default-features --features zarr-backend
```

---

## 3. Automated CI Release (GitHub Actions)

`.github/workflows/package-windows.yml` builds, lints (`cargo clippy --all-targets -- -D warnings`), tests (`cargo test`), and packages the portable archive on `windows-latest`:

- **Manual test build:** GitHub **Actions → Package Windows Client → Run workflow** (`workflow_dispatch`, with optional `release_version`).
- **Tagged Windows release:** Push a tag matching `windows-v*` (e.g., `windows-v0.3.0`) to create a GitHub Release with `ncvi-<version>-windows-x86_64.zip` and `SHA256SUMS-windows.txt` attached automatically.
