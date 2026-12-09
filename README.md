# ncvi (NetCDF Visualizer)

`ncvi` is a keyboard-only NetCDF visualizer that pairs a Vim-style interface with GrADS-like commands. Built as a fast native app for macOS and Windows, it lets you inspect multidimensional grids and unstructured point datasets straight from the terminal or file explorer (Zarr is also supported).

## Background and Design

Anyone who works with weather or climate data spends a surprising amount of time just looking at files before writing analysis code—checking whether the spatial domain and time axis look right, how precipitation patterns behave, or how a front tilts with height. What you want at that moment is something close to `vi` and `awk` for scientific arrays: a tool that opens without hesitation, moves through space, height, and time by touch, and evaluates quick checks on the spot.

`ncview` has filled that role for a long time. It is small and quick, though on macOS it runs through X11 (XQuartz), on Windows it requires WSL or an X11 server, and viewing even a simple derived quantity such as wind speed or an anomaly requires writing a temporary file first. GrADS offers fast, lightweight analysis, yet its development has stalled and aging library dependencies make legacy workflows hard to maintain. Python's rich ecosystem (`xarray`, `matplotlib`, `iris`, and more) can compute and plot almost anything, but writing a script just to inspect one file breaks interactive momentum. `ncvi` fills the gap between them. It pairs a keyboard-only, Vim-style interface with parts of GrADS's command-driven analysis so you can inspect NetCDF data lightly and quickly. Put more broadly, it aims to follow the Unix design philosophy: one tool doing one job well, with no hidden behavior and clean command pipelines into other tools.

Opening a multidimensional file of tens of gigabytes without delay means not loading the whole array into memory. At startup `ncvi` reads only metadata, dimension info, and the slice currently in view. Changing visualization settings such as colormaps or value ranges avoids redundant disk I/O, and coastline data is built in. Pointwise expressions such as `hypot(u10, v10)` run directly on the active slice, while averages and anomalies across thousands of time steps stream one slice at a time so memory use stays flat regardless of file size.

Once you drive multidimensional data from the keyboard in `ncvi`, a distinction quickly becomes clear: selecting a region is not the same as cropping the screen. Many viewers use box selection solely to decide what is drawn, yet in analysis you often want regional statistics alone—or an area-averaged time series—while keeping the surrounding synoptic pattern in view. To handle this flexibly, `ncvi` treats the underlying unit not as rectangular pixels or grid cells, but as a subset of geolocated points, separating selection commands (`:sel`, `:isel`, `v`) from actions on that selection (`:zoom`, `:i @sel`, `:ts`). That foundation also lets the same workflow extend naturally beyond regular grids to curvilinear, unstructured, and non-gridded data such as station observations, point clouds, and meshes.

Another premise of the design is that operational NetCDF files rarely follow CF conventions to the letter. Unrecognized dimension names, undeclared fill values, and projection metadata that disagrees with actual grid coordinates are common. Silently guessing around these mismatches eventually draws a map that looks plausible and is wrong, while editing source files in place just to inspect them is tedious and risky. Instead, `ncvi` provides a TOML overlay descriptor that lets you diagnose and adjust missing or conflicting metadata without modifying the original file *(experimental)*.

`ncvi` does not try to replace established tools; it is built to help people already comfortable with classic CLI tools like `vi`/`vim` and GrADS inspect data quickly by eye. Presentation and publication figures belong in Matplotlib and Cartopy, and batch operations or conversions across many files belong in CDO and NCO. `ncvi`'s job ends once you spot the feature or region of interest—a slice, time series, or transect—and export it as CSV or NetCDF for the next tool. On macOS, that handoff extends into Vim-style Unix pipes.

## Who Is ncvi For?

The NetCDF ecosystem already has mature, actively maintained tools. **Panoply** stands out for supporting multiple formats (NetCDF, GRIB, and more) and map projections with intuitive point-and-click controls and no learning curve. **`ncvue`** brings Python-based exploration into a GUI when you do not want to write code for every plot. **QGIS** fits GIS-centric workflows, while **ParaView** and **VAPOR** serve 3D volumetric visualization well.

`ncvi` is not an all-in-one replacement for those tools. It tends to fit people who already work like this:

- You open NetCDF (or Zarr) files frequently and want a native macOS or Windows app that starts immediately—without X11, a JVM, or a Python environment.
- You are more comfortable working with data from the keyboard and command line—like `vi` and `awk`—than clicking through menus and dialog boxes.
- You want to step past a plain 2D map—checking quick diagnostic fields, regional statistics, vertical transects, and time series—in one place without breaking your flow.
- You regularly work with model output whose metadata is slightly off-spec, and prefer a tool that flags discrepancies plainly instead of guessing silently.

At `0.3`, the current scope is intentionally narrower than the longer-term plan. Even setting features aside, if the style above does not match how you work, the established tools will serve you much better. If it does, `ncvi` will feel right at home.

## Installation, Building, and Running

### macOS (Apple Silicon)

The macOS release (`ncvi-<version>-macos-arm64.dmg` or `.tar.gz`) bundles `ncvi.app` with all required NetCDF and HDF5 libraries—no Homebrew or Conda setup is needed to run it.

- **Install the App Bundle:** Open the `.dmg` and drag `ncvi.app` into `/Applications`. Because initial builds are unsigned, macOS Gatekeeper may ask for confirmation on first launch: right-click `ncvi.app` → **Open**, or run `xattr -dr com.apple.quarantine /Applications/ncvi.app` in Terminal.
- **Run from Terminal (Optional):** Link the executable inside the bundle onto your `PATH` (bundled profiles and frameworks resolve automatically through the symlink):
  ```bash
  ln -sf /Applications/ncvi.app/Contents/MacOS/ncvi ~/.local/bin/ncvi
  ncvi -p era5 era5_inst_198007.nc
  ncvi --demo
  ```
- **Build from Source:** Building from source requires Rust 1.91+ and Homebrew's `netcdf`, `hdf5`, and `pkg-config` (map projections and Zarr v2/v3 are pure Rust and do not require `libproj`):
  ```bash
  brew install netcdf hdf5 pkg-config
  source scripts/macos-env.sh
  cargo build --release
  ```
  See [macOS Build Guide (`docs/macos/BUILD.md`)](docs/macos/BUILD.md) for `--features netcdf-static` and `.app`/`.dmg` packaging.

### Windows (x86_64)

The Windows edition (`x86_64-pc-windows-msvc`) ships as a self-contained portable `.zip` archive (`ncvi-<version>-windows-x86_64.zip`) with bundled libraries and a monospace font—no Conda, WSL, X11 server, or VC++ redistributable installation is required.

- **Launch with Session Launcher:** Extract the archive and double-click `ncvi.exe` to choose `.nc`/`.nc4`/`.toml` files or `.zarr` folders, preview metadata, generate diagnostic TOML overlays, and optionally enter an initial Ex pipeline (`sel lon=124..132 lat=33..40 | zoom | ts`) or macOS CLI flags (`-p era5 -v t2m -z 500`).
- **Direct Open from Explorer:** Double-click a `.nc`/`.nc4`/`.toml` file via **Open With** (or drop it onto `ncvi.exe`) to jump straight into the viewer canvas without showing the launcher.
- **Reopen & Export:** Press `Ctrl+O` (or `:open`) inside the viewer to reopen the Session Launcher, or run bare `:w` to open the native Windows Save File dialog.
- **SmartScreen Note:** Initial unsigned builds may trigger *"Windows protected your PC"* on first launch; click **More info -> Run anyway**, or run `Unblock-File .\ncvi-*-windows-x86_64.zip` in PowerShell before extracting.
- **Full Windows Usage:** See [Windows User Guide (`docs/windows/USER_GUIDE.md`)](docs/windows/USER_GUIDE.md) and [Windows Reference Manual (`docs/windows/manual.html`)](docs/windows/manual.html).

Inside the window on either platform, `:h` opens built-in help and `:q` (or `q` in Normal mode) quits.

## Documentation

### User Documentation (Included in Release Archives)

- **macOS:** [macOS User Guide (`docs/macos/USER_GUIDE.md`)](docs/macos/USER_GUIDE.md) · [macOS Reference Manual (`docs/macos/manual.html`)](docs/macos/manual.html)
- **Windows:** [Windows User Guide (`docs/windows/USER_GUIDE.md`)](docs/windows/USER_GUIDE.md) · [Windows Reference Manual (`docs/windows/manual.html`)](docs/windows/manual.html)
- **Profiles & Overlays:** [TOML Descriptor and Profile Guide (`profiles/README.md`)](profiles/README.md) — *(Experimental)* Sample profiles (`era5`, `cmip6`) and non-destructive metadata overlays
- **한국어 문서:** [Korean Overview (`docs/ko/README.md`)](docs/ko/README.md)

### Source Build Guides (Source Repository Only)

- [macOS Build Guide (`docs/macos/BUILD.md`)](docs/macos/BUILD.md) — Dynamic and static C library linking and `.app`/`.dmg` packaging on macOS
- [Windows Build Guide (`docs/windows/BUILD.md`)](docs/windows/BUILD.md) — MSVC + `vcpkg` build, test, and portable `.zip` packaging on Windows

## License

Copyright (C) 2026 Jonghun Jin <jonghunjin@gmail.com>

`ncvi` is distributed under the GNU General Public License v3.0 only (`GPL-3.0-only`). See [LICENSE](LICENSE) for the full license text and [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES) for notices covering linked third-party libraries (`libnetcdf`, `libhdf5`, and Rust dependencies). Complete Corresponding Source—including all Rust crates, build scripts, and packaging recipes—is available at <https://github.com/jonghun/ncvi> under the release tag matching each binary distribution (`macos-v*` / `windows-v*`).
