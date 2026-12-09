# ncvi User Guide (macOS)

This guide walks through opening and inspecting real reanalysis files in `ncvi` on macOS, showing how its controls fit together in practice. Rather than listing keys in isolation, the sections follow one continuous workflow from first glance to cross-sections, derived fields, multi-file comparisons, metadata repair, and Unix pipes. Every flag, keybinding, function, projection, calendar, and TOML field not covered here is documented in the [macOS Reference Manual (`manual.html`)](manual.html).

---

## 1. Sample Data and First Launch

The examples below use hourly ERA5 NetCDF files downloaded from the Copernicus Climate Data Store for summer 1980 over East Asia and the Korean Peninsula (`121°E..135°E`, `30°N..43°N`, `0.25°` spacing, `57×53` grid). As is common in operational workflows, variables are split across three file groups according to their physical role:

- `era5_inst_198007.nc`, `era5_inst_198008.nc`: instantaneous surface fields (`t2m` 2 m temperature [K], `d2m` 2 m dewpoint [K], `u10` and `v10` 10 m wind components [m s⁻¹], `msl` mean sea-level pressure [Pa])
- `era5_acc_198007.nc`: accumulated surface fields (`tp` total precipitation [m], `ssrd` surface downward shortwave radiation [J m⁻²])
- `era5_plev_198007.nc`: pressure-level fields (`pressure_level` `1000..200 hPa`, `t` temperature [K], `u` and `v` wind [m s⁻¹], `q` specific humidity [kg kg⁻¹], `z` geopotential [m² s⁻²])

Two sample profiles ship with `ncvi`—`era5` and `cmip6` (`ncvi --list-profiles`). Copy and adapt them under `~/.config/ncvi/profiles/` when your local files use different conventions. Open the July instantaneous surface file with the `era5` profile:

```bash
ncvi -p era5 era5_inst_198007.nc
```

If you do not have an ERA5 file handy, `ncvi --demo` generates a synthetic 4D East Asian meteorological dataset in memory on which nearly every command below can be tried directly.

The window has three parts. The main canvas draws the 2D field alongside its colorbar. Directly below it, a single-line status bar (HUD) shows the active mode, variable name, time and vertical coordinates, the cursor's grid index and longitude/latitude, the value under the cursor, and slice statistics (`min`, `max`, `mean`, `NaN` percentage). The bottom line accepts `:` commands and `/` searches and displays status messages.

---

## 2. Moving Through Space and Time

Even with 744 hourly steps (`valid_time=744`), the window appears right away because startup reads only file metadata, 1D coordinate vectors, and a single 2D slice (`t2m` at `1980-07-01 00:00`, `t=0/743`).

One detail of ERA5 grids is worth noticing early. CDS exports `latitude` in descending order, running from north (`j=0`, `43.0°N`) to south (`j=52`, `30.0°N`). Drawing rows bottom-to-top in storage order would turn the map upside down; flipping the array on every read would make grid indices disagree with the source file. `ncvi` leaves the array and its raw `(i, j)` indices untouched and orients GPU texture mapping and screen cursor motion so north is always up. Pressing `k` moves north and `j` moves south, while the HUD reports the exact `(i, j)` indices stored on disk.

Whenever a dataset resolves to valid geographic `(lon, lat)` coordinates, `ncvi` draws Natural Earth coastlines and dashed latitude/longitude graticules over the map automatically, choosing `1:110m`, `1:50m`, or `1:10m` coastline detail according to the active zoom span. Datasets without resolved geographic coordinates—such as index-only arrays or unprojected `x`/`y` meter grids—omit both overlays rather than guessing a map location. You can adjust or hide either layer at any time with `:set coast=<auto|low|med|high|off>` (`:set coast!`) and `:set grid=<on|off>` (`:set grid!`).

Spatial movement in Normal mode follows `vi`:

- `h`, `j`, `k`, `l` step west, south, north, and east by one grid point, taking optional numeric counts such as `10l`.
- `0` and `$` jump to the western and eastern edges of the current viewport, `gg` and `G` jump to the northern and southern edges, and `M` moves to the center.

Non-spatial axes and variables use bracket and tab motions:

- `]` and `[` advance and rewind time (`6]` jumps forward six hours). Once a stepping direction is established, a background worker prefetches neighboring slices into an LRU cache so scrubbing or playing with `Space` does not stall.
- `}` and `{` move through vertical levels, and `gt` / `gT` cycle through variables.
- When a file holds many variables, `/` enters incremental search across raw variable names, profile aliases (`dew2m`, `precip`), and `long_name` attributes alike—typing `/dew` jumps straight to `d2m`.

Two display toggles matter whenever you step across time. By default, colorbar bounds rescale to each slice's minimum and maximum. That is convenient for inspecting a single snapshot, but when tracking diurnal warming or a cold surge it shifts the color reference on every frame. Pressing `f` on a reference frame locks the color scale (`[LOCK]`) so subsequent slices share the same bounds. Pressing `c` cycles through built-in colormaps (`viridis`, `turbo`, `rdbu`, `plasma`, `gray`).

When inspecting accumulated fields such as `era5_acc_198007.nc`, pressing `d` toggles step-difference mode (`t - (t-1)`), revealing hourly tendencies directly without creating a differenced file on disk.

---

## 3. Selecting Points and Composing Actions

In most grid viewers, drawing a rectangle crops the view immediately. When auditing data, though, you often want to keep the broader East Asian pressure field on screen while checking mean values over Korea, or inspect an area-averaged time series before deciding whether to zoom in or write the region out.

`ncvi` therefore separates selecting a set of points from acting on that set.

### Physical Coordinates (`:sel`) vs. Array Indices (`:isel`)

From the `:` command line, `:sel` selects by physical coordinates and `:isel` selects by 0-based integer indices. To select the Korean Peninsula at 06 UTC on 20 July 1980:

```vim
:sel lon=125.0..130.0 lat=34.0..38.5 time=1980-07-20T06:00
```

Two rules govern `:sel` and `:isel`:

First, `:sel` writes closed intervals with two dots (`..`), including both endpoints. Using `..` avoids any ambiguity with colons inside ISO timestamps such as `1980-07-20T06:00`. Integer indexing in `:isel`, by contrast, follows Python and xarray conventions: half-open slices `a:b` and negative indices (`t=-1` for the last step), as in `:isel x=16:37 y=18:37`.

Second, neither `:sel` nor `:isel` accepts shortened aliases. Confusing latitude `36` with grid index `36` silently points at the wrong place, so both verbs are always spelled in full, while `:i` always means `:info`.

Running the `:sel` command above jumps to `1980-07-20 06:00` and highlights the 399 grid points inside the box. Points outside the selection dim slightly rather than disappearing. You can now apply actions to those 399 points in any order:

- `:i @sel` opens the lower text split pane with `min`, `max`, `mean`, and valid point count computed strictly over the 399 selected points (scroll with `j`/`k` or `Ctrl-D`/`Ctrl-U`, and close with `:close` or `Ctrl-W c`).
- `z` (or `:zoom`) frames the viewport around the selection.
- `:ts` splits the window and plots the 744-hour area-mean curve together with its spatial `min..max` envelope across the selected points.

### Flowing from Visual Mode Straight into Ex Commands (`v` → `:`)

When you prefer framing a region by eye rather than typing coordinates, press `v` to enter Visual-Box mode. Move with `h/j/k/l` (`o` swaps the anchor and moving corner), then press `Enter` to commit the selection, or press `z` (zoom), `s` (open `:ts` time series), or `y` (copy coordinates and summary statistics to the clipboard) directly.

Even more fluid is pressing `:` while still in Visual mode. That opens the command line with the highlighted point set temporarily active, so `:i @sel` or `:w sel front_core.nc` runs immediately without an extra `Enter`. If you cancel the command line with `Esc`, the prior selection state is restored cleanly.

Commands chain with `|`, and passing the same pipeline to `-c` on the shell reproduces the exact view at startup:

```bash
ncvi -p era5 era5_inst_198007.nc \
  -c "sel lon=125.0..130.0 lat=34.0..38.5 | zoom | ts"
```

---

## 4. Vertical Structure, Transects, and Hovmöller Diagrams

A single horizontal slice rarely shows how a front slopes with height or how fast a rainband propagates. Open the pressure-level dataset (`era5_plev_198007.nc`) at 850 hPa temperature to explore split panes:

```bash
ncvi -p era5 era5_plev_198007.nc -v t -z 850
```

### Vertical Cross-Sections and Oblique Transects (`:xsec`, `V`)

Running `:xsec` opens an east-west vertical section along the cursor's latitude in the lower pane; `:xsec lon` opens a north-south section along the cursor's longitude. Because ERA5's `pressure_level` axis increases downward (`positive = "down"`), `ncvi` places `1000 hPa` at the bottom of the plot and `200 hPa` at the top.

Weather systems rarely align with grid rows or columns, however. To slice perpendicular to a monsoon front or upper-level jet, press `V` (Visual-Line) on the map and move the cursor from southwest (`123.5°E, 32.5°N`) to northeast (`131.5°E, 39.5°N`). As you move, the HUD displays both endpoints and the great-circle distance in kilometers.

Pressing `Enter` samples a bilinearly interpolated vertical cross-section along that great-circle path. If you want to customize sample density or the interpolation kernel (`bicubic`, `nearest`), press `:` from Visual-Line mode and append options to the pre-filled command:

```vim
:xsec lon=123.500..131.500 lat=32.500..39.500 n=256 interp=bicubic
```

When the window is split, `Tab` or `Ctrl-W w` toggles keyboard focus between the upper map and the lower pane (`Ctrl-W +` / `-` adjusts the split ratio; `:close` or `Ctrl-W c` closes the focused lower pane, while `:only` or `Ctrl-W o` from the upper map keeps only the map). Focus the `:xsec` pane and step left or right with `h` and `l`: as the vertical guide moves along distance (km) in the cross-section, **the cursor on the upper 2D map tracks along the oblique transect line to the exact corresponding `(lon, lat)` position.** Stepping `j` and `k` (or `gg` / `G`) in the cross-section shifts vertical levels and updates the upper map's displayed pressure level in lockstep.

### Hovmöller Diagrams (`v=t`) and Time-Window Zoom

The vertical axis (`v=`) of `:xsec` does not have to be height (`z`); it can also be time (`t`) or ensemble member (`e`). On the accumulated precipitation file (`era5_acc_198007.nc`), setting `v=t` along `36°N` produces a longitude-time Hovmöller diagram:

```bash
ncvi -p era5 era5_acc_198007.nc \
  -c "d tp * 1000 | set cmap=turbo | xsec v=t lon=121..135 lat=36.0"
```

Eastward-propagating rainbands across the Yellow Sea (`121°E`) to the East Sea (`135°E`) over all 744 hours of July appear in a single view. Likewise, `:xsec time=1980-07-18..1980-07-23` plots a Time-Height curtain over a chosen point or area selection.

Inside a focused `:ts` time-series pane, pressing `v` enters Visual-Time mode. Dragging across a 48-hour heavy-rain episode with `h` and `l` computes `min`, `max`, `mean`, and start-to-end change (`Δ`) over that window in the HUD, and pressing `z` zooms the time axis to that interval (`u` restores the full span).

---

## 5. On-the-Fly Formulas and Streaming Statistics

Instead of writing scratch NetCDF files for unit conversions or diagnostic quantities, `:d <expr>` evaluates vector expressions directly on the active slice. Passing a bare variable name (`:d t2m`) returns to raw variable display.

Common expressions during meteorological inspection include:

```vim
:d t2m - 273.15                         " Kelvin to Celsius
:d t2m - d2m                            " dewpoint depression (near-saturated air)
:d hypot(u10, v10)                      " 10 m wind speed (m/s)
:d wdir(u10, v10)                       " meteorological wind-from direction (0..360 deg)
:d mask_below(hypot(u10, v10), 8.0)     " mask winds below 8 m/s as NaN
:d diff_z(z / 9.80665)                  " geopotential thickness between adjacent levels (m)
```

When working with staggered Arakawa-C model output (such as raw WRF wind components whose dimension is one cell wider than mass points), the expression evaluator automatically averages staggered faces onto cell centers (`destagger`) so mixed-variable formulas work without preprocessing.

Reductions across an entire time or ensemble axis use the same `:d` syntax. Open three summer months of hourly surface data (`2,208` steps) together and compute temperature anomalies and a 24-hour centered moving average:

```bash
ncvi -p era5 "era5_inst_19800[678].nc"
```

```vim
:d anom_t(t2m) | set cmap=rdbu | set scale=-8..8
:d zscore_t(hypot(u10, v10))
:d roll_t(t2m - 273.15, 24)
```

Even nested expressions such as `zscore_t(hypot(u10, v10))` never load 2,208 slices into RAM at once. A streaming pass reads one slice at a time—bypassing the interactive LRU cache so scrubbing stays warm—and updates per-gridpoint mean and variance via Welford's online algorithm. Once computed, the summary grids stay cached in memory, so stepping through individual hours of `anom_t(t2m)` with `]` and `[` afterward is instantaneous.

---

## 6. Multiple Files and Heterogeneous Grids

When given multiple files or a wildcard pattern, `ncvi` compares their horizontal domains and time spans and chooses one of three arrangements (`--concat-axis auto`):

1. **Virtual time concatenation (`time`):** Same-grid files covering successive periods—such as `era5_inst_19800[678].nc`—join into a single chronological axis. Even if individual files use different CF reference epochs (`hours since ...`), timestamps are converted to a common epoch and sorted, resolving any overlap according to `--duplicate-time` (`last` by default).
2. **Virtual ensemble concatenation (`ensemble`):** Same-grid files sharing an identical time span—such as multi-model downscaled runs—join along an ensemble axis (`e`) with short member labels stripped from common filename prefixes and suffixes. Step across members with `)` and `(` (or `:sel e=...`), and inspect multi-model mean or spread directly with `:d mean_e(tas)` and `:d std_e(tas)`.
3. **Independent Vim buffers (`buffers`):** What happens if you open a `0.25°` regional ERA5 file alongside raw global CMIP6 GCM files whose horizontal resolutions differ? Regridding behind the user's back would distort native grid values and boundaries. When horizontal grids disagree, `ncvi` keeps each dataset on its native grid in a separate Vim buffer (which can also be forced with `--buffers`):

```bash
ncvi -p cmip6 era5_inst_198007.nc /path/to/cmip6/tas_*.nc
```

A tab strip at the top lists short buffer labels, `:ls` shows every buffer and its dimensions, and `)` / `(` (or `:bn`, `:bp`, `:b <num|name>`, and `:b #` for the alternate buffer) switches datasets.

Switching buffers does not carry over raw `(i, j, t)` array indices blindly. Instead, **`ncvi` takes the geographic `(lon, lat)` under the cursor and the active calendar date, and snaps to the nearest grid point and matching calendar date (`proleptic_gregorian`, `noleap`, `360_day`, etc.) in the target buffer**, while preserving your colormap and any locked color scale (`f`). You can flip back and forth across models of different resolutions and calendars while staying anchored on the same place and day.

---

## 7. Diagnosing Non-Standard Files with TOML Overlays (Experimental)

> **Note:** TOML overlay descriptors, sample profiles, and `--emit-toml` / `:export-toml` are currently **experimental**. They have not yet been broadly tested across diverse real-world datasets, and both their syntax and behavior may change incompatibly in future releases. Whenever you apply a profile or TOML overlay, verify the resulting axes, units, and missing-value masking yourself via `--diagnose`, `:i @axes`, and `:i @diag`.

Global archives like ERA5 and CMIP6 follow strict conventions, whereas regional model output and lab post-processing files frequently omit or contradict CF metadata. Suppose a downscaled regional file `era5_kr_downscaled.nc` names its dimensions `rec`, `yc`, and `xc`, fills ocean cells with `-9999.0` without declaring `_FillValue`, and labels temperature `units = "K"` even though values sit in Celsius (`15..33`).

Handling this file without touching the original NetCDF takes three steps.

First, run `--diagnose` to audit header declarations against representative slice values:

```bash
ncvi --diagnose era5_kr_downscaled.nc
```

Rather than trusting headers alone, the auditor inspects actual slice distributions and separates findings into two classes: dimensions or coordinates that cannot be mapped unambiguously appear as `[UNKNOWN]`, while contradictions—such as `units = "K"` paired with `15.0..33.6` values, or repeated undeclared `-9999.0` sentinels—appear as `[MISMATCH]` (add `--json` for machine-readable output).

Second, generate an annotated, executable TOML overlay draft with `--emit-toml`:

```bash
ncvi --emit-toml era5_kr_downscaled.nc > downscaled.toml
```

Comments in `downscaled.toml` list every dimension and candidate coordinate variable found in the file, while unresolved slots are marked `"unknown"`. Even with `"unknown"` entries still present, `ncvi downscaled.toml` opens safely using index fallbacks and surfaces remaining issues in the HUD and `:i @diag`.

Third, edit the few lines that need explicit mapping:

```toml
version = 1

[dataset]
files = ["era5_kr_downscaled.nc"]

[axes.t]
dim = "rec"
coord = "obs_date"      # accepts numeric CF times, char/string dates, or time_format = "yyyymmddhh"

[axes.y]
dim = "yc"

[axes.x]
dim = "xc"

[grid]
grid_type = "curvilinear"
lon_var = "xlon"
lat_var = "ylat"

[variables.T2M_DS]
alias = "t2m"
units = "degC"
fill_value = -9999.0
```

Running `ncvi downscaled.toml` now renders proper coordinates, timestamps, and missing-value masking without modifying `era5_kr_downscaled.nc`. Apply the same overlay to another file with `ncvi -d downscaled.toml other_day.nc`, or drop `[dataset].files` and save the TOML under `~/.config/ncvi/profiles/` to reuse it anywhere via `-p`.

To keep data interpretation deterministic, `ncvi` never auto-loads `.toml` files that happen to sit in the working directory; only profiles and descriptors explicitly requested on the command line take effect. Full schema rules are covered in [profiles/README.md](../../profiles/README.md).

---

## 8. Handing Off to Unix Tools

Once visual inspection turns up an interesting event or sub-domain, you can pass the active state straight to disk or to external programs without leaving the window. During a live session you can also reload an updating file from disk with `:e` (or open another path with `:e other.nc`) and run `:diagnose` or `:export-toml fix.toml`.

### Exporting CSV and CF-NetCDF (`:w`)

`:w` writes data to `.csv` or self-describing CF-1.8 `.nc` files (`:w!` overwrites an existing file), or writes pure CSV directly to standard output when the path is `-`. Omitting the source selects the active context automatically (focused `:ts` or `:xsec` pane, committed `PointSelection`, or current 2D slice), or you can name `slice`, `sel`, `ts`, or `xsec` explicitly:

```vim
:w sel korea_era5_19800720.nc
:w ts seoul_t2m_198007.csv
:w xsec changma_front_xsec.nc
```

Combining `:w -` with `:q` inside `-c` turns `ncvi` into a non-interactive Unix filter that exits without opening a window, keeping `stdout` strictly for data and `stderr` for errors:

```bash
ncvi -p era5 era5_inst_198007.nc \
  -c "d t2m - 273.15 | sel lon=125..130 lat=34..38.5 | ts | w - | q" | head
```

### Streaming CSV into `stdin` (`:w !`) and Running Shell Commands (`:!`)

To pipe extracted CSV rows directly into another command's standard input without creating a temporary file, use `:w !<cmd>`. Standard output and standard error return in an in-window panel:

```vim
:w !python3 -c "import sys, pandas as pd; print(pd.read_csv(sys.stdin).describe())"
```

To invoke CDO, NCO, `ncdump`, or a plotting script against the underlying dataset files, use `:!<cmd>`. Placeholders such as `%` (source file for the active slice), `%*` (all session files), `%r` (path without extension), `%B` (`lon_min,lon_max,lat_min,lat_max` of the active selection or viewport), `%v` (active variable/expression token), and `%t0` (active timestamp token) are shell-quoted safely before execution:

```vim
:!ncdump -h %
:!cdo sellonlatbox,%B % %r_korea_cut.nc
:!python3 plot_cartopy.py --input % --var %v --time %t0 --bbox %B
```

A region framed visually with `v` on the map flows straight through `%B` into `cdo sellonlatbox` or a Cartopy figure script.

---

## 9. Complete Feature Reference

Everything beyond this walkthrough is specified in the standalone [macOS Reference Manual (`manual.html`)](manual.html):

- **Storage and unstructured point domains:** Zarr v2/v3 chunked stores, `Unstructured1D` azimuth-weighted neighbor navigation, and Wendland C² radial cross-section interpolation (`r=`)
- **CLI and headless batch checks:** Complete flag table, `--duplicate-time` policies, `--check-only` CI/script validation, and environment variables (`NCVI_PROFILE_DIR`, `HDF5_USE_FILE_LOCKING`, `RUST_LOG`)
- **Modal keymap and Ex grammar:** Every key across all six modes, 4D moving-track curtains (`:xsec lon=.. lat=.. time=..`), `:set` options, dual `:info`/`:help` namespaces (`var:`, `dim:`, `cmd:`, `fn:`, `opt:`), and all `:!` `%` expansion tokens
- **Expressions, projections, calendars, and TOML v1:** All 27 streaming axis reductions, 11 pure-Rust map projections, external CDO `griddes` files, 6 CF climate calendars, `--diagnose --json` output structure, and the full TOML overlay schema
