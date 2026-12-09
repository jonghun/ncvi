use crate::storage::SpatialDomain;
use crate::vim_state::{CoastlineMode, GeoBox, GridBox};

use super::layout::Rect;

const COASTLINES_BIN: &[u8] = include_bytes!("../../assets/coastlines.bin");
const COAST_MAGIC: &[u8; 8] = b"NCVICOST";
const COAST_HEADER_LEN: usize = 16 + 3 * 16;
const CHUNK_META_LEN: usize = 24;

const GRATICULE_STEPS: &[f64] = &[
    0.01, 0.02, 0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 45.0, 60.0,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoastlineLod {
    Low = 0,
    Med = 1,
    High = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderSide {
    Left,
    Right,
    Bottom,
    Top,
}

#[derive(Debug, Clone)]
pub struct GraticuleTick {
    pub side: BorderSide,
    pub pos_px: [f32; 2],
    pub label: String,
    pub is_lon: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GeoOverlayGeometry {
    pub coastline_segments: Vec<([f32; 2], [f32; 2])>,
    pub graticule_segments: Vec<([f32; 2], [f32; 2])>,
    pub ticks: Vec<GraticuleTick>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DomainFingerprint {
    kind: u8,
    width: usize,
    height: usize,
    samples: [u64; 6],
}

impl DomainFingerprint {
    fn of(domain: &SpatialDomain) -> Self {
        fn sample_slice(xs: &[f64]) -> [u64; 3] {
            if xs.is_empty() {
                return [0; 3];
            }
            let a = xs[0].to_bits();
            let b = xs[xs.len() / 2].to_bits();
            let c = xs[xs.len() - 1].to_bits();
            [a, b, c]
        }

        match domain {
            SpatialDomain::Regular2D { lon, lat } => {
                let s0 = sample_slice(lon);
                let s1 = sample_slice(lat);
                Self {
                    kind: 1,
                    width: lon.len(),
                    height: lat.len(),
                    samples: [s0[0], s0[1], s0[2], s1[0], s1[1], s1[2]],
                }
            }
            SpatialDomain::Curvilinear2D {
                width,
                height,
                lon,
                lat,
            } => {
                let s0 = sample_slice(lon);
                let s1 = sample_slice(lat);
                Self {
                    kind: 2,
                    width: *width,
                    height: *height,
                    samples: [s0[0], s0[1], s0[2], s1[0], s1[1], s1[2]],
                }
            }
            SpatialDomain::Unstructured1D { lon, lat, .. } => {
                let s0 = sample_slice(lon);
                let s1 = sample_slice(lat);
                Self {
                    kind: 3,
                    width: lon.len(),
                    height: 1,
                    samples: [s0[0], s0[1], s0[2], s1[0], s1[1], s1[2]],
                }
            }
            SpatialDomain::IndexOnly2D { width, height } => Self {
                kind: 0,
                width: *width,
                height: *height,
                samples: [0; 6],
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverlayCacheKey {
    domain_fp: DomainFingerprint,
    viewport: GridBox,
    geo_viewport_bits: Option<[u64; 4]>,
    map_rect_bits: [u32; 4],
    scale_bits: u32,
    y_descending: bool,
    coast_mode: CoastlineMode,
    show_graticule: bool,
}

#[derive(Default)]
pub struct GeoOverlayCache {
    domain_fp: Option<DomainFingerprint>,
    projector: Option<GeoDomainProjector>,
    cache_key: Option<OverlayCacheKey>,
    geometry: GeoOverlayGeometry,
}

impl GeoOverlayCache {
    pub fn set_domain(&mut self, domain: &SpatialDomain) {
        let fp = DomainFingerprint::of(domain);
        if self.domain_fp == Some(fp) {
            return;
        }
        self.domain_fp = Some(fp);
        self.projector = GeoDomainProjector::from_domain(domain);
        self.cache_key = None;
        self.geometry = GeoOverlayGeometry::default();
    }

    pub fn has_valid_geography(&self) -> bool {
        self.projector.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_geometry(
        &mut self,
        viewport: GridBox,
        geo_viewport: Option<GeoBox>,
        full_geo_bounds: Option<GeoBox>,
        y_descending: bool,
        coast_mode: CoastlineMode,
        show_graticule: bool,
        map_rect: Rect,
        scale_factor: f32,
    ) -> &GeoOverlayGeometry {
        let Some(domain_fp) = self.domain_fp else {
            self.geometry = GeoOverlayGeometry::default();
            return &self.geometry;
        };
        let Some(ref projector) = self.projector else {
            self.geometry = GeoOverlayGeometry::default();
            return &self.geometry;
        };
        if (!coast_mode.is_enabled() && !show_graticule) || !map_rect.is_valid() {
            self.cache_key = None;
            self.geometry = GeoOverlayGeometry::default();
            return &self.geometry;
        }

        let eff_geo = geo_viewport.or(full_geo_bounds);
        let geo_viewport_bits = eff_geo.map(|g| {
            [
                g.lon_min.to_bits(),
                g.lon_max.to_bits(),
                g.lat_min.to_bits(),
                g.lat_max.to_bits(),
            ]
        });
        let key = OverlayCacheKey {
            domain_fp,
            viewport,
            geo_viewport_bits,
            map_rect_bits: [
                map_rect.x.to_bits(),
                map_rect.y.to_bits(),
                map_rect.w.to_bits(),
                map_rect.h.to_bits(),
            ],
            scale_bits: scale_factor.to_bits(),
            y_descending,
            coast_mode,
            show_graticule,
        };
        if self.cache_key == Some(key) {
            return &self.geometry;
        }

        self.geometry = build_overlay_geometry(
            projector,
            viewport,
            eff_geo,
            y_descending,
            coast_mode,
            show_graticule,
            map_rect,
            scale_factor,
        );
        self.cache_key = Some(key);
        &self.geometry
    }
}

pub fn domain_has_valid_geography(domain: &SpatialDomain) -> bool {
    match domain {
        SpatialDomain::IndexOnly2D { .. } => false,
        SpatialDomain::Regular2D { lon, lat } => {
            if lon.len() < 2 || lat.len() < 2 {
                return false;
            }
            if !is_strictly_monotonic_finite(lon) || !is_strictly_monotonic_finite(lat) {
                return false;
            }
            let lon_min = lon[0].min(lon[lon.len() - 1]);
            let lon_max = lon[0].max(lon[lon.len() - 1]);
            let lat_min = lat[0].min(lat[lat.len() - 1]);
            let lat_max = lat[0].max(lat[lat.len() - 1]);
            lat_min >= -90.05
                && lat_max <= 90.05
                && (lat_max - lat_min) >= 1e-4
                && lon_min >= -720.0
                && lon_max <= 720.0
                && (lon_max - lon_min) >= 1e-4
                && (lon_max - lon_min) <= 365.0
        }
        SpatialDomain::Curvilinear2D {
            width,
            height,
            lon,
            lat,
        } => {
            let n = width.saturating_mul(*height);
            if *width < 2 || *height < 2 || lon.len() != n || lat.len() != n {
                return false;
            }
            let step_i = (*width / 256).max(1);
            let step_j = (*height / 256).max(1);
            let mut lat_min = f64::INFINITY;
            let mut lat_max = f64::NEG_INFINITY;
            let mut lon_min = f64::INFINITY;
            let mut lon_max = f64::NEG_INFINITY;
            let mut finite = 0usize;

            for j in (0..*height).step_by(step_j).chain(std::iter::once(*height - 1)) {
                for i in (0..*width).step_by(step_i).chain(std::iter::once(*width - 1)) {
                    let idx = j * *width + i;
                    let lo = lon[idx];
                    let la = lat[idx];
                    if lo.is_finite() && la.is_finite() {
                        if !(-90.05..=90.05).contains(&la) || !(-720.0..=720.0).contains(&lo) {
                            return false;
                        }
                        lat_min = lat_min.min(la);
                        lat_max = lat_max.max(la);
                        lon_min = lon_min.min(lo);
                        lon_max = lon_max.max(lo);
                        finite += 1;
                    }
                }
            }
            finite >= 4
                && (lat_max - lat_min) >= 1e-4
                && (lon_max - lon_min) >= 1e-4
                && (lon_max - lon_min) <= 365.0
        }
        SpatialDomain::Unstructured1D { lon, lat, .. } => {
            if lon.len() < 2 || lon.len() != lat.len() {
                return false;
            }
            let stride = (lon.len() / 65_536).max(1);
            let mut lat_min = f64::INFINITY;
            let mut lat_max = f64::NEG_INFINITY;
            let mut lon_min = f64::INFINITY;
            let mut lon_max = f64::NEG_INFINITY;
            let mut finite = 0usize;
            for idx in (0..lon.len())
                .step_by(stride)
                .chain(std::iter::once(lon.len() - 1))
            {
                let lo = lon[idx];
                let la = lat[idx];
                if lo.is_finite() && la.is_finite() {
                    if !(-90.05..=90.05).contains(&la) || !(-720.0..=720.0).contains(&lo) {
                        return false;
                    }
                    lat_min = lat_min.min(la);
                    lat_max = lat_max.max(la);
                    lon_min = lon_min.min(lo);
                    lon_max = lon_max.max(lo);
                    finite += 1;
                }
            }
            finite >= 2
                && ((lat_max - lat_min) >= 1e-4 || (lon_max - lon_min) >= 1e-4)
                && (lon_max - lon_min) <= 365.0
        }
    }
}

fn is_strictly_monotonic_finite(xs: &[f64]) -> bool {
    if xs.len() < 2 || !xs.iter().all(|v| v.is_finite()) {
        return false;
    }
    let asc = xs[1] > xs[0];
    for pair in xs.windows(2) {
        if asc {
            if pair[1] <= pair[0] {
                return false;
            }
        } else if pair[1] >= pair[0] {
            return false;
        }
    }
    true
}

#[inline]
fn wrap_lon_pm180(lon: f64) -> f64 {
    let mut d = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if d <= -180.0 && lon > 0.0 {
        d = 180.0;
    }
    d
}

#[inline]
fn signed_lon_delta(a: f64, b: f64) -> f64 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

enum GeoDomainProjector {
    Regular(RegularProjector),
    Curvilinear(CurvilinearProjector),
    Unstructured,
}

struct RegularProjector {
    lon: Vec<f64>,
    lat: Vec<f64>,
    lon_descending: bool,
    lat_descending: bool,
    lon_min: f64,
    lon_max: f64,
    is_cyclic_lon: bool,
}

impl RegularProjector {
    fn new(lon: &[f64], lat: &[f64]) -> Self {
        let lon_descending = lon[0] > lon[lon.len() - 1];
        let lat_descending = lat[0] > lat[lat.len() - 1];
        let lon_min = lon[0].min(lon[lon.len() - 1]);
        let lon_max = lon[0].max(lon[lon.len() - 1]);
        let avg_step = (lon_max - lon_min) / ((lon.len() - 1).max(1) as f64);
        let is_cyclic_lon = (lon_max - lon_min) + avg_step * 1.5 >= 358.0;
        Self {
            lon: lon.to_vec(),
            lat: lat.to_vec(),
            lon_descending,
            lat_descending,
            lon_min,
            lon_max,
            is_cyclic_lon,
        }
    }

    fn interp_axis(coords: &[f64], descending: bool, target: f64, max_extrap_deg: f64) -> Option<f64> {
        let n = coords.len();
        if n < 2 {
            return None;
        }
        if !descending {
            if target < coords[0] {
                let step = (coords[1] - coords[0]).max(1e-9);
                let diff = coords[0] - target;
                if diff > max_extrap_deg.max(step * 2.0) {
                    return None;
                }
                return Some(-diff / step);
            }
            if target > coords[n - 1] {
                let step = (coords[n - 1] - coords[n - 2]).max(1e-9);
                let diff = target - coords[n - 1];
                if diff > max_extrap_deg.max(step * 2.0) {
                    return None;
                }
                return Some((n - 1) as f64 + diff / step);
            }
            let hi = coords.partition_point(|&v| v < target);
            if hi == 0 {
                return Some(0.0);
            }
            let lo = (hi - 1).min(n - 2);
            let span = (coords[lo + 1] - coords[lo]).max(1e-12);
            Some(lo as f64 + (target - coords[lo]) / span)
        } else {
            if target > coords[0] {
                let step = (coords[0] - coords[1]).max(1e-9);
                let diff = target - coords[0];
                if diff > max_extrap_deg.max(step * 2.0) {
                    return None;
                }
                return Some(-diff / step);
            }
            if target < coords[n - 1] {
                let step = (coords[n - 2] - coords[n - 1]).max(1e-9);
                let diff = coords[n - 1] - target;
                if diff > max_extrap_deg.max(step * 2.0) {
                    return None;
                }
                return Some((n - 1) as f64 + diff / step);
            }
            let hi = coords.partition_point(|&v| v > target);
            if hi == 0 {
                return Some(0.0);
            }
            let lo = (hi - 1).min(n - 2);
            let span = (coords[lo] - coords[lo + 1]).max(1e-12);
            Some(lo as f64 + (coords[lo] - target) / span)
        }
    }

    fn project_lat(&self, lat: f64) -> Option<f64> {
        Self::interp_axis(&self.lat, self.lat_descending, lat, 4.0)
    }

    fn align_lon(&self, raw_lon: f64) -> f64 {
        let mut best = raw_lon;
        let mut best_out = f64::INFINITY;
        for cand in [raw_lon, raw_lon + 360.0, raw_lon - 360.0] {
            let out = if cand < self.lon_min {
                self.lon_min - cand
            } else if cand > self.lon_max {
                cand - self.lon_max
            } else {
                0.0
            };
            if out < best_out {
                best_out = out;
                best = cand;
            }
        }
        best
    }

    fn project_lon_with_shift(&self, shifted_lon: f64) -> Option<f64> {
        let extrap = if self.is_cyclic_lon { 3.0 } else { 5.0 };
        Self::interp_axis(&self.lon, self.lon_descending, shifted_lon, extrap)
    }

    fn visible_bounds(&self, vp: GridBox) -> VisibleGeoBounds {
        let i0 = vp.i_min.min(self.lon.len() - 1);
        let i1 = vp.i_max.min(self.lon.len() - 1);
        let j0 = vp.j_min.min(self.lat.len() - 1);
        let j1 = vp.j_max.min(self.lat.len() - 1);

        let step_lon = ((self.lon_max - self.lon_min) / ((self.lon.len() - 1).max(1) as f64)).abs();
        let step_lat = ((self.lat[self.lat.len() - 1] - self.lat[0]).abs()
            / ((self.lat.len() - 1).max(1) as f64))
            .abs();

        let lo_a = self.lon[i0].min(self.lon[i1]) - step_lon;
        let lo_b = self.lon[i0].max(self.lon[i1]) + step_lon;
        let la_a = (self.lat[j0].min(self.lat[j1]) - step_lat).clamp(-90.0, 90.0);
        let la_b = (self.lat[j0].max(self.lat[j1]) + step_lat).clamp(-90.0, 90.0);

        VisibleGeoBounds {
            lon_min: lo_a,
            lon_max: lo_b,
            lat_min: la_a,
            lat_max: la_b,
            full_globe_lon: (lo_b - lo_a) >= 355.0,
        }
    }
}

#[derive(Clone, Copy)]
struct MacroQuad {
    i0: u32,
    i1: u32,
    j0: u32,
    j1: u32,
    x00: f64,
    y00: f64,
    x10: f64,
    y10: f64,
    x01: f64,
    y01: f64,
    x11: f64,
    y11: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
    boundary_mask: u8,
}

const BUCKET_DIM: usize = 64;

struct CurvilinearProjector {
    width: usize,
    height: usize,
    xs: Vec<usize>,
    ys: Vec<usize>,
    node_lon: Vec<f64>,
    node_lat: Vec<f64>,
    lon_ref: f64,
    bx_min: f64,
    bx_max: f64,
    by_min: f64,
    by_max: f64,
    spans_full_lon: bool,
    quads: Vec<MacroQuad>,
    buckets: Vec<Vec<u32>>,
}

impl CurvilinearProjector {
    fn build(width: usize, height: usize, lon: &[f64], lat: &[f64]) -> Option<Self> {
        let xs = build_macro_indices(width, 256);
        let ys = build_macro_indices(height, 256);
        let nx = xs.len();
        let ny = ys.len();
        if nx < 2 || ny < 2 {
            return None;
        }

        // Compute circular mean reference longitude so regional dateline-crossing grids unwrap cleanly.
        let mut sum_sin = 0.0_f64;
        let mut sum_cos = 0.0_f64;
        for &j in &ys {
            for &i in &xs {
                let idx = j * width + i;
                let lo = lon[idx];
                let la = lat[idx];
                if lo.is_finite() && la.is_finite() {
                    let r = lo.to_radians();
                    sum_sin += r.sin();
                    sum_cos += r.cos();
                }
            }
        }
        let lon_ref = if sum_sin.hypot(sum_cos) > 1e-6 {
            sum_sin.atan2(sum_cos).to_degrees()
        } else {
            0.0
        };

        let mut node_lon = Vec::with_capacity(nx * ny);
        let mut node_lat = Vec::with_capacity(nx * ny);
        for &j in &ys {
            for &i in &xs {
                let idx = j * width + i;
                node_lon.push(lon[idx]);
                node_lat.push(lat[idx]);
            }
        }

        let mut quads = Vec::with_capacity((nx - 1) * (ny - 1));
        let mut bx_min = f64::INFINITY;
        let mut bx_max = f64::NEG_INFINITY;
        let mut by_min = f64::INFINITY;
        let mut by_max = f64::NEG_INFINITY;

        for mj in 0..(ny - 1) {
            for mi in 0..(nx - 1) {
                let k00 = mj * nx + mi;
                let k10 = k00 + 1;
                let k01 = (mj + 1) * nx + mi;
                let k11 = k01 + 1;

                let y00 = node_lat[k00];
                let y10 = node_lat[k10];
                let y01 = node_lat[k01];
                let y11 = node_lat[k11];
                let r00 = node_lon[k00];
                let r10 = node_lon[k10];
                let r01 = node_lon[k01];
                let r11 = node_lon[k11];
                if !(y00.is_finite()
                    && y10.is_finite()
                    && y01.is_finite()
                    && y11.is_finite()
                    && r00.is_finite()
                    && r10.is_finite()
                    && r01.is_finite()
                    && r11.is_finite())
                {
                    continue;
                }

                let x00 = lon_ref + signed_lon_delta(r00, lon_ref);
                let x10 = x00 + signed_lon_delta(r10, r00);
                let x01 = x00 + signed_lon_delta(r01, r00);
                let x11 = x00 + signed_lon_delta(r11, r00);

                let q_min_x = x00.min(x10).min(x01).min(x11);
                let q_max_x = x00.max(x10).max(x01).max(x11);
                let q_min_y = y00.min(y10).min(y01).min(y11);
                let q_max_y = y00.max(y10).max(y01).max(y11);
                let span_x = q_max_x - q_min_x;
                let span_y = q_max_y - q_min_y;
                if span_x > 60.0 || span_y > 45.0 {
                    continue;
                }

                let mut bmask = 0u8;
                if mi == 0 {
                    bmask |= 1;
                }
                if mi + 1 == nx - 1 {
                    bmask |= 2;
                }
                if mj == 0 {
                    bmask |= 4;
                }
                if mj + 1 == ny - 1 {
                    bmask |= 8;
                }
                let pad_x = if bmask != 0 {
                    (span_x * 2.0).max(1.1)
                } else {
                    (span_x * 0.08).max(0.005)
                };
                let pad_y = if bmask != 0 {
                    (span_y * 2.0).max(1.1)
                } else {
                    (span_y * 0.08).max(0.005)
                };

                let min_x = q_min_x - pad_x;
                let max_x = q_max_x + pad_x;
                let min_y = (q_min_y - pad_y).max(-90.5);
                let max_y = (q_max_y + pad_y).min(90.5);

                bx_min = bx_min.min(min_x);
                bx_max = bx_max.max(max_x);
                by_min = by_min.min(min_y);
                by_max = by_max.max(max_y);

                quads.push(MacroQuad {
                    i0: xs[mi] as u32,
                    i1: xs[mi + 1] as u32,
                    j0: ys[mj] as u32,
                    j1: ys[mj + 1] as u32,
                    x00,
                    y00,
                    x10,
                    y10,
                    x01,
                    y01,
                    x11,
                    y11,
                    min_x,
                    max_x,
                    min_y,
                    max_y,
                    boundary_mask: bmask,
                });
            }
        }

        if quads.is_empty() || !bx_min.is_finite() || !by_min.is_finite() {
            return None;
        }
        let spans_full_lon = (bx_max - bx_min) >= 340.0;
        let inv_w = (BUCKET_DIM as f64) / (bx_max - bx_min).max(1e-6);
        let inv_h = (BUCKET_DIM as f64) / (by_max - by_min).max(1e-6);

        let mut buckets = vec![Vec::new(); BUCKET_DIM * BUCKET_DIM];
        for (q_idx, q) in quads.iter().enumerate() {
            let ix0 = (((q.min_x - bx_min) * inv_w).floor() as isize).clamp(0, BUCKET_DIM as isize - 1)
                as usize;
            let ix1 = (((q.max_x - bx_min) * inv_w).floor() as isize).clamp(0, BUCKET_DIM as isize - 1)
                as usize;
            let iy0 = (((q.min_y - by_min) * inv_h).floor() as isize).clamp(0, BUCKET_DIM as isize - 1)
                as usize;
            let iy1 = (((q.max_y - by_min) * inv_h).floor() as isize).clamp(0, BUCKET_DIM as isize - 1)
                as usize;
            for by in iy0..=iy1 {
                let row = by * BUCKET_DIM;
                for bx in ix0..=ix1 {
                    buckets[row + bx].push(q_idx as u32);
                }
            }
        }

        Some(Self {
            width,
            height,
            xs,
            ys,
            node_lon,
            node_lat,
            lon_ref,
            bx_min,
            bx_max,
            by_min,
            by_max,
            spans_full_lon,
            quads,
            buckets,
        })
    }

    fn project(&self, raw_lon: f64, raw_lat: f64) -> Option<(f64, f64)> {
        if raw_lat < self.by_min || raw_lat > self.by_max {
            return None;
        }
        let base_x = self.lon_ref + signed_lon_delta(raw_lon, self.lon_ref);
        let mut x_cands = [base_x, 0.0, 0.0];
        let mut n_cands = 1usize;
        if self.spans_full_lon {
            if base_x + 360.0 <= self.bx_max + 2.0 {
                x_cands[n_cands] = base_x + 360.0;
                n_cands += 1;
            }
            if base_x - 360.0 >= self.bx_min - 2.0 {
                x_cands[n_cands] = base_x - 360.0;
                n_cands += 1;
            }
        }

        let inv_w = (BUCKET_DIM as f64) / (self.bx_max - self.bx_min).max(1e-6);
        let inv_h = (BUCKET_DIM as f64) / (self.by_max - self.by_min).max(1e-6);
        let by = (((raw_lat - self.by_min) * inv_h).floor() as isize)
            .clamp(0, BUCKET_DIM as isize - 1) as usize;

        let mut best_extrap: Option<(f64, f64, f64)> = None;

        for &qx in &x_cands[..n_cands] {
            if qx < self.bx_min || qx > self.bx_max {
                continue;
            }
            let bx = (((qx - self.bx_min) * inv_w).floor() as isize)
                .clamp(0, BUCKET_DIM as isize - 1) as usize;
            let candidates = &self.buckets[by * BUCKET_DIM + bx];

            for &q_idx in candidates {
                let q = &self.quads[q_idx as usize];
                if qx < q.min_x || qx > q.max_x || raw_lat < q.min_y || raw_lat > q.max_y {
                    continue;
                }
                let Some((s, t, resid)) = solve_quad_bilinear(q, qx, raw_lat) else {
                    continue;
                };
                let fi = q.i0 as f64 + s * ((q.i1 - q.i0) as f64);
                let fj = q.j0 as f64 + t * ((q.j1 - q.j0) as f64);

                if (-1e-3..=1.001).contains(&s) && (-1e-3..=1.001).contains(&t) && resid < 5e-3 {
                    return Some((fi, fj));
                }

                let s_min = if (q.boundary_mask & 1) != 0 { -80.0 } else { -0.06 };
                let s_max = if (q.boundary_mask & 2) != 0 { 81.0 } else { 1.06 };
                let t_min = if (q.boundary_mask & 4) != 0 { -80.0 } else { -0.06 };
                let t_max = if (q.boundary_mask & 8) != 0 { 81.0 } else { 1.06 };
                if s >= s_min && s <= s_max && t >= t_min && t <= t_max && resid < 0.08 {
                    let out_s = if s < 0.0 { -s } else if s > 1.0 { s - 1.0 } else { 0.0 };
                    let out_t = if t < 0.0 { -t } else if t > 1.0 { t - 1.0 } else { 0.0 };
                    let score = out_s * out_s + out_t * out_t + resid * 4.0;
                    if best_extrap.is_none_or(|(_, _, b)| score < b) {
                        best_extrap = Some((fi, fj, score));
                    }
                }
            }
        }

        best_extrap.map(|(fi, fj, _)| (fi, fj))
    }

    fn visible_bounds(&self, vp: GridBox) -> VisibleGeoBounds {
        let nx = self.xs.len();
        let ny = self.ys.len();
        let mut lat_min = f64::INFINITY;
        let mut lat_max = f64::NEG_INFINITY;
        let mut sum_sin = 0.0_f64;
        let mut sum_cos = 0.0_f64;
        let mut samples = Vec::with_capacity(289);

        let steps = 16usize;
        for sy in 0..=steps {
            let gy = vp.j_min as f64
                + (vp.j_max.saturating_sub(vp.j_min) as f64) * (sy as f64 / steps as f64);
            let mj = self
                .ys
                .partition_point(|&v| (v as f64) < gy)
                .min(ny - 1);
            for sx in 0..=steps {
                let gx = vp.i_min as f64
                    + (vp.i_max.saturating_sub(vp.i_min) as f64) * (sx as f64 / steps as f64);
                let mi = self
                    .xs
                    .partition_point(|&v| (v as f64) < gx)
                    .min(nx - 1);
                let k = mj * nx + mi;
                let lo = self.node_lon[k];
                let la = self.node_lat[k];
                if lo.is_finite() && la.is_finite() {
                    lat_min = lat_min.min(la);
                    lat_max = lat_max.max(la);
                    let r = lo.to_radians();
                    sum_sin += r.sin();
                    sum_cos += r.cos();
                    samples.push(lo);
                }
            }
        }

        if samples.is_empty() || !lat_min.is_finite() {
            return VisibleGeoBounds {
                lon_min: -180.0,
                lon_max: 180.0,
                lat_min: -90.0,
                lat_max: 90.0,
                full_globe_lon: true,
            };
        }

        let center_lon = if sum_sin.hypot(sum_cos) > 1e-6 {
            sum_sin.atan2(sum_cos).to_degrees()
        } else {
            self.lon_ref
        };

        let mut d_min = f64::INFINITY;
        let mut d_max = f64::NEG_INFINITY;
        for lo in samples {
            let d = signed_lon_delta(lo, center_lon);
            d_min = d_min.min(d);
            d_max = d_max.max(d);
        }

        let pad_lat = ((lat_max - lat_min) * 0.08).max(0.25);
        let pad_lon = ((d_max - d_min) * 0.08).max(0.25);
        let near_pole = lat_max > 86.0 || lat_min < -86.0;
        let full_globe_lon = near_pole || (d_max - d_min + 2.0 * pad_lon) >= 345.0;

        if full_globe_lon {
            VisibleGeoBounds {
                lon_min: -180.0,
                lon_max: 180.0,
                lat_min: (lat_min - pad_lat).clamp(-90.0, 90.0),
                lat_max: (lat_max + pad_lat).clamp(-90.0, 90.0),
                full_globe_lon: true,
            }
        } else {
            VisibleGeoBounds {
                lon_min: center_lon + d_min - pad_lon,
                lon_max: center_lon + d_max + pad_lon,
                lat_min: (lat_min - pad_lat).clamp(-90.0, 90.0),
                lat_max: (lat_max + pad_lat).clamp(-90.0, 90.0),
                full_globe_lon: false,
            }
        }
    }
}

fn build_macro_indices(len: usize, max_cells: usize) -> Vec<usize> {
    if len <= 1 {
        return (0..len).collect();
    }
    let step = ((len - 1) / max_cells).max(1);
    let mut out: Vec<usize> = (0..len - 1).step_by(step).collect();
    if out.last().copied() != Some(len - 1) {
        out.push(len - 1);
    }
    out
}

fn solve_quad_bilinear(q: &MacroQuad, tx: f64, ty: f64) -> Option<(f64, f64, f64)> {
    let max_param = if q.boundary_mask != 0 { 96.0 } else { 4.0 };
    let mut s = 0.5_f64;
    let mut t = 0.5_f64;
    for _ in 0..5 {
        let oms = 1.0 - s;
        let omt = 1.0 - t;
        let fx = oms * omt * q.x00 + s * omt * q.x10 + oms * t * q.x01 + s * t * q.x11;
        let fy = oms * omt * q.y00 + s * omt * q.y10 + oms * t * q.y01 + s * t * q.y11;
        let rx = tx - fx;
        let ry = ty - fy;
        if rx * rx + ry * ry < 1e-14 {
            return Some((s, t, 0.0));
        }
        let dx_ds = omt * (q.x10 - q.x00) + t * (q.x11 - q.x01);
        let dx_dt = oms * (q.x01 - q.x00) + s * (q.x11 - q.x10);
        let dy_ds = omt * (q.y10 - q.y00) + t * (q.y11 - q.y01);
        let dy_dt = oms * (q.y01 - q.y00) + s * (q.y11 - q.y10);
        let det = dx_ds * dy_dt - dx_dt * dy_ds;
        if det.abs() < 1e-14 {
            return None;
        }
        s += (rx * dy_dt - ry * dx_dt) / det;
        t += (dx_ds * ry - dy_ds * rx) / det;
        if !s.is_finite() || !t.is_finite() || s.abs() > max_param || t.abs() > max_param {
            return None;
        }
    }
    let oms = 1.0 - s;
    let omt = 1.0 - t;
    let fx = oms * omt * q.x00 + s * omt * q.x10 + oms * t * q.x01 + s * t * q.x11;
    let fy = oms * omt * q.y00 + s * omt * q.y10 + oms * t * q.y01 + s * t * q.y11;
    let resid = (tx - fx).hypot(ty - fy);
    Some((s, t, resid))
}

impl GeoDomainProjector {
    fn from_domain(domain: &SpatialDomain) -> Option<Self> {
        if !domain_has_valid_geography(domain) {
            return None;
        }
        match domain {
            SpatialDomain::Regular2D { lon, lat } => {
                Some(Self::Regular(RegularProjector::new(lon, lat)))
            }
            SpatialDomain::Curvilinear2D {
                width,
                height,
                lon,
                lat,
            } => CurvilinearProjector::build(*width, *height, lon, lat).map(Self::Curvilinear),
            SpatialDomain::Unstructured1D { .. } => Some(Self::Unstructured),
            SpatialDomain::IndexOnly2D { .. } => None,
        }
    }

    fn visible_bounds(&self, vp: GridBox, geo_view: Option<GeoBox>) -> Option<VisibleGeoBounds> {
        match self {
            Self::Regular(r) => Some(r.visible_bounds(vp)),
            Self::Curvilinear(c) => Some(c.visible_bounds(vp)),
            Self::Unstructured => {
                let g = geo_view?;
                Some(VisibleGeoBounds {
                    lon_min: g.lon_min,
                    lon_max: g.lon_max,
                    lat_min: g.lat_min.clamp(-90.0, 90.0),
                    lat_max: g.lat_max.clamp(-90.0, 90.0),
                    full_globe_lon: (g.lon_max - g.lon_min) >= 355.0,
                })
            }
        }
    }

    fn project_polyline_clipped(
        &self,
        points: &[(f64, f64)],
        vp: GridBox,
        geo_view: Option<GeoBox>,
        y_descending: bool,
        map_rect: Rect,
        out: &mut Vec<([f32; 2], [f32; 2])>,
    ) {
        if points.len() < 2 {
            return;
        }
        match self {
            Self::Regular(reg) => {
                let shifts: &[f64] = if reg.is_cyclic_lon {
                    &[0.0, 360.0, -360.0]
                } else {
                    &[0.0]
                };
                for (p0, p1) in points.iter().zip(points.iter().skip(1)) {
                    let Some(fj0) = reg.project_lat(p0.1) else {
                        continue;
                    };
                    let Some(fj1) = reg.project_lat(p1.1) else {
                        continue;
                    };
                    if reg.is_cyclic_lon {
                        let base0 = reg.align_lon(p0.0);
                        let base1 = base0 + signed_lon_delta(p1.0, p0.0);
                        for &sh in shifts {
                            let l0 = base0 + sh;
                            let l1 = base1 + sh;
                            if l0.max(l1) < reg.lon_min - 2.5 || l0.min(l1) > reg.lon_max + 2.5 {
                                continue;
                            }
                            if let (Some(fi0), Some(fi1)) = (
                                reg.project_lon_with_shift(l0),
                                reg.project_lon_with_shift(l1),
                            ) {
                                let a = grid_to_screen(fi0, fj0, vp, y_descending, map_rect);
                                let b = grid_to_screen(fi1, fj1, vp, y_descending, map_rect);
                                if let Some(seg) = clip_segment_to_rect(a, b, map_rect) {
                                    out.push(seg);
                                }
                            }
                        }
                    } else {
                        let l0 = reg.align_lon(p0.0);
                        let l1 = l0 + signed_lon_delta(p1.0, p0.0);
                        if let (Some(fi0), Some(fi1)) = (
                            reg.project_lon_with_shift(l0),
                            reg.project_lon_with_shift(l1),
                        ) {
                            let a = grid_to_screen(fi0, fj0, vp, y_descending, map_rect);
                            let b = grid_to_screen(fi1, fj1, vp, y_descending, map_rect);
                            if let Some(seg) = clip_segment_to_rect(a, b, map_rect) {
                                out.push(seg);
                            }
                        }
                    }
                }
            }
            Self::Curvilinear(curv) => {
                let max_di = (curv.width as f64) * 0.35;
                let max_dj = (curv.height as f64) * 0.35;
                let mut prev_pt = points[0];
                let mut prev = curv.project(prev_pt.0, prev_pt.1);
                for &pt in &points[1..] {
                    let cur = curv.project(pt.0, pt.1);
                    let resolved_pair = match (prev, cur) {
                        (Some(a), Some(b)) => Some((a, b)),
                        (Some(a), None) => bisect_curvilinear_edge(curv, prev_pt, a, pt)
                            .map(|b| (a, b)),
                        (None, Some(b)) => bisect_curvilinear_edge(curv, pt, b, prev_pt)
                            .map(|a| (a, b)),
                        (None, None) => None,
                    };
                    if let Some(((fi0, fj0), (fi1, fj1))) = resolved_pair
                        && (fi1 - fi0).abs() <= max_di
                        && (fj1 - fj0).abs() <= max_dj
                    {
                        let a = grid_to_screen(fi0, fj0, vp, y_descending, map_rect);
                        let b = grid_to_screen(fi1, fj1, vp, y_descending, map_rect);
                        if let Some(seg) = clip_segment_to_rect(a, b, map_rect) {
                            out.push(seg);
                        }
                    }
                    prev_pt = pt;
                    prev = cur;
                }
            }
            Self::Unstructured => {
                let Some(view) = geo_view else {
                    return;
                };
                let lon_span = (view.lon_max - view.lon_min).max(1e-6);
                let lat_span = (view.lat_max - view.lat_min).max(1e-6);
                let mid_lon = 0.5 * (view.lon_min + view.lon_max);
                for (p0, p1) in points.iter().zip(points.iter().skip(1)) {
                    let l0 = mid_lon + signed_lon_delta(p0.0, mid_lon);
                    let l1 = l0 + signed_lon_delta(p1.0, p0.0);
                    let u0 = ((l0 - view.lon_min) / lon_span) as f32;
                    let v0 = 1.0 - ((p0.1 - view.lat_min) / lat_span) as f32;
                    let u1 = ((l1 - view.lon_min) / lon_span) as f32;
                    let v1 = 1.0 - ((p1.1 - view.lat_min) / lat_span) as f32;
                    let a = [map_rect.x + u0 * map_rect.w, map_rect.y + v0 * map_rect.h];
                    let b = [map_rect.x + u1 * map_rect.w, map_rect.y + v1 * map_rect.h];
                    if let Some(seg) = clip_segment_to_rect(a, b, map_rect) {
                        out.push(seg);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct VisibleGeoBounds {
    lon_min: f64,
    lon_max: f64,
    lat_min: f64,
    lat_max: f64,
    full_globe_lon: bool,
}

fn bisect_curvilinear_edge(
    curv: &CurvilinearProjector,
    p_in: (f64, f64),
    proj_in: (f64, f64),
    p_out: (f64, f64),
) -> Option<(f64, f64)> {
    let dlon = signed_lon_delta(p_out.0, p_in.0);
    let dlat = p_out.1 - p_in.1;
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best = None;
    for _ in 0..6 {
        let mid = 0.5 * (lo + hi);
        let mlon = p_in.0 + dlon * mid;
        let mlat = p_in.1 + dlat * mid;
        if let Some(p) = curv.project(mlon, mlat) {
            best = Some(p);
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if best == Some(proj_in) {
        None
    } else {
        best
    }
}

#[inline]
fn grid_to_screen(fi: f64, fj: f64, vp: GridBox, y_descending: bool, map_rect: Rect) -> [f32; 2] {
    let vp_w = (vp.i_max.saturating_sub(vp.i_min) + 1).max(1) as f64;
    let vp_h = (vp.j_max.saturating_sub(vp.j_min) + 1).max(1) as f64;
    let u = ((fi + 0.5) - vp.i_min as f64) / vp_w;
    let uv_y = ((fj + 0.5) - vp.j_min as f64) / vp_h;
    let v = if y_descending { uv_y } else { 1.0 - uv_y };
    [
        map_rect.x + (u as f32) * map_rect.w,
        map_rect.y + (v as f32) * map_rect.h,
    ]
}

pub fn clip_segment_to_rect(a: [f32; 2], b: [f32; 2], rect: Rect) -> Option<([f32; 2], [f32; 2])> {
    let xmin = rect.x;
    let xmax = rect.right();
    let ymin = rect.y;
    let ymax = rect.bottom();

    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;

    for (p, q) in [
        (-dx, a[0] - xmin),
        (dx, xmax - a[0]),
        (-dy, a[1] - ymin),
        (dy, ymax - a[1]),
    ] {
        if p.abs() < 1e-8 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }

    if t1 < t0 {
        return None;
    }
    let c0 = [
        (a[0] + t0 * dx).clamp(xmin, xmax),
        (a[1] + t0 * dy).clamp(ymin, ymax),
    ];
    let c1 = [
        (a[0] + t1 * dx).clamp(xmin, xmax),
        (a[1] + t1 * dy).clamp(ymin, ymax),
    ];
    if (c1[0] - c0[0]).hypot(c1[1] - c0[1]) < 0.15 {
        return None;
    }
    Some((c0, c1))
}

#[allow(clippy::too_many_arguments)]
fn build_overlay_geometry(
    projector: &GeoDomainProjector,
    vp: GridBox,
    geo_view: Option<GeoBox>,
    y_descending: bool,
    coast_mode: CoastlineMode,
    show_graticule: bool,
    map_rect: Rect,
    scale_factor: f32,
) -> GeoOverlayGeometry {
    let Some(vis) = projector.visible_bounds(vp, geo_view) else {
        return GeoOverlayGeometry::default();
    };

    let s = scale_factor.clamp(0.75, 4.0);
    let logical_w = (map_rect.w / s).max(1.0) as f64;
    let logical_h = (map_rect.h / s).max(1.0) as f64;
    let lon_span = (vis.lon_max - vis.lon_min).clamp(1e-4, 360.0);
    let lat_span = (vis.lat_max - vis.lat_min).clamp(1e-4, 180.0);

    let mut geom = GeoOverlayGeometry::default();

    if coast_mode.is_enabled() {
        let lod = resolve_coastline_lod(coast_mode, lon_span, lat_span, logical_w, logical_h);
        let mut scratch = Vec::with_capacity(96);
        for_each_coastline_chunk(lod, &vis, |pts| {
            projector.project_polyline_clipped(
                pts,
                vp,
                geo_view,
                y_descending,
                map_rect,
                &mut geom.coastline_segments,
            );
        }, &mut scratch);
    }

    if show_graticule {
        build_graticules_and_ticks(
            projector,
            &vis,
            vp,
            geo_view,
            y_descending,
            map_rect,
            logical_w,
            logical_h,
            &mut geom,
        );
    }

    geom
}

fn resolve_coastline_lod(
    mode: CoastlineMode,
    lon_span: f64,
    lat_span: f64,
    logical_w: f64,
    logical_h: f64,
) -> CoastlineLod {
    match mode {
        CoastlineMode::Low => CoastlineLod::Low,
        CoastlineMode::Med => CoastlineLod::Med,
        CoastlineMode::High => CoastlineLod::High,
        CoastlineMode::Off | CoastlineMode::Auto => {
            let deg_per_pt = (lon_span / logical_w).min(lat_span / logical_h);
            if deg_per_pt > 0.30 {
                CoastlineLod::Low
            } else if deg_per_pt > 0.045 {
                CoastlineLod::Med
            } else {
                CoastlineLod::High
            }
        }
    }
}

fn for_each_coastline_chunk(
    lod: CoastlineLod,
    vis: &VisibleGeoBounds,
    mut cb: impl FnMut(&[(f64, f64)]),
    scratch: &mut Vec<(f64, f64)>,
) {
    if COASTLINES_BIN.len() < COAST_HEADER_LEN || &COASTLINES_BIN[..8] != COAST_MAGIC {
        return;
    }
    let version = u32::from_le_bytes(COASTLINES_BIN[8..12].try_into().unwrap());
    let quant_scale = u32::from_le_bytes(COASTLINES_BIN[12..16].try_into().unwrap());
    if version != 1 || quant_scale == 0 {
        return;
    }
    let inv_scale = 1.0 / (quant_scale as f64);
    let q_scale = quant_scale as f64;

    let dir_off = 16 + (lod as usize) * 16;
    let meta_off = u32::from_le_bytes(COASTLINES_BIN[dir_off..dir_off + 4].try_into().unwrap()) as usize;
    let chunk_count =
        u32::from_le_bytes(COASTLINES_BIN[dir_off + 4..dir_off + 8].try_into().unwrap()) as usize;
    let data_off =
        u32::from_le_bytes(COASTLINES_BIN[dir_off + 8..dir_off + 12].try_into().unwrap()) as usize;
    let data_len =
        u32::from_le_bytes(COASTLINES_BIN[dir_off + 12..dir_off + 16].try_into().unwrap()) as usize;

    let Some(meta_end) = meta_off.checked_add(chunk_count.saturating_mul(CHUNK_META_LEN)) else {
        return;
    };
    let Some(data_end) = data_off.checked_add(data_len) else {
        return;
    };
    if meta_end > COASTLINES_BIN.len() || data_end > COASTLINES_BIN.len() {
        return;
    }

    let q_lat_min = (vis.lat_min.clamp(-90.0, 90.0) * q_scale).floor() as i32;
    let q_lat_max = (vis.lat_max.clamp(-90.0, 90.0) * q_scale).ceil() as i32;
    let (lon_intervals, n_lon_iv) = quantize_lon_intervals(vis, q_scale);

    let meta_slice = &COASTLINES_BIN[meta_off..meta_end];
    let data_slice = &COASTLINES_BIN[data_off..data_end];

    for idx in 0..chunk_count {
        let m = &meta_slice[idx * CHUNK_META_LEN..(idx + 1) * CHUNK_META_LEN];
        let c_min_lat = i32::from_le_bytes(m[4..8].try_into().unwrap());
        let c_max_lat = i32::from_le_bytes(m[12..16].try_into().unwrap());
        if c_max_lat < q_lat_min || c_min_lat > q_lat_max {
            continue;
        }
        let c_min_lon = i32::from_le_bytes(m[0..4].try_into().unwrap());
        let c_max_lon = i32::from_le_bytes(m[8..12].try_into().unwrap());
        let mut lon_hit = false;
        for &(iv_lo, iv_hi) in &lon_intervals[..n_lon_iv] {
            if c_max_lon >= iv_lo && c_min_lon <= iv_hi {
                lon_hit = true;
                break;
            }
        }
        if !lon_hit {
            continue;
        }

        let rel_off = u32::from_le_bytes(m[16..20].try_into().unwrap()) as usize;
        let v_count = u16::from_le_bytes(m[20..22].try_into().unwrap()) as usize;
        if v_count < 2 {
            continue;
        }
        let byte_len = 8 + (v_count - 1) * 4;
        if rel_off.saturating_add(byte_len) > data_slice.len() {
            continue;
        }
        let d = &data_slice[rel_off..rel_off + byte_len];
        let mut qlon = i32::from_le_bytes(d[0..4].try_into().unwrap());
        let mut qlat = i32::from_le_bytes(d[4..8].try_into().unwrap());

        scratch.clear();
        scratch.push((qlon as f64 * inv_scale, qlat as f64 * inv_scale));
        for k in 0..(v_count - 1) {
            let off = 8 + k * 4;
            let dlon = i16::from_le_bytes(d[off..off + 2].try_into().unwrap()) as i32;
            let dlat = i16::from_le_bytes(d[off + 2..off + 4].try_into().unwrap()) as i32;
            qlon += dlon;
            qlat += dlat;
            scratch.push((qlon as f64 * inv_scale, qlat as f64 * inv_scale));
        }
        cb(scratch);
    }
}

fn quantize_lon_intervals(vis: &VisibleGeoBounds, q_scale: f64) -> ([(i32, i32); 2], usize) {
    let q_180 = (180.0 * q_scale).round() as i32;
    if vis.full_globe_lon || (vis.lon_max - vis.lon_min) >= 358.0 {
        return ([(-q_180, q_180), (0, 0)], 1);
    }
    let a = wrap_lon_pm180(vis.lon_min);
    let b = wrap_lon_pm180(vis.lon_max);
    let qa = (a * q_scale).floor() as i32;
    let qb = (b * q_scale).ceil() as i32;
    if qa <= qb {
        ([(qa, qb), (0, 0)], 1)
    } else {
        ([(qa, q_180), (-q_180, qb)], 2)
    }
}

fn choose_graticule_step(span_deg: f64, logical_px: f64, target_spacing_pt: f64) -> f64 {
    let desired_lines = (logical_px / target_spacing_pt).clamp(2.0, 12.0);
    let raw_step = span_deg / desired_lines;
    let mut best = GRATICULE_STEPS[GRATICULE_STEPS.len() - 1];
    let mut best_err = f64::INFINITY;
    for &step in GRATICULE_STEPS {
        let ratio = (step / raw_step).ln().abs();
        if ratio < best_err {
            best_err = ratio;
            best = step;
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn build_graticules_and_ticks(
    projector: &GeoDomainProjector,
    vis: &VisibleGeoBounds,
    vp: GridBox,
    geo_view: Option<GeoBox>,
    y_descending: bool,
    map_rect: Rect,
    logical_w: f64,
    logical_h: f64,
    geom: &mut GeoOverlayGeometry,
) {
    let lon_span = (vis.lon_max - vis.lon_min).clamp(1e-4, 360.0);
    let lat_span = (vis.lat_max - vis.lat_min).clamp(1e-4, 180.0);

    let lon_step = choose_graticule_step(lon_span, logical_w, 125.0);
    let lat_step = choose_graticule_step(lat_span, logical_h, 110.0);

    let lat_lo = (vis.lat_min.max(-88.0) / lat_step).ceil() as i64;
    let lat_hi = (vis.lat_max.min(88.0) / lat_step).floor() as i64;

    let (lon_lo, lon_hi) = if vis.full_globe_lon || lon_span >= 359.5 {
        let k_min = (-180.0 / lon_step).ceil() as i64;
        let k_max = (180.0 / lon_step).floor() as i64;
        (k_min, k_max)
    } else {
        (
            (vis.lon_min / lon_step).ceil() as i64,
            (vis.lon_max / lon_step).floor() as i64,
        )
    };

    let mut line_pts = Vec::with_capacity(96);
    let mut seg_buf = Vec::with_capacity(96);

    // Parallels (constant latitude)
    let sample_lon_min = if vis.full_globe_lon { -180.0 } else { vis.lon_min };
    let sample_lon_max = if vis.full_globe_lon { 180.0 } else { vis.lon_max };
    let n_lon_samples = (((sample_lon_max - sample_lon_min) / 0.75).ceil() as usize).clamp(24, 360);

    for k in lat_lo..=lat_hi {
        let lat_val = (k as f64) * lat_step;
        if !(-89.5..=89.5).contains(&lat_val) {
            continue;
        }
        line_pts.clear();
        for s_idx in 0..=n_lon_samples {
            let frac = (s_idx as f64) / (n_lon_samples as f64);
            let lo = sample_lon_min + (sample_lon_max - sample_lon_min) * frac;
            line_pts.push((lo, lat_val));
        }
        seg_buf.clear();
        projector.project_polyline_clipped(&line_pts, vp, geo_view, y_descending, map_rect, &mut seg_buf);
        if seg_buf.is_empty() {
            continue;
        }
        if let Some(tick) = pick_border_tick(
            &seg_buf,
            map_rect,
            false,
            format_degree_label(lat_val, lat_step, false),
        ) {
            geom.ticks.push(tick);
        }
        geom.graticule_segments.extend_from_slice(&seg_buf);
    }

    // Meridians (constant longitude)
    let sample_lat_min = vis.lat_min.clamp(-89.5, 89.5);
    let sample_lat_max = vis.lat_max.clamp(-89.5, 89.5);
    let n_lat_samples = (((sample_lat_max - sample_lat_min) / 0.75).ceil() as usize).clamp(24, 240);

    let mut seen_wrapped_lons: Vec<i64> = Vec::new();
    for k in lon_lo..=lon_hi {
        let lon_val = (k as f64) * lon_step;
        let wrapped_key = (wrap_lon_pm180(lon_val) * 10_000.0).round() as i64;
        // Avoid duplicate -180 and +180 meridian on global grids unless at opposite map edges.
        if seen_wrapped_lons.contains(&wrapped_key) && wrapped_key.abs() != 1_800_000 {
            continue;
        }
        seen_wrapped_lons.push(wrapped_key);

        line_pts.clear();
        for s_idx in 0..=n_lat_samples {
            let frac = (s_idx as f64) / (n_lat_samples as f64);
            let la = sample_lat_min + (sample_lat_max - sample_lat_min) * frac;
            line_pts.push((lon_val, la));
        }
        seg_buf.clear();
        projector.project_polyline_clipped(&line_pts, vp, geo_view, y_descending, map_rect, &mut seg_buf);
        if seg_buf.is_empty() {
            continue;
        }
        if let Some(tick) = pick_border_tick(
            &seg_buf,
            map_rect,
            true,
            format_degree_label(lon_val, lon_step, true),
        ) {
            geom.ticks.push(tick);
        }
        geom.graticule_segments.extend_from_slice(&seg_buf);
    }
}

fn pick_border_tick(
    segs: &[([f32; 2], [f32; 2])],
    rect: Rect,
    is_lon: bool,
    label: String,
) -> Option<GraticuleTick> {
    let eps = 1.2_f32;
    let mut left_hit: Option<[f32; 2]> = None;
    let mut right_hit: Option<[f32; 2]> = None;
    let mut bottom_hit: Option<[f32; 2]> = None;
    let mut top_hit: Option<[f32; 2]> = None;

    for &(a, b) in segs {
        for pt in [a, b] {
            if (pt[0] - rect.x).abs() <= eps && left_hit.is_none() {
                left_hit = Some([rect.x, pt[1]]);
            }
            if (pt[0] - rect.right()).abs() <= eps && right_hit.is_none() {
                right_hit = Some([rect.right(), pt[1]]);
            }
            if (pt[1] - rect.bottom()).abs() <= eps && bottom_hit.is_none() {
                bottom_hit = Some([pt[0], rect.bottom()]);
            }
            if (pt[1] - rect.y).abs() <= eps && top_hit.is_none() {
                top_hit = Some([pt[0], rect.y]);
            }
        }
    }

    let (side, pos_px) = if is_lon {
        if let Some(p) = bottom_hit {
            (BorderSide::Bottom, p)
        } else {
            (BorderSide::Top, top_hit?)
        }
    } else if let Some(p) = left_hit {
        (BorderSide::Left, p)
    } else {
        (BorderSide::Right, right_hit?)
    };

    Some(GraticuleTick {
        side,
        pos_px,
        label,
        is_lon,
    })
}

pub fn format_degree_label(raw_deg: f64, step: f64, is_lon: bool) -> String {
    let val = if is_lon {
        let w = wrap_lon_pm180(raw_deg);
        if (w.abs() - 180.0).abs() < 1e-6 {
            180.0
        } else {
            w
        }
    } else {
        raw_deg.clamp(-90.0, 90.0)
    };

    let decimals = if step >= 1.0 - 1e-9 {
        0
    } else if ((step * 10.0) - (step * 10.0).round()).abs() < 1e-6 {
        1
    } else {
        2
    };

    let abs_v = val.abs();
    if abs_v < 1e-6 {
        return "0°".to_string();
    }
    if is_lon && (abs_v - 180.0).abs() < 1e-6 {
        return "180°".to_string();
    }
    let hemi = if is_lon {
        if val >= 0.0 { 'E' } else { 'W' }
    } else if val >= 0.0 {
        'N'
    } else {
        'S'
    };

    match decimals {
        0 => format!("{:.0}°{hemi}", abs_v),
        1 => format!("{:.1}°{hemi}", abs_v),
        _ => format!("{:.2}°{hemi}", abs_v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_geography_gate_rejects_index_only_and_meter_cartesian_grids() {
        let index_only = SpatialDomain::IndexOnly2D {
            width: 100,
            height: 80,
        };
        assert!(!domain_has_valid_geography(&index_only));

        let cartesian_meters = SpatialDomain::Regular2D {
            lon: (0..50).map(|i| i as f64 * 1000.0).collect(),
            lat: (0..40).map(|j| j as f64 * 1000.0).collect(),
        };
        assert!(!domain_has_valid_geography(&cartesian_meters));

        let out_of_range_curv = SpatialDomain::Curvilinear2D {
            width: 4,
            height: 4,
            lon: (0..16).map(|k| (k % 4) as f64 * 10.0).collect(),
            lat: (0..16).map(|k| 120.0 + (k / 4) as f64 * 10.0).collect(),
        };
        assert!(!domain_has_valid_geography(&out_of_range_curv));
    }

    #[test]
    fn valid_regular_curvilinear_and_unstructured_produce_clipped_overlays() {
        let reg_0_360 = SpatialDomain::Regular2D {
            lon: (0..360).map(|i| i as f64).collect(),
            lat: (0..181).map(|j| -90.0 + j as f64).collect(),
        };
        assert!(domain_has_valid_geography(&reg_0_360));

        let rect = Rect::new(10.0, 10.0, 800.0, 400.0);
        let mut cache = GeoOverlayCache::default();
        cache.set_domain(&reg_0_360);
        let geom = cache.prepare_geometry(
            GridBox::full(360, 181),
            None,
            None,
            false,
            CoastlineMode::Auto,
            true,
            rect,
            1.0,
        );
        assert!(!geom.coastline_segments.is_empty());
        assert!(!geom.graticule_segments.is_empty());
        assert!(!geom.ticks.is_empty());
        for &(a, b) in geom
            .coastline_segments
            .iter()
            .chain(geom.graticule_segments.iter())
        {
            for pt in [a, b] {
                assert!(pt[0] >= rect.x - 1e-3 && pt[0] <= rect.right() + 1e-3);
                assert!(pt[1] >= rect.y - 1e-3 && pt[1] <= rect.bottom() + 1e-3);
            }
        }

        // Regional curvilinear Korea domain
        let w = 40usize;
        let h = 36usize;
        let mut clon = Vec::with_capacity(w * h);
        let mut clat = Vec::with_capacity(w * h);
        for j in 0..h {
            for i in 0..w {
                let u = i as f64 / (w - 1) as f64;
                let v = j as f64 / (h - 1) as f64;
                clon.push(124.5 + u * 7.5 + 0.15 * (v - 0.5));
                clat.push(33.0 + v * 5.8 - 0.08 * (u - 0.5).powi(2));
            }
        }
        let korea_curv = SpatialDomain::Curvilinear2D {
            width: w,
            height: h,
            lon: clon,
            lat: clat,
        };
        cache.set_domain(&korea_curv);
        let kgeom = cache.prepare_geometry(
            GridBox::full(w, h),
            None,
            None,
            false,
            CoastlineMode::Auto,
            true,
            rect,
            1.0,
        );
        assert!(
            kgeom.coastline_segments.len() > 100,
            "expected high-res 1:10m Korean coastline segments, got {}",
            kgeom.coastline_segments.len()
        );
        assert!(!kgeom.graticule_segments.is_empty());
        assert!(!kgeom.ticks.is_empty());
    }
}
