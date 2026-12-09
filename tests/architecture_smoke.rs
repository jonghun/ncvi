use std::path::Path;

use ncvi::app::{compute_active_slice, compute_time_series, compute_xsec};
use ncvi::descriptor::{
    CalendarKind, CliOverrides, DescriptorResolver, GriddesSpec, LogicalAxis, VerticalDirection,
};
use ncvi::expr::{StorageSliceProvider, eval_expr, parse_expr};
use ncvi::renderer::HudSnapshot;
use ncvi::storage::{CachedStorage, InMemoryBackend, SliceRequest};
use ncvi::vim_state::{
    InspectTarget, KeyInput, StateAction, ViewerState, VimMode, build_help_panel, build_info_panel,
    parse_command, parse_command_line,
};

#[test]
fn descriptor_profile_inheritance_and_cli_priority() {
    let sample_overlay = Path::new("examples/sample_overlay.toml");
    let resolver = DescriptorResolver::default();
    let cli = CliOverrides {
        colormap: Some("turbo".to_string()),
        ..Default::default()
    };

    let resolved = resolver
        .resolve(Some(sample_overlay), &cli)
        .expect("resolve sample overlay + wrf_base profile");

    let t_spec = resolved
        .descriptor
        .axes
        .as_ref()
        .and_then(|a| a.t.as_ref())
        .expect("time axis spec");
    assert_eq!(
        t_spec.dim.as_ref().and_then(ncvi::descriptor::DimSpec::primary),
        Some("Time")
    );
    assert_eq!(t_spec.calendar, Some(CalendarKind::Noleap));

    let z_spec = resolved
        .descriptor
        .axes
        .as_ref()
        .and_then(|a| a.z.as_ref())
        .expect("vertical axis spec");
    assert_eq!(z_spec.positive, Some(VerticalDirection::Up));

    let u_var = resolved
        .descriptor
        .variables
        .get("U")
        .expect("U variable override");
    assert_eq!(u_var.stagger_axis, Some(LogicalAxis::X));
    assert_eq!(u_var.missing_value, Some(-9999.0));

    assert_eq!(
        resolved
            .descriptor
            .defaults
            .as_ref()
            .and_then(|d| d.colormap.as_deref()),
        Some("turbo")
    );

    let griddes = resolved.griddes.expect("loaded sample.griddes");
    assert_eq!(griddes.xsize, Some(128));
    assert_eq!(griddes.ysize, Some(96));
    assert_eq!(griddes.gridtype.as_deref(), Some("lonlat"));
}

#[test]
fn lru_cache_and_expr_engine_with_auto_destagger_and_diff() {
    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(32, 24, 3, 6)), 8);

    let s1 = storage
        .get_slice_2d(&SliceRequest::new("t2m", 1, 0, 0))
        .expect("t2m slice");
    let s2 = storage
        .get_slice_2d(&SliceRequest::new("t2m", 1, 0, 0))
        .expect("cached t2m slice");
    assert_eq!(s1.width, 32);
    assert_eq!(s1.height, 24);
    assert_eq!(s1.data[0].to_bits(), s2.data[0].to_bits());
    let metrics = storage.metrics();
    assert_eq!(metrics.misses, 1);
    assert_eq!(metrics.hits, 1);

    let provider = StorageSliceProvider::new(&storage, 2, 1, 0);
    let wind_expr = parse_expr("hypot(u_stag, v10)").expect("parse wind expr");
    let wind = eval_expr(&wind_expr, &provider).expect("eval wind speed");
    assert_eq!((wind.width, wind.height), (32, 24));
    assert!(wind.stats.min >= 0.0);

    let diff_expr = parse_expr("diff(tp)").expect("parse diff(tp)");
    let dtp = eval_expr(&diff_expr, &provider).expect("eval diff(tp)");
    assert!(dtp.stats.min > 0.0);
}

#[test]
fn vim_state_normal_visual_and_command_loop() {
    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(64, 48, 5, 12)), 16);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);

    let start_i = state.cursor.i;
    assert_eq!(state.handle_key(KeyInput::Char('5')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::Redraw);
    assert_eq!(state.cursor.i, start_i + 5);

    assert_eq!(state.handle_key(KeyInput::Char('3')), StateAction::Redraw);
    assert_eq!(
        state.handle_key(KeyInput::Char(']')),
        StateAction::ReloadSlice
    );
    assert_eq!(state.t_index, 3);

    assert_eq!(state.handle_key(KeyInput::Char(':')), StateAction::Redraw);
    assert_eq!(state.mode, VimMode::Command);
    for ch in "sel lev=500".chars() {
        let key = if ch == ' ' {
            KeyInput::Space
        } else {
            KeyInput::Char(ch)
        };
        state.handle_key(key);
    }
    let action = state.handle_key(KeyInput::Enter);
    assert!(matches!(action, StateAction::ExecuteCommands(ref v) if v.len() == 1));
    if let StateAction::ExecuteCommands(cmds) = action {
        let outcome = state.apply_commands(cmds, &meta).expect("apply :sel lev=500");
        assert!(outcome.needs_reload);
    }
    assert_eq!(state.z_index, 3);

    let cmds =
        parse_command_line(":isel x=10:20 y=5:15 | zoom | set cmap=turbo lock").unwrap();
    let outcome = state.apply_commands(cmds, &meta).unwrap();
    assert!(!outcome.needs_reload);
    assert_eq!(state.selection.as_ref().unwrap().count(), 100);
    assert_eq!(state.viewport.i_min, 10);
    assert_eq!(state.viewport.i_max, 19);
    assert_eq!(state.viewport.j_min, 5);
    assert_eq!(state.viewport.j_max, 14);
    assert!(state.scale.locked);

    let q_cmd = parse_command(":set cmap?").unwrap();
    state.apply_command(q_cmd, &meta).unwrap();
    assert_eq!(
        state.status_message.as_ref().unwrap().text,
        "cmap=turbo"
    );

    state.reset_view();
    state.handle_key(KeyInput::Char('v'));
    assert_eq!(state.mode, VimMode::VisualBox);
    state.handle_key(KeyInput::Char('4'));
    state.handle_key(KeyInput::Char('l'));
    state.handle_key(KeyInput::Char('3'));
    state.handle_key(KeyInput::Char('k'));
    state.handle_key(KeyInput::Char('z'));
    assert_eq!(state.mode, VimMode::Normal);
    assert_eq!(state.viewport.i_max - state.viewport.i_min, 4);
    assert_eq!(state.viewport.j_max - state.viewport.j_min, 3);

    let slice = compute_active_slice(&storage, &state).expect("compute slice");
    state.sync_scale_from_slice(&slice);
    let probe = state.probe(&slice, &meta);
    let hud = HudSnapshot::capture(&state, &meta, &slice, probe);
    assert!(hud.format_window_title().contains("t=3/11"));
    assert!(hud.format_window_title().contains("500hPa"));

    assert_eq!(state.aspect_mode, ncvi::vim_state::AspectMode::FitGrid);
    state.handle_key(KeyInput::Char('a'));
    assert_eq!(state.aspect_mode, ncvi::vim_state::AspectMode::FillCanvas);
    let cmd = parse_command(":set aspect=fit").expect("parse :set aspect=fit");
    state.apply_command(cmd, &meta).expect("apply :set aspect=fit");
    assert_eq!(state.aspect_mode, ncvi::vim_state::AspectMode::FitGrid);
}

#[test]
fn griddes_standalone_parse() {
    let spec = GriddesSpec::load(Path::new("examples/sample.griddes")).expect("load griddes");
    let (lon, lat) = spec.regular_lon_lat().expect("regular lon/lat");
    assert_eq!(lon.len(), 128);
    assert_eq!(lat.len(), 96);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn netcdf_backend_roundtrip_lazy_slice_and_masking() {
    let tmp_path = std::env::temp_dir().join(format!(
        "ncvi_test_roundtrip_{}.nc",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp_path);

    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&tmp_path).expect("create netcdf4 file");
        nc.add_dimension("time", 2).unwrap();
        nc.add_dimension("lat", 3).unwrap();
        nc.add_dimension("lon", 4).unwrap();

        let mut lon = nc.add_variable::<f64>("lon", &["lon"]).unwrap();
        lon.put_values(&[126.0, 127.0, 128.0, 129.0], ..).unwrap();

        let mut lat = nc.add_variable::<f64>("lat", &["lat"]).unwrap();
        lat.put_values(&[35.0, 36.0, 37.0], ..).unwrap();

        let mut time = nc.add_variable::<f64>("time", &["time"]).unwrap();
        time.put_values(&[0.0, 6.0], ..).unwrap();

        let mut t2m = nc
            .add_variable::<i16>("t2m", &["time", "lat", "lon"])
            .unwrap();
        t2m.put_attribute("units", "K").unwrap();
        t2m.put_attribute("scale_factor", 0.1_f64).unwrap();
        t2m.put_attribute("add_offset", 273.15_f64).unwrap();
        t2m.put_attribute("missing_value", -9999_i16).unwrap();

        let mut values = vec![100_i16; 2 * 3 * 4];
        values[12 + 4 + 2] = 200;
        values[12] = -9999;
        t2m.put_values(&values, ..).unwrap();
    }

    let resolved = ncvi::descriptor::ResolvedDescriptor::default();
    let backend = ncvi::storage::open_dataset(&tmp_path, &resolved).expect("open netcdf");
    let meta = backend.metadata();
    assert_eq!(meta.grid.lon_lat_at(2, 1), Some((128.0, 36.0)));

    let slice = backend
        .read_slice_2d(&SliceRequest::new("t2m", 1, 0, 0))
        .expect("read t=1 slice");
    assert_eq!((slice.width, slice.height), (4, 3));
    assert!(slice.get(0, 0).unwrap().is_nan());
    assert!((slice.get(2, 1).unwrap() - 293.15).abs() < 1e-3);
    assert_eq!(slice.stats.nan_count, 1);

    let _ = std::fs::remove_file(&tmp_path);
}

#[cfg(feature = "zarr-backend")]
#[test]
fn zarr_backend_roundtrip_lazy_slice_and_overlay() {
    use std::sync::Arc;
    use zarrs::array::{ArrayBuilder, data_type};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;

    let tmp_dir = std::env::temp_dir().join(format!(
        "ncvi_test_roundtrip_{}.zarr",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    {
        let store = Arc::new(FilesystemStore::new(&tmp_dir).expect("create zarr store"));
        GroupBuilder::new()
            .build(Arc::clone(&store), "/")
            .unwrap()
            .store_metadata()
            .unwrap();

        let arr = ArrayBuilder::new(
            vec![2, 3, 4],
            vec![1, 3, 4],
            data_type::float32(),
            f32::NAN,
        )
        .dimension_names(Some(["time", "lat", "lon"]))
        .build(Arc::clone(&store), "/temp")
        .unwrap();
        arr.store_metadata().unwrap();

        let chunk0 = vec![280.0_f32; 12];
        let mut chunk1 = vec![290.0_f32; 12];
        chunk1[0] = -999.0;
        chunk1[5] = 300.15;
        arr.store_chunk(&[0, 0, 0], &chunk0).unwrap();
        arr.store_chunk(&[1, 0, 0], &chunk1).unwrap();
    }

    let mut resolved = ncvi::descriptor::ResolvedDescriptor::default();
    resolved.descriptor.variables.insert(
        "temp".to_string(),
        ncvi::descriptor::VariableOverride {
            missing_value: Some(-999.0),
            add_offset: Some(-273.15),
            units: Some("degC".to_string()),
            ..Default::default()
        },
    );

    let backend = ncvi::storage::open_dataset(&tmp_dir, &resolved).expect("open zarr");
    let slice = backend
        .read_slice_2d(&SliceRequest::new("temp", 1, 0, 0))
        .expect("read zarr slice");
    assert_eq!((slice.width, slice.height), (4, 3));
    assert!(slice.get(0, 0).unwrap().is_nan());
    assert!((slice.get(1, 1).unwrap() - 27.0).abs() < 1e-3);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn metal_wgsl_shader_and_uniform_layout_valid() {
    assert_eq!(
        std::mem::size_of::<ncvi::renderer::ShaderUniforms>() % 16,
        0,
        "WGSL uniform buffer must be 16-byte aligned"
    );

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(target_os = "macos") {
        desc.backends = wgpu::Backends::METAL;
    }
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("Metal/GPU adapter should be available");

    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("ncvi-shader-test-device"),
        ..Default::default()
    }))
    .expect("create GPU device");

    let _module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ncvi-grid-shader-validation"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../src/renderer/shader.wgsl").into()),
    });

    let _ui_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ncvi-ui-shader-validation"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../src/renderer/ui_shader.wgsl").into()),
    });

    let _pt_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ncvi-point-shader-validation"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../src/renderer/point_shader.wgsl").into()),
    });

    let cmap_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-cmap"),
        size: wgpu::Extent3d {
            width: ncvi::renderer::LUT_WIDTH,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let cmap_view = cmap_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let cmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let mut ui = ncvi::renderer::UiOverlayRenderer::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        &cmap_view,
        &cmap_sampler,
        2.0,
    );

    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(64, 48, 5, 12)), 8);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    let slice = compute_active_slice(&storage, &state).unwrap();
    state.sync_scale_from_slice(&slice);
    state.open_text_pane(build_info_panel(
        &InspectTarget::Overview,
        &state,
        &meta,
        Some(&slice),
        storage.metrics(),
    ));
    let probe = state.probe(&slice, &meta);
    let hud = HudSnapshot::capture(&state, &meta, &slice, probe);
    let layout = ncvi::renderer::WindowLayout::compute_with_split(
        2240,
        1560,
        2.0,
        64,
        48,
        state.aspect_mode,
        hud.has_split,
        hud.split_ratio,
    );
    ui.prepare(&device, &_queue, &layout, &hud);

    let mut pt_renderer = ncvi::renderer::PointCloudRenderer::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        &cmap_view,
        &cmap_sampler,
    );
    let pt_storage = CachedStorage::new(
        Box::new(ncvi::storage::InMemoryPointsBackend::new(256, 2, 4)),
        8,
    );
    let pt_meta = pt_storage.metadata().clone();
    let mut pt_state = ViewerState::from_metadata(&pt_meta, None);
    let pt_slice = compute_active_slice(&pt_storage, &pt_state).unwrap();
    pt_state.sync_scale_from_slice(&pt_slice);
    let _ = pt_state.handle_key(KeyInput::Char('v'));
    pt_state.sync_visual_geo_selection(&pt_meta.grid);
    pt_state.move_directional(ncvi::storage::CompassDir::East, 4, &pt_meta.grid);
    pt_state.move_directional(ncvi::storage::CompassDir::South, 4, &pt_meta.grid);
    let pt_probe = pt_state.probe(&pt_slice, &pt_meta);
    let pt_hud = HudSnapshot::capture(&pt_state, &pt_meta, &pt_slice, pt_probe);
    assert!(pt_hud.visual_geo_overlay.is_some());
    ui.prepare(&device, &_queue, &layout, &pt_hud);
    pt_renderer.set_slice(&pt_slice, &pt_meta.grid);
    pt_renderer.prepare(&device, &_queue, &pt_state, 1600.0, 1200.0, 2.0);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn era5_descending_lat_flip_y_modular_lon_and_iso_time() {
    let tmp_path = std::env::temp_dir().join(format!(
        "ncvi_test_era5_{}.nc",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp_path);

    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&tmp_path).expect("create ERA5-style netcdf4");
        nc.add_dimension("time", 4).unwrap();
        nc.add_dimension("latitude", 5).unwrap();
        nc.add_dimension("longitude", 4).unwrap();

        let mut lat = nc.add_variable::<f64>("latitude", &["latitude"]).unwrap();
        lat.put_values(&[90.0, 45.0, 0.0, -45.0, -90.0], ..).unwrap();

        let mut lon = nc.add_variable::<f64>("longitude", &["longitude"]).unwrap();
        lon.put_values(&[0.0, 90.0, 180.0, 270.0], ..).unwrap();

        let mut time = nc.add_variable::<f64>("time", &["time"]).unwrap();
        time.put_attribute("units", "hours since 2026-07-01 00:00:00")
            .unwrap();
        time.put_attribute("calendar", "360_day").unwrap();
        time.put_values(&[0.0, 6.0, 12.0, 18.0], ..).unwrap();

        let mut t2m = nc
            .add_variable::<f32>("t2m", &["time", "latitude", "longitude"])
            .unwrap();
        t2m.put_attribute("units", "K").unwrap();
        t2m.put_values(&vec![285.0_f32; 4 * 5 * 4], ..).unwrap();
    }

    let resolved = ncvi::descriptor::ResolvedDescriptor::default();
    let backend = ncvi::storage::open_dataset(&tmp_path, &resolved).expect("open ERA5 nc");
    let meta = backend.metadata();
    assert!(meta.grid.y_is_descending());

    let mut state = ViewerState::from_metadata(meta, None);
    assert!(state.y_descending);

    let uniforms = ncvi::renderer::ShaderUniforms::from_state(&state, 800, 600);
    assert_eq!(uniforms.surface_info[2], 1.0);

    let lat_before = meta.grid.lon_lat_at(state.cursor.i, state.cursor.j).unwrap().1;
    state.handle_key(KeyInput::Char('k'));
    let lat_after_k = meta.grid.lon_lat_at(state.cursor.i, state.cursor.j).unwrap().1;
    assert!(lat_after_k > lat_before);

    state.handle_key(KeyInput::Char('j'));
    let lat_after_j = meta.grid.lon_lat_at(state.cursor.i, state.cursor.j).unwrap().1;
    assert_eq!(lat_after_j, lat_before);

    let pt_cmd = parse_command(":sel lon=-90 lat=45").unwrap();
    state.apply_command(pt_cmd, meta).unwrap();
    assert_eq!(
        meta.grid.lon_lat_at(state.cursor.i, state.cursor.j),
        Some((270.0, 45.0))
    );

    let t_cmd = parse_command(":sel time=2026-07-01T12:00").unwrap();
    assert!(state.apply_command(t_cmd, meta).unwrap().needs_reload);
    assert_eq!(state.t_index, 2);
    assert_eq!(
        meta.t_axis.as_ref().unwrap().format_time_at(state.t_index).as_deref(),
        Some("2026-07-01 12:00")
    );

    let _ = std::fs::remove_file(&tmp_path);
}

#[test]
fn unstructured_point_domain_selection_and_info_help_namespaces() {
    use ncvi::storage::{CompassDir, PointRef, SpatialDomain};

    let domain = SpatialDomain::Unstructured1D {
        lon: vec![126.97, 129.07, 127.38, 126.53, 128.60],
        lat: vec![37.56, 35.17, 36.35, 33.49, 35.87],
        ids: Some(vec![
            "Seoul".into(),
            "Busan".into(),
            "Daejeon".into(),
            "Jeju".into(),
            "Daegu".into(),
        ]),
    };

    let pts = domain.select_points_in_lonlat(Some((126.0, 130.0)), Some((33.0, 36.5)));
    assert_eq!(pts, vec![1, 2, 3, 4]);

    let south = domain.step_directional(PointRef::Point(0), CompassDir::South);
    assert_eq!(south, PointRef::Point(2));
    assert_eq!(domain.point_id_of(south), Some("Daejeon"));

    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(32, 24, 3, 6)), 8);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    let slice = compute_active_slice(&storage, &state).unwrap();

    let sel_cmd = parse_command(":sel lon=124..132 lat=33..40").unwrap();
    state.apply_command(sel_cmd, &meta).unwrap();
    assert!(state.selection.is_some());
    assert_eq!(state.viewport, ncvi::vim_state::GridBox::full(32, 24));

    let sel_info = build_info_panel(
        &InspectTarget::Special("sel".to_string()),
        &state,
        &meta,
        Some(&slice),
        storage.metrics(),
    );
    assert!(sel_info.lines.iter().any(|l| l.contains("Stats:")));

    let var_help = build_help_panel(&InspectTarget::Auto("t2m".to_string()), &meta);
    assert!(var_help.lines.iter().any(|l| l.contains("Air Temperature")));

    let cmd_help = build_help_panel(&InspectTarget::Auto("isel".to_string()), &meta);
    assert!(cmd_help.lines.iter().any(|l| l.contains("half-open")));
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn unstructured_netcdf_ncol_roundtrip_sel_zoom_and_expr() {
    let tmp_path = std::env::temp_dir().join(format!(
        "ncvi_test_unstructured_{}.nc",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp_path);

    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&tmp_path).expect("create unstructured ncol netcdf4");
        nc.add_dimension("time", 2).unwrap();
        nc.add_dimension("ncol", 5).unwrap();

        let mut t = nc.add_variable::<f64>("time", &["time"]).unwrap();
        t.put_attribute("units", "hours since 2026-07-01 00:00:00").unwrap();
        t.put_values(&[0.0, 6.0], ..).unwrap();

        let mut lon = nc.add_variable::<f64>("lon", &["ncol"]).unwrap();
        lon.put_values(&[126.97, 129.07, 127.38, 126.53, 128.60], ..).unwrap();
        let mut lat = nc.add_variable::<f64>("lat", &["ncol"]).unwrap();
        lat.put_values(&[37.56, 35.17, 36.35, 33.49, 35.87], ..).unwrap();

        let mut u = nc.add_variable::<f32>("u", &["time", "ncol"]).unwrap();
        u.put_attribute("units", "m s-1").unwrap();
        u.put_values(&[3.0_f32; 10], ..).unwrap();

        let mut v = nc.add_variable::<f32>("v", &["time", "ncol"]).unwrap();
        v.put_attribute("units", "m s-1").unwrap();
        v.put_values(&[4.0_f32; 10], ..).unwrap();
    }

    let resolved = ncvi::descriptor::ResolvedDescriptor::default();
    let backend = ncvi::storage::open_dataset(&tmp_path, &resolved).expect("open unstructured nc");
    let storage = CachedStorage::new(backend, 8);
    let meta = storage.metadata().clone();
    assert!(meta.grid.is_unstructured());
    assert_eq!(meta.grid.point_count(), 5);
    assert_eq!(meta.plottable_variable_names(), vec!["u", "v"]);

    let mut state = ViewerState::from_metadata(&meta, None);
    let cmds =
        parse_command_line(":sel lon=126..130 lat=34..37 | zoom | d hypot(u, v)").unwrap();
    let outcome = state.apply_commands(cmds, &meta).unwrap();
    assert!(outcome.needs_reload);
    assert_eq!(state.selection.as_ref().unwrap().count(), 3);
    assert!(state.geo_viewport.unwrap().lat_min < 35.17);

    let slice = compute_active_slice(&storage, &state).unwrap();
    assert_eq!((slice.width, slice.height), (5, 1));
    assert!((slice.get(0, 0).unwrap() - 5.0).abs() < 1e-4);

    let _ = std::fs::remove_file(&tmp_path);
}

#[cfg(feature = "zarr-backend")]
#[test]
fn unstructured_zarr_station_roundtrip() {
    use std::sync::Arc;
    use zarrs::array::{ArrayBuilder, data_type};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;

    let tmp_dir = std::env::temp_dir().join(format!(
        "ncvi_test_unstructured_{}.zarr",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    {
        let store = Arc::new(FilesystemStore::new(&tmp_dir).unwrap());
        GroupBuilder::new()
            .build(Arc::clone(&store), "/")
            .unwrap()
            .store_metadata()
            .unwrap();

        let lon = ArrayBuilder::new(vec![4], vec![4], data_type::float64(), 0.0_f64)
            .dimension_names(Some(["station"]))
            .build(Arc::clone(&store), "/lon")
            .unwrap();
        lon.store_metadata().unwrap();
        lon.store_chunk(&[0], &[126.97_f64, 129.07, 127.38, 126.53])
            .unwrap();

        let lat = ArrayBuilder::new(vec![4], vec![4], data_type::float64(), 0.0_f64)
            .dimension_names(Some(["station"]))
            .build(Arc::clone(&store), "/lat")
            .unwrap();
        lat.store_metadata().unwrap();
        lat.store_chunk(&[0], &[37.56_f64, 35.17, 36.35, 33.49])
            .unwrap();

        let t2m = ArrayBuilder::new(vec![2, 4], vec![1, 4], data_type::float32(), f32::NAN)
            .dimension_names(Some(["time", "station"]))
            .build(Arc::clone(&store), "/t2m")
            .unwrap();
        t2m.store_metadata().unwrap();
        t2m.store_chunk(&[0, 0], &[290.0_f32, 293.0, 291.5, f32::NAN])
            .unwrap();
        t2m.store_chunk(&[1, 0], &[291.0_f32, 294.0, 292.5, 296.0])
            .unwrap();
    }

    let resolved = ncvi::descriptor::ResolvedDescriptor::default();
    let backend = ncvi::storage::open_dataset(&tmp_dir, &resolved).expect("open unstructured zarr");
    let meta = backend.metadata();
    assert!(meta.grid.is_unstructured());
    assert_eq!(meta.plottable_variable_names(), vec!["t2m"]);
    let slice = backend
        .read_slice_2d(&SliceRequest::new("t2m", 0, 0, 0))
        .unwrap();
    assert_eq!((slice.width, slice.height), (4, 1));
    assert!(slice.get(3, 0).unwrap().is_nan());
    assert!((slice.get(1, 0).unwrap() - 293.0).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn background_prefetcher_warms_lru_cache_for_neighbors() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let storage = Arc::new(CachedStorage::new(
        Box::new(InMemoryBackend::new(32, 24, 2, 10)),
        32,
    ));
    let prefetcher = ncvi::storage::SlicePrefetcher::spawn(Arc::clone(&storage));

    prefetcher.schedule_time_neighbors(&["t2m".to_string(), "u10".to_string()], 2, 10, 0, 0, 1);

    let deadline = Instant::now() + Duration::from_secs(2);
    while prefetcher.prefetched_count() < 6 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        prefetcher.prefetched_count() >= 6,
        "expected 6 neighbor slices prefetched, got {}",
        prefetcher.prefetched_count()
    );

    let misses_before = storage.metrics().misses;
    let _ = storage.get_slice_2d(&SliceRequest::new("t2m", 3, 0, 0)).unwrap();
    let _ = storage.get_slice_2d(&SliceRequest::new("u10", 3, 0, 0)).unwrap();
    let metrics_after = storage.metrics();
    assert_eq!(metrics_after.misses, misses_before);
    assert!(metrics_after.hits >= 2);
}

#[test]
fn unstructured_visual_box_directional_rubberband_zoom_and_gpu() {
    use ncvi::storage::{CompassDir, GeoJumpTarget, InMemoryPointsBackend, PointRef};

    let storage = CachedStorage::new(Box::new(InMemoryPointsBackend::demo()), 8);
    let meta = storage.metadata().clone();
    let grid = meta.grid.clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    let slice = compute_active_slice(&storage, &state).unwrap();
    state.sync_scale_from_slice(&slice);

    let (start_lon, start_lat) = grid.lon_lat_of(PointRef::Point(state.cursor.i)).unwrap();

    assert_eq!(state.handle_key(KeyInput::Char('V')), StateAction::SyncVisualLine);
    assert_eq!(state.mode, VimMode::VisualLine);
    assert_eq!(state.handle_key(KeyInput::Escape), StateAction::Redraw);
    assert_eq!(state.mode, VimMode::Normal);

    assert_eq!(state.handle_key(KeyInput::Char('v')), StateAction::SyncVisualBox);
    assert_eq!(state.mode, VimMode::VisualBox);
    state.sync_visual_geo_selection(&grid);
    assert!(state.visual_geo_box.is_some());
    assert_eq!(state.visual_selection.as_ref().unwrap().count(), 1);

    assert_eq!(state.handle_key(KeyInput::Char('1')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('0')), StateAction::Redraw);
    assert_eq!(
        state.handle_key(KeyInput::Char('l')),
        StateAction::MoveDirectional {
            dir: CompassDir::East,
            count: 10
        }
    );
    state.move_directional(CompassDir::East, 10, &grid);
    let (east_lon, east_lat) = grid.lon_lat_of(PointRef::Point(state.cursor.i)).unwrap();
    assert!(east_lon > start_lon + 0.5, "10l should advance clearly east: {start_lon} -> {east_lon}");
    assert!(
        (east_lat - start_lat).abs() < (east_lon - start_lon),
        "directional cone should stay predominantly eastward"
    );

    assert_eq!(state.handle_key(KeyInput::Char('1')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('0')), StateAction::Redraw);
    assert_eq!(
        state.handle_key(KeyInput::Char('j')),
        StateAction::MoveDirectional {
            dir: CompassDir::South,
            count: 10
        }
    );
    state.move_directional(CompassDir::South, 10, &grid);
    let (se_lon, se_lat) = grid.lon_lat_of(PointRef::Point(state.cursor.i)).unwrap();
    assert!(se_lat < east_lat - 0.5, "10j should advance clearly south");

    let live_box = state.visual_geo_box.expect("live geographic rubber-band box");
    let live_count = state.visual_selection.as_ref().unwrap().count();
    assert!(live_count > 10, "expected >10 points inside geographic box, got {live_count}");
    assert!((live_box.lon_min - start_lon.min(se_lon)).abs() < 1e-6);
    assert!((live_box.lat_min - start_lat.min(se_lat)).abs() < 1e-6);

    let probe = state.probe(&slice, &meta);
    let hud = HudSnapshot::capture(&state, &meta, &slice, probe);
    assert!(hud.visual_geo_overlay.is_some());
    assert!(
        hud.selection_summary
            .as_deref()
            .is_some_and(|s| s.starts_with(&format!("SEL {live_count}pts")))
    );

    let anchor_before = state.visual_anchor.unwrap();
    let cursor_before = state.cursor;
    assert_eq!(state.handle_key(KeyInput::Char('o')), StateAction::SyncVisualBox);
    assert_eq!(state.cursor, anchor_before);
    assert_eq!(state.visual_anchor, Some(cursor_before));
    state.sync_visual_geo_selection(&grid);
    assert_eq!(state.visual_selection.as_ref().unwrap().count(), live_count);

    assert_eq!(state.handle_key(KeyInput::Escape), StateAction::Redraw);
    assert_eq!(state.mode, VimMode::Normal);
    assert!(state.visual_geo_box.is_none());
    assert!(state.visual_selection.is_none());
    assert!(state.selection.is_none());

    assert_eq!(state.handle_key(KeyInput::Char('v')), StateAction::SyncVisualBox);
    state.sync_visual_geo_selection(&grid);
    state.move_directional(CompassDir::East, 8, &grid);
    state.move_directional(CompassDir::South, 8, &grid);
    assert_eq!(
        state.handle_key(KeyInput::Enter),
        StateAction::CommitVisualBox { zoom: false }
    );
    state.commit_visual_box(Some(&grid), false);
    assert_eq!(state.mode, VimMode::Normal);
    assert!(state.visual_geo_box.is_none());
    let committed_count = state.selection.as_ref().expect("committed selection").count();
    assert!(committed_count > 5);

    assert_eq!(state.handle_key(KeyInput::Char('v')), StateAction::SyncVisualBox);
    state.sync_visual_geo_selection(&grid);
    state.move_directional(CompassDir::West, 6, &grid);
    state.move_directional(CompassDir::North, 6, &grid);
    assert_eq!(
        state.handle_key(KeyInput::Char('z')),
        StateAction::CommitVisualBox { zoom: true }
    );
    let full_lon_span = {
        let fb = state.full_geo_bounds.unwrap();
        fb.lon_max - fb.lon_min
    };
    state.commit_visual_box(Some(&grid), true);
    let zoomed = state.geo_viewport.unwrap();
    assert!(
        (zoomed.lon_max - zoomed.lon_min) < full_lon_span * 0.6,
        "visual `z` should meaningfully zoom geo_viewport"
    );

    assert_eq!(
        state.handle_key(KeyInput::Char('M')),
        StateAction::JumpGeoTarget(GeoJumpTarget::Center)
    );
    state.jump_geo_target(GeoJumpTarget::Center, &grid);
    let (mid_lon, mid_lat) = grid.lon_lat_of(PointRef::Point(state.cursor.i)).unwrap();
    assert!(mid_lon >= zoomed.lon_min && mid_lon <= zoomed.lon_max);
    assert!(mid_lat >= zoomed.lat_min && mid_lat <= zoomed.lat_max);
}

#[test]
fn split_views_ts_and_xsec_on_grids_points_exprs_and_metal_gpu() {
    use ncvi::storage::InMemoryPointsBackend;
    use ncvi::vim_state::SecondaryPane;

    let grid_storage = CachedStorage::new(Box::new(InMemoryBackend::new(32, 24, 5, 12)), 64);
    let grid_meta = grid_storage.metadata().clone();
    let mut gstate = ViewerState::from_metadata(&grid_meta, None);
    let cmds = parse_command_line(":sel lon=122..134 lat=32..40 | d hypot(u10, v10) | ts").unwrap();
    let outcome = gstate.apply_commands(cmds, &grid_meta).unwrap();
    assert!(outcome.needs_reload);
    assert!(outcome.split_refresh);
    assert_eq!(gstate.layout.secondary(), Some(&SecondaryPane::TimeSeries));

    let gslice = compute_active_slice(&grid_storage, &gstate).unwrap();
    gstate.sync_scale_from_slice(&gslice);
    let ts = compute_time_series(&grid_storage, &gstate).unwrap();
    assert_eq!(ts.mean.len(), 12);
    assert!(ts.point_count > 10);
    assert!(ts.band_min.is_some() && ts.band_max.is_some());
    assert!(ts.overall_mean.is_finite() && ts.overall_mean > 0.0);
    for ((&lo, &mu), &hi) in ts
        .band_min
        .as_ref()
        .unwrap()
        .iter()
        .zip(ts.mean.iter())
        .zip(ts.band_max.as_ref().unwrap().iter())
    {
        assert!(lo <= mu + 1e-4 && mu <= hi + 1e-4);
    }
    gstate.time_series = Some(ts);

    let xcmd = parse_command(":xsec").unwrap();
    let xout = gstate.apply_command(xcmd, &grid_meta).unwrap();
    assert!(xout.split_refresh);
    let xsec_zonal =
        compute_xsec(&grid_storage, &gstate, &ncvi::vim_state::XSecSpec::zonal()).unwrap();
    assert_eq!((xsec_zonal.slice.width, xsec_zonal.slice.height), (32, 5));
    assert!(!xsec_zonal.flip_z);
    assert_eq!(xsec_zonal.x_axis_label, "lon");

    let xsec_merid =
        compute_xsec(&grid_storage, &gstate, &ncvi::vim_state::XSecSpec::meridional()).unwrap();
    assert_eq!((xsec_merid.slice.width, xsec_merid.slice.height), (24, 5));
    assert_eq!(xsec_merid.x_axis_label, "lat");

    assert!(gstate.apply_command(parse_command(":only").unwrap(), &grid_meta).is_err());
    let close_cmd = parse_command(":close").unwrap();
    gstate.apply_command(close_cmd, &grid_meta).unwrap();
    assert!(!gstate.layout.is_split());
    assert!(gstate.time_series.is_none());
    assert!(gstate.xsec.is_none());

    let pt_storage = CachedStorage::new(Box::new(InMemoryPointsBackend::new(512, 5, 10)), 64);
    let pt_meta = pt_storage.metadata().clone();
    let mut pstate = ViewerState::from_metadata(&pt_meta, None);
    let pcmds = parse_command_line(":sel lon=125..131 lat=33..39 | ts").unwrap();
    pstate.apply_commands(pcmds, &pt_meta).unwrap();
    let pts_ts = compute_time_series(&pt_storage, &pstate).unwrap();
    assert_eq!(pts_ts.mean.len(), 10);
    assert!(pts_ts.point_count > 5);
    assert!(pts_ts.band_min.is_some());

    let pts_xsec =
        compute_xsec(&pt_storage, &pstate, &ncvi::vim_state::XSecSpec::zonal()).unwrap();
    assert_eq!(pts_xsec.slice.height, 5);
    assert_eq!(pts_xsec.interp_label, "bilinear");
    assert!(pts_xsec.slice.width >= 32);
    assert!(pts_xsec.x_coords.windows(2).all(|w| w[0] <= w[1]));
    assert!(pts_xsec.transect_geo_line.is_some());

    let instance = wgpu::Instance::default();
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    })) else {
        return;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("ncvi-split-test-device"),
        ..Default::default()
    }))
    .expect("request test Metal device");
    let cmap_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-cmap"),
        size: wgpu::Extent3d {
            width: 256,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let cmap_view = cmap_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let cmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let mut ui = ncvi::renderer::UiOverlayRenderer::new(
        &device,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        &cmap_view,
        &cmap_sampler,
        2.0,
    );

    pstate.time_series = Some(pts_ts);
    pstate.ts_viewport = Some((1, 8));
    pstate.ts_selection = Some((2, 6));
    let pslice = compute_active_slice(&pt_storage, &pstate).unwrap();
    pstate.sync_scale_from_slice(&pslice);
    let phud = HudSnapshot::capture(&pstate, &pt_meta, &pslice, pstate.probe(&pslice, &pt_meta));
    assert!(phud.has_split && phud.time_series.is_some());
    let split_layout = ncvi::renderer::WindowLayout::compute_with_split(
        2240,
        1560,
        2.0,
        128,
        96,
        pstate.aspect_mode,
        phud.has_split,
        phud.split_ratio,
    );
    ui.prepare(&device, &queue, &split_layout, &phud);

    pstate.time_series = None;
    pstate.layout = ncvi::vim_state::SplitLayout::HorizontalSplit {
        secondary: SecondaryPane::VerticalXSec {
            spec: ncvi::vim_state::XSecSpec::zonal(),
        },
    };
    pstate.set_xsec_data(Some(pts_xsec));
    let xhud = HudSnapshot::capture(&pstate, &pt_meta, &pslice, pstate.probe(&pslice, &pt_meta));
    assert!(xhud.has_split && xhud.xsec_info.is_some() && xhud.map_transect.is_some());
    ui.prepare(&device, &queue, &split_layout, &xhud);
}

#[test]
fn interactive_split_focus_ts_scrub_visual_time_zoom_and_xsec_navigation() {
    use ncvi::storage::InMemoryPointsBackend;
    use ncvi::vim_state::FocusedPane;

    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(32, 24, 5, 24)), 64);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);

    state.apply_command(parse_command(":ts").unwrap(), &meta).unwrap();
    assert_eq!(state.focused_pane, FocusedPane::Secondary);
    state.time_series = Some(compute_time_series(&storage, &state).unwrap());

    assert_eq!(state.handle_key(KeyInput::Char('5')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 5);

    assert_eq!(state.handle_key(KeyInput::Char('$')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 23);
    assert_eq!(state.handle_key(KeyInput::Char('0')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 0);
    assert_eq!(state.handle_key(KeyInput::Char('M')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 11);

    assert_eq!(state.handle_key(KeyInput::Char('k')), StateAction::ReloadSlice);
    assert_eq!(state.z_index, 1);
    assert_eq!(state.handle_key(KeyInput::Char('j')), StateAction::ReloadSlice);
    assert_eq!(state.z_index, 0);

    assert_eq!(state.handle_key(KeyInput::Char('v')), StateAction::Redraw);
    assert_eq!(state.mode, VimMode::VisualTime);
    assert_eq!(state.handle_key(KeyInput::Char('6')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::ReloadSlice);
    assert_eq!(state.active_ts_selection(), Some((11, 17)));

    assert_eq!(state.handle_key(KeyInput::Char('o')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 11);
    assert_eq!(state.active_ts_selection(), Some((11, 17)));

    assert_eq!(state.handle_key(KeyInput::Char('z')), StateAction::Redraw);
    assert_eq!(state.mode, VimMode::Normal);
    assert_eq!(state.ts_viewport, Some((11, 17)));
    assert_eq!(state.ts_selection, Some((11, 17)));

    state.playing = true;
    state.t_index = 17;
    assert!(state.advance_playback_frame());
    assert_eq!(state.t_index, 11);
    state.playing = false;

    assert_eq!(state.handle_key(KeyInput::Tab), StateAction::Redraw);
    assert_eq!(state.focused_pane, FocusedPane::PrimaryMap);
    assert_eq!(state.handle_key(KeyInput::CtrlW), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('j')), StateAction::Redraw);
    assert_eq!(state.focused_pane, FocusedPane::Secondary);
    let ratio_before = state.split_ratio;
    assert_eq!(state.handle_key(KeyInput::CtrlW), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('+')), StateAction::Redraw);
    assert!(state.split_ratio < ratio_before, "growing bottom pane decreases top split_ratio");

    assert_eq!(state.handle_key(KeyInput::CtrlW), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('o')), StateAction::Redraw);
    assert!(state.layout.is_split());
    assert_eq!(state.handle_key(KeyInput::CtrlW), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('c')), StateAction::Redraw);
    assert!(!state.layout.is_split());
    assert_eq!(state.focused_pane, FocusedPane::PrimaryMap);

    let pt_storage = CachedStorage::new(Box::new(InMemoryPointsBackend::new(256, 5, 6)), 64);
    let pt_meta = pt_storage.metadata().clone();
    let mut pstate = ViewerState::from_metadata(&pt_meta, None);
    pstate.apply_command(parse_command(":xsec").unwrap(), &pt_meta).unwrap();
    assert_eq!(pstate.focused_pane, FocusedPane::Secondary);
    let xsec = compute_xsec(&pt_storage, &pstate, &ncvi::vim_state::XSecSpec::zonal()).unwrap();
    let refs = xsec.transect_refs.as_ref().unwrap();
    let expected_first_pt = match refs[0].unwrap() {
        ncvi::storage::PointRef::Point(idx) => idx,
        _ => panic!("expected PointRef::Point"),
    };
    let expected_second_pt = match refs[1].unwrap() {
        ncvi::storage::PointRef::Point(idx) => idx,
        _ => panic!("expected PointRef::Point"),
    };
    pstate.set_xsec_data(Some(xsec));

    assert_eq!(pstate.handle_key(KeyInput::Char('0')), StateAction::Redraw);
    assert_eq!(pstate.cursor.i, expected_first_pt);
    assert_eq!(pstate.handle_key(KeyInput::Char('l')), StateAction::Redraw);
    assert_eq!(pstate.cursor.i, expected_second_pt);
    assert_eq!(pstate.handle_key(KeyInput::Char('g')), StateAction::Redraw);
    assert_eq!(pstate.handle_key(KeyInput::Char('g')), StateAction::ReloadSlice);
    assert_eq!(pstate.z_index, 4);
    assert_eq!(pstate.handle_key(KeyInput::Char('G')), StateAction::ReloadSlice);
    assert_eq!(pstate.z_index, 0);
}

#[test]
fn xsec_interpolation_oblique_multidim_timeheight_hovmoller_and_diagonal_v() {
    use ncvi::storage::{InMemoryPointsBackend, InterpMethod, Slice2D, SpatialDomain};
    use ncvi::vim_state::{Command, XSecXAxisKind};

    let lons = vec![120.0, 122.0, 124.0, 126.0, 128.0];
    let lats = vec![30.0, 32.0, 34.0, 36.0, 38.0];
    let reg = SpatialDomain::Regular2D {
        lon: lons.clone(),
        lat: lats.clone(),
    };
    let mut linear_data = Vec::new();
    for &la in &lats {
        for &lo in &lons {
            linear_data.push((2.0 * lo + 3.0 * la) as f32);
        }
    }
    let lin_slice = Slice2D::new(5, 5, linear_data);
    let expected = (2.0 * 123.3 + 3.0 * 34.7) as f32;
    let v_bilin = reg.sample_slice(&lin_slice, 123.3, 34.7, InterpMethod::Bilinear, None);
    let v_bicub = reg.sample_slice(&lin_slice, 123.3, 34.7, InterpMethod::Bicubic, None);
    let v_near = reg.sample_slice(&lin_slice, 123.3, 34.7, InterpMethod::Nearest, None);
    assert!((v_bilin - expected).abs() < 1e-3, "bilinear={v_bilin} expected={expected}");
    assert!((v_bicub - expected).abs() < 1e-3, "bicubic={v_bicub} expected={expected}");
    assert!((v_near - (2.0 * 124.0 + 3.0 * 34.0) as f32).abs() < 1e-3);

    let udom = SpatialDomain::Unstructured1D {
        lon: vec![126.0, 130.0, 128.0, 126.0, 130.0],
        lat: vec![34.0, 34.0, 38.0, 38.0, 38.0],
        ids: None,
    };
    let udata: Vec<f32> = [
        (126.0, 34.0),
        (130.0, 34.0),
        (128.0, 38.0),
        (126.0, 38.0),
        (130.0, 38.0),
    ]
    .iter()
    .map(|&(lo, la)| (2.0 * lo + 3.0 * la) as f32)
    .collect();
    let uslice = Slice2D::new(5, 1, udata);
    let u_bilin = udom.sample_slice(&uslice, 128.0, 35.5, InterpMethod::Bilinear, None);
    let u_exp = (2.0 * 128.0 + 3.0 * 35.5) as f32;
    assert!((u_bilin - u_exp).abs() < 1e-3, "unstructured barycentric={u_bilin} expected={u_exp}");
    assert!(udom
        .sample_slice(&uslice, 140.0, 45.0, InterpMethod::Bilinear, Some(1.0))
        .is_nan());

    assert!(parse_command(":xsec 126.5,33.5..129.5,38.0").is_err());

    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(40, 30, 5, 12)), 64);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    assert_eq!(state.interp_method, InterpMethod::Bilinear);

    let Command::XSec(sw_ne_spec) =
        parse_command(":xsec lon=120..136 lat=30..42 n=64").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let sw_ne = compute_xsec(&storage, &state, &sw_ne_spec).unwrap();
    assert_eq!((sw_ne.slice.width, sw_ne.slice.height), (64, 5));
    assert_eq!(sw_ne.interp_label, "bilinear");
    assert_eq!(sw_ne.x_axis_kind, XSecXAxisKind::DistanceKm);
    assert!(sw_ne.x_coords[0].abs() < 1e-6);
    assert!(*sw_ne.x_coords.last().unwrap() > 1500.0);
    assert_eq!(sw_ne.transect_geo_line, Some(((120.0, 30.0), (136.0, 42.0))));

    let Command::XSec(nw_se_spec) =
        parse_command(":xsec lon=120..136 lat=42..30 n=48 interp=bicubic").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let nw_se = compute_xsec(&storage, &state, &nw_se_spec).unwrap();
    assert_eq!((nw_se.slice.width, nw_se.slice.height), (48, 5));
    assert_eq!(nw_se.interp_label, "bicubic");
    assert_eq!(nw_se.transect_geo_line, Some(((120.0, 42.0), (136.0, 30.0))));

    state
        .apply_command(parse_command(":set interp=bicubic").unwrap(), &meta)
        .unwrap();
    assert_eq!(state.interp_method, InterpMethod::Bicubic);

    let Command::XSec(th_spec) = parse_command(":xsec time=..").unwrap() else {
        panic!("expected Command::XSec");
    };
    let th = compute_xsec(&storage, &state, &th_spec).unwrap();
    assert_eq!((th.slice.width, th.slice.height), (12, 5));
    assert_eq!(th.x_axis_kind, XSecXAxisKind::Time);
    assert!(th.x_labels.is_some());
    assert_eq!(th.time_indices.as_ref().unwrap().len(), 12);
    state.apply_command(Command::XSec(th_spec), &meta).unwrap();
    state.set_xsec_data(Some(th));
    assert_eq!(state.handle_key(KeyInput::Char('3')), StateAction::Redraw);
    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, 3);

    let Command::XSec(hov_spec) =
        parse_command(":xsec v=t lon=120..136 lat=36 n=40").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let hov = compute_xsec(&storage, &state, &hov_spec).unwrap();
    assert_eq!(hov.vertical_axis, LogicalAxis::T);
    assert_eq!((hov.slice.width, hov.slice.height), (40, 12));
    assert!(hov.y_labels.is_some());
    state.apply_command(Command::XSec(hov_spec), &meta).unwrap();
    state.set_xsec_data(Some(hov));
    let t_before = state.t_index;
    assert_eq!(state.handle_key(KeyInput::Char('k')), StateAction::ReloadSlice);
    assert_eq!(state.t_index, t_before + 1);

    let Command::XSec(track_spec) =
        parse_command(":xsec lon=120..136 lat=30..42 time=.. n=24").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let track = compute_xsec(&storage, &state, &track_spec).unwrap();
    assert_eq!((track.slice.width, track.slice.height), (24, 5));
    assert_eq!(track.time_indices.as_ref().unwrap().len(), 24);
    assert_eq!(track.time_indices.as_ref().unwrap()[0], 0);
    assert_eq!(track.time_indices.as_ref().unwrap()[23], 11);

    let pt_storage = CachedStorage::new(Box::new(InMemoryPointsBackend::new(512, 5, 6)), 64);
    let pt_meta = pt_storage.metadata().clone();
    let mut pstate = ViewerState::from_metadata(&pt_meta, None);
    let pslice = compute_active_slice(&pt_storage, &pstate).unwrap();
    assert_eq!(pstate.handle_key(KeyInput::Char('V')), StateAction::SyncVisualLine);
    pstate.sync_visual_line(&pt_meta.grid);
    pstate.move_directional(ncvi::storage::CompassDir::East, 8, &pt_meta.grid);
    pstate.move_directional(ncvi::storage::CompassDir::South, 8, &pt_meta.grid);
    let live_hud = HudSnapshot::capture(&pstate, &pt_meta, &pslice, pstate.probe(&pslice, &pt_meta));
    assert!(live_hud.map_transect.is_some_and(|t| t.is_live_drag));

    let committed_spec = pstate.commit_visual_line(&pt_meta.grid);
    assert_eq!(committed_spec.axes.len(), 2);
    let diag_xsec = compute_xsec(&pt_storage, &pstate, &committed_spec).unwrap();
    assert_eq!(diag_xsec.interp_label, "bilinear");
    assert_eq!(diag_xsec.x_axis_kind, XSecXAxisKind::DistanceKm);
    assert_eq!(diag_xsec.slice.height, 5);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn multifile_netcdf_cf_origin_normalization_dedup_gap_ts_and_xsec() {
    use ncvi::descriptor::{DatasetSection, DuplicateTimePolicy, ResolvedDescriptor};
    use ncvi::storage::open_datasets;
    use ncvi::vim_state::Command;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_multifile_nc_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let write_day_nc = |path: &Path, units: &str, times: &[f64], base_val: f32, nlon: usize| {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(path).expect("create netcdf4 file");
        nc.add_dimension("time", times.len()).unwrap();
        nc.add_dimension("lev", 2).unwrap();
        nc.add_dimension("lat", 3).unwrap();
        nc.add_dimension("lon", nlon).unwrap();

        let lons: Vec<f64> = (0..nlon).map(|i| 126.0 + i as f64).collect();
        let mut lon = nc.add_variable::<f64>("lon", &["lon"]).unwrap();
        lon.put_values(&lons, ..).unwrap();

        let mut lat = nc.add_variable::<f64>("lat", &["lat"]).unwrap();
        lat.put_values(&[35.0, 36.0, 37.0], ..).unwrap();

        let mut lev = nc.add_variable::<f64>("lev", &["lev"]).unwrap();
        lev.put_attribute("units", "hPa").unwrap();
        lev.put_attribute("positive", "down").unwrap();
        lev.put_values(&[1000.0, 500.0], ..).unwrap();

        let mut time = nc.add_variable::<f64>("time", &["time"]).unwrap();
        time.put_attribute("units", units).unwrap();
        time.put_attribute("calendar", "standard").unwrap();
        time.put_values(times, ..).unwrap();

        let mut t2m = nc
            .add_variable::<f32>("t2m", &["time", "lev", "lat", "lon"])
            .unwrap();
        t2m.put_attribute("units", "degC").unwrap();
        let mut data = Vec::with_capacity(times.len() * 2 * 3 * nlon);
        for ti in 0..times.len() {
            for zi in 0..2 {
                for _j in 0..3 {
                    for _i in 0..nlon {
                        data.push(base_val + ti as f32 + (zi as f32) * 100.0);
                    }
                }
            }
        }
        t2m.put_values(&data, ..).unwrap();
    };

    let day1 = base_dir.join("day1.nc");
    let day2 = base_dir.join("day2.nc");
    let day4 = base_dir.join("day4.nc");
    let bad_grid = base_dir.join("bad_grid.nc");

    write_day_nc(&day1, "hours since 2026-07-01 00:00:00", &[0.0, 6.0, 12.0, 18.0], 10.0, 4);
    write_day_nc(&day2, "hours since 2026-07-02 00:00:00", &[-6.0, 0.0, 6.0, 12.0], 20.0, 4);
    write_day_nc(&day4, "hours since 2026-07-04 00:00:00", &[0.0, 6.0], 40.0, 4);
    write_day_nc(&bad_grid, "hours since 2026-07-05 00:00:00", &[0.0], 50.0, 5);

    let resolved_last = ResolvedDescriptor::default();
    let backend = open_datasets(&[day4.clone(), day1.clone(), day2.clone()], &resolved_last)
        .expect("open multi-file netcdf (Last)");
    let storage = CachedStorage::new(backend, 32);
    let meta = storage.metadata().clone();

    assert_eq!(meta.t_axis.as_ref().unwrap().len, 9, "4 + 4 + 2 - 1 overlap = 9 steps");
    assert_eq!(meta.path.to_string_lossy(), "day1.nc..day4.nc (3 files)");
    let t_axis = meta.t_axis.as_ref().expect("merged t_axis");
    assert_eq!(t_axis.format_time_at(0).as_deref(), Some("2026-07-01 00:00"));
    assert_eq!(t_axis.format_time_at(3).as_deref(), Some("2026-07-01 18:00"));
    assert_eq!(t_axis.format_time_at(6).as_deref(), Some("2026-07-02 12:00"));
    assert_eq!(t_axis.format_time_at(7).as_deref(), Some("2026-07-04 00:00"));
    assert_eq!(t_axis.format_time_at(8).as_deref(), Some("2026-07-04 06:00"));

    let s_overlap = storage.get_slice_2d(&SliceRequest::new("t2m", 3, 0, 0)).unwrap();
    assert!((s_overlap.get(0, 0).unwrap() - 20.0).abs() < 1e-4);
    let s_day4_z1 = storage.get_slice_2d(&SliceRequest::new("t2m", 7, 1, 0)).unwrap();
    assert!((s_day4_z1.get(0, 0).unwrap() - 140.0).abs() < 1e-4);

    assert!(
        meta.diagnostics
            .warnings
            .iter()
            .any(|w| w.contains("overlapping timestamp")),
        "expected overlap warning, got: {:?}",
        meta.diagnostics.warnings
    );
    assert!(
        meta.diagnostics
            .warnings
            .iter()
            .any(|w| w.contains("time gap")),
        "expected gap warning, got: {:?}",
        meta.diagnostics.warnings
    );

    let mut state = ViewerState::from_metadata(&meta, None);
    let diag_panel = build_info_panel(
        &InspectTarget::Special("diag".to_string()),
        &state,
        &meta,
        None,
        storage.metrics(),
    );
    assert!(diag_panel.lines.iter().any(|l| l.contains("[WARN]")));
    assert!(diag_panel.lines.iter().any(|l| l.contains("dataset.files")));

    let provider = StorageSliceProvider::new(&storage, 7, 0, 0);
    let diff_expr = parse_expr("diff(t2m)").unwrap();
    let diff_slice = eval_expr(&diff_expr, &provider).unwrap();
    assert!((diff_slice.get(1, 1).unwrap() - 17.0).abs() < 1e-4);

    let ts = compute_time_series(&storage, &state).unwrap();
    assert_eq!(ts.mean.len(), 9);
    assert!((ts.mean[0] - 10.0).abs() < 1e-4);
    assert!((ts.mean[3] - 20.0).abs() < 1e-4);
    assert!((ts.mean[7] - 40.0).abs() < 1e-4);
    assert!((ts.mean[8] - 41.0).abs() < 1e-4);

    let Command::XSec(th_spec) = parse_command(":xsec time=..").unwrap() else {
        panic!("expected Command::XSec");
    };
    let th = compute_xsec(&storage, &state, &th_spec).unwrap();
    assert_eq!((th.slice.width, th.slice.height), (9, 2));
    assert!((th.slice.get(7, 1).unwrap() - 140.0).abs() < 1e-4);

    let Command::XSec(hov_spec) =
        parse_command(":xsec v=t lon=126..129 lat=36 n=8").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let hov = compute_xsec(&storage, &state, &hov_spec).unwrap();
    assert_eq!((hov.slice.width, hov.slice.height), (8, 9));
    assert!((hov.slice.get(0, 8).unwrap() - 41.0).abs() < 1e-4);

    let mut resolved_first = ResolvedDescriptor::default();
    resolved_first.descriptor.dataset = Some(DatasetSection {
        duplicate_time: Some(DuplicateTimePolicy::First),
        ..Default::default()
    });
    let b_first =
        open_datasets(&[day4.clone(), day1.clone(), day2.clone()], &resolved_first).unwrap();
    let s_first = b_first.read_slice_2d(&SliceRequest::new("t2m", 3, 0, 0)).unwrap();
    assert!((s_first.get(0, 0).unwrap() - 13.0).abs() < 1e-4);

    let mut resolved_keep = ResolvedDescriptor::default();
    resolved_keep.descriptor.dataset = Some(DatasetSection {
        duplicate_time: Some(DuplicateTimePolicy::Keep),
        ..Default::default()
    });
    let b_keep = open_datasets(&[day1.clone(), day2.clone(), day4.clone()], &resolved_keep).unwrap();
    assert_eq!(b_keep.metadata().t_axis.as_ref().unwrap().len, 10);

    let mut resolved_err = ResolvedDescriptor::default();
    resolved_err.descriptor.dataset = Some(DatasetSection {
        duplicate_time: Some(DuplicateTimePolicy::Error),
        ..Default::default()
    });
    let err_msg = open_datasets(&[day1.clone(), day2.clone()], &resolved_err)
        .err()
        .expect("duplicate_time=error must fail")
        .to_string();
    assert!(err_msg.contains("duplicate timestamp"), "unexpected error: {err_msg}");

    let mismatch_err = open_datasets(&[day1.clone(), bad_grid.clone()], &resolved_last)
        .err()
        .expect("grid mismatch must fail")
        .to_string();
    assert!(mismatch_err.contains("grid mismatch"), "unexpected error: {mismatch_err}");

    let _ = state.handle_key(KeyInput::Escape);
    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "zarr-backend")]
#[test]
fn multifile_zarr_glob_and_toml_descriptor_files() {
    use std::sync::Arc;
    use ncvi::storage::{expand_file_patterns, open_datasets};
    use zarrs::array::{ArrayBuilder, data_type};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_multifile_zarr_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let write_zarr = |dir: &Path, times: &[f64], base_val: f32| {
        std::fs::create_dir_all(dir).unwrap();
        let store = Arc::new(FilesystemStore::new(dir).expect("create zarr store"));
        GroupBuilder::new()
            .build(Arc::clone(&store), "/")
            .unwrap()
            .store_metadata()
            .unwrap();

        let mut time_attrs = serde_json::Map::new();
        time_attrs.insert(
            "units".to_string(),
            serde_json::Value::String("hours since 2026-08-01 00:00:00".to_string()),
        );
        let t_arr = ArrayBuilder::new(
            vec![times.len() as u64],
            vec![times.len() as u64],
            data_type::float64(),
            f64::NAN,
        )
        .dimension_names(Some(["time"]))
        .attributes(time_attrs)
        .build(Arc::clone(&store), "/time")
        .unwrap();
        t_arr.store_metadata().unwrap();
        t_arr.store_chunk(&[0], times).unwrap();

        let arr = ArrayBuilder::new(
            vec![times.len() as u64, 3, 4],
            vec![1, 3, 4],
            data_type::float32(),
            f32::NAN,
        )
        .dimension_names(Some(["time", "lat", "lon"]))
        .build(Arc::clone(&store), "/temp")
        .unwrap();
        arr.store_metadata().unwrap();
        for ti in 0..times.len() {
            let chunk = vec![base_val + ti as f32; 12];
            arr.store_chunk(&[ti as u64, 0, 0], &chunk).unwrap();
        }
    };

    write_zarr(&base_dir.join("run_01.zarr"), &[0.0, 6.0], 15.0);
    write_zarr(&base_dir.join("run_02.zarr"), &[12.0, 18.0], 25.0);

    let toml_path = base_dir.join("series.toml");
    std::fs::write(
        &toml_path,
        r#"
[dataset]
files = ["run_*.zarr"]
duplicate_time = "error"
"#,
    )
    .unwrap();

    let resolved = DescriptorResolver::default()
        .resolve(Some(&toml_path), &CliOverrides::default())
        .expect("resolve series.toml");
    assert_eq!(resolved.descriptor_dir.as_deref(), Some(base_dir.as_path()));

    let patterns = resolved
        .descriptor
        .dataset
        .as_ref()
        .and_then(|d| d.files.as_ref())
        .expect("[dataset].files");
    let expanded = expand_file_patterns(patterns, resolved.descriptor_dir.as_deref())
        .expect("expand run_*.zarr glob");
    assert_eq!(expanded.len(), 2);

    let backend = open_datasets(&expanded, &resolved).expect("open multi-zarr");
    let meta = backend.metadata();
    assert_eq!(meta.t_axis.as_ref().unwrap().len, 4);
    assert!(
        meta.diagnostics.warnings.is_empty(),
        "uniform 6h Zarr series should have no warnings, got: {:?}",
        meta.diagnostics.warnings
    );

    let s0 = backend.read_slice_2d(&SliceRequest::new("temp", 0, 0, 0)).unwrap();
    let s3 = backend.read_slice_2d(&SliceRequest::new("temp", 3, 0, 0)).unwrap();
    assert!((s0.get(0, 0).unwrap() - 15.0).abs() < 1e-4);
    assert!((s3.get(0, 0).unwrap() - 26.0).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn multifile_cmip6_ensemble_auto_detect_labels_keys_ts_and_xsec_ve() {
    use ncvi::descriptor::{ConcatAxis, DatasetSection, ResolvedDescriptor};
    use ncvi::storage::open_datasets;
    use ncvi::vim_state::Command;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_cmip6_ens_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let write_cmip6 = |name: &str, units: &str, cal: &str, t_val: f64, val: f32| -> std::path::PathBuf {
        let p = base_dir.join(name);
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&p).expect("create cmip6 nc");
        nc.add_dimension("time", 1).unwrap();
        nc.add_dimension("latitude", 3).unwrap();
        nc.add_dimension("longitude", 4).unwrap();

        let mut lon = nc.add_variable::<f64>("longitude", &["longitude"]).unwrap();
        lon.put_values(&[126.0, 127.0, 128.0, 129.0], ..).unwrap();

        let mut lat = nc.add_variable::<f64>("latitude", &["latitude"]).unwrap();
        lat.put_values(&[35.0, 36.0, 37.0], ..).unwrap();

        let mut time = nc.add_variable::<f64>("time", &["time"]).unwrap();
        time.put_attribute("units", units).unwrap();
        time.put_attribute("calendar", cal).unwrap();
        time.put_values(&[t_val], ..).unwrap();

        let mut tasmin = nc
            .add_variable::<f32>("tasmin", &["time", "latitude", "longitude"])
            .unwrap();
        tasmin.put_values(&[val; 12], ..).unwrap();
        p
    };

    let f_access = write_cmip6(
        "timmean_adj_tasmin_ACCESS-CM2_historical_r1i1p1f1_gn_19910101-20131231.nc",
        "days since 1991-01-01 00:00:00",
        "proleptic_gregorian",
        4200.0,
        5.5,
    );
    let f_kace = write_cmip6(
        "timmean_adj_tasmin_KACE-1-0-G_historical_r1i1p1f1_gr_19910101-20131231.nc",
        "days since 1991-01-01 00:00:00.000000",
        "360_day",
        4139.0,
        8.2,
    );
    let f_ukesm = write_cmip6(
        "timmean_adj_tasmin_UKESM1-0-LL_historical_r1i1p1f2_gn_19910101-20131231.nc",
        "days since 1991-01-01 00:00:00.000000",
        "360_day",
        4139.0,
        11.4,
    );

    let backend = open_datasets(
        &[f_access.clone(), f_kace.clone(), f_ukesm.clone()],
        &ResolvedDescriptor::default(),
    )
    .expect("open cmip6 auto ensemble");
    let storage = CachedStorage::new(backend, 16);
    let meta = storage.metadata().clone();

    assert_eq!(meta.e_axis.as_ref().unwrap().len, 3);
    assert_eq!(meta.t_axis.as_ref().unwrap().len, 1);
    assert_eq!(meta.path.to_string_lossy(), "ACCESS-CM2..UKESM1-0-LL (3 members)");
    assert_eq!(
        meta.e_axis.as_ref().unwrap().labels.as_deref(),
        Some(
            &[
                "ACCESS-CM2".to_string(),
                "KACE-1-0-G".to_string(),
                "UKESM1-0-LL".to_string()
            ][..]
        )
    );
    assert!(meta.diagnostics.warnings.is_empty());

    let mut state = ViewerState::from_metadata(&meta, None);
    assert_eq!(state.e_index, 0);
    assert_eq!(state.handle_key(KeyInput::Char(')')), StateAction::ReloadSlice);
    assert_eq!(state.e_index, 1);
    let slice_kace = compute_active_slice(&storage, &state).unwrap();
    assert!((slice_kace.get(0, 0).unwrap() - 8.2).abs() < 1e-4);

    let hud = HudSnapshot::capture(&state, &meta, &slice_kace, state.probe(&slice_kace, &meta));
    assert!(hud.format_console_line().contains("e=1/2 (KACE-1-0-G)"));
    assert!(hud.format_window_title().contains("e=1/2 (KACE-1-0-G)"));

    let out = state
        .apply_command(parse_command(":sel e=ukesm").unwrap(), &meta)
        .unwrap();
    assert!(out.needs_reload);
    assert_eq!(state.e_index, 2);
    assert_eq!(state.handle_key(KeyInput::Char('(')), StateAction::ReloadSlice);
    assert_eq!(state.e_index, 1);

    state.apply_command(parse_command(":ts").unwrap(), &meta).unwrap();
    let ts = compute_time_series(&storage, &state).unwrap();
    assert_eq!(ts.axis, LogicalAxis::E);
    assert_eq!(ts.mean.len(), 3);
    assert_eq!(ts.t_labels, vec!["ACCESS-CM2", "KACE-1-0-G", "UKESM1-0-LL"]);
    assert!((ts.mean[0] - 5.5).abs() < 1e-4);
    assert!((ts.mean[1] - 8.2).abs() < 1e-4);
    assert!((ts.mean[2] - 11.4).abs() < 1e-4);
    state.time_series = Some(ts);

    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::ReloadSlice);
    assert_eq!(state.e_index, 2);
    assert_eq!(state.handle_key(KeyInput::Char('0')), StateAction::ReloadSlice);
    assert_eq!(state.e_index, 0);

    let Command::XSec(auto_spec) = parse_command(":xsec").unwrap() else {
        panic!("expected Command::XSec");
    };
    let exsec = compute_xsec(&storage, &state, &auto_spec).unwrap();
    assert_eq!(exsec.vertical_axis, LogicalAxis::E);
    assert_eq!(exsec.slice.height, 3);
    assert_eq!(
        exsec.y_labels.as_deref(),
        Some(
            &[
                "ACCESS-CM2".to_string(),
                "KACE-1-0-G".to_string(),
                "UKESM1-0-LL".to_string()
            ][..]
        )
    );
    assert!((exsec.slice.get(0, 2).unwrap() - 11.4).abs() < 1e-4);

    state.apply_command(Command::XSec(auto_spec), &meta).unwrap();
    state.set_xsec_data(Some(exsec));
    assert_eq!(state.e_index, 0);
    assert_eq!(state.handle_key(KeyInput::Char('k')), StateAction::ReloadSlice);
    assert_eq!(state.e_index, 1);

    let mut resolved_t = ResolvedDescriptor::default();
    resolved_t.descriptor.dataset = Some(DatasetSection {
        concat_axis: Some(ConcatAxis::Time),
        ..Default::default()
    });
    let b_time = open_datasets(&[f_access, f_kace, f_ukesm], &resolved_t).unwrap();
    assert!(b_time.metadata().e_axis.is_none());
    assert_eq!(b_time.metadata().t_axis.as_ref().unwrap().len, 2);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn multifile_mixed_calendar_day360_standard_date_aligned_ensemble() {
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_datasets;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_mixed_cal_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let write_nc = |name: &str, units: &str, cal: &str, times: &[f64], base_val: f32| {
        let p = base_dir.join(name);
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&p).expect("create nc");
        nc.add_dimension("time", times.len()).unwrap();
        nc.add_dimension("lat", 3).unwrap();
        nc.add_dimension("lon", 4).unwrap();
        nc.add_variable::<f64>("lon", &["lon"])
            .unwrap()
            .put_values(&[126.0, 127.0, 128.0, 129.0], ..)
            .unwrap();
        nc.add_variable::<f64>("lat", &["lat"])
            .unwrap()
            .put_values(&[35.0, 36.0, 37.0], ..)
            .unwrap();
        let mut t = nc.add_variable::<f64>("time", &["time"]).unwrap();
        t.put_attribute("units", units).unwrap();
        t.put_attribute("calendar", cal).unwrap();
        t.put_values(times, ..).unwrap();

        let mut pr = nc
            .add_variable::<f32>("pr", &["time", "lat", "lon"])
            .unwrap();
        let mut vals = Vec::with_capacity(times.len() * 12);
        for ti in 0..times.len() {
            vals.extend(std::iter::repeat_n(base_val + ti as f32, 12));
        }
        pr.put_values(&vals, ..).unwrap();
        p
    };

    let f_std = write_nc(
        "pr_day_ACCESS-CM2_historical.nc",
        "days since 1950-02-26 12:00:00",
        "standard",
        &[0.0, 1.0, 2.0, 3.0, 4.0],
        10.0,
    );
    let f_360 = write_nc(
        "pr_day_KACE-1-0-G_historical.nc",
        "days since 1950-02-26 12:00:00",
        "360_day",
        &[-56.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        100.0,
    );

    let backend = open_datasets(&[f_std, f_360], &ResolvedDescriptor::default())
        .expect("mixed Standard + Day360 must auto-detect date-aligned Ensemble");
    let storage = CachedStorage::new(backend, 16);
    let meta = storage.metadata().clone();

    assert_eq!(meta.e_axis.as_ref().unwrap().len, 2);
    let t_ax = meta.t_axis.as_ref().unwrap();
    assert_eq!(t_ax.len, 8);
    assert_eq!(t_ax.format_time_at(0).as_deref(), Some("1949-12-30 12:00"));
    assert_eq!(t_ax.format_time_at(5).as_deref(), Some("1950-02-30 12:00"));
    assert_eq!(t_ax.format_time_at(6).as_deref(), Some("1950-03-01 12:00"));

    assert!(
        storage
            .get_slice_2d(&SliceRequest::new("pr", 0, 0, 0))
            .unwrap()
            .get(0, 0)
            .unwrap()
            .is_nan()
    );
    assert!(
        (storage
            .get_slice_2d(&SliceRequest::new("pr", 0, 0, 1))
            .unwrap()
            .get(0, 0)
            .unwrap()
            - 100.0)
            .abs()
            < 1e-4
    );

    assert!(
        storage
            .get_slice_2d(&SliceRequest::new("pr", 5, 0, 0))
            .unwrap()
            .get(0, 0)
            .unwrap()
            .is_nan()
    );
    assert!(
        (storage
            .get_slice_2d(&SliceRequest::new("pr", 5, 0, 1))
            .unwrap()
            .get(0, 0)
            .unwrap()
            - 105.0)
            .abs()
            < 1e-4
    );

    let mut state = ViewerState::from_metadata(&meta, None);
    state
        .apply_command(parse_command(":sel time=1950-03-01T12:00").unwrap(), &meta)
        .unwrap();
    assert_eq!(state.t_index, 6);
    assert!(
        (storage
            .get_slice_2d(&SliceRequest::new("pr", 6, 0, 0))
            .unwrap()
            .get(0, 0)
            .unwrap()
            - 13.0)
            .abs()
            < 1e-4
    );
    assert!(
        (storage
            .get_slice_2d(&SliceRequest::new("pr", 6, 0, 1))
            .unwrap()
            .get(0, 0)
            .unwrap()
            - 106.0)
            .abs()
            < 1e-4
    );

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn multibuffer_heterogeneous_grids_ls_bn_bp_b_and_geo_time_sync() {
    use ncvi::app::{BufferManager, switch_buffer_session};
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::{StorageError, open_datasets};
    use ncvi::vim_state::ColormapId;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_buffers_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let write_grid_nc = |name: &str, nx: usize, ny: usize, cal: &str, times: &[f64], val: f32| {
        let p = base_dir.join(name);
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&p).expect("create nc");
        nc.add_dimension("time", times.len()).unwrap();
        nc.add_dimension("lat", ny).unwrap();
        nc.add_dimension("lon", nx).unwrap();
        let lons: Vec<f64> = (0..nx)
            .map(|i| 125.0 + 6.0 * (i as f64) / ((nx - 1) as f64))
            .collect();
        let lats: Vec<f64> = (0..ny)
            .map(|j| 34.0 + 5.0 * (j as f64) / ((ny - 1) as f64))
            .collect();
        nc.add_variable::<f64>("lon", &["lon"]).unwrap().put_values(&lons, ..).unwrap();
        nc.add_variable::<f64>("lat", &["lat"]).unwrap().put_values(&lats, ..).unwrap();
        let mut t = nc.add_variable::<f64>("time", &["time"]).unwrap();
        t.put_attribute("units", "days since 1990-07-01 12:00:00").unwrap();
        t.put_attribute("calendar", cal).unwrap();
        t.put_values(times, ..).unwrap();

        let mut pr = nc.add_variable::<f32>("pr", &["time", "lat", "lon"]).unwrap();
        pr.put_values(&vec![val; times.len() * ny * nx], ..).unwrap();
        p
    };

    let f_coarse = write_grid_nc("pr_day_CanESM5_hist.nc", 4, 3, "standard", &[0.0, 1.0, 2.0, 3.0], 1.5);
    let f_fine = write_grid_nc("pr_day_EC-Earth3_hist.nc", 8, 6, "360_day", &[0.0, 1.0, 2.0, 3.0, 4.0], 4.5);

    let resolved = ResolvedDescriptor::default();
    let err = open_datasets(&[f_coarse.clone(), f_fine.clone()], &resolved).err().unwrap();
    assert!(matches!(err, StorageError::GridMismatch(_)));

    let mut mgr = BufferManager::new(vec![f_coarse, f_fine], resolved.clone(), 16);
    let mut storage = mgr.open_buffer(0).unwrap();
    assert!(mgr.entries()[0].dims_summary.is_some());
    assert!(mgr.entries()[1].dims_summary.is_none());

    let mut state = ViewerState::from_metadata(storage.metadata(), None);
    state.set_buffers(mgr.entries().to_vec(), 0, None);

    state
        .apply_command(parse_command(":ls").unwrap(), storage.metadata())
        .unwrap();
    let ls_panel = state.info_panel.as_ref().expect(":ls panel");
    assert!(ls_panel.lines.iter().any(|l| l.contains("%a") && l.contains("CanESM5")));
    assert!(ls_panel.lines.iter().any(|l| l.contains("EC-Earth3")));

    state
        .apply_commands(
            parse_command_line(":sel lon=129.0 lat=39.0 time=1990-07-03T12:00 | set cmap=turbo lock")
                .unwrap(),
            storage.metadata(),
        )
        .unwrap();
    assert_eq!(state.t_index, 2);
    let (prev_lon, prev_lat) = storage
        .metadata()
        .grid
        .lon_lat_at(state.cursor.i, state.cursor.j)
        .unwrap();

    assert_eq!(state.handle_key(KeyInput::Char(')')), StateAction::SwitchBuffer(1));

    let out = state
        .apply_command(parse_command(":b ec-earth").unwrap(), storage.metadata())
        .unwrap();
    assert_eq!(out.switch_buffer, Some(1));
    switch_buffer_session(&mut mgr, 1, &mut storage, &mut state, &resolved).unwrap();

    assert_eq!(state.active_buffer, 1);
    assert_eq!(state.alt_buffer, Some(0));
    assert_eq!((state.grid_width, state.grid_height), (8, 6));
    assert_eq!(state.t_index, 2);
    assert_eq!(state.scale.colormap, ColormapId::Turbo);
    assert!(state.scale.locked);
    let (synced_lon, synced_lat) = storage
        .metadata()
        .grid
        .lon_lat_at(state.cursor.i, state.cursor.j)
        .unwrap();
    assert!(
        (synced_lon - prev_lon).abs() < 0.6 && (synced_lat - prev_lat).abs() < 0.6,
        "expected synced ({synced_lon}, {synced_lat}) near ({prev_lon}, {prev_lat})"
    );

    let slice = compute_active_slice(&storage, &state).unwrap();
    let hud = HudSnapshot::capture(
        &state,
        storage.metadata(),
        &slice,
        state.probe(&slice, storage.metadata()),
    );
    assert!(hud.format_console_line().contains("[buf 2/2 (EC-Earth3)]"));

    let alt_out = state
        .apply_command(parse_command(":b #").unwrap(), storage.metadata())
        .unwrap();
    assert_eq!(alt_out.switch_buffer, Some(0));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn projected_netcdf_cf_grid_mapping_lcc_sel_zoom_ts_and_xsec() {
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_dataset;
    use ncvi::vim_state::Command;

    let tmp_path = std::env::temp_dir().join(format!(
        "ncvi_test_proj_lcc_{}.nc",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp_path);

    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&tmp_path).expect("create LCC netcdf4");
        nc.add_dimension("time", 4).unwrap();
        nc.add_dimension("lev", 3).unwrap();
        nc.add_dimension("y", 21).unwrap();
        nc.add_dimension("x", 21).unwrap();

        let coords_km: Vec<f64> = (0..21).map(|i| -200.0 + (i as f64) * 20.0).collect();
        let mut x = nc.add_variable::<f64>("x", &["x"]).unwrap();
        x.put_attribute("standard_name", "projection_x_coordinate").unwrap();
        x.put_attribute("units", "km").unwrap();
        x.put_values(&coords_km, ..).unwrap();

        let mut y = nc.add_variable::<f64>("y", &["y"]).unwrap();
        y.put_attribute("standard_name", "projection_y_coordinate").unwrap();
        y.put_attribute("units", "km").unwrap();
        y.put_values(&coords_km, ..).unwrap();

        let mut lev = nc.add_variable::<f64>("lev", &["lev"]).unwrap();
        lev.put_attribute("units", "hPa").unwrap();
        lev.put_attribute("positive", "down").unwrap();
        lev.put_values(&[1000.0, 850.0, 500.0], ..).unwrap();

        let mut time = nc.add_variable::<f64>("time", &["time"]).unwrap();
        time.put_attribute("units", "hours since 2026-07-01 00:00:00").unwrap();
        time.put_values(&[0.0, 6.0, 12.0, 18.0], ..).unwrap();

        let mut crs = nc
            .add_variable::<i32>("lambert_conformal_conic", &[])
            .unwrap();
        crs.put_attribute("grid_mapping_name", "lambert_conformal_conic")
            .unwrap();
        crs.put_attribute("standard_parallel", vec![30.0_f64, 60.0_f64])
            .unwrap();
        crs.put_attribute("longitude_of_central_meridian", 126.0_f64)
            .unwrap();
        crs.put_attribute("latitude_of_projection_origin", 38.0_f64)
            .unwrap();
        crs.put_attribute("earth_radius", 6_371_000.0_f64).unwrap();

        let mut t2m = nc
            .add_variable::<f32>("t2m", &["time", "lev", "y", "x"])
            .unwrap();
        t2m.put_attribute("units", "degC").unwrap();
        t2m.put_attribute("grid_mapping", "lambert_conformal_conic")
            .unwrap();
        let mut vals = Vec::with_capacity(4 * 3 * 21 * 21);
        for ti in 0..4 {
            for zi in 0..3 {
                for j in 0..21 {
                    for i in 0..21 {
                        vals.push(25.0 - (zi as f32) * 8.0 + (ti as f32) * 0.5 + (i as f32) * 0.1 - (j as f32) * 0.2);
                    }
                }
            }
        }
        t2m.put_values(&vals, ..).unwrap();
    }

    let backend = open_dataset(&tmp_path, &ResolvedDescriptor::default()).expect("open LCC nc");
    let storage = CachedStorage::new(backend, 32);
    let meta = storage.metadata().clone();

    assert_eq!(meta.grid.kind_name(), "curvilinear_2d");
    assert!(meta.grid_crs.as_deref().is_some_and(|c| c.contains("lcc")));
    let (lo_c, la_c) = meta.grid.lon_lat_at(10, 10).unwrap();
    assert!((lo_c - 126.0).abs() < 1e-6 && (la_c - 38.0).abs() < 1e-6);

    let mut state = ViewerState::from_metadata(&meta, None);
    let cmds = parse_command_line(":sel lon=125.0..127.5 lat=37.0..39.0 | zoom | ts").unwrap();
    state.apply_commands(cmds, &meta).unwrap();
    assert!(state.selection.as_ref().unwrap().count() > 20);
    let ts = compute_time_series(&storage, &state).unwrap();
    assert_eq!(ts.mean.len(), 4);
    assert!(ts.band_min.is_some());

    let Command::XSec(xspec) =
        parse_command(":xsec lon=124.5..127.5 lat=36.5..39.5 n=32").unwrap()
    else {
        panic!("expected Command::XSec");
    };
    let xsec = compute_xsec(&storage, &state, &xspec).unwrap();
    assert_eq!((xsec.slice.width, xsec.slice.height), (32, 3));
    assert_eq!(xsec.interp_label, "bilinear");
    assert_eq!(xsec.slice.stats.nan_count, 0);

    let info = build_info_panel(&InspectTarget::Overview, &state, &meta, None, storage.metrics());
    assert!(info.lines.iter().any(|l| l.contains("CRS:") && l.contains("lcc")));

    let _ = std::fs::remove_file(&tmp_path);
}

#[cfg(all(feature = "zarr-backend", feature = "netcdf-backend"))]
#[test]
fn cdo_griddes_projection_cli_proj_on_zarr_and_wrf_global_attrs() {
    use std::sync::Arc;
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_dataset;
    use zarrs::array::{ArrayBuilder, data_type};
    use zarrs::filesystem::FilesystemStore;
    use zarrs::group::GroupBuilder;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_proj_zarr_wrf_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let zarr_dir = base_dir.join("korea_tm.zarr");
    std::fs::create_dir_all(&zarr_dir).unwrap();
    {
        let store = Arc::new(FilesystemStore::new(&zarr_dir).unwrap());
        GroupBuilder::new()
            .build(Arc::clone(&store), "/")
            .unwrap()
            .store_metadata()
            .unwrap();

        let x_arr = ArrayBuilder::new(vec![5], vec![5], data_type::float64(), f64::NAN)
            .dimension_names(Some(["x"]))
            .build(Arc::clone(&store), "/x")
            .unwrap();
        x_arr.store_metadata().unwrap();
        x_arr
            .store_chunk(&[0], &[980_000.0, 990_000.0, 1_000_000.0, 1_010_000.0, 1_020_000.0])
            .unwrap();

        let y_arr = ArrayBuilder::new(vec![5], vec![5], data_type::float64(), f64::NAN)
            .dimension_names(Some(["y"]))
            .build(Arc::clone(&store), "/y")
            .unwrap();
        y_arr.store_metadata().unwrap();
        y_arr
            .store_chunk(&[0], &[1_980_000.0, 1_990_000.0, 2_000_000.0, 2_010_000.0, 2_020_000.0])
            .unwrap();

        let d_arr = ArrayBuilder::new(vec![1, 5, 5], vec![1, 5, 5], data_type::float32(), f32::NAN)
            .dimension_names(Some(["time", "y", "x"]))
            .build(Arc::clone(&store), "/temp")
            .unwrap();
        d_arr.store_metadata().unwrap();
        d_arr.store_chunk(&[0, 0, 0], vec![12.5_f32; 25]).unwrap();
    }

    let resolved_cli_proj = DescriptorResolver::default()
        .resolve(
            None,
            &CliOverrides {
                proj: Some("EPSG:5179".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    let b_tm = open_dataset(&zarr_dir, &resolved_cli_proj).expect("open Zarr with EPSG:5179");
    let (lo_tm, la_tm) = b_tm.metadata().grid.lon_lat_at(2, 2).unwrap();
    assert!((lo_tm - 127.5).abs() < 1e-6 && (la_tm - 38.0).abs() < 1e-6);

    let griddes_path = base_dir.join("arctic_stere.griddes");
    std::fs::write(
        &griddes_path,
        r#"
gridtype = projection
xsize = 5
ysize = 5
xfirst = -200.0
xinc = 100.0
yfirst = -200.0
yinc = 100.0
xunits = km
yunits = km
grid_mapping_name = polar_stereographic
latitude_of_projection_origin = 90.0
straight_vertical_longitude_from_pole = -45.0
standard_parallel = 70.0
"#,
    )
    .unwrap();
    let resolved_griddes = DescriptorResolver::default()
        .resolve(
            None,
            &CliOverrides {
                griddes_file: Some(griddes_path),
                ..Default::default()
            },
        )
        .unwrap();
    let b_stere = open_dataset(&zarr_dir, &resolved_griddes).expect("open Zarr with stere griddes");
    assert!(
        b_stere
            .metadata()
            .grid_crs
            .as_deref()
            .is_some_and(|c| c.contains("stere"))
    );
    let (_, la_pole) = b_stere.metadata().grid.lon_lat_at(2, 2).unwrap();
    assert!((la_pole - 90.0).abs() < 1e-6);

    let wrf_path = base_dir.join("wrfout_no_coords.nc");
    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&wrf_path).expect("create wrf nc");
        nc.add_attribute("MAP_PROJ", 1_i32).unwrap();
        nc.add_attribute("TRUELAT1", 30.0_f64).unwrap();
        nc.add_attribute("TRUELAT2", 60.0_f64).unwrap();
        nc.add_attribute("STAND_LON", 126.0_f64).unwrap();
        nc.add_attribute("CEN_LAT", 38.0_f64).unwrap();
        nc.add_attribute("CEN_LON", 126.0_f64).unwrap();
        nc.add_attribute("DX", 10_000.0_f64).unwrap();
        nc.add_attribute("DY", 10_000.0_f64).unwrap();

        nc.add_dimension("Time", 1).unwrap();
        nc.add_dimension("south_north", 11).unwrap();
        nc.add_dimension("west_east", 11).unwrap();
        let mut t2 = nc
            .add_variable::<f32>("T2", &["Time", "south_north", "west_east"])
            .unwrap();
        t2.put_values(&vec![295.0_f32; 121], ..).unwrap();
    }
    let b_wrf = open_dataset(&wrf_path, &ResolvedDescriptor::default()).expect("open wrf attrs nc");
    assert_eq!(b_wrf.metadata().grid.kind_name(), "curvilinear_2d");
    let (lo_w, la_w) = b_wrf.metadata().grid.lon_lat_at(5, 5).unwrap();
    assert!((lo_w - 126.0).abs() < 1e-6 && (la_w - 38.0).abs() < 1e-6);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn kma_rawm_global_proj_nx_ny_and_timeless_snapshot_multifile() {
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_datasets;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_kma_rawm_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let files = [
        ("rawm_modl_wind_d3_202106020000.nc", 3.0_f32),
        ("rawm_modl_wind_d3_202106020010.nc", 4.5_f32),
        ("rawm_modl_wind_d3_202106020020.nc", 6.0_f32),
    ];
    let mut paths = Vec::new();
    for (fname, base_ws) in files {
        let p = base_dir.join(fname);
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&p).expect("create rawm-style nc");
        nc.add_attribute("map_pro", "lambert_conformal_conic").unwrap();
        nc.add_attribute("map_sx", 4_i64).unwrap();
        nc.add_attribute("map_sy", 6_i64).unwrap();
        nc.add_attribute("grid_size", 10.0_f64).unwrap();
        nc.add_attribute(
            "grid_proj",
            "+proj=lcc +lat_1=30.0 +lat_2=60.0 +lat_0=38.0 +lon_0=126.0 +x_0=40000 +y_0=60000 +a=6371008.77 +b=6371008.77 +units=m +no_defs",
        )
        .unwrap();

        nc.add_dimension("ny", 11).unwrap();
        nc.add_dimension("nx", 11).unwrap();
        let mut ws = nc.add_variable::<f32>("ws10m", &["ny", "nx"]).unwrap();
        ws.put_attribute("_FillValue", -9999.0_f32).unwrap();
        ws.put_attribute("unit", "m/s").unwrap();
        ws.put_attribute("desc", "10m Wind Speed").unwrap();
        let vals: Vec<f32> = (0..121).map(|k| base_ws + (k % 11) as f32 * 0.1).collect();
        ws.put_values(&vals, ..).unwrap();
        paths.push(p);
    }

    let backend = open_datasets(&paths, &ResolvedDescriptor::default())
        .expect("open 3 KMA RAWM-style snapshot files");
    let storage = CachedStorage::new(backend, 16);
    let meta = storage.metadata().clone();
    assert_eq!(meta.grid.kind_name(), "curvilinear_2d");
    assert_eq!(meta.grid.dims(), (11, 11));
    assert!(meta.grid_crs.as_deref().is_some_and(|c| c.contains("lcc")));

    let (lo_ref, la_ref) = meta.grid.lon_lat_at(4, 6).unwrap();
    assert!((lo_ref - 126.0).abs() < 1e-6 && (la_ref - 38.0).abs() < 1e-6);

    let ws_meta = meta.variable("ws10m").unwrap();
    assert_eq!(ws_meta.units.as_deref(), Some("m/s"));
    assert_eq!(ws_meta.long_name.as_deref(), Some("10m Wind Speed"));
    assert_eq!(ws_meta.dims[0], ("time".to_string(), 3));

    let t_ax = meta.t_axis.as_ref().unwrap();
    assert_eq!(t_ax.len, 3);
    assert_eq!(t_ax.format_time_at(0).as_deref(), Some("2021-06-02 00:00"));
    assert_eq!(t_ax.format_time_at(2).as_deref(), Some("2021-06-02 00:20"));

    let mut state = ViewerState::from_metadata(&meta, None);
    let cmds = parse_command_line(":sel lon=126.0 lat=38.0 t=2021-06-02T00:10 | ts").unwrap();
    state.apply_commands(cmds, &meta).unwrap();
    assert_eq!(state.t_index, 1);
    assert_eq!((state.cursor.i, state.cursor.j), (4, 6));
    let ts = compute_time_series(&storage, &state).unwrap();
    assert_eq!(ts.mean.len(), 3);
    assert!((ts.mean[0] - 3.4).abs() < 1e-4);
    assert!((ts.mean[1] - 4.9).abs() < 1e-4);
    assert!((ts.mean[2] - 6.4).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn kma_ncrawd_cf_proj4string_first_point_reanchor_and_global_forecast_time() {
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_datasets;

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_kma_ncrawd_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let specs = [
        ("kimr_rawd_d3_h015_202609292100.nc", "2026-09-30T12:00:00+0900", 29315_u16),
        ("kimr_rawd_d3_h016_202609292100.nc", "2026-09-30T13:00:00+0900", 29415_u16),
    ];
    let mut paths = Vec::new();
    for (fname, fcst, raw_t2m) in specs {
        let p = base_dir.join(fname);
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&p).expect("create kimr-style nc");
        nc.add_attribute("initial_time", "2026-09-29T21:00:00+0900").unwrap();
        nc.add_attribute("forecast_time", fcst).unwrap();
        nc.add_dimension("y", 10).unwrap();
        nc.add_dimension("x", 10).unwrap();

        let mut xv = nc.add_variable::<f64>("x", &["x"]).unwrap();
        xv.put_attribute("units", "m").unwrap();
        let xs: Vec<f64> = (0..10).map(|i| 1_419_000.0 + (i as f64) * 3000.0).collect();
        xv.put_values(&xs, ..).unwrap();

        let mut yv = nc.add_variable::<f64>("y", &["y"]).unwrap();
        yv.put_attribute("units", "m").unwrap();
        let ys: Vec<f64> = (0..10).map(|j| 678_000.0 + (j as f64) * 3000.0).collect();
        yv.put_values(&ys, ..).unwrap();

        let mut gm = nc.add_variable::<i64>("grid_mapping", &[]).unwrap();
        gm.put_attribute("grid_mapping_name", "lambert_conformal_conic").unwrap();
        gm.put_attribute("standard_parallel1", 30.0_f64).unwrap();
        gm.put_attribute("standard_parallel2", 60.0_f64).unwrap();
        gm.put_attribute("latitude_of_projection_origin", 38.0_f64).unwrap();
        gm.put_attribute("longitude_of_central_meridian", 126.0_f64).unwrap();
        gm.put_attribute("false_easting", 154_748.06186214_f64).unwrap();
        gm.put_attribute("false_northing", 580_699.21085703_f64).unwrap();
        gm.put_attribute("longitudeOfFirstGridPointInDegrees", 124.331481933594_f64).unwrap();
        gm.put_attribute("latitudeOfFirstGridPointInDegrees", 32.6631889343262_f64).unwrap();
        gm.put_attribute(
            "proj4string",
            "+proj=lcc +lat_0=38 +lon_0=126 +lat_1=30 +lat_2=60 +x_0=154748.06186213996 +y_0=580699.21085703 +R=6371008.77 +units=m +no_defs +type=crs",
        )
        .unwrap();

        let mut t2m = nc.add_variable::<u16>("t2m", &["y", "x"]).unwrap();
        t2m.put_attribute("_FillValue", 65535_u16).unwrap();
        t2m.put_attribute("grid_mapping", "grid_mapping").unwrap();
        t2m.put_attribute("units", "C").unwrap();
        t2m.put_attribute("scale_factor", 0.01_f32).unwrap();
        t2m.put_attribute("add_offset", -273.15_f32).unwrap();
        t2m.put_values(&[raw_t2m; 100], ..).unwrap();

        paths.push(p);
    }

    let backend = open_datasets(&paths, &ResolvedDescriptor::default())
        .expect("open 2 KIM-R snapshots");
    let meta = backend.metadata();
    assert!(meta.grid_crs.as_deref().is_some_and(|c| c.contains("lat_1=30.00") && c.contains("lat_2=60.00")));
    let (lo0, la0) = meta.grid.lon_lat_at(0, 0).unwrap();
    assert!((lo0 - 124.331481933594).abs() < 1e-4);
    assert!((la0 - 32.6631889343262).abs() < 1e-4);
    assert!(meta.diagnostics.warnings.iter().any(|w| w.contains("re-anchored")));

    assert!(meta.e_axis.is_none());
    let t_ax = meta.t_axis.as_ref().unwrap();
    assert_eq!(t_ax.len, 2);
    assert_eq!(t_ax.format_time_at(0).as_deref(), Some("2026-09-30 12:00"));
    assert_eq!(t_ax.format_time_at(1).as_deref(), Some("2026-09-30 13:00"));

    let s0 = backend.read_slice_2d(&SliceRequest::new("t2m", 0, 0, 0)).unwrap();
    let s1 = backend.read_slice_2d(&SliceRequest::new("t2m", 1, 0, 0)).unwrap();
    assert!((s0.data[0] - 20.0).abs() < 0.02);
    assert!((s1.data[0] - 21.0).abs() < 0.02);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn visual_colon_entry_esc_restore_selection_consistency_and_unix_write_shell_edit() {
    use std::sync::Arc;
    use ncvi::app::{
        BufferManager, compute_active_slice, edit_dataset_session, execute_write,
        run_shell_command, switch_buffer_session,
    };
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::open_dataset;
    use ncvi::vim_state::{KeyInput, StateAction, VimMode, WriteSource, WriteTarget};

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_phase24_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let demo_storage = Arc::new(CachedStorage::new(Box::new(InMemoryBackend::demo()), 16));
    let demo_meta = demo_storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&demo_meta, None);

    let init_cmds = parse_command_line(":isel x=2:5 y=2:5").unwrap();
    state.apply_commands(init_cmds, &demo_meta).unwrap();
    let orig_count = state.selection.as_ref().unwrap().count();
    assert_eq!(orig_count, 9);

    state.handle_key(KeyInput::Char('v'));
    assert_eq!(state.mode, VimMode::VisualBox);
    for ch in ['5', 'l', '4', 'k'] {
        state.handle_key(KeyInput::Char(ch));
    }
    state.handle_key(KeyInput::Char(':'));
    assert_eq!(state.mode, VimMode::Command);
    assert_eq!(state.selection.as_ref().unwrap().count(), 30);

    state.handle_key(KeyInput::Escape);
    assert_eq!(state.mode, VimMode::Normal);
    assert_eq!(state.selection.as_ref().unwrap().count(), 9);

    state.handle_key(KeyInput::Char('v'));
    for ch in ['3', 'l', '2', 'k'] {
        state.handle_key(KeyInput::Char(ch));
    }
    state.handle_key(KeyInput::Char(':'));
    for ch in "zoom".chars() {
        state.handle_key(KeyInput::Char(ch));
    }
    let act = state.handle_key(KeyInput::Enter);
    let StateAction::ExecuteCommands(cmds) = act else {
        panic!("expected ExecuteCommands from Visual -> :zoom");
    };
    state.apply_commands(cmds, &demo_meta).unwrap();
    assert_eq!(state.selection.as_ref().unwrap().count(), 12);
    assert_eq!(state.viewport.width(), 4);
    assert_eq!(state.viewport.height(), 3);

    state.reset_view();
    state.handle_key(KeyInput::Char('v'));
    state.handle_key(KeyInput::Char('2'));
    state.handle_key(KeyInput::Char('l'));
    state.handle_key(KeyInput::Char('z'));
    assert_eq!(state.mode, VimMode::Normal);
    assert_eq!(state.selection.as_ref().unwrap().count(), 3);

    state.set_selection(None);
    state.reset_view();
    state.handle_key(KeyInput::Char('v'));
    state.handle_key(KeyInput::Char('2'));
    state.handle_key(KeyInput::Char('l'));
    let yank_act = state.handle_key(KeyInput::Char('y'));
    assert!(matches!(yank_act, StateAction::YankSummary(_)));
    assert_eq!(state.selection.as_ref().unwrap().count(), 3);

    state.handle_key(KeyInput::Char('V'));
    state.handle_key(KeyInput::Char('4'));
    state.handle_key(KeyInput::Char('l'));
    assert_eq!(
        state.handle_key(KeyInput::Char(':')),
        StateAction::EnterCommandFromVisual
    );
    state.enter_command_from_visual(Some(&demo_meta.grid));
    assert_eq!(state.mode, VimMode::Command);
    assert!(state.cmdline_buffer.starts_with("xsec lon="));
    state.handle_key(KeyInput::Escape);

    let src_nc = base_dir.join("src_korea.nc");
    {
        let _ffi = ncvi::storage::NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&src_nc).unwrap();
        nc.add_dimension("time", 3).unwrap();
        nc.add_dimension("lat", 10).unwrap();
        nc.add_dimension("lon", 12).unwrap();
        let mut tv = nc.add_variable::<f64>("time", &["time"]).unwrap();
        tv.put_attribute("units", "hours since 2026-07-01 00:00:00").unwrap();
        tv.put_values(&[0.0_f64, 6.0, 12.0], ..).unwrap();
        let mut lav = nc.add_variable::<f64>("lat", &["lat"]).unwrap();
        lav.put_values(&(0..10).map(|j| 33.0 + j as f64).collect::<Vec<_>>(), ..).unwrap();
        let mut lov = nc.add_variable::<f64>("lon", &["lon"]).unwrap();
        lov.put_values(&(0..12).map(|i| 124.0 + i as f64).collect::<Vec<_>>(), ..).unwrap();
        let mut v = nc.add_variable::<f32>("t2m", &["time", "lat", "lon"]).unwrap();
        v.put_attribute("units", "degC").unwrap();
        let vals: Vec<f32> = (0..360).map(|k| 15.0 + (k % 12) as f32).collect();
        v.put_values(&vals, ..).unwrap();
    }

    let resolved = ResolvedDescriptor::default();
    let backend = open_dataset(&src_nc, &resolved).unwrap();
    let mut storage = Arc::new(CachedStorage::new(backend, 16));
    let meta = storage.metadata().clone();
    let mut s = ViewerState::from_metadata(&meta, None);
    let sel_cmds = parse_command_line(":sel lon=125..128 lat=34..36").unwrap();
    s.apply_commands(sel_cmds, &meta).unwrap();
    let slice = compute_active_slice(&storage, &s).unwrap();

    let csv_path = base_dir.join("subset.csv");
    let w_csv = execute_write(
        WriteSource::Auto,
        &WriteTarget::File {
            path: csv_path.to_string_lossy().into_owned(),
            force: false,
        },
        &storage,
        &s,
        Some(&slice),
    )
    .expect("write subset CSV");
    assert!(w_csv.status.contains("12 rows"));
    let csv_text = std::fs::read_to_string(&csv_path).unwrap();
    assert!(csv_text.starts_with("i,j,lon,lat,value\n"));
    assert_eq!(csv_text.lines().count(), 13);

    assert!(
        execute_write(
            WriteSource::Auto,
            &WriteTarget::File {
                path: csv_path.to_string_lossy().into_owned(),
                force: false,
            },
            &storage,
            &s,
            Some(&slice),
        )
        .is_err(),
        ":w must refuse to overwrite existing file without '!'"
    );
    assert!(
        execute_write(
            WriteSource::Auto,
            &WriteTarget::File {
                path: csv_path.to_string_lossy().into_owned(),
                force: true,
            },
            &storage,
            &s,
            Some(&slice),
        )
        .is_ok(),
        ":w! must overwrite existing file"
    );

    #[cfg(unix)]
    {
        let pipe_out = execute_write(
            WriteSource::Auto,
            &WriteTarget::ShellPipe {
                command: "wc -l | tr -d ' '".to_string(),
            },
            &storage,
            &s,
            Some(&slice),
        )
        .expect(":w !wc -l");
        assert!(
            pipe_out
                .panel
                .as_ref()
                .unwrap()
                .lines
                .iter()
                .any(|l| l.trim() == "13")
        );

        let sh_out = run_shell_command("echo %t %v %B %t0", &storage, &s).expect("run :! echo");
        assert_eq!(sh_out.exit_code, 0);
        assert!(sh_out.panel.lines.iter().any(|l| {
            l.contains("src_korea.nc")
                && l.contains("t2m")
                && l.contains("125.0000,128.0000,34.0000,36.0000")
                && l.contains("2026-07-01T00:00")
        }));
    }

    #[cfg(windows)]
    {
        let pipe_err = execute_write(
            WriteSource::Auto,
            &WriteTarget::ShellPipe {
                command: "findstr foo".to_string(),
            },
            &storage,
            &s,
            Some(&slice),
        )
        .unwrap_err();
        assert_eq!(pipe_err, ncvi::app::external_io::WINDOWS_SHELL_UNSUPPORTED_MSG);

        let sh_err = run_shell_command("dir", &storage, &s).unwrap_err();
        assert_eq!(sh_err, ncvi::app::external_io::WINDOWS_SHELL_UNSUPPORTED_MSG);
    }

    let crop_nc = base_dir.join("crop.nc");
    let w_nc = execute_write(
        WriteSource::Auto,
        &WriteTarget::File {
            path: crop_nc.to_string_lossy().into_owned(),
            force: true,
        },
        &storage,
        &s,
        Some(&slice),
    )
    .expect("write NetCDF-4 crop");
    assert!(w_nc.status.contains("4x3 NetCDF-4"));

    let mut buf_mgr: Option<BufferManager> = None;
    edit_dataset_session(
        Some(&crop_nc.to_string_lossy()),
        false,
        &mut buf_mgr,
        &mut storage,
        &mut s,
        &resolved,
        16,
    )
    .expect(":e crop.nc");
    assert_eq!(storage.metadata().grid.dims(), (4, 3));
    assert_eq!(s.buffers.len(), 2);
    assert_eq!(s.active_buffer, 1);

    let back_idx = s.resolve_buffer_target("#").unwrap();
    assert_eq!(back_idx, 0);
    switch_buffer_session(
        buf_mgr.as_mut().unwrap(),
        back_idx,
        &mut storage,
        &mut s,
        &resolved,
    )
    .unwrap();
    assert_eq!(storage.metadata().grid.dims(), (12, 10));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[test]
fn builtin_toml_profile_catalog_multi_extends_cli_and_user_override() {
    use ncvi::descriptor::{
        CalendarKind, CliOverrides, DescriptorResolver, VerticalDirection, list_available_profiles,
    };

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_profiles_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    let user_dir = base_dir.join("user_profiles");
    std::fs::create_dir_all(&user_dir).unwrap();

    let bare_resolver = DescriptorResolver::default();
    let default_catalog = list_available_profiles(bare_resolver.search_dirs());
    assert_eq!(
        default_catalog.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        vec!["cmip6", "era5"]
    );
    let era5_builtin = bare_resolver
        .resolve(
            None,
            &CliOverrides {
                profile: Some("era5".to_string()),
                ..Default::default()
            },
        )
        .expect("resolve builtin era5");
    assert_eq!(era5_builtin.profile_chain.len(), 1);
    assert_eq!(
        era5_builtin.descriptor.variables["t2m"].alias.as_deref(),
        Some("temp2m")
    );
    assert_eq!(
        era5_builtin
            .descriptor
            .axes
            .as_ref()
            .unwrap()
            .z
            .as_ref()
            .unwrap()
            .positive,
        Some(VerticalDirection::Down)
    );

    let site_patch = base_dir.join("site_patch.toml");
    std::fs::write(
        &site_patch,
        r#"
version = 1
[axes.t]
calendar = "360_day"
[defaults]
colormap = "plasma"
"#,
    )
    .unwrap();

    let case_overlay = base_dir.join("case_kace.toml");
    std::fs::write(
        &case_overlay,
        r#"
version = 1
extends = ["cmip6", "site_patch.toml"]
[dataset]
title = "KACE-1-0-G SSP245 Korea"
"#,
    )
    .unwrap();

    let res = bare_resolver
        .resolve(
            Some(&case_overlay),
            &CliOverrides {
                colormap: Some("turbo".to_string()),
                ..Default::default()
            },
        )
        .expect("resolve multi-extends overlay");
    assert_eq!(
        res.descriptor.dataset.as_ref().unwrap().title.as_deref(),
        Some("KACE-1-0-G SSP245 Korea")
    );
    assert_eq!(
        res.descriptor.variables["sfcWind"].alias.as_deref(),
        Some("wind")
    );
    assert_eq!(
        res.descriptor.axes.as_ref().unwrap().t.as_ref().unwrap().calendar,
        Some(CalendarKind::Day360)
    );
    assert_eq!(
        res.descriptor.defaults.as_ref().unwrap().colormap.as_deref(),
        Some("turbo")
    );

    std::fs::write(
        user_dir.join("era5.toml"),
        r#"
version = 1
description = "Custom user ERA5 override"
[defaults]
colormap = "rdbu"
"#,
    )
    .unwrap();
    let user_resolver = DescriptorResolver::new(vec![user_dir.clone()]);
    let catalog = list_available_profiles(user_resolver.search_dirs());
    let era5_entry = catalog.iter().find(|e| e.name == "era5").unwrap();
    assert_eq!(era5_entry.description, "Custom user ERA5 override");
    let era5_res = user_resolver
        .resolve(
            None,
            &CliOverrides {
                profile: Some("era5".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        era5_res.descriptor.defaults.as_ref().unwrap().colormap.as_deref(),
        Some("rdbu")
    );

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn diagnostic_unknown_sentinel_metadata_mismatch_and_executable_toml_roundtrip() {
    use ncvi::descriptor::{DiagnosticSeverity, ResolvedDescriptor};
    use ncvi::storage::{DiagnoseOptions, NETCDF_FFI_LOCK, diagnose_dataset, open_dataset};

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_diag_toml_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let unknown_toml = base_dir.join("with_unknowns.toml");
    std::fs::write(
        &unknown_toml,
        r#"
version = 1
[axes.t]
dim = "time"
units = "unknown"
calendar = "unknown"

[axes.z]
dim = "plev"
positive = "unknown"

[grid]
grid_type = "unknown"
lon_var = "unknown"
lat_var = "unknown"
proj = "unknown"

[variables.tas]
fill_value = "unknown"
"#,
    )
    .unwrap();

    let resolver = DescriptorResolver::with_default_search_dirs();
    let res_unknown = resolver
        .resolve(
            Some(&unknown_toml),
            &CliOverrides {
                proj: Some("+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +R=6371000".to_string()),
                ..Default::default()
            },
        )
        .expect("TOML containing 'unknown' sentinels must parse cleanly");
    assert!(res_unknown.diagnostics.unknown_count() >= 7);
    assert!(
        !res_unknown
            .diagnostics
            .findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Unknown && f.field == "grid.proj"),
        "CLI override should resolve grid.proj unknown finding"
    );

    let broken_nc = base_dir.join("broken_met.nc");
    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&broken_nc).expect("create broken_met.nc");
        nc.add_dimension("time", 3).unwrap();
        nc.add_dimension("plev", 3).unwrap();
        nc.add_dimension("y", 4).unwrap();
        nc.add_dimension("x", 5).unwrap();

        let mut tv = nc.add_variable::<f64>("time", &["time"]).unwrap();
        tv.put_values(&[0.0, 6.0, 12.0], ..).unwrap();

        let mut zv = nc.add_variable::<f64>("plev", &["plev"]).unwrap();
        zv.put_attribute("units", "hPa").unwrap();
        zv.put_attribute("positive", "up").unwrap();
        zv.put_values(&[100_000.0, 50_000.0, 20_000.0], ..).unwrap();

        let mut tas = nc
            .add_variable::<f32>("tas", &["time", "plev", "y", "x"])
            .unwrap();
        tas.put_attribute("units", "K").unwrap();
        tas.put_attribute("long_name", "2m Air Temperature").unwrap();
        let mut vals = vec![20.0_f32; 3 * 3 * 4 * 5];
        for (idx, v) in vals.iter_mut().enumerate() {
            *v = 14.0 + ((idx % 13) as f32);
        }
        vals[0] = -9999.0;
        vals[1] = -9999.0;
        vals[2] = -9999.0;
        tas.put_values(&vals, ..).unwrap();
    }

    let base_res = ResolvedDescriptor::default();
    let backend = open_dataset(&broken_nc, &base_res).expect("open broken_met.nc");
    let diag = diagnose_dataset(
        backend.as_ref(),
        &base_res,
        &DiagnoseOptions {
            source_paths: vec![broken_nc.clone()],
            ..Default::default()
        },
    );

    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Unknown && f.field == "grid"
        }),
        "expected grid UNKNOWN finding; got: {:?}",
        diag.findings
    );
    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Unknown && f.field == "axes.t.units"
        }),
        "expected axes.t.units UNKNOWN finding"
    );
    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Mismatch && f.field == "axes.z.positive"
        }),
        "expected axes.z.positive MISMATCH finding"
    );
    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Mismatch && f.field == "axes.z.units"
        }),
        "expected axes.z.units MISMATCH finding (hPa vs Pa)"
    );
    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Mismatch && f.field == "variables.tas.fill_value"
        }),
        "expected variables.tas.fill_value MISMATCH finding (-9999)"
    );
    assert!(
        diag.findings.iter().any(|f| {
            f.severity == DiagnosticSeverity::Mismatch && f.field == "variables.tas.units"
        }),
        "expected variables.tas.units MISMATCH finding (K vs degC)"
    );

    let json_str = diag.render_json().expect("render diagnostic JSON");
    assert!(json_str.contains("\"mismatch\""));
    assert!(json_str.contains("variables.tas.fill_value"));

    let emitted = diag.render_executable_toml();
    assert!(emitted.contains("units = \"unknown\""));
    assert!(emitted.contains("grid_type = \"unknown\""));
    assert!(emitted.contains("[MISMATCH]"));
    let emitted_path = base_dir.join("emitted.toml");
    std::fs::write(&emitted_path, &emitted).unwrap();

    let resolved_emitted = resolver
        .resolve(Some(&emitted_path), &CliOverrides::default())
        .expect("emitted TOML with 'unknown' sentinels must parse cleanly");
    assert!(resolved_emitted.diagnostics.unknown_count() >= 4);
    let reopened = open_dataset(&broken_nc, &resolved_emitted)
        .expect("emitted TOML must open dataset using safe fallbacks");
    assert!(reopened.metadata().diagnostics.unknown_count() >= 4);

    let fixed_toml = base_dir.join("fixed.toml");
    std::fs::write(
        &fixed_toml,
        format!(
            r#"
version = 1
[dataset]
format = "netcdf"
files = ["{}"]

[axes.t]
dim = "time"
coord = "time"
units = "hours since 2026-07-01 00:00:00"
calendar = "standard"

[axes.z]
dim = "plev"
coord = "plev"
units = "Pa"
positive = "down"

[variables.tas]
units = "degC"
fill_value = -9999.0

[defaults]
variable = "tas"
"#,
            broken_nc
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        ),
    )
    .unwrap();

    let resolved_fixed = resolver
        .resolve(Some(&fixed_toml), &CliOverrides::default())
        .expect("fixed TOML resolves");
    let fixed_backend = open_dataset(&broken_nc, &resolved_fixed).expect("open with fixed TOML");
    let fixed_slice = fixed_backend
        .read_slice_2d(&SliceRequest::new("tas", 0, 0, 0))
        .expect("read masked slice");
    assert_eq!(fixed_slice.stats.nan_count, 3, "-9999 cells must now be masked to NaN");
    assert!(fixed_slice.stats.min >= 14.0 && fixed_slice.stats.max <= 26.0);
    assert_eq!(
        fixed_backend.metadata().t_axis.as_ref().unwrap().format_time_at(1).as_deref(),
        Some("2026-07-01 06:00")
    );
    let fixed_diag = diagnose_dataset(
        fixed_backend.as_ref(),
        &resolved_fixed,
        &DiagnoseOptions {
            source_paths: vec![broken_nc.clone()],
            ..Default::default()
        },
    );
    assert_eq!(
        fixed_diag.counts.mismatch, 0,
        "all metadata-vs-data mismatches must be resolved after editing TOML; got: {:?}",
        fixed_diag.findings
    );

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn nonstandard_netcdf_dim_coord_string_time_crs_stagger_and_typo_validation() {
    use ncvi::descriptor::{DiagnosticSeverity, ResolvedDescriptor, VerticalDirection};
    use ncvi::storage::{
        DiagnoseOptions, HorizontalGrid, NETCDF_FFI_LOCK, PointRef, diagnose_dataset, open_dataset,
    };

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_nonstd_map_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let weird_nc = base_dir.join("weird_roms_kma.nc");
    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&weird_nc).expect("create weird_roms_kma.nc");
        nc.add_dimension("rec", 3).unwrap();
        nc.add_dimension("c19", 19).unwrap();
        nc.add_dimension("k_lvl", 3).unwrap();
        nc.add_dimension("eta_rho", 4).unwrap();
        nc.add_dimension("xi_rho", 5).unwrap();
        nc.add_dimension("xi_u", 6).unwrap();

        let mut obs_date = nc
            .add_variable::<ncvi::storage::netcdf_backend::NcChar>("obs_date", &["rec", "c19"])
            .unwrap();
        let mut tchars = Vec::new();
        for s in [
            "2026-07-01_00:00:00",
            "2026-07-01_06:00:00",
            "2026-07-01_12:00:00",
        ] {
            tchars.extend(s.bytes().map(ncvi::storage::netcdf_backend::NcChar));
        }
        obs_date.put_values(&tchars, ..).unwrap();

        let mut sigma_h = nc.add_variable::<f64>("sigma_h", &["k_lvl"]).unwrap();
        sigma_h.put_values(&[1000.0, 500.0, 200.0], ..).unwrap();

        let mut lon_vals = Vec::with_capacity(5 * 4);
        let mut lat_vals = Vec::with_capacity(5 * 4);
        for i in 0..5 {
            for j in 0..4 {
                lon_vals.push(125.0 + (i as f64) * 1.5);
                lat_vals.push(34.0 + (j as f64) * 1.2);
            }
        }
        let mut glon = nc
            .add_variable::<f64>("glon_2d", &["xi_rho", "eta_rho"])
            .unwrap();
        glon.put_values(&lon_vals, ..).unwrap();
        let mut glat = nc
            .add_variable::<f64>("glat_2d", &["xi_rho", "eta_rho"])
            .unwrap();
        glat.put_values(&lat_vals, ..).unwrap();

        let mut crs = nc.add_variable::<i32>("kma_lcc", &[]).unwrap();
        crs.put_attribute("grid_mapping_name", "lambert_conformal_conic")
            .unwrap();
        crs.put_attribute("standard_parallel", vec![30.0_f64, 60.0_f64])
            .unwrap();
        crs.put_attribute("longitude_of_central_meridian", 126.0_f64)
            .unwrap();
        crs.put_attribute("latitude_of_projection_origin", 38.0_f64)
            .unwrap();
        crs.put_value(0_i32, ..).unwrap();

        let mut tmp = nc
            .add_variable::<f32>("TMP_2M", &["rec", "k_lvl", "eta_rho", "xi_rho"])
            .unwrap();
        tmp.put_attribute("units", "degC").unwrap();
        let tmp_data: Vec<f32> = (0..(3 * 3 * 4 * 5))
            .map(|k| 15.0 + (k % 10) as f32)
            .collect();
        tmp.put_values(&tmp_data, ..).unwrap();

        let mut u_stag = nc
            .add_variable::<f32>("U_STAG", &["rec", "k_lvl", "eta_rho", "xi_u"])
            .unwrap();
        u_stag.put_attribute("units", "m s-1").unwrap();
        let u_data: Vec<f32> = (0..(3 * 3 * 4 * 6))
            .map(|k| 2.0 + (k % 6) as f32)
            .collect();
        u_stag.put_values(&u_data, ..).unwrap();

        let mut aux = nc
            .add_variable::<f32>("aux_mask", &["eta_rho", "xi_rho"])
            .unwrap();
        aux.put_values(&[1.0_f32; 4 * 5], ..).unwrap();
    }

    let empty_res = ResolvedDescriptor::default();
    let cold_backend = open_dataset(&weird_nc, &empty_res).expect("cold open succeeds");
    assert!(cold_backend.metadata().plottable_variable_names().is_empty());
    let cold_diag = diagnose_dataset(
        cold_backend.as_ref(),
        &empty_res,
        &DiagnoseOptions {
            source_paths: vec![weird_nc.clone()],
            ..Default::default()
        },
    );
    assert!(cold_diag.counts.unknown >= 3);
    assert!(
        cold_diag
            .crs_candidates
            .iter()
            .any(|(n, _)| n == "kma_lcc"),
        "expected kma_lcc in crs_candidates; got: {:?}",
        cold_diag.crs_candidates
    );
    let cold_toml = cold_diag.render_executable_toml();
    assert!(cold_toml.contains("File Inventory"));
    assert!(cold_toml.contains("kma_lcc"));
    assert!(cold_toml.contains("TMP_2M"));

    let resolver = DescriptorResolver::with_default_search_dirs();
    let typo_toml = base_dir.join("typo.toml");
    std::fs::write(
        &typo_toml,
        r#"
version = 1
[axes.x]
dim = "xi_typo"
[axes.y]
dim = "eta_rho"
[grid]
lon_var = "glon_typo"
lat_var = "glat_2d"
crs_var = "crs_typo"
"#,
    )
    .unwrap();
    let typo_res = resolver
        .resolve(Some(&typo_toml), &CliOverrides::default())
        .unwrap();
    let typo_backend = open_dataset(&weird_nc, &typo_res).unwrap();
    let typo_findings = &typo_backend.metadata().diagnostics.findings;
    assert!(
        typo_findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Mismatch && f.field == "axes.x.dim"),
        "expected axes.x.dim typo mismatch; got: {typo_findings:?}"
    );
    assert!(
        typo_findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Mismatch && f.field == "grid.lon_var"),
        "expected grid.lon_var typo mismatch"
    );
    assert!(
        typo_findings
            .iter()
            .any(|f| f.severity == DiagnosticSeverity::Mismatch && f.field == "grid.crs_var"),
        "expected grid.crs_var typo mismatch"
    );

    let mapped_toml = base_dir.join("mapped.toml");
    std::fs::write(
        &mapped_toml,
        format!(
            r#"
version = 1
[dataset]
files = ["{}"]

[axes.t]
dim = "rec"
coord = "obs_date"

[axes.z]
dim = "k_lvl"
coord = "sigma_h"
units = "hPa"
positive = "down"

[axes.y]
dim = "eta_rho"

[axes.x]
dim = ["xi_rho", "xi_u"]

[grid]
grid_type = "curvilinear"
lon_var = "glon_2d"
lat_var = "glat_2d"
crs_var = "kma_lcc"

[variables.TMP_2M]
alias = "temp"

[variables.U_STAG]
stagger_axis = "x"

[variables.aux_mask]
is_coordinate = true
"#,
            weird_nc
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        ),
    )
    .unwrap();

    let mapped_res = resolver
        .resolve(Some(&mapped_toml), &CliOverrides::default())
        .unwrap();
    let mapped = open_dataset(&weird_nc, &mapped_res).expect("open via non-standard TOML mapping");
    let meta = mapped.metadata();
    assert_eq!(meta.plottable_variable_names(), vec!["TMP_2M", "U_STAG"]);
    assert_eq!(
        meta.t_axis.as_ref().unwrap().format_time_at(1).as_deref(),
        Some("2026-07-01 06:00")
    );
    assert_eq!(meta.z_axis.as_ref().unwrap().value_at(1), Some(500.0));
    assert_eq!(
        meta.z_axis.as_ref().unwrap().positive,
        Some(VerticalDirection::Down)
    );
    assert!(
        meta.grid_crs
            .as_deref()
            .is_some_and(|c| c.starts_with("lcc")),
        "expected LCC CRS from kma_lcc; got: {:?}",
        meta.grid_crs
    );
    assert_eq!(meta.grid.dims(), (5, 4));
    let (lo, la) = meta.grid.lon_lat_at(4, 3).expect("corner lon/lat");
    assert!((lo - 131.0).abs() < 1e-6 && (la - 37.6).abs() < 1e-6);

    let s_tmp = mapped
        .read_slice_2d(&SliceRequest::new("TMP_2M", 1, 1, 0))
        .expect("slice TMP_2M");
    assert_eq!((s_tmp.width, s_tmp.height), (5, 4));
    let s_u = mapped
        .read_slice_2d(&SliceRequest::new("U_STAG", 1, 1, 0))
        .expect("slice U_STAG");
    assert_eq!((s_u.width, s_u.height), (6, 4));

    let aws_nc = base_dir.join("weird_aws.nc");
    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&aws_nc).expect("create weird_aws.nc");
        nc.add_dimension("nrec", 2).unwrap();
        nc.add_dimension("npts", 3).unwrap();
        nc.add_dimension("idlen", 4).unwrap();

        let mut dnum = nc.add_variable::<i64>("date_num", &["nrec"]).unwrap();
        dnum.put_values(&[2026070100_i64, 2026070112_i64], ..)
            .unwrap();
        let mut plon = nc.add_variable::<f64>("pt_lon", &["npts"]).unwrap();
        plon.put_values(&[126.97, 126.53, 129.07], ..).unwrap();
        let mut plat = nc.add_variable::<f64>("pt_lat", &["npts"]).unwrap();
        plat.put_values(&[37.56, 33.49, 35.18], ..).unwrap();
        let mut stn = nc.add_string_variable("stn_cd", &["npts"]).unwrap();
        stn.put_string("RKSS", 0).unwrap();
        stn.put_string("RKPC", 1).unwrap();
        stn.put_string("RKPK", 2).unwrap();
        let mut tobs = nc
            .add_variable::<f32>("temp_obs", &["nrec", "npts"])
            .unwrap();
        tobs.put_attribute("units", "degC").unwrap();
        tobs.put_values(&[22.1_f32, 24.5, 23.0, 28.4, 29.1, 27.8], ..)
            .unwrap();
    }

    let aws_toml = base_dir.join("aws_map.toml");
    std::fs::write(
        &aws_toml,
        format!(
            r#"
version = 1
[dataset]
files = ["{}"]
[axes.t]
dim = "nrec"
coord = "date_num"
time_format = "yyyymmddhh"
[axes.p]
dim = "npts"
[grid]
grid_type = "unstructured"
lon_var = "pt_lon"
lat_var = "pt_lat"
id_var = "stn_cd"
"#,
            aws_nc
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        ),
    )
    .unwrap();
    let aws_res = resolver
        .resolve(Some(&aws_toml), &CliOverrides::default())
        .unwrap();
    let aws_backend = open_dataset(&aws_nc, &aws_res).expect("open weird_aws via TOML");
    let aws_meta = aws_backend.metadata();
    assert_eq!(aws_meta.plottable_variable_names(), vec!["temp_obs"]);
    assert_eq!(
        aws_meta.t_axis.as_ref().unwrap().format_time_at(1).as_deref(),
        Some("2026-07-01 12:00")
    );
    assert!(matches!(aws_meta.grid, HorizontalGrid::Unstructured1D { .. }));
    assert_eq!(aws_meta.grid.point_id_of(PointRef::Point(1)), Some("RKPC"));
    let aws_slice = aws_backend
        .read_slice_2d(&SliceRequest::new("temp_obs", 1, 0, 0))
        .expect("slice temp_obs");
    assert_eq!(aws_slice.get(1, 0), Some(29.1));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn phase32_streaming_reductions_nested_exprs_trig_wdir_and_derived_cache() {
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::{NETCDF_FFI_LOCK, open_dataset};

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_phase32_expr_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();

    let nc_path = base_dir.join("ens_5d.nc");
    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&nc_path).expect("create ens_5d.nc");
        nc.add_dimension("member", 3).unwrap();
        nc.add_dimension("time", 4).unwrap();
        nc.add_dimension("lev", 3).unwrap();
        nc.add_dimension("lat", 3).unwrap();
        nc.add_dimension("lon", 4).unwrap();

        let mut mv = nc.add_variable::<f64>("member", &["member"]).unwrap();
        mv.put_values(&[0.0, 1.0, 2.0], ..).unwrap();
        let mut tv = nc.add_variable::<f64>("time", &["time"]).unwrap();
        tv.put_attribute("units", "hours since 2026-07-01 00:00:00")
            .unwrap();
        tv.put_values(&[0.0, 6.0, 12.0, 18.0], ..).unwrap();
        let mut zv = nc.add_variable::<f64>("lev", &["lev"]).unwrap();
        zv.put_attribute("units", "hPa").unwrap();
        zv.put_values(&[850.0, 500.0, 200.0], ..).unwrap();
        let mut latv = nc.add_variable::<f64>("lat", &["lat"]).unwrap();
        latv.put_values(&[35.0, 36.0, 37.0], ..).unwrap();
        let mut lonv = nc.add_variable::<f64>("lon", &["lon"]).unwrap();
        lonv.put_values(&[126.0, 127.0, 128.0, 129.0], ..).unwrap();

        let mut tas = vec![0.0_f32; 3 * 4 * 3 * 3 * 4];
        let mut u = vec![0.0_f32; 3 * 4 * 3 * 3 * 4];
        let mut v = vec![0.0_f32; 3 * 4 * 3 * 3 * 4];
        for e in 0..3 {
            for t in 0..4 {
                for z in 0..3 {
                    for j in 0..3 {
                        for i in 0..4 {
                            let idx = ((((e * 4 + t) * 3 + z) * 3 + j) * 4) + i;
                            tas[idx] = 290.0 + (2 * e) as f32 + (3 * t) as f32 + (10 * z) as f32;
                            let spd = ((1 + e) * (1 + z)) as f32;
                            let (uu, vv) = match i {
                                0 => (spd, 0.0),
                                1 => (0.0, spd),
                                2 => (-spd, 0.0),
                                _ => (0.0, -spd),
                            };
                            u[idx] = uu;
                            v[idx] = vv;
                        }
                    }
                }
            }
        }
        let mut tas_var = nc
            .add_variable::<f32>("tas", &["member", "time", "lev", "lat", "lon"])
            .unwrap();
        tas_var.put_attribute("units", "K").unwrap();
        tas_var.put_values(&tas, ..).unwrap();

        let mut u_var = nc
            .add_variable::<f32>("u", &["member", "time", "lev", "lat", "lon"])
            .unwrap();
        u_var.put_attribute("units", "m s-1").unwrap();
        u_var.put_values(&u, ..).unwrap();

        let mut v_var = nc
            .add_variable::<f32>("v", &["member", "time", "lev", "lat", "lon"])
            .unwrap();
        v_var.put_attribute("units", "m s-1").unwrap();
        v_var.put_values(&v, ..).unwrap();
    }

    let backend = open_dataset(&nc_path, &ResolvedDescriptor::default()).unwrap();
    let storage = CachedStorage::new(backend, 32);

    let p0 = StorageSliceProvider::new(&storage, 0, 0, 0);
    let wdir = eval_expr(&parse_expr("wdir(u, v)").unwrap(), &p0).unwrap();
    assert!((wdir.get(0, 0).unwrap() - 270.0).abs() < 1e-3);
    assert!((wdir.get(1, 0).unwrap() - 180.0).abs() < 1e-3);
    assert!((wdir.get(2, 0).unwrap() - 90.0).abs() < 1e-3);
    assert!(wdir.get(3, 0).unwrap().abs() < 1e-3);

    let trig = eval_expr(&parse_expr("sin(deg2rad(wdir(u, v))) + cos(pi)").unwrap(), &p0).unwrap();
    assert!((trig.get(0, 0).unwrap() - (-2.0)).abs() < 1e-4);
    assert!(trig.get(2, 0).unwrap().abs() < 1e-4);

    let masked = eval_expr(&parse_expr("mask_below(wdir(u, v), 150)").unwrap(), &p0).unwrap();
    assert!(masked.get(0, 0).unwrap().is_finite());
    assert!(masked.get(2, 0).unwrap().is_nan());

    let p_e2 = StorageSliceProvider::new(&storage, 1, 1, 2);
    let mean_spd = eval_expr(&parse_expr("mean_e(hypot(u, v))").unwrap(), &p_e2).unwrap();
    assert!((mean_spd.get(0, 0).unwrap() - 4.0).abs() < 1e-4);

    let std_t = eval_expr(&parse_expr("std_e(tas - 273.15)").unwrap(), &p_e2).unwrap();
    let expected_std = (8.0_f32 / 3.0).sqrt();
    assert!((std_t.get(0, 0).unwrap() - expected_std).abs() < 1e-4);

    let range_e = eval_expr(&parse_expr("range_e(tas)").unwrap(), &p_e2).unwrap();
    assert!((range_e.get(0, 0).unwrap() - 4.0).abs() < 1e-4);

    let zscore_e = eval_expr(&parse_expr("zscore_e(tas)").unwrap(), &p_e2).unwrap();
    assert!((zscore_e.get(0, 0).unwrap() - 1.5_f32.sqrt()).abs() < 1e-4);

    let before_hits = storage.metrics().derived_hits;
    let anom_expr = parse_expr("anom_t(tas)").unwrap();
    for (t, expected) in [(0, -4.5_f32), (1, -1.5), (2, 1.5), (3, 4.5)] {
        let pt = StorageSliceProvider::new(&storage, t, 0, 0);
        let sl = eval_expr(&anom_expr, &pt).unwrap();
        assert!((sl.get(0, 0).unwrap() - expected).abs() < 1e-4);
    }
    let after_hits = storage.metrics().derived_hits;
    assert!(
        after_hits >= before_hits + 3,
        "expected mean_t(tas) derived cache hits across t=1..3 (before={before_hits}, after={after_hits})"
    );

    let p_t2 = StorageSliceProvider::new(&storage, 2, 1, 0);
    let d2 = eval_expr(&parse_expr("diff(tas, 2)").unwrap(), &p_t2).unwrap();
    assert!((d2.get(0, 0).unwrap() - 6.0).abs() < 1e-4);

    let roll3 = eval_expr(&parse_expr("roll_t(tas, 3)").unwrap(), &p_t2).unwrap();
    assert!((roll3.get(0, 0).unwrap() - 306.0).abs() < 1e-4);

    let max_z = eval_expr(&parse_expr("max_z(hypot(u, v))").unwrap(), &p_t2).unwrap();
    assert!((max_z.get(0, 0).unwrap() - 3.0).abs() < 1e-4);

    let dz = eval_expr(&parse_expr("diff_z(tas)").unwrap(), &p_t2).unwrap();
    assert!((dz.get(0, 0).unwrap() - 10.0).abs() < 1e-4);

    let nested = eval_expr(&parse_expr("mean_e(mean_t(tas))").unwrap(), &p0).unwrap();
    assert!((nested.get(0, 0).unwrap() - 296.5).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(unix)]
#[test]
fn unix_cli_stdout_purity_and_broken_pipe() {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let bin = env!("CARGO_BIN_EXE_ncvi");

    let csv_out = Command::new(bin)
        .args([
            "--demo",
            "-c",
            "d t2m - 273.15 | sel lon=125..130 lat=34..38 | ts | w - | q",
        ])
        .output()
        .expect("spawn ncvi csv stdout pipeline");
    assert!(
        csv_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&csv_out.stderr)
    );
    assert!(
        csv_out.stderr.is_empty(),
        "expected silent stderr on clean Unix filter run, got: {}",
        String::from_utf8_lossy(&csv_out.stderr)
    );
    let csv_text = String::from_utf8(csv_out.stdout).unwrap();
    let mut csv_lines = csv_text.lines();
    assert_eq!(csv_lines.next(), Some("index,coord,label,mean,min,max"));
    assert_eq!(csv_lines.count(), 24);

    let toml_out = Command::new(bin)
        .args(["--demo", "--emit-toml"])
        .output()
        .expect("spawn ncvi --emit-toml");
    assert!(toml_out.status.success());
    assert!(toml_out.stderr.is_empty());
    let parsed_toml: toml::Value = toml::from_str(&String::from_utf8(toml_out.stdout).unwrap())
        .expect("stdout of --emit-toml must be pure valid TOML");
    assert_eq!(parsed_toml.get("version").and_then(toml::Value::as_integer), Some(1));

    let json_out = Command::new(bin)
        .args(["--demo", "--diagnose", "--json"])
        .output()
        .expect("spawn ncvi --diagnose --json");
    assert!(json_out.status.success());
    assert!(json_out.stderr.is_empty());
    let parsed_json: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("stdout of --diagnose --json must be pure JSON");
    assert!(parsed_json.is_object());

    let mut child = Command::new(bin)
        .args(["--demo", "-c", "w - | q"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ncvi for broken pipe test");
    {
        let mut out_pipe = child.stdout.take().unwrap();
        let mut head_buf = [0_u8; 32];
        let _ = out_pipe.read_exact(&mut head_buf);
    }
    let status = child.wait().expect("wait after closing stdout pipe early");
    assert!(
        status.success(),
        "ncvi must exit 0 cleanly on EPIPE rather than panicking (status={status})"
    );

    let no_arg_out = Command::new(bin)
        .output()
        .expect("spawn ncvi with zero arguments");
    assert!(!no_arg_out.status.success());
    assert!(no_arg_out.stdout.is_empty());
    let no_arg_err = String::from_utf8_lossy(&no_arg_out.stderr);
    assert!(no_arg_err.contains("--demo"));
    assert!(no_arg_err.contains("--help"));
}

#[test]
fn text_split_pane_scrolling_and_consistent_window_control() {
    use ncvi::renderer::HudSnapshot;
    use ncvi::vim_state::{FocusedPane, InfoPanel, SecondaryPane, SplitLayout};

    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(32, 24, 6, 4)), 8);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    let slice = compute_active_slice(&storage, &state).unwrap();
    state.sync_scale_from_slice(&slice);
    state.set_text_pane_viewport(10, 60);

    let long_lines: Vec<String> = (1..=45)
        .map(|i| {
            format!(
                "row {:02}: {:<110} [end_{:02}]",
                i,
                "variable metadata description segment for horizontal panning test",
                i
            )
        })
        .collect();
    state.open_text_pane(InfoPanel {
        title: "INFO @vars (45 variables)".to_string(),
        lines: long_lines,
    });

    assert_eq!(
        state.layout,
        SplitLayout::HorizontalSplit {
            secondary: SecondaryPane::Text
        }
    );
    assert_eq!(state.focused_pane, FocusedPane::Secondary);
    let probe = state.probe(&slice, &meta);
    let hud = HudSnapshot::capture(&state, &meta, &slice, probe);
    assert!(hud.has_split);

    assert_eq!(state.handle_key(KeyInput::Char('j')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 1);
    state.handle_key(KeyInput::Char('5'));
    assert_eq!(state.handle_key(KeyInput::Char('j')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 6);
    assert_eq!(state.handle_key(KeyInput::CtrlD), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 11);
    assert_eq!(state.handle_key(KeyInput::CtrlU), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 6);

    assert_eq!(state.handle_key(KeyInput::Char('G')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 35);
    assert_eq!(state.handle_key(KeyInput::Char('k')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 34);

    state.handle_key(KeyInput::Char('1'));
    state.handle_key(KeyInput::Char('2'));
    assert_eq!(state.handle_key(KeyInput::Char('G')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 11);

    state.handle_key(KeyInput::Char('g'));
    assert_eq!(state.handle_key(KeyInput::Char('g')), StateAction::Redraw);
    assert_eq!(state.text_scroll_row, 0);

    assert_eq!(state.handle_key(KeyInput::Char('l')), StateAction::Redraw);
    assert_eq!(state.text_scroll_col, 4);
    assert_eq!(state.handle_key(KeyInput::Char('$')), StateAction::Redraw);
    assert!(state.text_scroll_col > 40);
    assert_eq!(state.handle_key(KeyInput::Char('0')), StateAction::Redraw);
    assert_eq!(state.text_scroll_col, 0);

    // Esc must not close split panes; lower-pane focus uses :close / Ctrl-W c, map focus uses :only / Ctrl-W o.
    state.handle_key(KeyInput::Escape);
    assert!(state.layout.is_split());
    assert_eq!(state.focused_pane, FocusedPane::Secondary);

    // While focused in the lower pane, Ctrl-W o (:only) refuses to discard the primary map.
    state.handle_key(KeyInput::CtrlW);
    state.handle_key(KeyInput::Char('o'));
    assert!(state.layout.is_split());
    assert!(state.apply_command(parse_command(":only").unwrap(), &meta).is_err());

    let orig_cursor = state.cursor;
    state.handle_key(KeyInput::Tab);
    assert_eq!(state.focused_pane, FocusedPane::PrimaryMap);
    state.handle_key(KeyInput::Char('l'));
    assert_eq!(state.cursor.i, orig_cursor.i + 1);
    assert_eq!(state.text_scroll_col, 0);

    // While focused on MAP, :close refuses to close the primary map, whereas :only closes the lower pane.
    assert!(state.apply_command(parse_command(":close").unwrap(), &meta).is_err());
    state.handle_key(KeyInput::CtrlW);
    state.handle_key(KeyInput::Char('j'));
    assert_eq!(state.focused_pane, FocusedPane::Secondary);
    assert_eq!(state.handle_key(KeyInput::Char('q')), StateAction::Quit);

    state.handle_key(KeyInput::CtrlW);
    state.handle_key(KeyInput::Char('c'));
    assert_eq!(state.layout, SplitLayout::SingleMap);
    assert_eq!(state.focused_pane, FocusedPane::PrimaryMap);
    assert!(state.info_panel.is_none());

    // Reopen and verify :only from MAP focus also closes the lower pane.
    state.open_text_pane(InfoPanel {
        title: "INFO reopen".to_string(),
        lines: vec!["line 1".to_string()],
    });
    state.handle_key(KeyInput::Tab);
    assert_eq!(state.focused_pane, FocusedPane::PrimaryMap);
    state.apply_command(parse_command(":only").unwrap(), &meta).unwrap();
    assert_eq!(state.layout, SplitLayout::SingleMap);
    assert!(state.info_panel.is_none());
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn korean_unicode_path_netcdf_roundtrip_and_open_file_overwrite_guard() {
    use std::sync::Arc;
    use ncvi::app::{compute_active_slice, execute_write};
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::storage::{CachedStorage, NETCDF_FFI_LOCK, open_dataset};
    use ncvi::vim_state::{ViewerState, WriteSource, WriteTarget};

    let base_dir = std::env::temp_dir().join(format!(
        "ncvi_test_한글_경로 테스트_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).expect("create Korean test dir");
    let nc_path = base_dir.join("샘플_기상.nc");

    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut nc = netcdf::create(&nc_path).expect("create NetCDF under Korean path");
        nc.add_dimension("lat", 4).unwrap();
        nc.add_dimension("lon", 5).unwrap();
        let mut lav = nc.add_variable::<f64>("lat", &["lat"]).unwrap();
        lav.put_values(&[34.0, 35.0, 36.0, 37.0], ..).unwrap();
        let mut lov = nc.add_variable::<f64>("lon", &["lon"]).unwrap();
        lov.put_values(&[125.0, 126.0, 127.0, 128.0, 129.0], ..).unwrap();
        let mut v = nc.add_variable::<f32>("t2m", &["lat", "lon"]).unwrap();
        v.put_attribute("units", "degC").unwrap();
        let vals: Vec<f32> = (0..20).map(|k| 20.0 + k as f32 * 0.5).collect();
        v.put_values(&vals, ..).unwrap();
    }

    let resolved = ResolvedDescriptor::default();
    let backend = open_dataset(&nc_path, &resolved).expect("open Korean path NetCDF");
    let storage = Arc::new(CachedStorage::new(backend, 8));
    let state = ViewerState::from_metadata(storage.metadata(), None);
    let slice = compute_active_slice(&storage, &state).expect("compute slice");
    assert_eq!(slice.width, 5);
    assert_eq!(slice.height, 4);

    // Overwriting the currently open source dataset must be refused cleanly (guards Windows NTFS lock).
    let overwrite_err = execute_write(
        WriteSource::Auto,
        &WriteTarget::File {
            path: nc_path.to_string_lossy().into_owned(),
            force: true,
        },
        &storage,
        &state,
        Some(&slice),
    )
    .expect_err("overwriting currently open dataset must be blocked");
    assert!(overwrite_err.contains("cannot overwrite currently open dataset"));

    // Writing to a separate Korean filename + overwriting it with `:w!` must succeed.
    let out_nc = base_dir.join("추출_결과.nc");
    let first_write = execute_write(
        WriteSource::Auto,
        &WriteTarget::File {
            path: out_nc.to_string_lossy().into_owned(),
            force: false,
        },
        &storage,
        &state,
        Some(&slice),
    )
    .expect("export to separate Korean NetCDF filename");
    assert!(first_write.status.contains("NetCDF-4"));

    let second_write = execute_write(
        WriteSource::Auto,
        &WriteTarget::File {
            path: out_nc.to_string_lossy().into_owned(),
            force: true,
        },
        &storage,
        &state,
        Some(&slice),
    )
    .expect(":w! must overwrite separate output file");
    assert!(second_write.status.contains("NetCDF-4"));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[cfg(feature = "netcdf-backend")]
#[test]
fn coastline_and_graticule_strict_geo_gate_options_and_curvilinear_projection() {
    use std::path::Path;
    use ncvi::descriptor::ResolvedDescriptor;
    use ncvi::renderer::{GeoOverlayCache, Rect, domain_has_valid_geography};
    use ncvi::storage::{
        CachedStorage, InMemoryBackend, InMemoryPointsBackend, NETCDF_FFI_LOCK, SpatialDomain,
        StorageBackend, open_dataset,
    };
    use ncvi::vim_state::{CoastlineMode, GridBox, InspectTarget, ViewerState, build_help_panel};

    // 1. Runtime :set coast / :set grid option grammar and :help lookup.
    let storage = CachedStorage::new(Box::new(InMemoryBackend::new(57, 53, 2, 1)), 4);
    let meta = storage.metadata().clone();
    let mut state = ViewerState::from_metadata(&meta, None);
    assert_eq!(state.coastline_mode, CoastlineMode::Auto);
    assert!(state.show_graticule);
    assert_eq!(state.query_option("coast").as_deref(), Some("auto"));
    assert_eq!(state.query_option("grid").as_deref(), Some("on"));

    state
        .apply_command(parse_command(":set coast=high nogrid").unwrap(), &meta)
        .unwrap();
    assert_eq!(state.coastline_mode, CoastlineMode::High);
    assert!(!state.show_graticule);

    state
        .apply_command(parse_command(":set coast! grid!").unwrap(), &meta)
        .unwrap();
    assert_eq!(state.coastline_mode, CoastlineMode::Off);
    assert!(state.show_graticule);

    state
        .apply_command(parse_command(":set coast graticule=off").unwrap(), &meta)
        .unwrap();
    assert_eq!(state.coastline_mode, CoastlineMode::Auto);
    assert!(!state.show_graticule);

    let coast_help = build_help_panel(&InspectTarget::Auto("coast".to_string()), &meta);
    assert!(coast_help.lines.iter().any(|l| l.contains("Natural Earth")));
    let grid_help = build_help_panel(&InspectTarget::Auto("grid".to_string()), &meta);
    assert!(grid_help.lines.iter().any(|l| l.contains("graticule")));

    // 2. Unprojected NetCDF with 1D x/y in km (and bare x/y without units) MUST fall back to
    // IndexOnly2D and emit ZERO coastlines or graticules.
    let base_dir = std::env::temp_dir().join(format!("ncvi_test_geo_gate_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&base_dir).unwrap();
    let km_nc = base_dir.join("les_km_unprojected.nc");
    let bare_nc = base_dir.join("bare_xy_index.nc");
    {
        let _ffi = NETCDF_FFI_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let mut nc1 = netcdf::create(&km_nc).unwrap();
        nc1.add_dimension("y", 16).unwrap();
        nc1.add_dimension("x", 20).unwrap();
        let mut xv = nc1.add_variable::<f64>("x", &["x"]).unwrap();
        xv.put_attribute("units", "km").unwrap();
        let xs: Vec<f64> = (0..20).map(|i| i as f64 * 2.0).collect();
        xv.put_values(&xs, ..).unwrap();
        let mut yv = nc1.add_variable::<f64>("y", &["y"]).unwrap();
        yv.put_attribute("units", "km").unwrap();
        let ys: Vec<f64> = (0..16).map(|j| j as f64 * 2.0).collect();
        yv.put_values(&ys, ..).unwrap();
        let mut wv = nc1.add_variable::<f32>("w", &["y", "x"]).unwrap();
        wv.put_values(&vec![1.0_f32; 320], ..).unwrap();

        let mut nc2 = netcdf::create(&bare_nc).unwrap();
        nc2.add_dimension("y", 16).unwrap();
        nc2.add_dimension("x", 20).unwrap();
        let mut bx = nc2.add_variable::<f64>("x", &["x"]).unwrap();
        bx.put_values(&xs, ..).unwrap();
        let mut by = nc2.add_variable::<f64>("y", &["y"]).unwrap();
        by.put_values(&ys, ..).unwrap();
        let mut qv = nc2.add_variable::<f32>("q", &["y", "x"]).unwrap();
        qv.put_values(&vec![2.0_f32; 320], ..).unwrap();
    }

    let resolved = ResolvedDescriptor::default();
    let map_rect = Rect::new(10.0, 10.0, 900.0, 620.0);
    for p in [&km_nc, &bare_nc] {
        let ds = open_dataset(p, &resolved).unwrap();
        assert!(
            matches!(ds.metadata().grid, SpatialDomain::IndexOnly2D { .. }),
            "expected IndexOnly2D for {}, got {}",
            p.display(),
            ds.metadata().grid.kind_name()
        );
        assert!(!domain_has_valid_geography(&ds.metadata().grid));
        let mut cache = GeoOverlayCache::default();
        cache.set_domain(&ds.metadata().grid);
        let geom = cache.prepare_geometry(
            GridBox::full(20, 16),
            None,
            None,
            false,
            CoastlineMode::Auto,
            true,
            map_rect,
            1.0,
        );
        assert!(geom.coastline_segments.is_empty());
        assert!(geom.graticule_segments.is_empty());
        assert!(geom.ticks.is_empty());
    }
    let _ = std::fs::remove_dir_all(&base_dir);

    // 3. Unstructured1D point cloud with valid geographic bounds emits coastlines & graticules.
    let pt_backend = InMemoryPointsBackend::new(64, 2, 1);
    let pt_meta = pt_backend.metadata().clone();
    assert!(domain_has_valid_geography(&pt_meta.grid));
    let pt_state = ViewerState::from_metadata(&pt_meta, None);
    let mut cache = GeoOverlayCache::default();
    cache.set_domain(&pt_meta.grid);
    let pt_geom = cache.prepare_geometry(
        pt_state.viewport,
        pt_state.geo_viewport,
        pt_state.full_geo_bounds,
        pt_state.y_descending,
        CoastlineMode::Auto,
        true,
        map_rect,
        1.0,
    );
    assert!(!pt_geom.coastline_segments.is_empty());
    assert!(!pt_geom.graticule_segments.is_empty());

    // 4. If the local 2377x2260 South Korea Transverse Mercator file is mounted, verify fast
    // curvilinear 1:10m coastline & 1-degree graticule projection.
    let sample_tm = Path::new(
        "/Volumes/archive/backup/20260824/agroclim/data/anal/nc/1991/tasmin_day_NAS_anal_r1i1p1f1_gn_19911201.nc",
    );
    if sample_tm.exists() {
        let ds = open_dataset(sample_tm, &resolved).expect("open 2377x2260 TM sample");
        assert!(domain_has_valid_geography(&ds.metadata().grid));
        let (w, h) = ds.metadata().grid.dims();
        let mut tm_cache = GeoOverlayCache::default();
        tm_cache.set_domain(&ds.metadata().grid);
        let retina_rect = Rect::new(20.0, 20.0, 1960.0, 1360.0);
        let tm_geom = tm_cache.prepare_geometry(
            GridBox::full(w, h),
            None,
            None,
            ds.metadata().grid.y_is_descending(),
            CoastlineMode::Auto,
            true,
            retina_rect,
            2.0,
        );
        assert!(
            tm_geom.coastline_segments.len() > 800,
            "expected rich 1:10m Korean Peninsula + island segments on 2377x2260 TM grid, got {}",
            tm_geom.coastline_segments.len()
        );
        assert!(tm_geom.ticks.iter().any(|t| t.label == "127°E"));
        assert!(tm_geom.ticks.iter().any(|t| t.label == "128°E"));
        assert!(tm_geom.ticks.iter().any(|t| t.label == "36°N"));

        // Smaller logical canvas (450x310 pt) coarsens graticule spacing cleanly to 2 degrees.
        let compact_geom = tm_cache.prepare_geometry(
            GridBox::full(w, h),
            None,
            None,
            ds.metadata().grid.y_is_descending(),
            CoastlineMode::Auto,
            true,
            map_rect,
            2.0,
        );
        assert!(compact_geom.ticks.iter().any(|t| t.label == "128°E"));
        assert!(compact_geom.ticks.iter().any(|t| t.label == "36°N"));
    }
}
