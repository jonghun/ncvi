use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use super::SpatialDomain;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipsoid {
    pub a: f64,
    pub e: f64,
    pub e2: f64,
}

impl Ellipsoid {
    pub fn wgs84() -> Self {
        Self::from_a_rf(6_378_137.0, 298.257_223_563)
    }

    pub fn grs80() -> Self {
        Self::from_a_rf(6_378_137.0, 298.257_222_101)
    }

    pub fn sphere(r: f64) -> Self {
        Self {
            a: r,
            e: 0.0,
            e2: 0.0,
        }
    }

    pub fn from_a_rf(a: f64, rf: f64) -> Self {
        if !rf.is_finite() || rf <= 0.0 {
            return Self::sphere(a);
        }
        let f = 1.0 / rf;
        let e2 = (2.0 * f - f * f).max(0.0);
        Self {
            a,
            e: e2.sqrt(),
            e2,
        }
    }

    pub fn from_a_b(a: f64, b: f64) -> Self {
        if (a - b).abs() < 1e-6 || b >= a {
            return Self::sphere(a);
        }
        let e2 = (1.0 - (b * b) / (a * a)).max(0.0);
        Self {
            a,
            e: e2.sqrt(),
            e2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CfGridAttr {
    Float(f64),
    Floats(Vec<f64>),
    Str(String),
}

impl CfGridAttr {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) if v.is_finite() => Some(*v),
            Self::Floats(vs) => vs.first().copied().filter(|v| v.is_finite()),
            Self::Str(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
            _ => None,
        }
    }

    fn as_f64_vec(&self) -> Vec<f64> {
        match self {
            Self::Float(v) if v.is_finite() => vec![*v],
            Self::Floats(vs) => vs.iter().copied().filter(|v| v.is_finite()).collect(),
            Self::Str(s) => s
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(|t| t.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
enum ProjectionKind {
    LongLat,
    Eqc {
        lon0: f64,
        lat0: f64,
        lat_ts: f64,
        x0: f64,
        y0: f64,
        ellps: Ellipsoid,
    },
    Lcc {
        lon0: f64,
        x0: f64,
        y0: f64,
        n: f64,
        f_const: f64,
        rho0: f64,
        ellps: Ellipsoid,
    },
    SterePolar {
        south: bool,
        lon0: f64,
        x0: f64,
        y0: f64,
        scale_factor: f64,
        ellps: Ellipsoid,
    },
    StereOblique {
        lon0: f64,
        chi0: f64,
        sin_chi0: f64,
        cos_chi0: f64,
        k0: f64,
        x0: f64,
        y0: f64,
        a_conformal: f64,
        ellps: Ellipsoid,
    },
    Merc {
        lon0: f64,
        k0: f64,
        x0: f64,
        y0: f64,
        ellps: Ellipsoid,
    },
    Tmerc {
        lon0: f64,
        lat0: f64,
        k0: f64,
        x0: f64,
        y0: f64,
        m0: f64,
        ellps: Ellipsoid,
    },
    Laea {
        lon0: f64,
        lat0: f64,
        beta0: f64,
        qp: f64,
        rq: f64,
        x0: f64,
        y0: f64,
        ellps: Ellipsoid,
    },
    Aea {
        lon0: f64,
        n: f64,
        c_const: f64,
        rho0: f64,
        x0: f64,
        y0: f64,
        ellps: Ellipsoid,
    },
    Geos {
        lon0: f64,
        h: f64,
        sweep_x: bool,
        x0: f64,
        y0: f64,
        ellps: Ellipsoid,
    },
    RotatedPole {
        o_lat_p: f64,
        pole_lon: f64,
        o_lon_p: f64,
    },
}

#[derive(Debug, Clone)]
pub struct MapProjection {
    kind: ProjectionKind,
    proj_to_meter: f64,
    summary: String,
}

impl MapProjection {
    pub fn parse_proj4(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("empty PROJ string".to_string());
        }
        if let Some(expanded) = expand_epsg_shortcut(trimmed) {
            return Self::parse_proj4(&expanded);
        }

        let mut params: BTreeMap<String, String> = BTreeMap::new();
        for token in trimmed.split_whitespace() {
            let t = token.trim_start_matches('+');
            if t.is_empty() {
                continue;
            }
            if let Some((k, v)) = t.split_once('=') {
                params.insert(k.to_ascii_lowercase(), v.to_string());
            } else {
                params.insert(t.to_ascii_lowercase(), "true".to_string());
            }
        }

        let proj = params
            .get("proj")
            .map(|s| s.to_ascii_lowercase())
            .ok_or_else(|| format!("missing '+proj=...' in PROJ specification '{trimmed}'"))?;

        let get_f64 = |k: &str| -> Option<f64> { params.get(k)?.parse::<f64>().ok() };
        let ellps = parse_ellipsoid(&params);
        let proj_to_meter = parse_proj_units_to_meter(&params);

        let x0 = get_f64("x_0").unwrap_or(0.0);
        let y0 = get_f64("y_0").unwrap_or(0.0);
        let lon0_deg = get_f64("lon_0").unwrap_or(0.0);
        let lat0_deg = get_f64("lat_0").unwrap_or(0.0);
        let lon0 = lon0_deg.to_radians();
        let lat0 = lat0_deg.to_radians();

        let (kind, summary) = match proj.as_str() {
            "longlat" | "latlong" | "lonlat" => (ProjectionKind::LongLat, "longlat (WGS84)".to_string()),

            "eqc" => {
                let lat_ts_deg = get_f64("lat_ts").unwrap_or(0.0);
                (
                    ProjectionKind::Eqc {
                        lon0,
                        lat0,
                        lat_ts: lat_ts_deg.to_radians(),
                        x0,
                        y0,
                        ellps,
                    },
                    format!("eqc (lon_0={lon0_deg:.2}, lat_ts={lat_ts_deg:.2})"),
                )
            }

            "lcc" => {
                let lat1_deg = get_f64("lat_1").unwrap_or(lat0_deg);
                let lat2_deg = get_f64("lat_2").unwrap_or(lat1_deg);
                let k0 = get_f64("k_0").or_else(|| get_f64("k")).unwrap_or(1.0);
                let kind = build_lcc(
                    lat1_deg.to_radians(),
                    lat2_deg.to_radians(),
                    lat0,
                    lon0,
                    k0,
                    x0,
                    y0,
                    ellps,
                )?;
                (
                    kind,
                    format!(
                        "lcc (lat_1={lat1_deg:.2}, lat_2={lat2_deg:.2}, lat_0={lat0_deg:.2}, lon_0={lon0_deg:.2})"
                    ),
                )
            }

            "stere" => {
                let lat_ts = get_f64("lat_ts").map(f64::to_radians);
                let k0 = get_f64("k_0").or_else(|| get_f64("k")).unwrap_or(1.0);
                let kind = build_stere(lat0, lon0, lat_ts, k0, x0, y0, ellps)?;
                let ts_desc = lat_ts
                    .map(|v| format!(", lat_ts={:.2}", v.to_degrees()))
                    .unwrap_or_else(|| format!(", k_0={k0:.4}"));
                (
                    kind,
                    format!("stere (lat_0={lat0_deg:.2}, lon_0={lon0_deg:.2}{ts_desc})"),
                )
            }

            "merc" => {
                let k0 = if let Some(ts_deg) = get_f64("lat_ts") {
                    msfn(ts_deg.to_radians(), ellps.e)
                } else {
                    get_f64("k_0").or_else(|| get_f64("k")).unwrap_or(1.0)
                };
                (
                    ProjectionKind::Merc {
                        lon0,
                        k0,
                        x0,
                        y0,
                        ellps,
                    },
                    format!("merc (lon_0={lon0_deg:.2}, k_0={k0:.4})"),
                )
            }

            "tmerc" => {
                let k0 = get_f64("k_0").or_else(|| get_f64("k")).unwrap_or(1.0);
                let m0 = mlfn(lat0, ellps.a, ellps.e2);
                (
                    ProjectionKind::Tmerc {
                        lon0,
                        lat0,
                        k0,
                        x0,
                        y0,
                        m0,
                        ellps,
                    },
                    format!("tmerc (lat_0={lat0_deg:.2}, lon_0={lon0_deg:.2}, k_0={k0:.4})"),
                )
            }

            "utm" => {
                let zone = params
                    .get("zone")
                    .and_then(|s| s.parse::<i32>().ok())
                    .filter(|z| (1..=60).contains(z))
                    .ok_or_else(|| "'+proj=utm' requires '+zone=1..60'".to_string())?;
                let south = params.contains_key("south");
                let utm_lon0_deg = (zone - 1) as f64 * 6.0 - 177.0;
                let utm_x0 = 500_000.0;
                let utm_y0 = if south { 10_000_000.0 } else { 0.0 };
                let k0 = 0.9996;
                let hemi = if south { "S" } else { "N" };
                (
                    ProjectionKind::Tmerc {
                        lon0: utm_lon0_deg.to_radians(),
                        lat0: 0.0,
                        k0,
                        x0: utm_x0,
                        y0: utm_y0,
                        m0: 0.0,
                        ellps,
                    },
                    format!("utm zone {zone}{hemi} (lon_0={utm_lon0_deg:.0})"),
                )
            }

            "laea" => {
                let qp = qsfn(FRAC_PI_2, ellps.e);
                let rq = ellps.a * (0.5 * qp).sqrt();
                let beta0 = if ellps.e == 0.0 {
                    lat0
                } else {
                    (qsfn(lat0, ellps.e) / qp).clamp(-1.0, 1.0).asin()
                };
                (
                    ProjectionKind::Laea {
                        lon0,
                        lat0,
                        beta0,
                        qp,
                        rq,
                        x0,
                        y0,
                        ellps,
                    },
                    format!("laea (lat_0={lat0_deg:.2}, lon_0={lon0_deg:.2})"),
                )
            }

            "aea" => {
                let lat1_deg = get_f64("lat_1").unwrap_or(lat0_deg);
                let lat2_deg = get_f64("lat_2").unwrap_or(lat1_deg);
                let kind = build_aea(
                    lat1_deg.to_radians(),
                    lat2_deg.to_radians(),
                    lat0,
                    lon0,
                    x0,
                    y0,
                    ellps,
                )?;
                (
                    kind,
                    format!(
                        "aea (lat_1={lat1_deg:.2}, lat_2={lat2_deg:.2}, lat_0={lat0_deg:.2}, lon_0={lon0_deg:.2})"
                    ),
                )
            }

            "geos" => {
                let h = get_f64("h").ok_or_else(|| "'+proj=geos' requires '+h=<meters>'".to_string())?;
                let sweep_x = params
                    .get("sweep")
                    .is_some_and(|s| s.eq_ignore_ascii_case("x"));
                (
                    ProjectionKind::Geos {
                        lon0,
                        h,
                        sweep_x,
                        x0,
                        y0,
                        ellps,
                    },
                    format!(
                        "geos (lon_0={lon0_deg:.2}, h={:.0}km, sweep={})",
                        h / 1000.0,
                        if sweep_x { "x" } else { "y" }
                    ),
                )
            }

            "ob_tran" => {
                let o_lat_p_deg = get_f64("o_lat_p").unwrap_or(90.0);
                let o_lon_p_deg = get_f64("o_lon_p").unwrap_or(0.0);
                let pole_lon_deg = lon0_deg + 180.0;
                (
                    ProjectionKind::RotatedPole {
                        o_lat_p: o_lat_p_deg.to_radians(),
                        pole_lon: pole_lon_deg.to_radians(),
                        o_lon_p: o_lon_p_deg.to_radians(),
                    },
                    format!("rotated_pole (pole_lat={o_lat_p_deg:.2}, pole_lon={pole_lon_deg:.2})"),
                )
            }

            other => {
                return Err(format!(
                    "unsupported PROJ projection '{other}' (supported: lcc, stere, merc, tmerc, utm, laea, aea, geos, ob_tran, eqc, longlat)"
                ));
            }
        };

        Ok(Self {
            kind,
            proj_to_meter,
            summary,
        })
    }

    pub fn from_cf_grid_mapping(
        grid_mapping_name: &str,
        attrs: &BTreeMap<String, CfGridAttr>,
    ) -> Result<Self, String> {
        for key in [
            "proj4_params",
            "proj_params",
            "proj4text",
            "proj4string",
            "proj4",
        ] {
            if let Some(s) = attrs.get(key).and_then(CfGridAttr::as_str)
                && let Ok(p) = Self::parse_proj4(s)
            {
                return Ok(p);
            }
        }

        let gm = grid_mapping_name.trim().to_ascii_lowercase();
        let get_f64 = |k: &str| -> Option<f64> { attrs.get(k).and_then(CfGridAttr::as_f64) };
        let get_f64s = |k: &str| -> Vec<f64> {
            attrs
                .get(k)
                .map(CfGridAttr::as_f64_vec)
                .unwrap_or_default()
        };

        let mut parts: Vec<String> = Vec::new();
        match gm.as_str() {
            "lambert_conformal_conic" => {
                parts.push("+proj=lcc".to_string());
                let sp = get_f64s("standard_parallel");
                if sp.len() >= 2 {
                    parts.push(format!("+lat_1={}", sp[0]));
                    parts.push(format!("+lat_2={}", sp[1]));
                } else if sp.len() == 1 {
                    parts.push(format!("+lat_1={}", sp[0]));
                    parts.push(format!("+lat_2={}", sp[0]));
                } else if let Some(p1) =
                    get_f64("standard_parallel1").or_else(|| get_f64("standard_parallel_1"))
                {
                    let p2 = get_f64("standard_parallel2")
                        .or_else(|| get_f64("standard_parallel_2"))
                        .unwrap_or(p1);
                    parts.push(format!("+lat_1={p1}"));
                    parts.push(format!("+lat_2={p2}"));
                }
                if let Some(v) = get_f64("longitude_of_central_meridian") {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(v) = get_f64("latitude_of_projection_origin") {
                    parts.push(format!("+lat_0={v}"));
                }
            }
            "polar_stereographic" | "stereographic" => {
                parts.push("+proj=stere".to_string());
                if let Some(v) = get_f64("latitude_of_projection_origin") {
                    parts.push(format!("+lat_0={v}"));
                }
                if let Some(v) = get_f64("straight_vertical_longitude_from_pole")
                    .or_else(|| get_f64("longitude_of_projection_origin"))
                    .or_else(|| get_f64("longitude_of_central_meridian"))
                {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(v) = get_f64("standard_parallel") {
                    parts.push(format!("+lat_ts={v}"));
                }
                if let Some(v) = get_f64("scale_factor_at_projection_origin") {
                    parts.push(format!("+k_0={v}"));
                }
            }
            "mercator" => {
                parts.push("+proj=merc".to_string());
                if let Some(v) = get_f64("longitude_of_projection_origin")
                    .or_else(|| get_f64("longitude_of_central_meridian"))
                {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(v) = get_f64("standard_parallel") {
                    parts.push(format!("+lat_ts={v}"));
                }
                if let Some(v) = get_f64("scale_factor_at_projection_origin") {
                    parts.push(format!("+k_0={v}"));
                }
            }
            "transverse_mercator" => {
                parts.push("+proj=tmerc".to_string());
                if let Some(v) = get_f64("latitude_of_projection_origin") {
                    parts.push(format!("+lat_0={v}"));
                }
                if let Some(v) = get_f64("longitude_of_central_meridian") {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(v) = get_f64("scale_factor_at_central_meridian") {
                    parts.push(format!("+k_0={v}"));
                }
            }
            "lambert_azimuthal_equal_area" => {
                parts.push("+proj=laea".to_string());
                if let Some(v) = get_f64("latitude_of_projection_origin") {
                    parts.push(format!("+lat_0={v}"));
                }
                if let Some(v) = get_f64("longitude_of_projection_origin") {
                    parts.push(format!("+lon_0={v}"));
                }
            }
            "albers_conical_equal_area" => {
                parts.push("+proj=aea".to_string());
                let sp = get_f64s("standard_parallel");
                if sp.len() >= 2 {
                    parts.push(format!("+lat_1={}", sp[0]));
                    parts.push(format!("+lat_2={}", sp[1]));
                } else if sp.len() == 1 {
                    parts.push(format!("+lat_1={}", sp[0]));
                    parts.push(format!("+lat_2={}", sp[0]));
                } else if let Some(p1) =
                    get_f64("standard_parallel1").or_else(|| get_f64("standard_parallel_1"))
                {
                    let p2 = get_f64("standard_parallel2")
                        .or_else(|| get_f64("standard_parallel_2"))
                        .unwrap_or(p1);
                    parts.push(format!("+lat_1={p1}"));
                    parts.push(format!("+lat_2={p2}"));
                }
                if let Some(v) = get_f64("longitude_of_central_meridian") {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(v) = get_f64("latitude_of_projection_origin") {
                    parts.push(format!("+lat_0={v}"));
                }
            }
            "geostationary" => {
                parts.push("+proj=geos".to_string());
                if let Some(v) = get_f64("perspective_point_height") {
                    parts.push(format!("+h={v}"));
                }
                if let Some(v) = get_f64("longitude_of_projection_origin") {
                    parts.push(format!("+lon_0={v}"));
                }
                if let Some(sw) = attrs.get("sweep_angle_axis").and_then(CfGridAttr::as_str) {
                    parts.push(format!("+sweep={}", sw.trim()));
                }
            }
            "rotated_latitude_longitude" => {
                parts.push("+proj=ob_tran +o_proj=longlat".to_string());
                if let Some(v) = get_f64("grid_north_pole_latitude") {
                    parts.push(format!("+o_lat_p={v}"));
                }
                if let Some(v) = get_f64("grid_north_pole_longitude") {
                    parts.push(format!("+lon_0={}", v - 180.0));
                }
                if let Some(v) = get_f64("north_pole_grid_longitude") {
                    parts.push(format!("+o_lon_p={v}"));
                }
            }
            "latitude_longitude" => return Self::parse_proj4("+proj=longlat"),
            other => {
                return Err(format!("unsupported CF grid_mapping_name '{other}'"));
            }
        }

        if let Some(v) = get_f64("false_easting") {
            parts.push(format!("+x_0={v}"));
        }
        if let Some(v) = get_f64("false_northing") {
            parts.push(format!("+y_0={v}"));
        }
        if let Some(r) = get_f64("earth_radius") {
            parts.push(format!("+R={r}"));
        } else {
            if let Some(a) = get_f64("semi_major_axis") {
                parts.push(format!("+a={a}"));
            }
            if let Some(b) = get_f64("semi_minor_axis") {
                parts.push(format!("+b={b}"));
            }
            if let Some(rf) = get_f64("inverse_flattening") {
                parts.push(format!("+rf={rf}"));
            }
        }
        Self::parse_proj4(&parts.join(" "))
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn is_geographic(&self) -> bool {
        matches!(self.kind, ProjectionKind::LongLat)
    }

    pub fn proj_to_meter(&self) -> f64 {
        self.proj_to_meter
    }

    pub fn false_easting_northing(&self) -> (f64, f64) {
        match self.kind {
            ProjectionKind::LongLat | ProjectionKind::RotatedPole { .. } => (0.0, 0.0),
            ProjectionKind::Eqc { x0, y0, .. }
            | ProjectionKind::Lcc { x0, y0, .. }
            | ProjectionKind::SterePolar { x0, y0, .. }
            | ProjectionKind::StereOblique { x0, y0, .. }
            | ProjectionKind::Merc { x0, y0, .. }
            | ProjectionKind::Tmerc { x0, y0, .. }
            | ProjectionKind::Laea { x0, y0, .. }
            | ProjectionKind::Aea { x0, y0, .. }
            | ProjectionKind::Geos { x0, y0, .. } => (x0, y0),
        }
    }

    pub fn expects_degree_inputs(&self) -> bool {
        matches!(
            self.kind,
            ProjectionKind::LongLat | ProjectionKind::RotatedPole { .. }
        )
    }

    pub fn inverse(&self, x_raw: f64, y_raw: f64) -> Option<(f64, f64)> {
        if !x_raw.is_finite() || !y_raw.is_finite() {
            return None;
        }
        let (x, y) = if self.expects_degree_inputs() {
            (x_raw, y_raw)
        } else {
            (x_raw * self.proj_to_meter, y_raw * self.proj_to_meter)
        };

        let (lam, phi) = match self.kind {
            ProjectionKind::LongLat => return Some((normalize_lon_180(x), y.clamp(-90.0, 90.0))),

            ProjectionKind::Eqc {
                lon0,
                lat0,
                lat_ts,
                x0,
                y0,
                ellps,
            } => {
                let c = lat_ts.cos().abs().max(1e-12);
                let lam = lon0 + (x - x0) / (ellps.a * c);
                let phi = lat0 + (y - y0) / ellps.a;
                (lam, phi)
            }

            ProjectionKind::Lcc {
                lon0,
                x0,
                y0,
                n,
                f_const,
                rho0,
                ellps,
            } => {
                let dx = x - x0;
                let dy = rho0 - (y - y0);
                let sign_n = if n >= 0.0 { 1.0 } else { -1.0 };
                let rho = sign_n * dx.hypot(dy);
                if rho.abs() < 1e-12 {
                    (lon0, sign_n * FRAC_PI_2)
                } else {
                    let theta = (sign_n * dx).atan2(sign_n * dy);
                    let lam = lon0 + theta / n;
                    let ratio = rho / (ellps.a * f_const);
                    if ratio <= 0.0 {
                        return None;
                    }
                    let t = ratio.powf(1.0 / n);
                    let phi = phi2_from_t(t, ellps.e);
                    (lam, phi)
                }
            }

            ProjectionKind::SterePolar {
                south,
                lon0,
                x0,
                y0,
                scale_factor,
                ellps,
            } => {
                let dx = x - x0;
                let dy = y - y0;
                let rho = dx.hypot(dy);
                if rho < 1e-12 {
                    (lon0, if south { -FRAC_PI_2 } else { FRAC_PI_2 })
                } else {
                    let t = rho / scale_factor;
                    let phi_n = phi2_from_t(t, ellps.e);
                    if south {
                        (lon0 + dx.atan2(dy), -phi_n)
                    } else {
                        (lon0 + dx.atan2(-dy), phi_n)
                    }
                }
            }

            ProjectionKind::StereOblique {
                lon0,
                chi0,
                sin_chi0,
                cos_chi0,
                k0,
                x0,
                y0,
                a_conformal,
                ellps,
            } => {
                let dx = x - x0;
                let dy = y - y0;
                let rho = dx.hypot(dy);
                if rho < 1e-12 {
                    let phi = phi_from_conformal(chi0, ellps.e);
                    (lon0, phi)
                } else {
                    let ce = 2.0 * (rho / (2.0 * a_conformal * k0)).atan();
                    let (sin_c, cos_c) = ce.sin_cos();
                    let chi = (cos_c * sin_chi0 + dy * sin_c * cos_chi0 / rho)
                        .clamp(-1.0, 1.0)
                        .asin();
                    let lam = lon0 + (dx * sin_c).atan2(rho * cos_chi0 * cos_c - dy * sin_chi0 * sin_c);
                    let phi = phi_from_conformal(chi, ellps.e);
                    (lam, phi)
                }
            }

            ProjectionKind::Merc {
                lon0,
                k0,
                x0,
                y0,
                ellps,
            } => {
                let ak = ellps.a * k0;
                let lam = lon0 + (x - x0) / ak;
                let t = (-(y - y0) / ak).exp();
                let phi = phi2_from_t(t, ellps.e);
                (lam, phi)
            }

            ProjectionKind::Tmerc {
                lon0,
                lat0,
                k0,
                x0,
                y0,
                m0,
                ellps,
            } => {
                let dx = x - x0;
                let dy = y - y0;
                if ellps.e == 0.0 {
                    let d = dy / (ellps.a * k0) + lat0;
                    let b = dx / (ellps.a * k0);
                    let phi = (d.sin() / b.cosh()).clamp(-1.0, 1.0).asin();
                    let lam = lon0 + b.sinh().atan2(d.cos());
                    (lam, phi)
                } else {
                    let m = m0 + dy / k0;
                    let phi1 = inv_mlfn(m, ellps.a, ellps.e2);
                    if (phi1.abs() - FRAC_PI_2).abs() < 1e-10 {
                        (lon0, phi1)
                    } else {
                        let (s1, c1) = phi1.sin_cos();
                        let t1 = s1 / c1;
                        let t1_2 = t1 * t1;
                        let ep2 = ellps.e2 / (1.0 - ellps.e2);
                        let c1_val = ep2 * c1 * c1;
                        let denom = 1.0 - ellps.e2 * s1 * s1;
                        let n1 = ellps.a / denom.sqrt();
                        let r1 = ellps.a * (1.0 - ellps.e2) / (denom * denom.sqrt());
                        let d = dx / (n1 * k0);
                        let d2 = d * d;
                        let d3 = d2 * d;
                        let d4 = d2 * d2;
                        let d5 = d4 * d;
                        let d6 = d4 * d2;

                        let phi = phi1
                            - (n1 * t1 / r1)
                                * (d2 / 2.0
                                    - (5.0 + 3.0 * t1_2 + 10.0 * c1_val - 4.0 * c1_val * c1_val
                                        - 9.0 * ep2)
                                        * d4
                                        / 24.0
                                    + (61.0
                                        + 90.0 * t1_2
                                        + 298.0 * c1_val
                                        + 45.0 * t1_2 * t1_2
                                        - 252.0 * ep2
                                        - 3.0 * c1_val * c1_val)
                                        * d6
                                        / 720.0);
                        let lam = lon0
                            + (d
                                - (1.0 + 2.0 * t1_2 + c1_val) * d3 / 6.0
                                + (5.0 - 2.0 * c1_val + 28.0 * t1_2 - 3.0 * c1_val * c1_val
                                    + 8.0 * ep2
                                    + 24.0 * t1_2 * t1_2)
                                    * d5
                                    / 120.0)
                                / c1;
                        (lam, phi)
                    }
                }
            }

            ProjectionKind::Laea {
                lon0,
                lat0,
                beta0,
                qp,
                rq,
                x0,
                y0,
                ellps,
            } => {
                let dx = x - x0;
                let dy = y - y0;
                let rho = dx.hypot(dy);
                if rho < 1e-12 {
                    (lon0, lat0)
                } else if (lat0.abs() - FRAC_PI_2).abs() < 1e-7 {
                    let sign = if lat0 >= 0.0 { 1.0 } else { -1.0 };
                    let q = sign * (qp - (rho * rho) / (ellps.a * ellps.a));
                    if q.abs() > qp + 1e-9 {
                        return None;
                    }
                    let phi = phi_from_q(q.clamp(-qp, qp), ellps.e);
                    let lam = lon0 + if sign > 0.0 { dx.atan2(-dy) } else { dx.atan2(dy) };
                    (lam, phi)
                } else {
                    let d_factor = ellps.a * msfn(lat0, ellps.e) / (rq * beta0.cos());
                    let x_s = dx / d_factor;
                    let y_s = dy * d_factor;
                    let rho_s = x_s.hypot(y_s);
                    let ratio = rho_s / (2.0 * rq);
                    if ratio > 1.0 + 1e-9 {
                        return None;
                    }
                    let ce = 2.0 * ratio.min(1.0).asin();
                    let (sin_c, cos_c) = ce.sin_cos();
                    let (sin_b0, cos_b0) = beta0.sin_cos();
                    let beta = (cos_c * sin_b0 + y_s * sin_c * cos_b0 / rho_s)
                        .clamp(-1.0, 1.0)
                        .asin();
                    let lam = lon0 + (x_s * sin_c).atan2(rho_s * cos_b0 * cos_c - y_s * sin_b0 * sin_c);
                    let phi = phi_from_q(qp * beta.sin(), ellps.e);
                    (lam, phi)
                }
            }

            ProjectionKind::Aea {
                lon0,
                n,
                c_const,
                rho0,
                x0,
                y0,
                ellps,
            } => {
                let dx = x - x0;
                let dy = rho0 - (y - y0);
                let sign_n = if n >= 0.0 { 1.0 } else { -1.0 };
                let rho = sign_n * dx.hypot(dy);
                let theta = (sign_n * dx).atan2(sign_n * dy);
                let lam = lon0 + theta / n;
                let q = (c_const - (rho * rho * n * n) / (ellps.a * ellps.a)) / n;
                let qp = qsfn(FRAC_PI_2, ellps.e);
                if q.abs() > qp + 1e-6 {
                    return None;
                }
                let phi = phi_from_q(q.clamp(-qp, qp), ellps.e);
                (lam, phi)
            }

            ProjectionKind::Geos {
                lon0,
                h,
                sweep_x,
                x0,
                y0,
                ellps,
            } => {
                let vx = (x - x0) / h;
                let vy = (y - y0) / h;
                let (sx_ang, sy_ang) = (vx, vy);
                let (sin_x, cos_x) = sx_ang.sin_cos();
                let (sin_y, cos_y) = sy_ang.sin_cos();

                let (vx_ray, vy_ray, vz_ray) = if sweep_x {
                    (cos_x * cos_y, sin_x, cos_x * sin_y)
                } else {
                    (cos_x * cos_y, sin_x * cos_y, sin_y)
                };
                let b = ellps.a * (1.0 - ellps.e2).sqrt();
                let a2_b2 = (ellps.a * ellps.a) / (b * b);
                let rs = ellps.a + h;
                let qa = vx_ray * vx_ray + vy_ray * vy_ray + a2_b2 * vz_ray * vz_ray;
                let qb = -2.0 * rs * vx_ray;
                let qc = rs * rs - ellps.a * ellps.a;
                let disc = qb * qb - 4.0 * qa * qc;
                if disc < 0.0 {
                    return None; // Off Earth limb
                }
                let sd = (-qb - disc.sqrt()) / (2.0 * qa);
                if sd <= 0.0 {
                    return None;
                }
                let px = rs - sd * vx_ray;
                let py = sd * vy_ray;
                let pz = sd * vz_ray;
                let lam = lon0 + py.atan2(px);
                let phi = (a2_b2 * pz).atan2(px.hypot(py));
                (lam, phi)
            }

            ProjectionKind::RotatedPole {
                o_lat_p,
                pole_lon,
                o_lon_p,
            } => {
                let rlon = x.to_radians() - o_lon_p;
                let rlat = y.to_radians();
                let (sin_p, cos_p) = o_lat_p.sin_cos();
                let (sin_rlat, cos_rlat) = rlat.sin_cos();
                let (sin_rlon, cos_rlon) = rlon.sin_cos();
                let phi = (sin_p * sin_rlat - cos_p * cos_rlat * cos_rlon)
                    .clamp(-1.0, 1.0)
                    .asin();
                let num = cos_rlat * sin_rlon;
                let den = cos_p * sin_rlat + sin_p * cos_rlat * cos_rlon;
                let lam = pole_lon + num.atan2(den);
                (lam, phi)
            }
        };

        if !lam.is_finite() || !phi.is_finite() {
            return None;
        }
        Some((normalize_lon_180(lam.to_degrees()), phi.to_degrees().clamp(-90.0, 90.0)))
    }

    pub fn forward(&self, lon_deg: f64, lat_deg: f64) -> Option<(f64, f64)> {
        if !lon_deg.is_finite() || !lat_deg.is_finite() {
            return None;
        }
        let lam = lon_deg.to_radians();
        let phi = lat_deg.clamp(-90.0, 90.0).to_radians();

        let (x, y) = match self.kind {
            ProjectionKind::LongLat => return Some((lon_deg, lat_deg)),

            ProjectionKind::Eqc {
                lon0,
                lat0,
                lat_ts,
                x0,
                y0,
                ellps,
            } => (
                x0 + ellps.a * (lam - lon0) * lat_ts.cos(),
                y0 + ellps.a * (phi - lat0),
            ),

            ProjectionKind::Lcc {
                lon0,
                x0,
                y0,
                n,
                f_const,
                rho0,
                ellps,
            } => {
                let t = tsfn(phi, ellps.e);
                let rho = ellps.a * f_const * t.powf(n);
                let theta = n * wrap_rad(lam - lon0);
                (x0 + rho * theta.sin(), y0 + rho0 - rho * theta.cos())
            }

            ProjectionKind::SterePolar {
                south,
                lon0,
                x0,
                y0,
                scale_factor,
                ellps,
            } => {
                let dlon = wrap_rad(lam - lon0);
                if south {
                    let t = tsfn(-phi, ellps.e);
                    let rho = scale_factor * t;
                    (x0 + rho * dlon.sin(), y0 + rho * dlon.cos())
                } else {
                    let t = tsfn(phi, ellps.e);
                    let rho = scale_factor * t;
                    (x0 + rho * dlon.sin(), y0 - rho * dlon.cos())
                }
            }

            ProjectionKind::StereOblique {
                lon0,
                sin_chi0,
                cos_chi0,
                k0,
                x0,
                y0,
                a_conformal,
                ellps,
                ..
            } => {
                let chi = conformal_lat(phi, ellps.e);
                let (sin_chi, cos_chi) = chi.sin_cos();
                let dlon = wrap_rad(lam - lon0);
                let denom = 1.0 + sin_chi0 * sin_chi + cos_chi0 * cos_chi * dlon.cos();
                if denom.abs() < 1e-12 {
                    return None;
                }
                let k = 2.0 * a_conformal * k0 / denom;
                (
                    x0 + k * cos_chi * dlon.sin(),
                    y0 + k * (cos_chi0 * sin_chi - sin_chi0 * cos_chi * dlon.cos()),
                )
            }

            ProjectionKind::Merc {
                lon0,
                k0,
                x0,
                y0,
                ellps,
            } => {
                let t = tsfn(phi, ellps.e);
                if t <= 0.0 {
                    return None;
                }
                let ak = ellps.a * k0;
                (x0 + ak * wrap_rad(lam - lon0), y0 - ak * t.ln())
            }

            ProjectionKind::Tmerc {
                lon0,
                lat0,
                k0,
                x0,
                y0,
                m0,
                ellps,
            } => {
                let dlon = wrap_rad(lam - lon0);
                if ellps.e == 0.0 {
                    let b = phi.cos() * dlon.sin();
                    if (1.0 - b.abs()) < 1e-12 {
                        return None;
                    }
                    let x = x0 + 0.5 * ellps.a * k0 * ((1.0 + b) / (1.0 - b)).ln();
                    let y = y0 + ellps.a * k0 * (phi.tan().atan2(dlon.cos()) - lat0);
                    (x, y)
                } else {
                    let (s, c) = phi.sin_cos();
                    let t = s / c;
                    let t2 = t * t;
                    let ep2 = ellps.e2 / (1.0 - ellps.e2);
                    let c_val = ep2 * c * c;
                    let a_val = c * dlon;
                    let a2 = a_val * a_val;
                    let a3 = a2 * a_val;
                    let a4 = a2 * a2;
                    let a5 = a4 * a_val;
                    let a6 = a4 * a2;
                    let n = ellps.a / (1.0 - ellps.e2 * s * s).sqrt();
                    let m = mlfn(phi, ellps.a, ellps.e2);

                    let x = x0
                        + k0 * n
                            * (a_val
                                + (1.0 - t2 + c_val) * a3 / 6.0
                                + (5.0 - 18.0 * t2 + t2 * t2 + 72.0 * c_val - 58.0 * ep2)
                                    * a5
                                    / 120.0);
                    let y = y0
                        + k0 * (m - m0
                            + n * t
                                * (a2 / 2.0
                                    + (5.0 - t2 + 9.0 * c_val + 4.0 * c_val * c_val) * a4 / 24.0
                                    + (61.0 - 58.0 * t2 + t2 * t2 + 600.0 * c_val - 330.0 * ep2)
                                        * a6
                                        / 720.0));
                    (x, y)
                }
            }

            ProjectionKind::Laea {
                lon0,
                lat0,
                beta0,
                qp,
                rq,
                x0,
                y0,
                ellps,
            } => {
                let dlon = wrap_rad(lam - lon0);
                if (lat0.abs() - FRAC_PI_2).abs() < 1e-7 {
                    let sign = if lat0 >= 0.0 { 1.0 } else { -1.0 };
                    let q = qsfn(phi, ellps.e);
                    let rho = ellps.a * (qp - sign * q).max(0.0).sqrt();
                    if sign > 0.0 {
                        (x0 + rho * dlon.sin(), y0 - rho * dlon.cos())
                    } else {
                        (x0 + rho * dlon.sin(), y0 + rho * dlon.cos())
                    }
                } else {
                    let beta = if ellps.e == 0.0 {
                        phi
                    } else {
                        (qsfn(phi, ellps.e) / qp).clamp(-1.0, 1.0).asin()
                    };
                    let (sin_b, cos_b) = beta.sin_cos();
                    let (sin_b0, cos_b0) = beta0.sin_cos();
                    let d_factor = ellps.a * msfn(lat0, ellps.e) / (rq * cos_b0);
                    let denom = 1.0 + sin_b0 * sin_b + cos_b0 * cos_b * dlon.cos();
                    if denom <= 1e-12 {
                        return None;
                    }
                    let b_scale = rq * (2.0 / denom).sqrt();
                    (
                        x0 + b_scale * d_factor * cos_b * dlon.sin(),
                        y0 + (b_scale / d_factor) * (cos_b0 * sin_b - sin_b0 * cos_b * dlon.cos()),
                    )
                }
            }

            ProjectionKind::Aea {
                lon0,
                n,
                c_const,
                rho0,
                x0,
                y0,
                ellps,
            } => {
                let q = qsfn(phi, ellps.e);
                let rho = ellps.a * (c_const - n * q).max(0.0).sqrt() / n;
                let theta = n * wrap_rad(lam - lon0);
                (x0 + rho * theta.sin(), y0 + rho0 - rho * theta.cos())
            }

            ProjectionKind::Geos {
                lon0,
                h,
                sweep_x,
                x0,
                y0,
                ellps,
            } => {
                let dlon = wrap_rad(lam - lon0);
                let phi_c = ((1.0 - ellps.e2) * phi.tan()).atan();
                let b = ellps.a * (1.0 - ellps.e2).sqrt();
                let rc = b / (1.0 - ellps.e2 * phi_c.cos().powi(2)).sqrt();
                let rs = ellps.a + h;
                let sx = rs - rc * phi_c.cos() * dlon.cos();
                let sy = rc * phi_c.cos() * dlon.sin();
                let sz = rc * phi_c.sin();
                if rs * (rs - sx) < sy * sy + (ellps.a * ellps.a / (b * b)) * sz * sz {
                    return None;
                }
                let (ax, ay) = if sweep_x {
                    (sy.atan2(sx.hypot(sz)), sz.atan2(sx))
                } else {
                    (sy.atan2(sx), sz.atan2(sx.hypot(sy)))
                };
                (x0 + h * ax, y0 + h * ay)
            }

            ProjectionKind::RotatedPole {
                o_lat_p,
                pole_lon,
                o_lon_p,
            } => {
                let dlon = lam - pole_lon;
                let (sin_p, cos_p) = o_lat_p.sin_cos();
                let (sin_phi, cos_phi) = phi.sin_cos();
                let (sin_dlon, cos_dlon) = dlon.sin_cos();
                let rlat = (sin_p * sin_phi + cos_p * cos_phi * cos_dlon)
                    .clamp(-1.0, 1.0)
                    .asin();
                let rlon = (cos_phi * sin_dlon)
                    .atan2(sin_p * cos_phi * cos_dlon - cos_p * sin_phi)
                    + o_lon_p;
                return Some((normalize_lon_180(rlon.to_degrees()), rlat.to_degrees()));
            }
        };

        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        Some((x / self.proj_to_meter, y / self.proj_to_meter))
    }

    pub fn materialize_grid(
        &self,
        x_coords: &[f64],
        y_coords: &[f64],
        x_axis_scale: f64,
        y_axis_scale: f64,
    ) -> SpatialDomain {
        let nx = x_coords.len();
        let ny = y_coords.len();
        if self.is_geographic() {
            return SpatialDomain::Regular2D {
                lon: x_coords.to_vec(),
                lat: y_coords.to_vec(),
            };
        }
        let (xs, ys) = if self.expects_degree_inputs() {
            (1.0, 1.0)
        } else {
            (x_axis_scale, y_axis_scale)
        };
        let mut lon = Vec::with_capacity(nx * ny);
        let mut lat = Vec::with_capacity(nx * ny);
        for &yc in y_coords {
            let ym = yc * ys;
            for &xc in x_coords {
                let xm = xc * xs;
                match self.inverse(xm, ym) {
                    Some((lo, la)) => {
                        lon.push(lo);
                        lat.push(la);
                    }
                    None => {
                        lon.push(f64::NAN);
                        lat.push(f64::NAN);
                    }
                }
            }
        }
        SpatialDomain::Curvilinear2D {
            width: nx,
            height: ny,
            lon,
            lat,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_wrf_projection_grid(
    map_proj: i32,
    truelat1: f64,
    truelat2: f64,
    stand_lon: f64,
    cen_lat: f64,
    cen_lon: f64,
    dx: f64,
    dy: f64,
    nx: usize,
    ny: usize,
) -> Result<(MapProjection, SpatialDomain), String> {
    let proj_str = match map_proj {
        1 => format!(
            "+proj=lcc +lat_1={truelat1} +lat_2={truelat2} +lat_0={truelat1} +lon_0={stand_lon} +R=6370000"
        ),
        2 => {
            let pole = if cen_lat >= 0.0 { 90.0 } else { -90.0 };
            format!(
                "+proj=stere +lat_0={pole} +lon_0={stand_lon} +lat_ts={truelat1} +R=6370000"
            )
        }
        3 => format!("+proj=merc +lat_ts={truelat1} +lon_0={stand_lon} +R=6370000"),
        6 => "+proj=longlat +R=6370000".to_string(),
        other => return Err(format!("unsupported WRF MAP_PROJ={other}")),
    };
    let proj = MapProjection::parse_proj4(&proj_str)?;
    let (cx, cy) = proj
        .forward(cen_lon, cen_lat)
        .ok_or_else(|| "failed to project WRF domain center".to_string())?;
    let x0 = cx - 0.5 * ((nx.saturating_sub(1)) as f64) * dx;
    let y0 = cy - 0.5 * ((ny.saturating_sub(1)) as f64) * dy;
    let xs: Vec<f64> = (0..nx).map(|i| x0 + (i as f64) * dx).collect();
    let ys: Vec<f64> = (0..ny).map(|j| y0 + (j as f64) * dy).collect();
    let grid = proj.materialize_grid(&xs, &ys, 1.0, 1.0);
    Ok((proj, grid))
}

fn expand_epsg_shortcut(raw: &str) -> Option<String> {
    let upper = raw.trim().to_ascii_uppercase();
    let code_str = upper.strip_prefix("EPSG:")?;
    let code: u32 = code_str.parse().ok()?;
    match code {
        4326 => Some("+proj=longlat +datum=WGS84".to_string()),
        3857 | 900913 => Some("+proj=merc +a=6378137 +b=6378137 +lat_ts=0 +lon_0=0".to_string()),
        5179 => Some(
            "+proj=tmerc +lat_0=38 +lon_0=127.5 +k=0.9996 +x_0=1000000 +y_0=2000000 +ellps=GRS80"
                .to_string(),
        ),
        5186 => Some(
            "+proj=tmerc +lat_0=38 +lon_0=127 +k=1 +x_0=200000 +y_0=600000 +ellps=GRS80"
                .to_string(),
        ),
        32601..=32660 => Some(format!("+proj=utm +zone={} +datum=WGS84", code - 32600)),
        32701..=32760 => Some(format!(
            "+proj=utm +zone={} +south +datum=WGS84",
            code - 32700
        )),
        _ => None,
    }
}

fn parse_ellipsoid(params: &BTreeMap<String, String>) -> Ellipsoid {
    let get_f64 = |k: &str| -> Option<f64> { params.get(k)?.parse::<f64>().ok() };
    if let Some(r) = get_f64("r") {
        return Ellipsoid::sphere(r);
    }
    if let Some(a) = get_f64("a") {
        if let Some(b) = get_f64("b") {
            return Ellipsoid::from_a_b(a, b);
        }
        if let Some(rf) = get_f64("rf") {
            return Ellipsoid::from_a_rf(a, rf);
        }
        if let Some(f) = get_f64("f") {
            return if f.abs() < 1e-12 {
                Ellipsoid::sphere(a)
            } else {
                Ellipsoid::from_a_rf(a, 1.0 / f)
            };
        }
        if let Some(es) = get_f64("es") {
            return Ellipsoid {
                a,
                e: es.max(0.0).sqrt(),
                e2: es.max(0.0),
            };
        }
        return Ellipsoid::sphere(a);
    }
    if let Some(ellps) = params.get("ellps").or_else(|| params.get("datum")) {
        match ellps.to_ascii_lowercase().as_str() {
            "grs80" => return Ellipsoid::grs80(),
            "sphere" => return Ellipsoid::sphere(6_370_997.0),
            "bessel" => return Ellipsoid::from_a_rf(6_377_397.155, 299.152_812_8),
            "clrk66" => return Ellipsoid::from_a_rf(6_378_206.4, 294.978_698_2),
            _ => return Ellipsoid::wgs84(),
        }
    }
    Ellipsoid::wgs84()
}

fn parse_proj_units_to_meter(params: &BTreeMap<String, String>) -> f64 {
    if let Some(v) = params.get("to_meter").and_then(|s| s.parse::<f64>().ok())
        && v.is_finite()
        && v > 0.0
    {
        return v;
    }
    match params
        .get("units")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("km" | "kmi") => 1000.0,
        Some("cm") => 0.01,
        Some("mm") => 0.001,
        _ => 1.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_lcc(
    phi1: f64,
    phi2: f64,
    phi0: f64,
    lon0: f64,
    k0: f64,
    x0: f64,
    y0: f64,
    ellps: Ellipsoid,
) -> Result<ProjectionKind, String> {
    if (phi1 + phi2).abs() < 1e-7 {
        return Err("LCC standard parallels cannot be symmetric across the equator".to_string());
    }
    let m1 = msfn(phi1, ellps.e);
    let t1 = tsfn(phi1, ellps.e);
    let t0 = tsfn(phi0, ellps.e);

    let (n, f_const) = if (phi1 - phi2).abs() < 1e-9 {
        let n = phi1.sin();
        if n.abs() < 1e-10 {
            return Err("LCC standard parallel cannot be at the equator".to_string());
        }
        let f_const = m1 * k0 / (n * t1.powf(n));
        (n, f_const)
    } else {
        let m2 = msfn(phi2, ellps.e);
        let t2 = tsfn(phi2, ellps.e);
        let n = (m1.ln() - m2.ln()) / (t1.ln() - t2.ln());
        let f_const = m1 / (n * t1.powf(n));
        (n, f_const)
    };
    let rho0 = if (phi0.abs() - FRAC_PI_2).abs() < 1e-9 {
        0.0
    } else {
        ellps.a * f_const * t0.powf(n)
    };
    Ok(ProjectionKind::Lcc {
        lon0,
        x0,
        y0,
        n,
        f_const,
        rho0,
        ellps,
    })
}

fn build_stere(
    phi0: f64,
    lon0: f64,
    lat_ts: Option<f64>,
    k0: f64,
    x0: f64,
    y0: f64,
    ellps: Ellipsoid,
) -> Result<ProjectionKind, String> {
    if (phi0.abs() - FRAC_PI_2).abs() < 1e-6 {
        let south = phi0 < 0.0;
        let scale_factor = if let Some(ts) = lat_ts {
            let abs_ts = ts.abs();
            let tc = tsfn(abs_ts, ellps.e);
            let mc = msfn(abs_ts, ellps.e);
            if tc.abs() < 1e-12 {
                return Err("invalid polar stereographic lat_ts".to_string());
            }
            ellps.a * mc / tc
        } else {
            let e = ellps.e;
            let e_term = if e == 0.0 {
                1.0
            } else {
                ((1.0 + e).powf(1.0 + e) * (1.0 - e).powf(1.0 - e)).sqrt()
            };
            2.0 * ellps.a * k0 / e_term
        };
        Ok(ProjectionKind::SterePolar {
            south,
            lon0,
            x0,
            y0,
            scale_factor,
            ellps,
        })
    } else {
        let chi0 = conformal_lat(phi0, ellps.e);
        let (sin_chi0, cos_chi0) = chi0.sin_cos();
        let a_conformal = if ellps.e == 0.0 {
            ellps.a
        } else {
            ellps.a * msfn(phi0, ellps.e) / cos_chi0.max(1e-12)
        };
        Ok(ProjectionKind::StereOblique {
            lon0,
            chi0,
            sin_chi0,
            cos_chi0,
            k0,
            x0,
            y0,
            a_conformal,
            ellps,
        })
    }
}

fn build_aea(
    phi1: f64,
    phi2: f64,
    phi0: f64,
    lon0: f64,
    x0: f64,
    y0: f64,
    ellps: Ellipsoid,
) -> Result<ProjectionKind, String> {
    if (phi1 + phi2).abs() < 1e-7 {
        return Err("Albers standard parallels cannot be symmetric across the equator".to_string());
    }
    let m1 = msfn(phi1, ellps.e);
    let q1 = qsfn(phi1, ellps.e);
    let q0 = qsfn(phi0, ellps.e);
    let n = if (phi1 - phi2).abs() < 1e-9 {
        phi1.sin()
    } else {
        let m2 = msfn(phi2, ellps.e);
        let q2 = qsfn(phi2, ellps.e);
        (m1 * m1 - m2 * m2) / (q2 - q1)
    };
    if n.abs() < 1e-10 {
        return Err("degenerate Albers cone constant".to_string());
    }
    let c_const = m1 * m1 + n * q1;
    let rho0 = ellps.a * (c_const - n * q0).max(0.0).sqrt() / n;
    Ok(ProjectionKind::Aea {
        lon0,
        n,
        c_const,
        rho0,
        x0,
        y0,
        ellps,
    })
}

#[inline]
fn msfn(phi: f64, e: f64) -> f64 {
    let es = e * phi.sin();
    phi.cos() / (1.0 - es * es).sqrt()
}

#[inline]
fn tsfn(phi: f64, e: f64) -> f64 {
    let base = (FRAC_PI_4 - 0.5 * phi).tan();
    if e == 0.0 {
        base
    } else {
        let es = e * phi.sin();
        base / ((1.0 - es) / (1.0 + es)).powf(0.5 * e)
    }
}

#[inline]
fn phi2_from_t(t: f64, e: f64) -> f64 {
    let mut phi = FRAC_PI_2 - 2.0 * t.atan();
    if e == 0.0 {
        return phi;
    }
    let half_e = 0.5 * e;
    for _ in 0..15 {
        let es = e * phi.sin();
        let next = FRAC_PI_2 - 2.0 * (t * ((1.0 - es) / (1.0 + es)).powf(half_e)).atan();
        if (next - phi).abs() < 1e-13 {
            return next;
        }
        phi = next;
    }
    phi
}

#[inline]
fn conformal_lat(phi: f64, e: f64) -> f64 {
    if e == 0.0 {
        phi
    } else {
        FRAC_PI_2 - 2.0 * tsfn(phi, e).atan()
    }
}

#[inline]
fn phi_from_conformal(chi: f64, e: f64) -> f64 {
    if e == 0.0 {
        chi
    } else {
        phi2_from_t((FRAC_PI_4 - 0.5 * chi).tan(), e)
    }
}

#[inline]
fn qsfn(phi: f64, e: f64) -> f64 {
    let s = phi.sin();
    if e == 0.0 {
        2.0 * s
    } else {
        let es = e * s;
        (1.0 - e * e) * (s / (1.0 - es * es) - (0.5 / e) * ((1.0 - es) / (1.0 + es)).ln())
    }
}

#[inline]
fn phi_from_q(q: f64, e: f64) -> f64 {
    if e == 0.0 {
        return (0.5 * q).clamp(-1.0, 1.0).asin();
    }
    let mut phi = (0.5 * q).clamp(-1.0, 1.0).asin();
    let e2 = e * e;
    let one_m_e2 = 1.0 - e2;
    for _ in 0..12 {
        let (s, c) = phi.sin_cos();
        if c.abs() < 1e-12 {
            break;
        }
        let es = e * s;
        let denom = 1.0 - es * es;
        let f = one_m_e2 * (s / denom - (0.5 / e) * ((1.0 - es) / (1.0 + es)).ln()) - q;
        let df = 2.0 * one_m_e2 * c / (denom * denom);
        let dphi = f / df;
        phi -= dphi;
        if dphi.abs() < 1e-13 {
            break;
        }
    }
    phi
}

#[inline]
fn mlfn(phi: f64, a: f64, e2: f64) -> f64 {
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    a * ((1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0) * phi
        - (3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0) * (2.0 * phi).sin()
        + (15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0) * (4.0 * phi).sin()
        - (35.0 * e6 / 3072.0) * (6.0 * phi).sin())
}

#[inline]
fn inv_mlfn(m: f64, a: f64, e2: f64) -> f64 {
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    let mu = m / (a * (1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0));
    let e1 = (1.0 - (1.0 - e2).sqrt()) / (1.0 + (1.0 - e2).sqrt());
    let e1_2 = e1 * e1;
    let e1_3 = e1_2 * e1;
    let e1_4 = e1_2 * e1_2;
    let mut phi = mu
        + (3.0 * e1 / 2.0 - 27.0 * e1_3 / 32.0) * (2.0 * mu).sin()
        + (21.0 * e1_2 / 16.0 - 55.0 * e1_4 / 32.0) * (4.0 * mu).sin()
        + (151.0 * e1_3 / 96.0) * (6.0 * mu).sin()
        + (1097.0 * e1_4 / 512.0) * (8.0 * mu).sin();
    for _ in 0..3 {
        let f = mlfn(phi, a, e2) - m;
        let s = phi.sin();
        let df = a * (1.0 - e2) / (1.0 - e2 * s * s).powf(1.5);
        let step = f / df;
        phi -= step;
        if step.abs() < 1e-13 {
            break;
        }
    }
    phi
}

#[inline]
fn wrap_rad(mut d: f64) -> f64 {
    while d > PI {
        d -= 2.0 * PI;
    }
    while d < -PI {
        d += 2.0 * PI;
    }
    d
}

#[inline]
fn normalize_lon_180(lon: f64) -> f64 {
    let mut l = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if l <= -180.0 {
        l += 360.0;
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_roundtrip(proj_str: &str, lon: f64, lat: f64, tol_deg: f64) {
        let p = MapProjection::parse_proj4(proj_str).unwrap_or_else(|e| panic!("{proj_str}: {e}"));
        let (x, y) = p
            .forward(lon, lat)
            .unwrap_or_else(|| panic!("forward failed for {proj_str} at ({lon}, {lat})"));
        let (lon2, lat2) = p
            .inverse(x, y)
            .unwrap_or_else(|| panic!("inverse failed for {proj_str} at ({x}, {y})"));
        let dlon = (lon2 - lon).abs().min(360.0 - (lon2 - lon).abs());
        let dlat = (lat2 - lat).abs();
        assert!(
            dlon < tol_deg && dlat < tol_deg,
            "{proj_str}: ({lon}, {lat}) -> ({x:.2}, {y:.2}) -> ({lon2:.6}, {lat2:.6}) err=({dlon:.2e}, {dlat:.2e})"
        );
    }

    #[test]
    fn roundtrip_all_meteorological_projections_sub_microdegree() {
        assert_roundtrip(
            "+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +R=6371000",
            127.0,
            37.5,
            1e-6,
        );
        assert_roundtrip(
            "+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +datum=WGS84 +x_0=500000 +y_0=300000",
            129.05,
            35.15,
            1e-6,
        );
        assert_roundtrip(
            "+proj=lcc +lat_1=38 +lat_0=38 +lon_0=126 +datum=WGS84",
            126.5,
            33.5,
            1e-6,
        );
        let kr_lcc =
            MapProjection::parse_proj4("+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +R=6371000")
                .unwrap();
        let (lo0, la0) = kr_lcc.inverse(0.0, 0.0).unwrap();
        assert!((lo0 - 126.0).abs() < 1e-9 && (la0 - 38.0).abs() < 1e-9);

        assert_roundtrip(
            "+proj=stere +lat_0=90 +lat_ts=70 +lon_0=-45 +datum=WGS84",
            127.0,
            72.5,
            1e-6,
        );
        assert_roundtrip(
            "+proj=stere +lat_0=-90 +lat_ts=-71 +lon_0=0 +datum=WGS84",
            140.0,
            -75.0,
            1e-6,
        );
        assert_roundtrip(
            "+proj=stere +lat_0=38 +lon_0=126 +k_0=0.9996 +datum=WGS84",
            128.5,
            36.2,
            1e-6,
        );

        assert_roundtrip("+proj=merc +lat_ts=30 +lon_0=126 +datum=WGS84", 129.0, 35.0, 1e-6);
        assert_roundtrip("EPSG:3857", 126.978, 37.5665, 1e-6);

        assert_roundtrip("EPSG:5179", 126.978, 37.5665, 1e-6);
        assert_roundtrip("EPSG:5186", 127.0276, 37.4979, 1e-6);
        assert_roundtrip("EPSG:32652", 127.0, 37.5, 1e-6);
        let k5179 = MapProjection::parse_proj4("EPSG:5179").unwrap();
        let (lo_k, la_k) = k5179.inverse(1_000_000.0, 2_000_000.0).unwrap();
        assert!((lo_k - 127.5).abs() < 1e-7 && (la_k - 38.0).abs() < 1e-7);

        assert_roundtrip("+proj=laea +lat_0=52 +lon_0=10 +datum=WGS84", 14.5, 48.2, 1e-6);
        assert_roundtrip("+proj=laea +lat_0=90 +lon_0=0 +datum=WGS84", 127.0, 70.0, 1e-6);
        assert_roundtrip(
            "+proj=aea +lat_1=33 +lat_2=43 +lat_0=38 +lon_0=126 +datum=WGS84",
            128.0,
            36.5,
            1e-6,
        );

        assert_roundtrip(
            "+proj=geos +h=35785831 +lon_0=128.2 +sweep=y +datum=WGS84",
            127.0,
            37.5,
            1e-5,
        );
        assert_roundtrip(
            "+proj=geos +h=35786023 +lon_0=-75.0 +sweep=x +datum=WGS84",
            -80.0,
            25.5,
            1e-5,
        );

        assert_roundtrip(
            "+proj=ob_tran +o_proj=longlat +o_lat_p=39.25 +lon_0=18",
            12.0,
            51.0,
            1e-6,
        );

        assert_roundtrip("+proj=eqc +lat_ts=35 +lon_0=126 +R=6371000", 128.0, 37.0, 1e-6);
    }
}
