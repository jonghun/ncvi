use crate::vim_state::ColormapId;

pub const LUT_WIDTH: u32 = 256;

pub fn build_lut_rgba8(cmap: ColormapId) -> Vec<u8> {
    let stops: &[(f32, [f32; 3])] = match cmap {
        ColormapId::Viridis => &[
            (0.00, [0.267, 0.005, 0.329]),
            (0.25, [0.229, 0.322, 0.545]),
            (0.50, [0.128, 0.567, 0.551]),
            (0.75, [0.369, 0.789, 0.383]),
            (1.00, [0.993, 0.906, 0.144]),
        ],
        ColormapId::Turbo => &[
            (0.00, [0.190, 0.072, 0.232]),
            (0.20, [0.252, 0.388, 0.875]),
            (0.40, [0.125, 0.722, 0.745]),
            (0.60, [0.576, 0.906, 0.278]),
            (0.80, [0.988, 0.631, 0.133]),
            (1.00, [0.478, 0.016, 0.012]),
        ],
        ColormapId::RdBu => &[
            (0.00, [0.020, 0.188, 0.380]),
            (0.25, [0.263, 0.576, 0.765]),
            (0.50, [0.969, 0.969, 0.969]),
            (0.75, [0.839, 0.376, 0.302]),
            (1.00, [0.404, 0.000, 0.122]),
        ],
        ColormapId::Plasma => &[
            (0.00, [0.050, 0.030, 0.528]),
            (0.25, [0.494, 0.012, 0.658]),
            (0.50, [0.798, 0.280, 0.470]),
            (0.75, [0.973, 0.580, 0.254]),
            (1.00, [0.940, 0.975, 0.131]),
        ],
        ColormapId::Grayscale => &[(0.00, [0.05, 0.05, 0.05]), (1.00, [0.98, 0.98, 0.98])],
    };

    let mut rgba = Vec::with_capacity((LUT_WIDTH as usize) * 4);
    for i in 0..LUT_WIDTH {
        let t = (i as f32) / ((LUT_WIDTH - 1) as f32);
        let rgb = sample_stops(stops, t);
        rgba.push((rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push((rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push((rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8);
        rgba.push(255);
    }
    rgba
}

fn sample_stops(stops: &[(f32, [f32; 3])], t: f32) -> [f32; 3] {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t <= t1 {
            let f = if (t1 - t0).abs() < 1e-6 {
                0.0
            } else {
                (t - t0) / (t1 - t0)
            };
            return [
                c0[0] + (c1[0] - c0[0]) * f,
                c0[1] + (c1[1] - c0[1]) * f,
                c0[2] + (c1[2] - c0[2]) * f,
            ];
        }
    }
    stops[stops.len() - 1].1
}
