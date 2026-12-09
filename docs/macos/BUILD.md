# Building and Linking on macOS

> **End users:** For `.dmg` / `.app` usage and interactive tutorials, see [macOS User Guide (`USER_GUIDE.md`)](USER_GUIDE.md) and [macOS Reference Manual (`manual.html`)](manual.html). This document is a **source-repository build guide** and is excluded from binary release archives.

`ncvi` implements Metal rendering (`wgpu`), its Zarr v2/v3 backend (`zarrs`), and cartographic projections (`storage::proj`) in pure Rust. Native C libraries (`libnetcdf` and `libhdf5`) are linked only for the NetCDF backend; external `libproj` is not required.

## 1. Prerequisites

Install Rust 1.91 or newer (Edition 2024) together with Homebrew's `netcdf`, `hdf5`, and `pkg-config` packages:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

brew install netcdf hdf5 pkg-config
```

On Apple Silicon (`aarch64-apple-darwin`), Homebrew installs these under `/opt/homebrew/opt/netcdf` and `/opt/homebrew/opt/hdf5`.

## 2. Build Modes

### Dynamic Homebrew Linking (Default Development Build)

Cargo runs dependency build scripts (`netcdf-sys`) before `ncvi`'s own `build.rs`. Source `scripts/macos-env.sh` first so `netcdf-sys` and `build.rs` resolve the same Homebrew prefix:

```bash
source scripts/macos-env.sh
cargo test
cargo build --release
./target/release/ncvi --demo
```

`build.rs` embeds `-Wl,-rpath` entries into the binary, so the compiled executable launches directly without setting `DYLD_LIBRARY_PATH`. At startup `ncvi` also defaults `HDF5_USE_FILE_LOCKING` to `FALSE` whenever it is unset in the environment, preventing HDF5 file-locking failures when opening files from Finder or on NFS, SMB, Lustre, or cloud-mounted volumes.

### Self-Contained Static Linking (`netcdf-static`, Recommended for Redistribution)

To produce a standalone binary that runs on macOS machines without Homebrew or Conda installed, install `cmake` and enable the `netcdf-static` feature:

```bash
brew install cmake
cargo build --release --features netcdf-static
```

The first build compiles `netcdf-c` and `hdf5` from source via CMake; the resulting binary has no external `libnetcdf.dylib` or `libhdf5.dylib` dependency.

### Pure-Rust Build (Zarr Only)

To compile and test the Zarr backend, projection engine, and Metal/Vim core without any C toolchain or NetCDF libraries:

```bash
cargo test --no-default-features --features zarr-backend
```

## 3. Linking Notes

- **Avoid mixing Homebrew and Conda prefixes:** Building inside an active Conda shell (`CONDA_PREFIX`) can pair Homebrew's `libnetcdf` with Conda's `libhdf5`, causing runtime `H5check_version` ABI aborts. Run `conda deactivate` and `source scripts/macos-env.sh` before building so both libraries come from one prefix (`build.rs` emits a warning if mixed prefixes are detected).
- **Use `--features netcdf-static` rather than system `pkg-config --static`:** Homebrew's `netcdf 4.10.x` ships a `netcdf.pc` whose `Libs.private` field contains unresolved CMake target tokens (`-lHDF5::HDF5`), breaking raw static `pkg-config` flags. The `netcdf-static` Cargo feature avoids this cleanly.

## 4. Packaging `ncvi.app` and Release Archives

`scripts/package-macos.sh` builds a self-contained macOS application bundle (`ncvi.app`) along with `.tar.gz` and `.dmg` release artifacts under `dist/`:

```bash
./scripts/package-macos.sh            # bundles NetCDF/HDF5 dylibs into Contents/Frameworks
./scripts/package-macos.sh --static   # compiles NetCDF/HDF5 statically into the binary
```

After moving `ncvi.app` into `/Applications`, you can expose the command-line `ncvi` binary on your `PATH` via a symlink (`@executable_path` and bundled sample profiles resolve automatically through the symlink):

```bash
ln -sf /Applications/ncvi.app/Contents/MacOS/ncvi ~/.local/bin/ncvi
```
