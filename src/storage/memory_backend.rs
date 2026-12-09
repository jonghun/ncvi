use std::path::PathBuf;

use crate::descriptor::{
    CalendarKind, DatasetFormat, LogicalAxis, MetadataDiagnostics, VerticalDirection,
};

use super::{
    CoordAxis, DatasetMetadata, HorizontalGrid, Slice2D, SliceRequest, StorageBackend,
    StorageError, VariableMeta,
};

pub struct InMemoryBackend {
    metadata: DatasetMetadata,
    nx: usize,
    ny: usize,
    nz: usize,
    nt: usize,
}

impl InMemoryBackend {
    pub fn demo() -> Self {
        Self::new(128, 96, 5, 24)
    }

    pub fn new(nx: usize, ny: usize, nz: usize, nt: usize) -> Self {
        let lon: Vec<f64> = (0..nx)
            .map(|i| 115.0 + 30.0 * (i as f64) / ((nx.saturating_sub(1).max(1)) as f64))
            .collect();
        let lat: Vec<f64> = (0..ny)
            .map(|j| 24.0 + 24.0 * (j as f64) / ((ny.saturating_sub(1).max(1)) as f64))
            .collect();

        let t_axis = CoordAxis {
            name: "time".to_string(),
            logical: LogicalAxis::T,
            len: nt,
            values: (0..nt).map(|t| (t as f64) * 3.0).collect(),
            labels: None,
            dates: None,
            units: Some("hours since 2026-07-01 00:00:00".to_string()),
            positive: None,
            calendar: Some(CalendarKind::Standard),
        };

        let pressure_levels = [1000.0, 850.0, 700.0, 500.0, 250.0];
        let z_vals: Vec<f64> = (0..nz)
            .map(|k| {
                pressure_levels
                    .get(k)
                    .copied()
                    .unwrap_or(1000.0 - (k as f64) * 100.0)
            })
            .collect();
        let z_axis = CoordAxis {
            name: "plev".to_string(),
            logical: LogicalAxis::Z,
            len: nz,
            values: z_vals,
            labels: None,
            dates: None,
            units: Some("hPa".to_string()),
            positive: Some(VerticalDirection::Down),
            calendar: None,
        };

        let dims_4d = vec![
            ("time".to_string(), nt),
            ("plev".to_string(), nz),
            ("lat".to_string(), ny),
            ("lon".to_string(), nx),
        ];
        let axes_4d = vec![
            Some(LogicalAxis::T),
            Some(LogicalAxis::Z),
            Some(LogicalAxis::Y),
            Some(LogicalAxis::X),
        ];

        let dims_ustag = vec![
            ("time".to_string(), nt),
            ("plev".to_string(), nz),
            ("lat".to_string(), ny),
            ("lon_stag".to_string(), nx + 1),
        ];

        let variables = vec![
            VariableMeta {
                name: "t2m".to_string(),
                alias: Some("temp".to_string()),
                long_name: Some("Air Temperature (Synthetic Synoptic Wave)".to_string()),
                units: Some("K".to_string()),
                dims: dims_4d.clone(),
                logical_axes: axes_4d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "u10".to_string(),
                alias: Some("u".to_string()),
                long_name: Some("Zonal Wind Component".to_string()),
                units: Some("m s-1".to_string()),
                dims: dims_4d.clone(),
                logical_axes: axes_4d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "v10".to_string(),
                alias: Some("v".to_string()),
                long_name: Some("Meridional Wind Component".to_string()),
                units: Some("m s-1".to_string()),
                dims: dims_4d.clone(),
                logical_axes: axes_4d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "u_stag".to_string(),
                alias: Some("ustag".to_string()),
                long_name: Some("X-Staggered Zonal Wind (Arakawa-C)".to_string()),
                units: Some("m s-1".to_string()),
                dims: dims_ustag,
                logical_axes: axes_4d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: Some(LogicalAxis::X),
            },
            VariableMeta {
                name: "tp".to_string(),
                alias: Some("precip".to_string()),
                long_name: Some("Accumulated Precipitation".to_string()),
                units: Some("mm".to_string()),
                dims: dims_4d,
                logical_axes: axes_4d,
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
        ];

        let metadata = DatasetMetadata {
            path: PathBuf::from("<in-memory:demo>"),
            format: DatasetFormat::Memory,
            title: Some("ncvi Synthetic East Asia 4D Demo".to_string()),
            variables,
            grid: HorizontalGrid::Regular2D { lon, lat },
            grid_crs: Some("longlat".to_string()),
            grid_provenance: super::GridProvenance {
                t_dim: Some("time".to_string()),
                z_dim: Some("lev".to_string()),
                y_dim: Some("lat".to_string()),
                x_dim: Some("lon".to_string()),
                lon_var: Some("lon".to_string()),
                lat_var: Some("lat".to_string()),
                all_dims: vec![
                    ("time".to_string(), nt),
                    ("lev".to_string(), nz),
                    ("lat".to_string(), ny),
                    ("lon".to_string(), nx),
                ],
                ..Default::default()
            },
            t_axis: Some(t_axis),
            z_axis: Some(z_axis),
            e_axis: None,
            diagnostics: MetadataDiagnostics::default(),
        };

        Self {
            metadata,
            nx,
            ny,
            nz,
            nt,
        }
    }
}

impl StorageBackend for InMemoryBackend {
    fn metadata(&self) -> &DatasetMetadata {
        &self.metadata
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError> {
        if req.t >= self.nt {
            return Err(StorageError::IndexOutOfBounds {
                axis: LogicalAxis::T,
                index: req.t,
                len: self.nt,
            });
        }
        if req.z >= self.nz {
            return Err(StorageError::IndexOutOfBounds {
                axis: LogicalAxis::Z,
                index: req.z,
                len: self.nz,
            });
        }

        let var_meta = self
            .metadata
            .variable(&req.var)
            .ok_or_else(|| StorageError::VariableNotFound(req.var.clone()))?;

        let phase = (req.t as f32) * 0.28;
        let level_factor = 1.0 + (req.z as f32) * 0.45;
        let width = if var_meta.name == "u_stag" {
            self.nx + 1
        } else {
            self.nx
        };
        let height = self.ny;
        let mut data = Vec::with_capacity(width * height);

        for j in 0..height {
            let yn = (j as f32) / (height.max(1) as f32);
            for i in 0..width {
                let xn = (i as f32) / (width.max(1) as f32);

                let mask_dx = xn - 0.24;
                let mask_dy = yn - 0.68;
                let is_masked = var_meta.name == "t2m"
                    && (mask_dx * mask_dx + mask_dy * mask_dy) < 0.008;
                if is_masked {
                    data.push(f32::NAN);
                    continue;
                }

                let cx = 0.5 + 0.18 * (phase * 0.7).cos();
                let cy = 0.48 + 0.12 * (phase * 0.5).sin();
                let dx = xn - cx;
                let dy = yn - cy;
                let r2 = dx * dx + dy * dy;

                let val = match var_meta.name.as_str() {
                    "t2m" => {
                        let meridional = 301.0 - 22.0 * yn - (req.z as f32) * 11.5;
                        let wave = 5.5 * (xn * std::f32::consts::TAU * 2.0 - phase).sin()
                            * (yn * std::f32::consts::PI).sin();
                        let cyclone_core = -8.0 * (-r2 / 0.018).exp();
                        meridional + wave + cyclone_core
                    }
                    "u10" | "u_stag" => {
                        let jet = 14.0 * level_factor * (-((yn - 0.55) / 0.18).powi(2)).exp();
                        let swirl = -22.0 * dy * (-r2 / 0.025).exp();
                        jet + swirl
                    }
                    "v10" => {
                        let rossby = 6.0 * (xn * std::f32::consts::TAU * 2.0 - phase).cos();
                        let swirl = 22.0 * dx * (-r2 / 0.025).exp();
                        rossby + swirl
                    }
                    "tp" => {
                        let rain_band =
                            12.0 * (-((dx - 0.06).powi(2) + (dy + 0.04).powi(2)) / 0.02).exp();
                        ((req.t + 1) as f32) * (0.4 + rain_band)
                    }
                    _ => return Err(StorageError::VariableNotFound(req.var.clone())),
                };
                data.push(val);
            }
        }

        Ok(Slice2D::new(width, height, data))
    }
}

pub struct InMemoryPointsBackend {
    metadata: DatasetMetadata,
    lons: Vec<f64>,
    lats: Vec<f64>,
    nz: usize,
    nt: usize,
}

impl InMemoryPointsBackend {
    pub fn demo() -> Self {
        Self::new(4096, 5, 24)
    }

    pub fn new(n_points: usize, nz: usize, nt: usize) -> Self {
        let mut lons = Vec::with_capacity(n_points);
        let mut lats = Vec::with_capacity(n_points);
        let mut ids = Vec::with_capacity(n_points);

        let named_stations: &[(&str, f64, f64)] = &[
            ("Seoul", 126.97, 37.56),
            ("Busan", 129.07, 35.17),
            ("Incheon", 126.70, 37.45),
            ("Daegu", 128.60, 35.87),
            ("Daejeon", 127.38, 36.35),
            ("Gwangju", 126.85, 35.16),
            ("Ulsan", 129.31, 35.54),
            ("Jeju", 126.53, 33.49),
            ("Gangneung", 128.88, 37.75),
            ("Mokpo", 126.39, 34.81),
        ];

        for &(name, lo, la) in named_stations.iter().take(n_points) {
            lons.push(lo);
            lats.push(la);
            ids.push(name.to_string());
        }

        let g = 1.324_717_957_244_746_f64;
        let a1 = 1.0 / g;
        let a2 = 1.0 / (g * g);
        let mut idx = 1_usize;
        while lons.len() < n_points {
            let u = (0.5 + a1 * (idx as f64)).fract();
            let v = (0.5 + a2 * (idx as f64)).fract();
            let (lo, la) = if idx.is_multiple_of(3) {
                (124.0 + u * 8.0, 33.0 + v * 7.0)
            } else {
                (115.0 + u * 30.0, 24.0 + v * 24.0)
            };
            lons.push(lo);
            lats.push(la);
            ids.push(format!("P{:04}", lons.len() - 1));
            idx += 1;
        }

        let t_axis = CoordAxis {
            name: "time".to_string(),
            logical: LogicalAxis::T,
            len: nt,
            values: (0..nt).map(|t| (t as f64) * 3.0).collect(),
            labels: None,
            dates: None,
            units: Some("hours since 2026-07-01 00:00:00".to_string()),
            positive: None,
            calendar: Some(CalendarKind::Standard),
        };
        let pressure_levels = [1000.0, 850.0, 700.0, 500.0, 250.0];
        let z_axis = CoordAxis {
            name: "plev".to_string(),
            logical: LogicalAxis::Z,
            len: nz,
            values: (0..nz)
                .map(|k| {
                    pressure_levels
                        .get(k)
                        .copied()
                        .unwrap_or(1000.0 - (k as f64) * 100.0)
                })
                .collect(),
            labels: None,
            dates: None,
            units: Some("hPa".to_string()),
            positive: Some(VerticalDirection::Down),
            calendar: None,
        };

        let dims_3d = vec![
            ("time".to_string(), nt),
            ("plev".to_string(), nz),
            ("ncol".to_string(), n_points),
        ];
        let axes_3d = vec![
            Some(LogicalAxis::T),
            Some(LogicalAxis::Z),
            Some(LogicalAxis::Point),
        ];

        let variables = vec![
            VariableMeta {
                name: "t2m".to_string(),
                alias: Some("temp".to_string()),
                long_name: Some("Air Temperature (Unstructured Mesh / Stations)".to_string()),
                units: Some("K".to_string()),
                dims: dims_3d.clone(),
                logical_axes: axes_3d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "u10".to_string(),
                alias: Some("u".to_string()),
                long_name: Some("Zonal Wind (Unstructured)".to_string()),
                units: Some("m s-1".to_string()),
                dims: dims_3d.clone(),
                logical_axes: axes_3d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "v10".to_string(),
                alias: Some("v".to_string()),
                long_name: Some("Meridional Wind (Unstructured)".to_string()),
                units: Some("m s-1".to_string()),
                dims: dims_3d.clone(),
                logical_axes: axes_3d.clone(),
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
            VariableMeta {
                name: "tp".to_string(),
                alias: Some("precip".to_string()),
                long_name: Some("Accumulated Precipitation (Unstructured)".to_string()),
                units: Some("mm".to_string()),
                dims: dims_3d,
                logical_axes: axes_3d,
                is_coordinate: false,
                fill_value: Some(f64::NAN),
                missing_value: None,
                scale_factor: 1.0,
                add_offset: 0.0,
                valid_min: None,
                valid_max: None,
                stagger_axis: None,
            },
        ];

        let metadata = DatasetMetadata {
            path: PathBuf::from("<in-memory:demo-points>"),
            format: DatasetFormat::Memory,
            title: Some("ncvi Unstructured East Asia Mesh / AWS Point Cloud Demo".to_string()),
            variables,
            grid: HorizontalGrid::Unstructured1D {
                lon: lons.clone(),
                lat: lats.clone(),
                ids: Some(ids),
            },
            grid_crs: Some("longlat".to_string()),
            grid_provenance: super::GridProvenance {
                t_dim: Some("time".to_string()),
                z_dim: Some("lev".to_string()),
                p_dim: Some("ncol".to_string()),
                lon_var: Some("lon".to_string()),
                lat_var: Some("lat".to_string()),
                all_dims: vec![
                    ("time".to_string(), nt),
                    ("lev".to_string(), nz),
                    ("ncol".to_string(), lons.len()),
                ],
                ..Default::default()
            },
            t_axis: Some(t_axis),
            z_axis: Some(z_axis),
            e_axis: None,
            diagnostics: MetadataDiagnostics::default(),
        };

        Self {
            metadata,
            lons,
            lats,
            nz,
            nt,
        }
    }
}

impl StorageBackend for InMemoryPointsBackend {
    fn metadata(&self) -> &DatasetMetadata {
        &self.metadata
    }

    fn read_slice_2d(&self, req: &SliceRequest) -> Result<Slice2D, StorageError> {
        if req.t >= self.nt {
            return Err(StorageError::IndexOutOfBounds {
                axis: LogicalAxis::T,
                index: req.t,
                len: self.nt,
            });
        }
        if req.z >= self.nz {
            return Err(StorageError::IndexOutOfBounds {
                axis: LogicalAxis::Z,
                index: req.z,
                len: self.nz,
            });
        }
        let var_meta = self
            .metadata
            .variable(&req.var)
            .ok_or_else(|| StorageError::VariableNotFound(req.var.clone()))?;

        let n = self.lons.len();
        let phase = (req.t as f32) * 0.28;
        let z_fac = 1.0 + (req.z as f32) * 0.45;
        let mut data = Vec::with_capacity(n);

        for p in 0..n {
            let xn = ((self.lons[p] - 115.0) / 30.0) as f32;
            let yn = ((self.lats[p] - 24.0) / 24.0) as f32;

            if var_meta.name == "t2m" && p > 10 && p % 47 == 0 {
                data.push(f32::NAN);
                continue;
            }

            let cx = 0.46 + 0.16 * (phase * 0.7).cos();
            let cy = 0.50 + 0.12 * (phase * 0.5).sin();
            let dx = xn - cx;
            let dy = yn - cy;
            let r2 = dx * dx + dy * dy;

            let val = match var_meta.name.as_str() {
                "t2m" => {
                    let meridional = 301.0 - 22.0 * yn - (req.z as f32) * 11.5;
                    let wave = 5.5
                        * (xn * std::f32::consts::TAU * 2.0 - phase).sin()
                        * (yn * std::f32::consts::PI).sin();
                    let core = -7.5 * (-r2 / 0.018).exp();
                    meridional + wave + core
                }
                "u10" => {
                    let jet = 14.0 * z_fac * (-((yn - 0.55) / 0.18).powi(2)).exp();
                    jet - 20.0 * dy * (-r2 / 0.025).exp()
                }
                "v10" => {
                    6.0 * (xn * std::f32::consts::TAU * 2.0 - phase).cos()
                        + 20.0 * dx * (-r2 / 0.025).exp()
                }
                "tp" => {
                    let rain =
                        12.0 * (-((dx - 0.05).powi(2) + (dy + 0.03).powi(2)) / 0.02).exp();
                    ((req.t + 1) as f32) * (0.4 + rain)
                }
                _ => return Err(StorageError::VariableNotFound(req.var.clone())),
            };
            data.push(val);
        }

        Ok(Slice2D::new(n, 1, data))
    }
}
