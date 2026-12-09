use super::Slice2D;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointRef {
    Grid { i: usize, j: usize },
    Point(usize),
}

impl PointRef {
    #[inline]
    pub fn linear_index(self, width: usize) -> usize {
        match self {
            Self::Grid { i, j } => j * width + i,
            Self::Point(idx) => idx,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompassDir {
    West,
    East,
    North,
    South,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoJumpTarget {
    WestEdge,
    EastEdge,
    NorthEdge,
    SouthEdge,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterpMethod {
    #[default]
    Bilinear,
    Bicubic,
    Nearest,
}

impl InterpMethod {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bilinear" | "linear" | "bilin" => Some(Self::Bilinear),
            "bicubic" | "cubic" | "bicub" => Some(Self::Bicubic),
            "nearest" | "nn" | "near" => Some(Self::Nearest),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::Bicubic => "bicubic",
            Self::Nearest => "nearest",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SampleKernel {
    Empty,
    Single(usize),
    Weighted {
        terms: Vec<(usize, f32)>,
        min_valid_weight: f32,
    },
    Bicubic4x4 {
        indices: [usize; 16],
        fx: f32,
        fy: f32,
        fallback: [(usize, f32); 4],
    },
}

#[derive(Debug, Clone)]
pub struct TransectSample {
    pub lon: f64,
    pub lat: f64,
    pub nearest: Option<PointRef>,
    pub kernel: SampleKernel,
}

impl TransectSample {
    pub fn evaluate(&self, slice: &Slice2D) -> f32 {
        match &self.kernel {
            SampleKernel::Empty => f32::NAN,
            SampleKernel::Single(idx) => slice.data.get(*idx).copied().unwrap_or(f32::NAN),
            SampleKernel::Weighted {
                terms,
                min_valid_weight,
            } => {
                let mut sum_wv = 0.0_f64;
                let mut sum_w = 0.0_f64;
                let mut total_w = 0.0_f64;
                for &(idx, w) in terms {
                    let wf = w as f64;
                    total_w += wf;
                    if let Some(&v) = slice.data.get(idx)
                        && v.is_finite()
                    {
                        sum_wv += wf * (v as f64);
                        sum_w += wf;
                    }
                }
                if total_w > 0.0 && sum_w >= total_w * (*min_valid_weight as f64) && sum_w > 0.0 {
                    (sum_wv / sum_w) as f32
                } else {
                    f32::NAN
                }
            }
            SampleKernel::Bicubic4x4 {
                indices,
                fx,
                fy,
                fallback,
            } => {
                let mut vals = [0.0_f32; 16];
                let mut all_finite = true;
                for (k, &idx) in indices.iter().enumerate() {
                    let v = slice.data.get(idx).copied().unwrap_or(f32::NAN);
                    if !v.is_finite() {
                        all_finite = false;
                        break;
                    }
                    vals[k] = v;
                }
                if all_finite {
                    let mut col = [0.0_f32; 4];
                    for (r, slot) in col.iter_mut().enumerate() {
                        let base = r * 4;
                        *slot = catmull_rom(
                            *fx,
                            vals[base],
                            vals[base + 1],
                            vals[base + 2],
                            vals[base + 3],
                        );
                    }
                    catmull_rom(*fy, col[0], col[1], col[2], col[3])
                } else {
                    let mut sum_wv = 0.0_f64;
                    let mut sum_w = 0.0_f64;
                    let mut total_w = 0.0_f64;
                    for &(idx, w) in fallback {
                        let wf = w as f64;
                        total_w += wf;
                        if let Some(&v) = slice.data.get(idx)
                            && v.is_finite()
                        {
                            sum_wv += wf * (v as f64);
                            sum_w += wf;
                        }
                    }
                    if total_w > 0.0 && sum_w >= total_w * 0.5 && sum_w > 0.0 {
                        (sum_wv / sum_w) as f32
                    } else {
                        f32::NAN
                    }
                }
            }
        }
    }
}

pub fn haversine_km(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    const EARTH_RADIUS_KM: f64 = 6371.0088;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = signed_lon_delta_deg(lon2, lon1).to_radians();
    let a = (dlat * 0.5).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon * 0.5).sin().powi(2);
    let c = 2.0 * a.clamp(0.0, 1.0).sqrt().asin();
    EARTH_RADIUS_KM * c
}

#[inline]
fn catmull_rom(t: f32, p0: f32, p1: f32, p2: f32, p3: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

#[derive(Debug, Clone)]
pub enum SpatialDomain {
    Regular2D { lon: Vec<f64>, lat: Vec<f64> },
    Curvilinear2D {
        width: usize,
        height: usize,
        lon: Vec<f64>,
        lat: Vec<f64>,
    },
    Unstructured1D {
        lon: Vec<f64>,
        lat: Vec<f64>,
        ids: Option<Vec<String>>,
    },
    IndexOnly2D { width: usize, height: usize },
}

pub type HorizontalGrid = SpatialDomain;

impl SpatialDomain {
    pub fn dims(&self) -> (usize, usize) {
        match self {
            Self::Regular2D { lon, lat } => (lon.len(), lat.len()),
            Self::Curvilinear2D { width, height, .. } | Self::IndexOnly2D { width, height } => {
                (*width, *height)
            }
            Self::Unstructured1D { lon, .. } => (lon.len(), 1),
        }
    }

    pub fn point_count(&self) -> usize {
        match self {
            Self::Regular2D { lon, lat } => lon.len() * lat.len(),
            Self::Curvilinear2D { width, height, .. } | Self::IndexOnly2D { width, height } => {
                width * height
            }
            Self::Unstructured1D { lon, .. } => lon.len(),
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Regular2D { .. } => "regular_2d",
            Self::Curvilinear2D { .. } => "curvilinear_2d",
            Self::Unstructured1D { .. } => "unstructured_1d",
            Self::IndexOnly2D { .. } => "index_only_2d",
        }
    }

    pub fn is_unstructured(&self) -> bool {
        matches!(self, Self::Unstructured1D { .. })
    }

    #[inline]
    pub fn lon_lat_at(&self, i: usize, j: usize) -> Option<(f64, f64)> {
        match self {
            Self::Regular2D { lon, lat } => Some((*lon.get(i)?, *lat.get(j)?)),
            Self::Curvilinear2D {
                width,
                height,
                lon,
                lat,
            } => {
                if i < *width && j < *height {
                    let idx = j * *width + i;
                    Some((*lon.get(idx)?, *lat.get(idx)?))
                } else {
                    None
                }
            }
            Self::Unstructured1D { lon, lat, .. } => Some((*lon.get(i)?, *lat.get(i)?)),
            Self::IndexOnly2D { .. } => None,
        }
    }

    #[inline]
    pub fn lon_lat_of(&self, pt: PointRef) -> Option<(f64, f64)> {
        match pt {
            PointRef::Grid { i, j } => self.lon_lat_at(i, j),
            PointRef::Point(idx) => match self {
                Self::Unstructured1D { lon, lat, .. } => Some((*lon.get(idx)?, *lat.get(idx)?)),
                Self::Regular2D { lon, lat } => {
                    let w = lon.len();
                    if w == 0 {
                        return None;
                    }
                    let i = idx % w;
                    let j = idx / w;
                    Some((*lon.get(i)?, *lat.get(j)?))
                }
                Self::Curvilinear2D { lon, lat, .. } => Some((*lon.get(idx)?, *lat.get(idx)?)),
                Self::IndexOnly2D { .. } => None,
            },
        }
    }

    pub fn point_id_of(&self, pt: PointRef) -> Option<&str> {
        let Self::Unstructured1D { ids: Some(ids), .. } = self else {
            return None;
        };
        let idx = match pt {
            PointRef::Point(idx) => idx,
            PointRef::Grid { i, .. } => i,
        };
        ids.get(idx).map(String::as_str)
    }

    pub fn coordinate_bounds(&self) -> Option<((f64, f64), (f64, f64))> {
        let (lons, lats): (&[f64], &[f64]) = match self {
            Self::Regular2D { lon, lat }
            | Self::Curvilinear2D { lon, lat, .. }
            | Self::Unstructured1D { lon, lat, .. } => (lon, lat),
            Self::IndexOnly2D { .. } => return None,
        };
        let mut lon_min = f64::INFINITY;
        let mut lon_max = f64::NEG_INFINITY;
        for &v in lons {
            if v.is_finite() {
                lon_min = lon_min.min(v);
                lon_max = lon_max.max(v);
            }
        }
        let mut lat_min = f64::INFINITY;
        let mut lat_max = f64::NEG_INFINITY;
        for &v in lats {
            if v.is_finite() {
                lat_min = lat_min.min(v);
                lat_max = lat_max.max(v);
            }
        }
        if lon_min.is_finite() && lat_min.is_finite() {
            Some(((lon_min, lon_max), (lat_min, lat_max)))
        } else {
            None
        }
    }

    pub fn y_is_descending(&self) -> bool {
        match self {
            Self::Regular2D { lat, .. } => {
                lat.len() >= 2
                    && lat[0].is_finite()
                    && lat[lat.len() - 1].is_finite()
                    && lat[0] > lat[lat.len() - 1]
            }
            Self::Curvilinear2D {
                width,
                height,
                lat,
                ..
            } => {
                if *width == 0 || *height < 2 {
                    return false;
                }
                let mid_i = *width / 2;
                let top = lat[mid_i];
                let bot = lat[(*height - 1) * *width + mid_i];
                top.is_finite() && bot.is_finite() && top > bot
            }
            Self::Unstructured1D { .. } | Self::IndexOnly2D { .. } => false,
        }
    }

    pub fn nearest_point(&self, target_lon: f64, target_lat: f64) -> Option<PointRef> {
        match self {
            Self::Regular2D { lon, lat } => {
                let i = lon
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.is_finite())
                    .min_by(|(_, a), (_, b)| {
                        lon_diff_deg(**a, target_lon).total_cmp(&lon_diff_deg(**b, target_lon))
                    })
                    .map(|(idx, _)| idx)?;
                let j = lat
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.is_finite())
                    .min_by(|(_, a), (_, b)| {
                        (*a - target_lat).abs().total_cmp(&(*b - target_lat).abs())
                    })
                    .map(|(idx, _)| idx)?;
                Some(PointRef::Grid { i, j })
            }
            Self::Curvilinear2D {
                width,
                height,
                lon,
                lat,
            } => {
                let mut best: Option<(usize, usize, f64)> = None;
                for j in 0..*height {
                    for i in 0..*width {
                        let idx = j * *width + i;
                        let dl = lon_diff_deg(lon[idx], target_lon);
                        let da = lat[idx] - target_lat;
                        let dist2 = dl * dl + da * da;
                        if dist2.is_finite() && best.is_none_or(|(_, _, b)| dist2 < b) {
                            best = Some((i, j, dist2));
                        }
                    }
                }
                best.map(|(i, j, _)| PointRef::Grid { i, j })
            }
            Self::Unstructured1D { lon, lat, .. } => {
                let mut best: Option<(usize, f64)> = None;
                for idx in 0..lon.len().min(lat.len()) {
                    let dl = lon_diff_deg(lon[idx], target_lon);
                    let da = lat[idx] - target_lat;
                    let dist2 = dl * dl + da * da;
                    if dist2.is_finite() && best.is_none_or(|(_, b)| dist2 < b) {
                        best = Some((idx, dist2));
                    }
                }
                best.map(|(idx, _)| PointRef::Point(idx))
            }
            Self::IndexOnly2D { .. } => None,
        }
    }

    pub fn nearest_cell(&self, target_lon: f64, target_lat: f64) -> Option<(usize, usize)> {
        match self.nearest_point(target_lon, target_lat)? {
            PointRef::Grid { i, j } => Some((i, j)),
            PointRef::Point(idx) => Some((idx, 0)),
        }
    }

    pub fn select_points_in_lonlat(
        &self,
        lon_range: Option<(f64, f64)>,
        lat_range: Option<(f64, f64)>,
    ) -> Vec<usize> {
        let lon_norm = lon_range.map(|(a, b)| (a.min(b), a.max(b)));
        let lat_norm = lat_range.map(|(a, b)| (a.min(b), a.max(b)));
        let mut out = Vec::new();

        match self {
            Self::Regular2D { lon, lat } => {
                let nx = lon.len();
                let matching_i: Vec<usize> = lon
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| lon_in_range(**x, lon_norm))
                    .map(|(i, _)| i)
                    .collect();
                let matching_j: Vec<usize> = lat
                    .iter()
                    .enumerate()
                    .filter(|(_, y)| lat_in_range(**y, lat_norm))
                    .map(|(j, _)| j)
                    .collect();
                out.reserve(matching_i.len() * matching_j.len());
                for &j in &matching_j {
                    let row = j * nx;
                    for &i in &matching_i {
                        out.push(row + i);
                    }
                }
            }
            Self::Curvilinear2D { lon, lat, .. } | Self::Unstructured1D { lon, lat, .. } => {
                for idx in 0..lon.len().min(lat.len()) {
                    if lon_in_range(lon[idx], lon_norm) && lat_in_range(lat[idx], lat_norm) {
                        out.push(idx);
                    }
                }
            }
            Self::IndexOnly2D { .. } => {}
        }

        out
    }

    pub fn step_directional(&self, current: PointRef, dir: CompassDir) -> PointRef {
        self.step_directional_in_bounds(current, dir, None)
    }

    pub fn step_directional_in_bounds(
        &self,
        current: PointRef,
        dir: CompassDir,
        bounds: Option<((f64, f64), (f64, f64))>,
    ) -> PointRef {
        match (self, current) {
            (Self::Unstructured1D { lon, lat, .. }, PointRef::Point(cur)) => {
                let (Some(&clon), Some(&clat)) = (lon.get(cur), lat.get(cur)) else {
                    return current;
                };
                let (lon_range, lat_range) = match bounds {
                    Some((lr, ar)) => (Some(lr), Some(ar)),
                    None => (None, None),
                };
                let mut best_cone: Option<(usize, f64)> = None;
                let mut best_wide: Option<(usize, f64)> = None;

                for idx in 0..lon.len().min(lat.len()) {
                    if idx == cur {
                        continue;
                    }
                    let lo = lon[idx];
                    let la = lat[idx];
                    if !lo.is_finite() || !la.is_finite() {
                        continue;
                    }
                    if bounds.is_some()
                        && (!lon_in_range(lo, lon_range) || !lat_in_range(la, lat_range))
                    {
                        continue;
                    }
                    let dx = signed_lon_delta_deg(lo, clon);
                    let dy = la - clat;
                    let (primary, ortho) = match dir {
                        CompassDir::East => (dx, dy.abs()),
                        CompassDir::West => (-dx, dy.abs()),
                        CompassDir::North => (dy, dx.abs()),
                        CompassDir::South => (-dy, dx.abs()),
                    };
                    if primary <= 1e-9 {
                        continue;
                    }
                    if ortho <= primary {
                        let score = primary * primary + (ortho * 1.75) * (ortho * 1.75);
                        if best_cone.is_none_or(|(_, b)| score < b) {
                            best_cone = Some((idx, score));
                        }
                    } else {
                        let score = primary * primary + (ortho * 2.5) * (ortho * 2.5);
                        if best_wide.is_none_or(|(_, b)| score < b) {
                            best_wide = Some((idx, score));
                        }
                    }
                }
                best_cone
                    .or(best_wide)
                    .map_or(current, |(idx, _)| PointRef::Point(idx))
            }
            _ => current,
        }
    }

    pub fn jump_in_bounds(
        &self,
        target: GeoJumpTarget,
        current: PointRef,
        bounds: Option<((f64, f64), (f64, f64))>,
    ) -> PointRef {
        let Self::Unstructured1D { lon, lat, .. } = self else {
            return current;
        };
        let (lon_range, lat_range) = match bounds {
            Some((lr, ar)) => (Some(lr), Some(ar)),
            None => (None, None),
        };
        let (center_lon, center_lat) = match bounds {
            Some(((lo0, lo1), (la0, la1))) => ((lo0 + lo1) * 0.5, (la0 + la1) * 0.5),
            None => match self.coordinate_bounds() {
                Some(((lo0, lo1), (la0, la1))) => ((lo0 + lo1) * 0.5, (la0 + la1) * 0.5),
                None => return current,
            },
        };

        let mut best: Option<(usize, f64)> = None;
        for idx in 0..lon.len().min(lat.len()) {
            let lo = lon[idx];
            let la = lat[idx];
            if !lo.is_finite() || !la.is_finite() {
                continue;
            }
            if bounds.is_some() && (!lon_in_range(lo, lon_range) || !lat_in_range(la, lat_range)) {
                continue;
            }
            let key = match target {
                GeoJumpTarget::WestEdge => lo,
                GeoJumpTarget::EastEdge => -lo,
                GeoJumpTarget::NorthEdge => -la,
                GeoJumpTarget::SouthEdge => la,
                GeoJumpTarget::Center => {
                    let dl = lon_diff_deg(lo, center_lon);
                    let da = la - center_lat;
                    dl * dl + da * da
                }
            };
            if best.is_none_or(|(_, b)| key < b) {
                best = Some((idx, key));
            }
        }
        best.map_or(current, |(idx, _)| PointRef::Point(idx))
    }

    pub fn build_sample_stencil(
        &self,
        target_lon: f64,
        target_lat: f64,
        method: InterpMethod,
        max_dist_deg: Option<f64>,
    ) -> TransectSample {
        if !target_lon.is_finite() || !target_lat.is_finite() {
            return TransectSample {
                lon: target_lon,
                lat: target_lat,
                nearest: None,
                kernel: SampleKernel::Empty,
            };
        }

        match self {
            Self::Regular2D { lon, lat } => {
                let nx = lon.len();
                let ny = lat.len();
                if nx == 0 || ny == 0 {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                }
                let Some((i0, i1, fx, dx_out)) = locate_monotonic_bracket(lon, target_lon, true)
                else {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                };
                let Some((j0, j1, fy, dy_out)) = locate_monotonic_bracket(lat, target_lat, false)
                else {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                };
                let ni = if fx < 0.5 { i0 } else { i1 };
                let nj = if fy < 0.5 { j0 } else { j1 };
                let nearest = Some(PointRef::Grid { i: ni, j: nj });

                if let Some(lim) = max_dist_deg
                    && (dx_out * dx_out + dy_out * dy_out).sqrt() > lim
                {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest,
                        kernel: SampleKernel::Empty,
                    };
                }
                let x_step = avg_step(lon);
                let y_step = avg_step(lat);
                if dx_out > x_step * 0.55 || dy_out > y_step * 0.55 {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest,
                        kernel: SampleKernel::Empty,
                    };
                }

                let kernel = build_regular_grid_kernel(nx, ny, i0, i1, fx, j0, j1, fy, method);
                TransectSample {
                    lon: target_lon,
                    lat: target_lat,
                    nearest,
                    kernel,
                }
            }
            Self::IndexOnly2D { width, height } => {
                let nx = *width;
                let ny = *height;
                if nx == 0 || ny == 0 {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                }
                let x = target_lon.clamp(0.0, (nx - 1) as f64);
                let y = target_lat.clamp(0.0, (ny - 1) as f64);
                let i0 = (x.floor() as usize).min(nx - 1);
                let i1 = (i0 + 1).min(nx - 1);
                let fx = (x - i0 as f64).clamp(0.0, 1.0);
                let j0 = (y.floor() as usize).min(ny - 1);
                let j1 = (j0 + 1).min(ny - 1);
                let fy = (y - j0 as f64).clamp(0.0, 1.0);
                let ni = if fx < 0.5 { i0 } else { i1 };
                let nj = if fy < 0.5 { j0 } else { j1 };
                let kernel = build_regular_grid_kernel(nx, ny, i0, i1, fx, j0, j1, fy, method);
                TransectSample {
                    lon: target_lon,
                    lat: target_lat,
                    nearest: Some(PointRef::Grid { i: ni, j: nj }),
                    kernel,
                }
            }
            Self::Curvilinear2D {
                width,
                height,
                lon,
                lat,
            } => {
                let Some(PointRef::Grid { i: ci, j: cj }) =
                    self.nearest_point(target_lon, target_lat)
                else {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                };
                let nearest = Some(PointRef::Grid { i: ci, j: cj });
                let radius_cells: isize = match method {
                    InterpMethod::Nearest => 0,
                    InterpMethod::Bilinear => 1,
                    InterpMethod::Bicubic => 2,
                };
                let mut cand = Vec::new();
                let cos_lat = target_lat.to_radians().cos().abs().max(0.05);
                for dj in -radius_cells..=radius_cells {
                    let jj = cj as isize + dj;
                    if jj < 0 || jj >= *height as isize {
                        continue;
                    }
                    for di in -radius_cells..=radius_cells {
                        let ii = ci as isize + di;
                        if ii < 0 || ii >= *width as isize {
                            continue;
                        }
                        let idx = (jj as usize) * *width + (ii as usize);
                        let dx = signed_lon_delta_deg(lon[idx], target_lon) * cos_lat;
                        let dy = lat[idx] - target_lat;
                        let dist = (dx * dx + dy * dy).sqrt();
                        if dist.is_finite() {
                            cand.push((idx, dx, dy, dist));
                        }
                    }
                }
                let kernel = build_scattered_kernel(cand, method, max_dist_deg);
                TransectSample {
                    lon: target_lon,
                    lat: target_lat,
                    nearest,
                    kernel,
                }
            }
            Self::Unstructured1D { lon, lat, .. } => {
                let n = lon.len().min(lat.len());
                if n == 0 {
                    return TransectSample {
                        lon: target_lon,
                        lat: target_lat,
                        nearest: None,
                        kernel: SampleKernel::Empty,
                    };
                }
                let k_need = match method {
                    InterpMethod::Nearest => 1,
                    InterpMethod::Bilinear => 8,
                    InterpMethod::Bicubic => 12,
                }
                .min(n);

                let cos_lat = target_lat.to_radians().cos().abs().max(0.05);
                let mut top: Vec<(usize, f64, f64, f64)> = Vec::with_capacity(k_need + 1);
                for idx in 0..n {
                    let lo = lon[idx];
                    let la = lat[idx];
                    if !lo.is_finite() || !la.is_finite() {
                        continue;
                    }
                    let dx = signed_lon_delta_deg(lo, target_lon) * cos_lat;
                    let dy = la - target_lat;
                    let d = (dx * dx + dy * dy).sqrt();
                    if top.len() < k_need || d < top[top.len() - 1].3 {
                        let pos = top
                            .iter()
                            .position(|t| d < t.3)
                            .unwrap_or(top.len());
                        top.insert(pos, (idx, dx, dy, d));
                        if top.len() > k_need {
                            top.pop();
                        }
                    }
                }
                let nearest = top.first().map(|t| PointRef::Point(t.0));
                let kernel = build_scattered_kernel(top, method, max_dist_deg);
                TransectSample {
                    lon: target_lon,
                    lat: target_lat,
                    nearest,
                    kernel,
                }
            }
        }
    }

    pub fn build_transect_stencils(
        &self,
        path: &[(f64, f64)],
        method: InterpMethod,
        max_dist_deg: Option<f64>,
    ) -> Vec<TransectSample> {
        path.iter()
            .map(|&(lo, la)| self.build_sample_stencil(lo, la, method, max_dist_deg))
            .collect()
    }

    pub fn sample_slice(
        &self,
        slice: &Slice2D,
        target_lon: f64,
        target_lat: f64,
        method: InterpMethod,
        max_dist_deg: Option<f64>,
    ) -> f32 {
        self.build_sample_stencil(target_lon, target_lat, method, max_dist_deg)
            .evaluate(slice)
    }
}

fn avg_step(coords: &[f64]) -> f64 {
    if coords.len() < 2 {
        return 1.0;
    }
    let span = (coords[coords.len() - 1] - coords[0]).abs();
    let step = span / ((coords.len() - 1) as f64);
    if step.is_finite() && step > 1e-9 {
        step
    } else {
        1.0
    }
}

fn locate_monotonic_bracket(
    coords: &[f64],
    raw_target: f64,
    is_lon: bool,
) -> Option<(usize, usize, f64, f64)> {
    let n = coords.len();
    if n == 0 || !raw_target.is_finite() {
        return None;
    }
    if n == 1 {
        let dist = if is_lon {
            lon_diff_deg(coords[0], raw_target)
        } else {
            (coords[0] - raw_target).abs()
        };
        return Some((0, 0, 0.0, dist));
    }

    let first = coords[0];
    let last = coords[n - 1];
    let descending = first > last;
    let c_min = first.min(last);
    let c_max = first.max(last);

    let mut target = raw_target;
    if is_lon {
        let candidates = [raw_target, raw_target + 360.0, raw_target - 360.0];
        let mut best = (raw_target, f64::INFINITY);
        for c in candidates {
            let out = if c < c_min {
                c_min - c
            } else if c > c_max {
                c - c_max
            } else {
                0.0
            };
            if out < best.1 {
                best = (c, out);
            }
        }
        target = best.0;
    }

    if target <= c_min {
        let edge = if descending { n - 1 } else { 0 };
        return Some((edge, edge, 0.0, c_min - target));
    }
    if target >= c_max {
        let edge = if descending { 0 } else { n - 1 };
        return Some((edge, edge, 0.0, target - c_max));
    }

    let mut lo = 0_usize;
    let mut hi = n - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        let go_right = if descending {
            coords[mid] > target
        } else {
            coords[mid] < target
        };
        if go_right {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let a = coords[lo];
    let b = coords[hi];
    let denom = b - a;
    let frac = if denom.abs() < 1e-12 {
        0.0
    } else {
        ((target - a) / denom).clamp(0.0, 1.0)
    };
    Some((lo, hi, frac, 0.0))
}

#[allow(clippy::too_many_arguments)]
fn build_regular_grid_kernel(
    nx: usize,
    ny: usize,
    i0: usize,
    i1: usize,
    fx: f64,
    j0: usize,
    j1: usize,
    fy: f64,
    method: InterpMethod,
) -> SampleKernel {
    match method {
        InterpMethod::Nearest => {
            let ni = if fx < 0.5 { i0 } else { i1 };
            let nj = if fy < 0.5 { j0 } else { j1 };
            SampleKernel::Single(nj * nx + ni)
        }
        InterpMethod::Bilinear => {
            let fx32 = fx as f32;
            let fy32 = fy as f32;
            let terms = vec![
                (j0 * nx + i0, (1.0 - fx32) * (1.0 - fy32)),
                (j0 * nx + i1, fx32 * (1.0 - fy32)),
                (j1 * nx + i0, (1.0 - fx32) * fy32),
                (j1 * nx + i1, fx32 * fy32),
            ];
            SampleKernel::Weighted {
                terms,
                min_valid_weight: 0.5,
            }
        }
        InterpMethod::Bicubic => {
            let fx32 = fx as f32;
            let fy32 = fy as f32;
            let fallback = [
                (j0 * nx + i0, (1.0 - fx32) * (1.0 - fy32)),
                (j0 * nx + i1, fx32 * (1.0 - fy32)),
                (j1 * nx + i0, (1.0 - fx32) * fy32),
                (j1 * nx + i1, fx32 * fy32),
            ];
            if nx < 2 || ny < 2 || i0 == i1 || j0 == j1 {
                return SampleKernel::Weighted {
                    terms: fallback.to_vec(),
                    min_valid_weight: 0.5,
                };
            }
            let clamp_i = |v: isize| v.clamp(0, (nx - 1) as isize) as usize;
            let clamp_j = |v: isize| v.clamp(0, (ny - 1) as isize) as usize;
            let cols = [
                clamp_i(i0 as isize - 1),
                i0,
                i1,
                clamp_i(i1 as isize + 1),
            ];
            let rows = [
                clamp_j(j0 as isize - 1),
                j0,
                j1,
                clamp_j(j1 as isize + 1),
            ];
            let mut indices = [0_usize; 16];
            for (r, &jr) in rows.iter().enumerate() {
                for (c, &ic) in cols.iter().enumerate() {
                    indices[r * 4 + c] = jr * nx + ic;
                }
            }
            SampleKernel::Bicubic4x4 {
                indices,
                fx: fx32,
                fy: fy32,
                fallback,
            }
        }
    }
}

fn build_scattered_kernel(
    mut cand: Vec<(usize, f64, f64, f64)>,
    method: InterpMethod,
    max_dist_deg: Option<f64>,
) -> SampleKernel {
    if cand.is_empty() {
        return SampleKernel::Empty;
    }
    cand.sort_by(|a, b| a.3.total_cmp(&b.3));
    let min_d = cand[0].3;
    if let Some(lim) = max_dist_deg
        && min_d > lim
    {
        return SampleKernel::Empty;
    }
    if min_d < 1e-7 || method == InterpMethod::Nearest || cand.len() == 1 {
        return SampleKernel::Single(cand[0].0);
    }

    match method {
        InterpMethod::Nearest => SampleKernel::Single(cand[0].0),
        InterpMethod::Bilinear => {
            let k_tri = cand.len().min(8);
            let mut best_tri: Option<([(usize, f32); 3], f64)> = None;
            for a in 0..k_tri {
                for b in (a + 1)..k_tri {
                    for c in (b + 1)..k_tri {
                        let (ia, ax, ay, da) = cand[a];
                        let (ib, bx, by, db) = cand[b];
                        let (ic, cx, cy, dc) = cand[c];
                        let det = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
                        if det.abs() < 1e-10 {
                            continue;
                        }
                        let wa = ((by - cy) * (-cx) + (cx - bx) * (-cy)) / det;
                        let wb = ((cy - ay) * (-cx) + (ax - cx) * (-cy)) / det;
                        let wc = 1.0 - wa - wb;
                        if wa >= -1e-5 && wb >= -1e-5 && wc >= -1e-5 {
                            let perimeter_proxy = da + db + dc;
                            if best_tri.is_none_or(|(_, best_p)| perimeter_proxy < best_p) {
                                best_tri = Some((
                                    [
                                        (ia, wa.max(0.0) as f32),
                                        (ib, wb.max(0.0) as f32),
                                        (ic, wc.max(0.0) as f32),
                                    ],
                                    perimeter_proxy,
                                ));
                            }
                        }
                    }
                }
            }
            if let Some((tri, _)) = best_tri {
                return SampleKernel::Weighted {
                    terms: tri.to_vec(),
                    min_valid_weight: 0.5,
                };
            }
            let terms: Vec<(usize, f32)> = cand
                .iter()
                .take(4)
                .map(|&(idx, _, _, d)| (idx, (1.0 / (d * d).max(1e-12)) as f32))
                .collect();
            SampleKernel::Weighted {
                terms,
                min_valid_weight: 0.5,
            }
        }
        InterpMethod::Bicubic => {
            let k = cand.len().min(12);
            let support_r = (cand[k - 1].3 * 1.15).max(1e-6);
            let terms: Vec<(usize, f32)> = cand
                .iter()
                .take(k)
                .filter_map(|&(idx, _, _, d)| {
                    let q = d / support_r;
                    if q >= 1.0 {
                        return None;
                    }
                    let one_m_q = 1.0 - q;
                    let w = one_m_q * one_m_q * one_m_q * one_m_q * (4.0 * q + 1.0);
                    (w > 0.0).then_some((idx, w as f32))
                })
                .collect();
            if terms.is_empty() {
                SampleKernel::Single(cand[0].0)
            } else {
                SampleKernel::Weighted {
                    terms,
                    min_valid_weight: 0.5,
                }
            }
        }
    }
}

#[inline]
fn signed_lon_delta_deg(target: f64, origin: f64) -> f64 {
    (target - origin + 180.0).rem_euclid(360.0) - 180.0
}

#[inline]
fn lon_diff_deg(a: f64, b: f64) -> f64 {
    let diff = (a - b).rem_euclid(360.0);
    diff.min(360.0 - diff)
}

#[inline]
fn lon_in_range(val: f64, range: Option<(f64, f64)>) -> bool {
    let Some((lo, hi)) = range else {
        return true;
    };
    if !val.is_finite() {
        return false;
    }
    (val >= lo && val <= hi)
        || (val + 360.0 >= lo && val + 360.0 <= hi)
        || (val - 360.0 >= lo && val - 360.0 <= hi)
}

#[inline]
fn lat_in_range(val: f64, range: Option<(f64, f64)>) -> bool {
    let Some((lo, hi)) = range else {
        return true;
    };
    val.is_finite() && val >= lo && val <= hi
}

