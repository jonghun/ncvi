# ncvi User Guide (Windows)

This guide walks through opening and inspecting real reanalysis files in `ncvi` on Microsoft Windows (`x86_64`, Windows 10 1903+ / Windows 11), showing how the native Win32 Session Launcher and the keyboard-driven DirectX 12 viewer work together in practice. Rather than listing keys in isolation, the sections follow one continuous workflow from first launch to cross-sections, derived fields, multi-file comparisons, metadata repair, and data export. Every launcher option, keybinding, Ex command, function, projection, calendar, and TOML field not covered here is documented in the [Windows Reference Manual (`manual.html`)](manual.html).

---

## 1. Portable Setup, Sample Data, and First Launch

### Installing the Portable Archive

`ncvi` for Windows ships as a self-contained portable archive (`ncvi-<version>-windows-x86_64.zip`) with bundled libraries, a monospace font, and built-in coastline data. No administrator privileges, Conda environment, WSL, X11 server, or Visual C++ Redistributable installer is required.

1. Download and extract `ncvi-<version>-windows-x86_64.zip` into any convenient folder (for example, `C:\Tools\ncvi` or a folder under your user directory—Korean and non-ASCII folder names work cleanly).
2. Because initial releases are unsigned, **Microsoft Defender SmartScreen** may show *"Windows protected your PC"* on the first launch:
   - Click **More info** → **Run anyway**, **or**
   - Unblock the `.zip` archive in PowerShell before extracting:
     ```powershell
     Unblock-File .\ncvi-*-windows-x86_64.zip
     ```

### Sample Data

The walkthrough below uses hourly ERA5 NetCDF files downloaded from the Copernicus Climate Data Store for summer 1980 over East Asia and the Korean Peninsula (`121°E..135°E`, `30°N..43°N`, `0.25°` spacing, `57×53` grid), organized by variable group:

- `era5_inst_198007.nc`, `era5_inst_198008.nc`: instantaneous surface fields (`t2m` 2 m temperature [K], `d2m` 2 m dewpoint [K], `u10` and `v10` 10 m wind components [m s⁻¹], `msl` mean sea-level pressure [Pa])
- `era5_acc_198007.nc`: accumulated surface fields (`tp` total precipitation [m], `ssrd` surface downward shortwave radiation [J m⁻²])
- `era5_plev_198007.nc`: pressure-level fields (`pressure_level` `1000..200 hPa`, `t` temperature [K], `u` and `v` wind [m s⁻¹], `q` specific humidity [kg kg⁻¹], `z` geopotential [m² s⁻²])

### Three Ways to Launch `ncvi.exe`

1. **Double-click `ncvi.exe` (Start Menu / Explorer):** Opens the native Win32 **Session Launcher** dialog with no flashing console window.
   - Click **Files...** to select `era5_inst_198007.nc` (or drag and drop the file onto the dialog). A metadata preview line appears immediately with grid shape, time/level counts, and detected variables.
   - In **2. Profile, Overlay TOML / griddes, and Multi-File Concatenation**, select `era5` from the profile dropdown (two sample profiles, `era5` and `cmip6`, ship bundled; custom user profiles live under `%APPDATA%\ncvi\profiles\`).
   - Click **Open** (or press `Enter`) to launch the GPU canvas.
2. **Double-click a `.nc` file in File Explorer (Direct Open):** Associate `.nc`, `.nc4`, or `.toml` files with `ncvi.exe` via **Open With**, or drag and drop a file directly onto the `ncvi.exe` icon. `ncvi` skips the launcher and opens the map canvas immediately. If a non-standard file cannot be opened directly (for example, 0 plottable variables are recognized), `ncvi` displays an explanation dialog and returns to the Session Launcher pre-filled with that file so you can run **Diagnose / TOML...**.
3. **Demo Mode or Shortcut / PowerShell Flags:** If you do not have an ERA5 file handy, click **Demo (4D Grid)** (or **Demo (Points)** for unstructured station data) at the bottom of the Session Launcher to generate a synthetic East Asian meteorological dataset in memory on which nearly every command below works directly. You can also launch shortcuts or PowerShell commands with flags such as `.\ncvi.exe --demo` or `.\ncvi.exe -p era5 era5_inst_198007.nc`.

Once the viewer window opens, it has three parts. The main canvas draws the 2D field alongside its colorbar. Directly below it, a single-line status bar (HUD) shows the active mode, variable name, time and vertical coordinates, the cursor's grid index and longitude/latitude, the value under the cursor, and slice statistics (`min`, `max`, `mean`, `NaN` percentage). The bottom line accepts `:` commands and `/` searches and displays status messages.

---

## 2. Moving Through Space and Time

Even with 744 hourly steps (`valid_time=744`), the window appears right away because startup reads only file metadata, 1D coordinate vectors, and a single 2D slice (`t2m` at `1980-07-01 00:00`, `t=0/743`).

One detail of ERA5 grids is worth noticing early. CDS exports `latitude` in descending order, running from north (`j=0`, `43.0°N`) to south (`j=52`, `30.0°N`). Drawing rows bottom-to-top in storage order would turn the map upside down; flipping the array on every read would make grid indices disagree with the source file. `ncvi` leaves the array and its raw `(i, j)` indices untouched and orients GPU texture mapping and screen cursor motion so north is always up. Pressing `k` moves north and `j` moves south, while the HUD reports the exact `(i, j)` indices stored on disk.

Whenever a dataset resolves to valid geographic `(lon, lat)` coordinates, `ncvi` draws embedded Natural Earth coastlines and dashed latitude/longitude graticules over the map automatically, choosing `1:110m`, `1:50m`, or `1:10m` coastline detail according to the active zoom span. Datasets without resolved geographic coordinates—such as index-only arrays or unprojected `x`/`y` meter grids—omit both overlays rather than guessing a map location. You can adjust or hide either layer at any time with `:set coast=<auto|low|med|high|off>` (`:set coast!`) and `:set grid=<on|off>` (`:set grid!`).

Spatial movement in Normal mode follows `vi`—and thanks to physical US-QWERTY key fallback, Normal and Visual shortcuts continue responding even if a Korean or non-Latin IME is currently active:

- `h`, `j`, `k`, `l` (or arrow keys) step west, south, north, and east by one grid point, taking optional numeric counts such as `10l`.
- `0` (`Home`) and `$` (`End`) jump to the western and eastern edges of the current viewport, `gg` and `G` jump to the northern and southern edges, and `M` moves to the center.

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

When you prefer framing a region by eye rather than typing coordinates, press `v` to enter Visual-Box mode. Move with `h/j/k/l` (`o` swaps the anchor and moving corner), then press `Enter` to commit the selection, or press `z` (zoom), `s` (open `:ts` time series), or `y` (copy coordinates and summary statistics to the Windows clipboard) directly.

Even more fluid is pressing `:` while still in Visual mode. That opens the command line with the highlighted point set temporarily active, so `:i @sel` or `:w sel front_core.nc` (or bare `:w` to open the Windows Save dialog) runs immediately without an extra `Enter`. If you cancel the command line with `Esc`, the prior selection state is restored cleanly.

### Reproducing Views with the Launcher's Initial Command Box

Commands chain with `|`. On Windows, you can reproduce the exact same startup state directly in **3. Initial Command Pipeline or CLI Flags** inside the Session Launcher (and select previous pipelines from its dropdown history). The launcher's parser validates syntax live and accepts **four input styles**:

```text
sel lon=125.0..130.0 lat=34.0..38.5 | zoom | ts
-p era5 -v t2m -z 850 --cmap rdbu
-p era5 -v t2m | sel lon=125.0..130.0 lat=34.0..38.5 | zoom | ts
ncvi -p era5 -c "sel lon=125.0..130.0 lat=34.0..38.5 | zoom | ts"
```

Pasting snippets copied from documentation or web pages works directly: any leading `ncvi` / `ncvi.exe`, smart quotes (`“”`, `‘’`), and Unicode en/em dashes (`–`, `—`) are normalized automatically.

---

## 4. Vertical Structure, Transects, and Hovmöller Diagrams

A single horizontal slice rarely shows how a front slopes with height or how fast a rainband propagates. Press `Ctrl-O` (or run `:open`) to open the Session Launcher, pick `era5_plev_198007.nc` with profile `era5`, and enter `-v t -z 850` in the Initial Command box to open 850 hPa temperature directly.

### Vertical Cross-Sections and Oblique Transects (`:xsec`, `V`)

Running `:xsec` opens an east-west vertical section along the cursor's latitude in the lower pane; `:xsec lon` opens a north-south section along the cursor's longitude. Because ERA5's `pressure_level` axis increases downward (`positive = "down"`), `ncvi` places `1000 hPa` at the bottom of the plot and `200 hPa` at the top.

Weather systems rarely align with grid rows or columns, however. To slice perpendicular to a monsoon front or upper-level jet, press `V` (Visual-Line) on the map and move the cursor from southwest (`123.5°E, 32.5°N`) to northeast (`131.5°E, 39.5°N`). As you move, the HUD displays both endpoints and the great-circle distance in kilometers.

Pressing `Enter` samples a bilinearly interpolated vertical cross-section along that great-circle path. If you want to customize sample density or the interpolation kernel (`bicubic`, `nearest`), press `:` from Visual-Line mode and append options to the pre-filled command:

```vim
:xsec lon=123.500..131.500 lat=32.500..39.500 n=256 interp=bicubic
```

When the window is split, `Tab` or `Ctrl-W w` toggles keyboard focus between the upper map and the lower pane (`Ctrl-W +` / `-` adjusts the split ratio; `:close` or `Ctrl-W c` closes the focused lower pane, while `:only` or `Ctrl-W o` from the upper map keeps only the map). Focus the `:xsec` pane and step left or right with `h` and `l`: as the vertical guide moves along distance (km) in the cross-section, **the cursor on the upper 2D map tracks along the oblique transect line to the exact corresponding `(lon, lat)` position.** Stepping `j` and `k` (or `gg` / `G`) in the cross-section shifts vertical levels and updates the upper map's displayed pressure level in lockstep.

### Hovmöller Diagrams (`v=t`) and Time-Window Zoom

The vertical axis (`v=`) of `:xsec` does not have to be height (`z`); it can also be time (`t`) or ensemble member (`e`). Open `era5_acc_198007.nc` with profile `era5` and enter the following pipeline either in the Session Launcher's Initial Command box or on the `:` command line:

```vim
:d tp * 1000 | set cmap=turbo | xsec v=t lon=121..135 lat=36.0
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

Reductions across an entire time or ensemble axis use the same `:d` syntax. In the Session Launcher, select all three summer monthly files via **Files...** (`Ctrl`/`Shift` multi-select), or type a wildcard pattern such as `C:\Data\era5_inst_19800[678].nc`, then compute temperature anomalies and a 24-hour centered moving average:

```vim
:d anom_t(t2m) | set cmap=rdbu | set scale=-8..8
:d zscore_t(hypot(u10, v10))
:d roll_t(t2m - 273.15, 24)
```

Even nested expressions such as `zscore_t(hypot(u10, v10))` never load 2,208 slices into RAM at once. A streaming pass reads one slice at a time—bypassing the interactive LRU cache so scrubbing stays warm—and updates per-gridpoint mean and variance via Welford's online algorithm. Once computed, the summary grids stay cached in memory, so stepping through individual hours of `anom_t(t2m)` with `]` and `[` afterward is instantaneous.

---

## 6. Multiple Files and Heterogeneous Grids

In the Session Launcher, you can open multiple datasets at once by multi-selecting in **Files...**, dragging and dropping several files onto the dialog, separating paths with `;` (e.g., `C:\Data\era5_01.nc ; C:\Data\era5_02.nc`), typing a wildcard pattern (`C:\Data\era5_*.nc`), or picking a `.zarr` directory with **Zarr Folder...**. Under the default **Concat: Auto** setting, `ncvi` compares horizontal domains and time spans and picks one of three arrangements (you can also pick `Concat: Time`, `Concat: Ensemble`, or `Concat: Buffers` explicitly):

1. **Virtual time concatenation (`Concat: Time`):** Same-grid files covering successive periods—such as `era5_inst_19800[678].nc`—join into a single chronological axis. Even if individual files use different CF reference epochs (`hours since ...`), timestamps are converted to a common epoch and sorted, resolving any overlap according to `--duplicate-time` (`last` by default).
2. **Virtual ensemble concatenation (`Concat: Ensemble`):** Same-grid files sharing an identical time span—such as multi-model downscaled runs—join along an ensemble axis (`e`) with short member labels stripped from common filename prefixes and suffixes. Step across members with `)` and `(` (or `:sel e=...`), and inspect multi-model mean or spread directly with `:d mean_e(tas)` and `:d std_e(tas)`.
3. **Independent Vim buffers (`Concat: Buffers`):** What happens if you open a `0.25°` regional ERA5 file alongside raw global CMIP6 GCM files whose horizontal resolutions differ? Regridding behind the user's back would distort native grid values and boundaries. When horizontal grids disagree, `ncvi` keeps each dataset on its native grid in a separate Vim buffer (which can also be forced with `Concat: Buffers` or `--buffers`).

A tab strip at the top lists short buffer labels, `:ls` shows every buffer and its dimensions, and `)` / `(` (or `:bn`, `:bp`, `:b <num|name>`, and `:b #` for the alternate buffer) switches datasets.

Switching buffers does not carry over raw `(i, j, t)` array indices blindly. Instead, **`ncvi` takes the geographic `(lon, lat)` under the cursor and the active calendar date, and snaps to the nearest grid point and matching calendar date (`proleptic_gregorian`, `noleap`, `360_day`, etc.) in the target buffer**, while preserving your colormap and any locked color scale (`f`). You can flip back and forth across models of different resolutions and calendars while staying anchored on the same place and day.

---

## 7. Diagnosing Non-Standard Files with TOML Overlays (Experimental)

> **Note:** TOML overlay descriptors, sample profiles, and **Diagnose / TOML...** / `:export-toml` are currently **experimental**. They have not yet been broadly tested across diverse real-world datasets, and both their syntax and behavior may change incompatibly in future releases. Whenever you apply a profile or TOML overlay, verify the resulting axes, units, and missing-value masking yourself via `:diagnose`, `:i @axes`, and `:i @diag`.

Global archives like ERA5 and CMIP6 follow strict conventions, whereas regional model output and lab post-processing files frequently omit or contradict CF metadata. Suppose a downscaled regional file `era5_kr_downscaled.nc` names its dimensions `rec`, `yc`, and `xc`, fills ocean cells with `-9999.0` without declaring `_FillValue`, and labels temperature `units = "K"` even though values sit in Celsius (`15..33`).

Handling this file without touching the original NetCDF takes three steps directly from Windows:

1. **Audit and generate an overlay draft:** Select `era5_kr_downscaled.nc` in the Session Launcher and click **Diagnose / TOML...** (or, once open in the viewer, run `:diagnose` to inspect findings in the lower text pane and `:export-toml browse` to save a draft via the Windows Save dialog). Rather than trusting headers alone, the auditor inspects actual slice distributions and separates findings into `[UNKNOWN]` (unmapped dimensions/coordinates) and `[MISMATCH]` (such as `units = "K"` paired with `15.0..33.6` values, or undeclared `-9999.0` sentinels).
2. **Edit the generated `downscaled.toml`:** Comments inside `downscaled.toml` list every dimension and candidate coordinate variable found in the file, while unresolved slots are marked `"unknown"`. Edit only the lines that need explicit mapping:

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

3. **Open with the overlay:** Double-click `downscaled.toml` (or pick it in the Session Launcher) to render proper coordinates, timestamps, and missing-value masking without modifying `era5_kr_downscaled.nc`. To apply the same overlay to another file, pick the data file in section 1 of the launcher and pick `downscaled.toml` via **Overlay...** in section 2. To reuse it across sessions via the profile dropdown, drop `[dataset].files` and save the `.toml` file under `%APPDATA%\ncvi\profiles\`.

To keep data interpretation deterministic, `ncvi` never auto-loads `.toml` files that happen to sit in the data folder; only profiles and overlays you select explicitly take effect. Full schema rules are covered in [profiles/README.md](../../profiles/README.md).

---

## 8. Switching Sessions, Exporting Data, and Troubleshooting

### Reopening Sessions and Live Reloading

- **Switch datasets via the Session Launcher (`Ctrl-O`, `:open`, or bare `:e`):** Opens the Win32 Session Launcher modally over the active viewer window. Confirming a new dataset resets modal state (active selection, zoom, split panes) and loads the new session cleanly.
- **Drag and drop onto the viewer canvas:** Dropping a `.nc`, `.nc4`, `.zarr`, or `.toml` item directly onto the open `ncvi` window immediately switches the active session to that dataset.
- **Reload in place (`:e!`) or open another path directly (`:e <path>`):** `:e!` purges slice caches and reloads the active file from disk (useful when a model run is writing new time steps). `:e C:\Data\other.nc` (or `:e ~\data\other.nc`, where `~\` expands to `%USERPROFILE%`) opens the file directly into the buffer list.

### Exporting CSV and CF-NetCDF (`:w`)

`:w` writes data to `.csv` or self-describing CF-1.8 `.nc` files (`:w!` overwrites an existing file). Omitting the source selects the active context automatically (focused `:ts` or `:xsec` pane, committed `PointSelection`, or current 2D slice), or you can name `slice`, `sel`, `ts`, or `xsec` explicitly.

On Windows, **omitting the destination filename opens the native Windows Save File dialog** (`.csv` or `.nc`), so you do not have to type long Windows paths by hand:

```vim
:w                                      " open Save File dialog for active context
:w sel                                  " open Save File dialog for selected points
:w ts C:\Exports\seoul_t2m_198007.csv   " write directly to an explicit path
:w xsec changma_front_xsec.nc           " write CF-1.8 NetCDF cross-section
```

To avoid NTFS file-lock corruption, `ncvi` refuses to overwrite the source `.nc` file that is currently open for reading—save subsets to a new filename instead.

> **External shell commands (`:!`, `:w !`):** Unlike the macOS edition, external Unix shell execution (`:!cmd`) and stdin piping (`:w !cmd`) are intentionally **not supported** on Windows. Export clean `.csv` or CF-1.8 `.nc` subsets with `:w` (or `:export-toml browse` for overlays) and hand those files to Python, MATLAB, Panoply, or CDO/WSL.

### Clipboard, Paths, Logs, and Troubleshooting

- **Clipboard (`y` / `Ctrl-V`):** `y` copies cursor probes, selection statistics, or time-series summaries to the Windows Unicode clipboard; `Ctrl-V` pastes into `:` command and `/` search prompts.
- **GPU / Remote Desktop (RDP) / Virtual Machines:** `ncvi` uses DirectX 12 by default and automatically falls back to Windows WARP software rendering when a hardware DirectX 12 adapter is unavailable. You can override the backend via the `WGPU_BACKEND` environment variable (`dx12` or `vulkan`) and check which adapter was selected in `%LOCALAPPDATA%\ncvi\logs\ncvi.log`.
- **Korean / non-ASCII paths:** `ncvi.exe` embeds `<activeCodePage>UTF-8</activeCodePage>` in its application manifest so NetCDF/HDF5 C libraries open paths such as `C:\Users\홍길동\바탕 화면\자료.nc` cleanly on Windows 10 1903+.
- **High-DPI displays (125% / 150% / 200%):** The manifest declares `PerMonitorV2` DPI awareness. If text appears blurry, right-click `ncvi.exe` → **Properties** → **Compatibility** → **Change high DPI settings** and ensure any legacy override is unchecked.
- **Settings & logs locations:**
  - User profiles: `%APPDATA%\ncvi\profiles\`
  - Launcher dropdown history (suggestions only, never auto-applied): `%APPDATA%\ncvi\launcher_history.toml`
  - Diagnostics log: `%LOCALAPPDATA%\ncvi\logs\ncvi.log`

---

## 9. Complete Feature Reference

Everything beyond this walkthrough is specified in the standalone [Windows Reference Manual (`manual.html`)](manual.html):

- **Storage and unstructured point domains:** Zarr v2/v3 chunked stores, `Unstructured1D` azimuth-weighted neighbor navigation, and Wendland C² radial cross-section interpolation (`r=`)
- **Session Launcher parser and Windows environment:** Full flag reference accepted in the launcher and shortcuts, Unicode normalization rules, diagnostic panels (`--diagnose`, `--emit-toml`, `--list-profiles`, `--help`), and Windows environment variables (`NCVI_PROFILE_DIR`, `HDF5_USE_FILE_LOCKING`, `WGPU_BACKEND`, `RUST_LOG`)
- **Modal keymap and Ex grammar:** Every key across all six modes, `Ctrl-O` launcher reopening, 4D moving-track curtains (`:xsec lon=.. lat=.. time=..`), `:set` options (`coast`, `grid`, `scale`, `cmap`, `interp`, `psize`, `fps`), and dual `:info`/`:help` namespaces (`var:`, `dim:`, `cmd:`, `fn:`, `opt:`)
- **Expressions, projections, calendars, and TOML v1:** All 27 streaming axis reductions, 11 pure-Rust map projections, external CDO `griddes` files, 6 CF climate calendars, two-stage metadata diagnostics, and the full TOML overlay schema
