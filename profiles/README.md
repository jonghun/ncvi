# TOML Overlay Descriptors and Calibration Profiles (Experimental)

> **Experimental status:** All TOML-related features—overlay descriptors (`-d`), sample profiles (`-p`, `extends`), and TOML emission (`--emit-toml`, `:export-toml`)—are currently experimental in `ncvi 0.3.x`. They have not yet been tested across a wide variety of operational datasets, and both their syntax and behavior may change incompatibly in future releases. Always run `--diagnose` (or check `:i @axes` and `:i @diag` in the viewer) to verify coordinates, units, and missing-value masking directly on your data rather than relying blindly on a sample profile or generated draft.

Operational NetCDF and Zarr files often fall short of CF conventions. Dimension names are idiosyncratic, sentinel fill values go undeclared, or projection attributes disagree with coordinate arrays. Hiding those discrepancies behind silent heuristics inside a viewer eventually produces maps that look reasonable and are quietly wrong; editing source archives in place with `ncrename` or `ncatted` just to inspect them is slow and error-prone.

`ncvi` instead applies partial TOML overlays from the outside without modifying source files. To keep file interpretation explicit, `ncvi` never auto-loads `.toml` files found in the working directory; only profiles (`-p`) and descriptors (`-d` or positional `.toml` arguments) passed on the command line are applied.

## 1. Sample Profiles (`era5`, `cmip6`)

Two sample profiles ship with the distribution (`ncvi --list-profiles`). They are intended as working starting points and concrete examples of the TOML overlay syntax for two widely used archives—not as rigid presets guaranteed to match every reprocessed or locally subsetted variant:

- **`era5`** *(sample)*: Example profile for standard Copernicus CDS ERA5 and ERA5-Land files (NetCDF and Zarr). Maps current and legacy dimension names (`valid_time`/`time`, `pressure_level`/`level`), sets `positive = "down"` on pressure levels, hides the auxiliary `expver` variable, and defines short search/expression aliases (`temp2m`, `dew2m`, `precip`, `swdown`, `mslp`, etc.).
- **`cmip6`** *(sample)*: Example profile for standard CMIP6 multi-model output (NetCDF and Zarr). Sets `concat_axis = "auto"` so same-grid models form an ensemble axis while differing grids open as synchronized Vim buffers, leaves `axes.t.calendar` unset so mixed calendars (`standard`, `noleap`, `360_day`) stay intact per model, and configures `1e20` fill values and common CF aliases (`tmean`, `tmin`, `tmax`, `precip`, `wind`, etc.).

If your downloaded ERA5/CMIP6 files or local model outputs diverge from these samples, copy them into `~/.config/ncvi/profiles/` to customize them (user profiles shadow the built-in samples of the same name), or generate a fresh descriptor directly from your file with `--emit-toml`.

## 2. Diagnose-and-Overlay Workflow

When opening an unfamiliar or non-standard dataset, audit it first with `--diagnose` and emit a starter descriptor with `--emit-toml`:

```bash
ncvi --diagnose dataset.nc
ncvi --emit-toml dataset.nc > fix.toml
```

`--diagnose` checks representative slice values against header metadata rather than reading headers alone. Unrecognized dimensions or missing coordinates are flagged as `[UNKNOWN]`, whereas contradictions—such as `units = "K"` paired with Celsius-range values or undeclared `-9999` / `1e20` fill sentinels—are flagged as `[MISMATCH]`.

The generated `fix.toml` lists every dimension and candidate coordinate variable in comments and marks unresolved fields with `"unknown"`. Even before you replace every `"unknown"`, running `ncvi fix.toml` opens safely using index fallbacks and lists remaining items in the HUD and `:i @diag`.

After editing the fields you need, open the dataset directly via `ncvi fix.toml`, apply the overlay to sibling files via `ncvi -d fix.toml other.nc`, or remove `[dataset].files` and place the file in `~/.config/ncvi/profiles/<name>.toml` so `ncvi -p <name> data.nc` works from any directory.

## 3. Example Overlay Descriptor

```toml
version = 1
description = "Regional post-processed dataset overlay"
# extends = "era5"            # single parent or ordered list: extends = ["cmip6", "site_base.toml"]

[dataset]
# files = ["case_*.nc"]       # set for standalone executable TOML; omit in reusable -p profiles
concat_axis = "auto"          # "auto" | "time" | "ensemble" | "buffers"
duplicate_time = "last"       # "last" | "first" | "keep" | "error"

[axes.t]
dim = "rec"                   # single name or candidate list: dim = ["rec", "nt"]
coord = "obs_date"            # supports numeric CF time, 2D char(rec, strlen), or 1D string dates
# units = "hours since 2025-01-01 00:00:00"
# calendar = "360_day"        # standard | proleptic_gregorian | noleap | 360_day | all_leap | julian
# time_format = "yyyymmddhh"  # coded numeric dates (yyyymmdd, yyyymmddhh, yyyymmddhhmm, CDO %Y%m%d.%f)

[axes.z]
dim = ["k_rho", "k_w"]        # multiple staggered dimensions can map to one logical axis
coord = "plev"
units = "hPa"
positive = "down"             # "down" (pressure/depth) | "up" (altitude)

[axes.y]
dim = ["eta_rho", "eta_v"]

[axes.x]
dim = ["xi_rho", "xi_u"]

# For unstructured meshes (ncol, nCells) or station point data:
# [axes.p]
# dim = "station"

[grid]
grid_type = "curvilinear"     # "regular_lat_lon" | "curvilinear" | "projected" | "unstructured"
lon_var = "glon_2d"           # 1D, 2D, or 3D longitude variable ([x, y] layouts auto-transpose to [y, x])
lat_var = "glat_2d"           # 1D, 2D, or 3D latitude variable
crs_var = "custom_lcc"        # non-standard CF grid_mapping / CRS variable name
# proj = "+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +datum=WGS84"  # or "EPSG:5179"
# griddes_file = "domain.griddes"  # external CDO griddes file (relative to this TOML file)
# id_var = "stn_id"           # station/point identifier variable (char/string/int)

[variables.TMP_2M]
alias = "t2m"                 # short alias used in / search, --var, and :d expressions
units = "K"
fill_value = -9999.0          # missing_value, valid_min, and valid_max are also supported
# scale_factor = 1.0
# add_offset = -273.15
# stagger_axis = "x"          # Arakawa-C staggered logical axis ("x" | "y" | "z")

[variables.aux_mask]
is_coordinate = true          # hide auxiliary variable from plottable list (false forces inclusion)

[defaults]
variable = "t2m"
colormap = "viridis"
```

If a TOML overlay names a dimension or variable that does not exist in the target file, `ncvi` does not ignore it silently; `--diagnose` and `:i @diag` report a `[MISMATCH]` alongside the candidate names present in the file. Every table and field is specified in the Reference Manual ([macOS `docs/macos/manual.html`](../docs/macos/manual.html#toml-schema) / [Windows `docs/windows/manual.html`](../docs/windows/manual.html#toml-schema)).

## 4. Precedence and Profile Discovery Order

When multiple layers specify the same attribute, more specific layers win:

1. Runtime Ex commands and CLI flags (`-v`, `--expr`, `--cmap`, `--proj`, `--griddes`, `--concat-axis`, `-c`)
2. Explicit per-dataset descriptor (`ncvi fix.toml` or `ncvi -d fix.toml data.nc`)
3. Selected or inherited profiles (`-p <name>` and `extends`)
4. Source file metadata and attributes
5. Minimal fallback inference

When resolving `-p <name>` or `extends`, `ncvi` searches directories in the order below (`ncvi --list-profiles` prints the active search paths on your machine), allowing user files to override bundled defaults of the same name:

1. Directory containing the referencing TOML descriptor (for relative `extends`)
2. `$NCVI_PROFILE_DIR` (`:`-separated on macOS/Linux, `;`-separated on Windows)
3. `~/.config/ncvi/profiles/` on macOS/Linux (`%APPDATA%\ncvi\profiles\` and `%USERPROFILE%\.config\ncvi\profiles\` on Windows)
4. `ncvi.app/Contents/Resources/profiles/` and `profiles/` adjacent to the executable (`ncvi.exe` folder on Windows)
5. `./profiles/` in the current working directory
6. Compile-time embedded sample profiles (`builtin:era5`, `builtin:cmip6`)
