use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::DescriptorError;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GriddesSpec {
    pub gridtype: Option<String>,
    pub gridsize: Option<usize>,
    pub xsize: Option<usize>,
    pub ysize: Option<usize>,
    pub xfirst: Option<f64>,
    pub xinc: Option<f64>,
    pub yfirst: Option<f64>,
    pub yinc: Option<f64>,
    pub xvals: Option<Vec<f64>>,
    pub yvals: Option<Vec<f64>>,
    pub xunits: Option<String>,
    pub yunits: Option<String>,
    pub proj_params: Option<String>,
    pub grid_mapping_name: Option<String>,
    pub raw_entries: BTreeMap<String, String>,
}

impl GriddesSpec {
    pub fn load(path: &Path) -> Result<Self, DescriptorError> {
        let content = fs::read_to_string(path).map_err(|source| DescriptorError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&content)
    }

    pub fn parse(content: &str) -> Result<Self, DescriptorError> {
        let mut raw_entries: BTreeMap<String, String> = BTreeMap::new();
        let mut current_key: Option<String> = None;

        for (line_idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                if key.is_empty() {
                    return Err(DescriptorError::InvalidGriddes {
                        line: line_idx + 1,
                        message: "empty key before '='".to_string(),
                    });
                }
                let val = strip_quotes(v.trim());
                raw_entries.insert(key.clone(), val);
                current_key = Some(key);
            } else if let Some(ref key) = current_key {
                if let Some(entry) = raw_entries.get_mut(key) {
                    entry.push(' ');
                    entry.push_str(line);
                }
            } else {
                return Err(DescriptorError::InvalidGriddes {
                    line: line_idx + 1,
                    message: format!("expected 'key = value', got '{line}'"),
                });
            }
        }

        let parse_usize = |k: &str| -> Result<Option<usize>, DescriptorError> {
            match raw_entries.get(k) {
                Some(v) => v
                    .parse::<usize>()
                    .map(Some)
                    .map_err(|_| DescriptorError::InvalidGriddes {
                        line: 0,
                        message: format!("invalid integer for '{k}': '{v}'"),
                    }),
                None => Ok(None),
            }
        };

        let parse_f64 = |k: &str| -> Result<Option<f64>, DescriptorError> {
            match raw_entries.get(k) {
                Some(v) => v
                    .parse::<f64>()
                    .map(Some)
                    .map_err(|_| DescriptorError::InvalidGriddes {
                        line: 0,
                        message: format!("invalid float for '{k}': '{v}'"),
                    }),
                None => Ok(None),
            }
        };

        let parse_f64_vec = |k: &str| -> Result<Option<Vec<f64>>, DescriptorError> {
            let Some(raw) = raw_entries.get(k) else {
                return Ok(None);
            };
            let mut out = Vec::new();
            for tok in raw.split(|c: char| c.is_whitespace() || c == ',') {
                if tok.is_empty() {
                    continue;
                }
                let val = tok.parse::<f64>().map_err(|_| DescriptorError::InvalidGriddes {
                    line: 0,
                    message: format!("invalid float '{tok}' in '{k}'"),
                })?;
                out.push(val);
            }
            Ok((!out.is_empty()).then_some(out))
        };

        Ok(Self {
            gridtype: raw_entries.get("gridtype").cloned(),
            gridsize: parse_usize("gridsize")?,
            xsize: parse_usize("xsize")?,
            ysize: parse_usize("ysize")?,
            xfirst: parse_f64("xfirst")?,
            xinc: parse_f64("xinc")?,
            yfirst: parse_f64("yfirst")?,
            yinc: parse_f64("yinc")?,
            xvals: parse_f64_vec("xvals")?,
            yvals: parse_f64_vec("yvals")?,
            xunits: raw_entries.get("xunits").cloned(),
            yunits: raw_entries.get("yunits").cloned(),
            proj_params: raw_entries
                .get("proj_params")
                .or_else(|| raw_entries.get("proj"))
                .cloned(),
            grid_mapping_name: raw_entries.get("grid_mapping_name").cloned(),
            raw_entries,
        })
    }

    pub fn is_projected(&self) -> bool {
        if let Some(ref gt) = self.gridtype
            && gt.eq_ignore_ascii_case("projection")
        {
            return true;
        }
        if let Some(ref gm) = self.grid_mapping_name
            && !gm.eq_ignore_ascii_case("latitude_longitude")
        {
            return true;
        }
        if let Some(ref p) = self.proj_params {
            let pl = p.to_ascii_lowercase();
            if !pl.contains("+proj=longlat") && !pl.contains("+proj=latlong") {
                return true;
            }
        }
        false
    }

    pub fn x_scale_to_meters(&self) -> f64 {
        unit_scale_to_meters(self.xunits.as_deref())
    }

    pub fn y_scale_to_meters(&self) -> f64 {
        unit_scale_to_meters(self.yunits.as_deref())
    }

    pub fn axis_coords_1d(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let xs = if let Some(ref xv) = self.xvals {
            let expected = self.xsize.unwrap_or(xv.len());
            if xv.len() == expected {
                Some(xv.clone())
            } else {
                None
            }
        } else if let (Some(nx), Some(x0), Some(dx)) = (self.xsize, self.xfirst, self.xinc) {
            Some((0..nx).map(|i| x0 + dx * (i as f64)).collect())
        } else {
            None
        }?;

        let ys = if let Some(ref yv) = self.yvals {
            let expected = self.ysize.unwrap_or(yv.len());
            if yv.len() == expected {
                Some(yv.clone())
            } else {
                None
            }
        } else if let (Some(ny), Some(y0), Some(dy)) = (self.ysize, self.yfirst, self.yinc) {
            Some((0..ny).map(|j| y0 + dy * (j as f64)).collect())
        } else {
            None
        }?;

        Some((xs, ys))
    }

    pub fn regular_lon_lat(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        if self.is_projected() {
            return None;
        }
        if let Some(ref gt) = self.gridtype
            && (gt.eq_ignore_ascii_case("curvilinear") || gt.eq_ignore_ascii_case("unstructured"))
        {
            return None;
        }
        self.axis_coords_1d()
    }

    pub fn curvilinear_lon_lat(&self) -> Option<(usize, usize, Vec<f64>, Vec<f64>)> {
        let gt = self.gridtype.as_deref()?;
        if !gt.eq_ignore_ascii_case("curvilinear") {
            return None;
        }
        let nx = self.xsize?;
        let ny = self.ysize?;
        let lon = self.xvals.as_ref()?;
        let lat = self.yvals.as_ref()?;
        if lon.len() == nx * ny && lat.len() == nx * ny {
            Some((nx, ny, lon.clone(), lat.clone()))
        } else {
            None
        }
    }

    pub fn unstructured_lon_lat(&self) -> Option<(Vec<f64>, Vec<f64>)> {
        let gt = self.gridtype.as_deref()?;
        if !gt.eq_ignore_ascii_case("unstructured") {
            return None;
        }
        let lon = self.xvals.as_ref()?;
        let lat = self.yvals.as_ref()?;
        if !lon.is_empty() && lon.len() == lat.len() {
            Some((lon.clone(), lat.clone()))
        } else {
            None
        }
    }

    pub fn effective_proj_string(&self) -> Option<String> {
        if let Some(ref p) = self.proj_params
            && !p.trim().is_empty()
        {
            return Some(p.trim().to_string());
        }
        let gm = self.grid_mapping_name.as_deref()?.trim().to_ascii_lowercase();
        let mut parts: Vec<String> = Vec::new();
        let get_f64 = |k: &str| -> Option<f64> { self.raw_entries.get(k)?.trim().parse::<f64>().ok() };
        let get_f64s = |k: &str| -> Vec<f64> {
            self.raw_entries
                .get(k)
                .map(|s| {
                    s.split(|c: char| c.is_whitespace() || c == ',')
                        .filter_map(|t| t.parse::<f64>().ok())
                        .collect()
                })
                .unwrap_or_default()
        };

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
                if let Some(sw) = self.raw_entries.get("sweep_angle_axis") {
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
            "latitude_longitude" => return Some("+proj=longlat".to_string()),
            _ => return None,
        }

        if let Some(v) = get_f64("false_easting") {
            parts.push(format!("+x_0={v}"));
        }
        if let Some(v) = get_f64("false_northing") {
            parts.push(format!("+y_0={v}"));
        }
        if let Some(v) = get_f64("earth_radius") {
            parts.push(format!("+R={v}"));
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
        Some(parts.join(" "))
    }
}

fn unit_scale_to_meters(units: Option<&str>) -> f64 {
    let Some(u) = units else {
        return 1.0;
    };
    let ul = u.trim().to_ascii_lowercase();
    if ul == "km" || ul.starts_with("kilometer") || ul.starts_with("kilometre") {
        1000.0
    } else {
        1.0
    }
}

fn strip_quotes(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cdo_lonlat_griddes() {
        let text = r#"
            # Sample CDO griddes
            gridtype  = lonlat
            xsize     = 4
            ysize     = 3
            xfirst    = 124.0
            xinc      = 0.5
            yfirst    = 33.0
            yinc      = 0.5
            proj_params = "+proj=longlat +datum=WGS84"
        "#;
        let spec = GriddesSpec::parse(text).expect("valid griddes");
        assert_eq!(spec.gridtype.as_deref(), Some("lonlat"));
        assert_eq!(spec.xsize, Some(4));
        assert_eq!(spec.ysize, Some(3));
        assert!(!spec.is_projected());
        assert_eq!(
            spec.proj_params.as_deref(),
            Some("+proj=longlat +datum=WGS84")
        );
        let (lon, lat) = spec.regular_lon_lat().expect("regular coords");
        assert_eq!(lon, vec![124.0, 124.5, 125.0, 125.5]);
        assert_eq!(lat, vec![33.0, 33.5, 34.0]);
    }

    #[test]
    fn parses_cdo_projection_griddes_with_cf_attrs_and_km_units() {
        let text = r#"
            gridtype = projection
            xsize = 3
            ysize = 2
            xunits = km
            yunits = km
            xvals = -10.0 0.0 10.0
            yvals = -5.0 5.0
            grid_mapping_name = lambert_conformal_conic
            standard_parallel = 30.0 60.0
            longitude_of_central_meridian = 126.0
            latitude_of_projection_origin = 38.0
            earth_radius = 6371000.0
        "#;
        let spec = GriddesSpec::parse(text).expect("valid projection griddes");
        assert!(spec.is_projected());
        assert!(spec.regular_lon_lat().is_none());
        assert_eq!(spec.x_scale_to_meters(), 1000.0);
        let (xs, ys) = spec.axis_coords_1d().expect("axis coords");
        assert_eq!(xs, vec![-10.0, 0.0, 10.0]);
        assert_eq!(ys, vec![-5.0, 5.0]);
        let proj = spec.effective_proj_string().expect("synthesized proj");
        assert!(proj.contains("+proj=lcc"));
        assert!(proj.contains("+lat_1=30"));
        assert!(proj.contains("+lat_2=60"));
        assert!(proj.contains("+lon_0=126"));
        assert!(proj.contains("+lat_0=38"));
    }
}
