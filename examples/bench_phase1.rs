use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ncvi::descriptor::ResolvedDescriptor;
use ncvi::expr::{StorageSliceProvider, eval_expr, parse_expr};
use ncvi::storage::{CachedStorage, SlicePrefetcher, SliceRequest, open_dataset};

const NT: usize = 24;
const NZ: usize = 5;
const NY: usize = 361;
const NX: usize = 720;

fn main() -> anyhow::Result<()> {
    let data_dir = PathBuf::from("data");
    std::fs::create_dir_all(&data_dir)?;

    let nc_path = data_dir.join("bench_era5_0p5deg.nc");
    let zarr_path = data_dir.join("bench_era5_0p5deg.zarr");

    println!(
        "=== ncvi Stage 2 Benchmark (ERA5 0.5 deg global: {}x{}x{}x{} = {} grid points/slice) ===",
        NT,
        NZ,
        NY,
        NX,
        NY * NX
    );

    #[cfg(feature = "netcdf-backend")]
    {
        if !nc_path.exists() {
            println!("Generating realistic chunked+compressed ERA5 NetCDF-4 at {} ...", nc_path.display());
            let t0 = Instant::now();
            generate_era5_netcdf(&nc_path)?;
            let mb = std::fs::metadata(&nc_path)?.len() as f64 / (1024.0 * 1024.0);
            println!("  Generated {:.1} MB in {:.2}s", mb, t0.elapsed().as_secs_f64());
        } else {
            let mb = std::fs::metadata(&nc_path)?.len() as f64 / (1024.0 * 1024.0);
            println!("Using existing NetCDF-4 fixture: {} ({:.1} MB)", nc_path.display(), mb);
        }
        benchmark_backend("NetCDF-4 (ERA5 chunked+deflate)", &nc_path)?;
    }

    #[cfg(feature = "zarr-backend")]
    {
        if !zarr_path.exists() {
            println!("Generating realistic Zarr v3 store at {} ...", zarr_path.display());
            let t0 = Instant::now();
            generate_era5_zarr(&zarr_path)?;
            println!("  Generated Zarr v3 store in {:.2}s", t0.elapsed().as_secs_f64());
        } else {
            println!("Using existing Zarr v3 fixture: {}", zarr_path.display());
        }
        benchmark_backend("Zarr v3 (FilesystemStore)", &zarr_path)?;
    }

    println!("\nTip: Open the generated ERA5 dataset interactively with:");
    println!("  ./target/release/ncvi {}", nc_path.display());
    println!("  ./target/release/ncvi {}", zarr_path.display());
    Ok(())
}

fn benchmark_backend(label: &str, path: &Path) -> anyhow::Result<()> {
    println!("\n--- {label} ---");
    let resolved = ResolvedDescriptor::default();

    let t_open = Instant::now();
    let backend = open_dataset(path, &resolved)?;
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    let storage = Arc::new(CachedStorage::new(backend, 64));
    let meta = storage.metadata();
    println!(
        "  Open metadata: {:.2} ms | y_descending={} | t[0]={:?}",
        open_ms,
        meta.grid.y_is_descending(),
        meta.t_axis.as_ref().and_then(|a| a.format_time_at(0)),
    );

    let t_first = Instant::now();
    let s0 = storage.get_slice_2d(&SliceRequest::new("t2m", 0, 0, 0))?;
    let first_ms = t_first.elapsed().as_secs_f64() * 1000.0;
    println!(
        "  First slice load ({}x{}, nan={:.1}%): {:.2} ms  (open+first = {:.2} ms, target < 200 ms)",
        s0.width,
        s0.height,
        s0.stats.nan_percent(),
        first_ms,
        open_ms + first_ms
    );

    storage.clear_cache();
    let t_cold_scan = Instant::now();
    for t in 0..NT {
        let _ = storage.get_slice_2d(&SliceRequest::new("t2m", t, 0, 0))?;
    }
    let cold_per_slice_ms = t_cold_scan.elapsed().as_secs_f64() * 1000.0 / (NT as f64);
    println!(
        "  Cold sequential scan ({NT} steps): {:.2} ms/slice ({:.0} fps)",
        cold_per_slice_ms,
        1000.0 / cold_per_slice_ms.max(1e-6)
    );

    let t_warm_scan = Instant::now();
    for t in 0..NT {
        let _ = storage.get_slice_2d(&SliceRequest::new("t2m", t, 0, 0))?;
    }
    let warm_per_slice_ms = t_warm_scan.elapsed().as_secs_f64() * 1000.0 / (NT as f64);
    println!(
        "  LRU-warm scan ({NT} steps):        {:.4} ms/slice ({:.0} fps, target >= 60 fps)",
        warm_per_slice_ms,
        1000.0 / warm_per_slice_ms.max(1e-6)
    );

    storage.clear_cache();
    let prefetcher = SlicePrefetcher::spawn(Arc::clone(&storage));
    let _ = storage.get_slice_2d(&SliceRequest::new("t2m", 0, 0, 0))?;
    prefetcher.schedule_time_neighbors(&["t2m".to_string()], 0, NT, 0, 0, 1);
    let wait_start = Instant::now();
    while prefetcher.prefetched_count() < 2 && wait_start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(2));
    }
    let t_pf = Instant::now();
    let _ = storage.get_slice_2d(&SliceRequest::new("t2m", 1, 0, 0))?;
    let pf_ms = t_pf.elapsed().as_secs_f64() * 1000.0;
    println!(
        "  Prefetched next-step read (t=1):  {:.4} ms (cache hits={})",
        pf_ms,
        storage.metrics().hits
    );

    let wind_ast = parse_expr("hypot(u, v)")?;
    let c_ast = parse_expr("t2m - 273.15")?;
    let provider = StorageSliceProvider::new(&storage, 3, 2, 0);
    let _ = eval_expr(&wind_ast, &provider)?;
    let _ = eval_expr(&c_ast, &provider)?;

    let t_expr = Instant::now();
    let iters = 20;
    for _ in 0..iters {
        let _ = eval_expr(&wind_ast, &provider)?;
    }
    let expr_ms = t_expr.elapsed().as_secs_f64() * 1000.0 / (iters as f64);
    println!(
        "  Expr `hypot(u, v)` ({}x{}):     {:.2} ms/eval (target < 50 ms)",
        NX, NY, expr_ms
    );

    Ok(())
}

fn synth_slice(var: &str, t: usize, z: usize) -> Vec<f32> {
    let phase = (t as f32) * 0.25;
    let z_fac = 1.0 + (z as f32) * 0.35;
    let mut out = Vec::with_capacity(NY * NX);
    for j in 0..NY {
        let lat_deg = 90.0 - (j as f32) * 0.5;
        let lat_rad = lat_deg.to_radians();
        for i in 0..NX {
            let lon_deg = (i as f32) * 0.5;
            let lon_rad = lon_deg.to_radians();
            if var == "t2m" && lat_deg < -78.0 {
                out.push(f32::NAN);
                continue;
            }
            let val = match var {
                "t2m" => {
                    let base = 298.0 - 48.0 * lat_rad.sin().abs() - (z as f32) * 10.0;
                    let rossby = 6.5 * (4.0 * lon_rad - phase).sin() * lat_rad.cos().powi(2);
                    base + rossby
                }
                "u" => {
                    let jet = 28.0 * z_fac * (-((lat_deg.abs() - 40.0) / 14.0).powi(2)).exp();
                    jet + 5.0 * (3.0 * lon_rad - phase).cos()
                }
                "v" => 11.0 * z_fac * (4.0 * lon_rad - phase).sin() * lat_rad.cos(),
                _ => 0.0,
            };
            out.push(val);
        }
    }
    out
}

#[cfg(feature = "netcdf-backend")]
fn generate_era5_netcdf(path: &Path) -> anyhow::Result<()> {
    let mut nc = netcdf::create(path)?;
    nc.add_attribute("title", "ERA5-style 0.5 deg Global Benchmark Dataset")?;
    nc.add_dimension("time", NT)?;
    nc.add_dimension("level", NZ)?;
    nc.add_dimension("latitude", NY)?;
    nc.add_dimension("longitude", NX)?;

    let times: Vec<f64> = (0..NT).map(|t| (t as f64) * 6.0).collect();
    let mut t_var = nc.add_variable::<f64>("time", &["time"])?;
    t_var.put_attribute("units", "hours since 2026-07-01 00:00:00")?;
    t_var.put_attribute("calendar", "proleptic_gregorian")?;
    t_var.put_values(&times, ..)?;

    let levels = [1000.0_f64, 850.0, 700.0, 500.0, 250.0];
    let mut z_var = nc.add_variable::<f64>("level", &["level"])?;
    z_var.put_attribute("units", "hPa")?;
    z_var.put_attribute("positive", "down")?;
    z_var.put_values(&levels, ..)?;

    let lats: Vec<f64> = (0..NY).map(|j| 90.0 - (j as f64) * 0.5).collect();
    let mut y_var = nc.add_variable::<f64>("latitude", &["latitude"])?;
    y_var.put_attribute("units", "degrees_north")?;
    y_var.put_values(&lats, ..)?;

    let lons: Vec<f64> = (0..NX).map(|i| (i as f64) * 0.5).collect();
    let mut x_var = nc.add_variable::<f64>("longitude", &["longitude"])?;
    x_var.put_attribute("units", "degrees_east")?;
    x_var.put_values(&lons, ..)?;

    let specs = [
        ("t2m", "2m Air Temperature", "K", 0.01_f64, 270.0_f64),
        ("u", "Zonal Wind", "m s-1", 0.01_f64, 0.0_f64),
        ("v", "Meridional Wind", "m s-1", 0.01_f64, 0.0_f64),
    ];

    for (name, long_name, units, scale, offset) in specs {
        let mut var = nc.add_variable::<i16>(name, &["time", "level", "latitude", "longitude"])?;
        var.set_chunking(&[1, 1, NY, NX])?;
        var.set_compression(1, true)?;
        var.put_attribute("long_name", long_name)?;
        var.put_attribute("units", units)?;
        var.put_attribute("scale_factor", scale)?;
        var.put_attribute("add_offset", offset)?;
        var.put_attribute("missing_value", -32767_i16)?;

        for t in 0..NT {
            for z in 0..NZ {
                let slice = synth_slice(name, t, z);
                let packed: Vec<i16> = slice
                    .iter()
                    .map(|&v| {
                        if !v.is_finite() {
                            -32767_i16
                        } else {
                            (((f64::from(v) - offset) / scale).round())
                                .clamp(-32766.0, 32766.0) as i16
                        }
                    })
                    .collect();
                var.put_values(&packed, (t..t + 1, z..z + 1, 0..NY, 0..NX))?;
            }
        }
    }

    Ok(())
}

#[cfg(feature = "zarr-backend")]
fn generate_era5_zarr(path: &Path) -> anyhow::Result<()> {
    use zarrs::array::{ArrayBuilder, data_type};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;

    std::fs::create_dir_all(path)?;
    let store = Arc::new(FilesystemStore::new(path)?);
    GroupBuilder::new()
        .build(Arc::clone(&store), "/")?
        .store_metadata()?;

    let times: Vec<f64> = (0..NT).map(|t| (t as f64) * 6.0).collect();
    let mut t_attrs = serde_json::Map::new();
    t_attrs.insert("units".into(), "hours since 2026-07-01 00:00:00".into());
    t_attrs.insert("calendar".into(), "proleptic_gregorian".into());
    let t_arr = ArrayBuilder::new(vec![NT as u64], vec![NT as u64], data_type::float64(), 0.0_f64)
        .dimension_names(Some(["time"]))
        .attributes(t_attrs)
        .build(Arc::clone(&store), "/time")?;
    t_arr.store_metadata()?;
    t_arr.store_chunk(&[0], &times)?;

    let levels = vec![1000.0_f64, 850.0, 700.0, 500.0, 250.0];
    let mut z_attrs = serde_json::Map::new();
    z_attrs.insert("units".into(), "hPa".into());
    z_attrs.insert("positive".into(), "down".into());
    let z_arr = ArrayBuilder::new(vec![NZ as u64], vec![NZ as u64], data_type::float64(), 0.0_f64)
        .dimension_names(Some(["level"]))
        .attributes(z_attrs)
        .build(Arc::clone(&store), "/level")?;
    z_arr.store_metadata()?;
    z_arr.store_chunk(&[0], &levels)?;

    let lats: Vec<f64> = (0..NY).map(|j| 90.0 - (j as f64) * 0.5).collect();
    let y_arr = ArrayBuilder::new(vec![NY as u64], vec![NY as u64], data_type::float64(), 0.0_f64)
        .dimension_names(Some(["latitude"]))
        .build(Arc::clone(&store), "/latitude")?;
    y_arr.store_metadata()?;
    y_arr.store_chunk(&[0], &lats)?;

    let lons: Vec<f64> = (0..NX).map(|i| (i as f64) * 0.5).collect();
    let x_arr = ArrayBuilder::new(vec![NX as u64], vec![NX as u64], data_type::float64(), 0.0_f64)
        .dimension_names(Some(["longitude"]))
        .build(Arc::clone(&store), "/longitude")?;
    x_arr.store_metadata()?;
    x_arr.store_chunk(&[0], &lons)?;

    for (name, units) in [("t2m", "K"), ("u", "m s-1"), ("v", "m s-1")] {
        let mut attrs = serde_json::Map::new();
        attrs.insert("units".into(), units.into());
        let arr = ArrayBuilder::new(
            vec![NT as u64, NZ as u64, NY as u64, NX as u64],
            vec![1, 1, NY as u64, NX as u64],
            data_type::float32(),
            f32::NAN,
        )
        .dimension_names(Some(["time", "level", "latitude", "longitude"]))
        .attributes(attrs)
        .build(Arc::clone(&store), &format!("/{name}"))?;
        arr.store_metadata()?;

        for t in 0..NT {
            for z in 0..NZ {
                let slice = synth_slice(name, t, z);
                arr.store_chunk(&[t as u64, z as u64, 0, 0], &slice)?;
            }
        }
    }

    Ok(())
}
