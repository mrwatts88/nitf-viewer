//! Turning a decoded raster into display pixels: per-band statistics, contrast
//! stretching, band selection and lookup tables.

use eframe::egui::{Color32, ColorImage};
use rayon::prelude::*;

use crate::nitf::image::Raster;
use crate::nitf::ImageInfo;

pub const HIST_BINS: usize = 256;

#[derive(Clone, Debug)]
pub struct BandStats {
    pub min: f32,
    pub max: f32,
    pub mean: f64,
    pub p2: f32,
    pub p98: f32,
    /// Histogram over [min, max].
    pub hist: Vec<u32>,
}

pub fn band_stats(r: &Raster) -> Vec<BandStats> {
    (0..r.nbands)
        .into_par_iter()
        .map(|b| {
            let vals = r.data.iter().skip(b).step_by(r.nbands).copied().filter(|v| v.is_finite());
            let (mut min, mut max, mut sum, mut n) = (f32::INFINITY, f32::NEG_INFINITY, 0f64, 0usize);
            for v in vals.clone() {
                min = min.min(v);
                max = max.max(v);
                sum += v as f64;
                n += 1;
            }
            if n == 0 {
                return BandStats { min: 0.0, max: 0.0, mean: 0.0, p2: 0.0, p98: 0.0, hist: vec![0; HIST_BINS] };
            }
            // A fine histogram for percentiles, folded into a coarse one for display.
            const FINE: usize = 4096;
            let mut fine = vec![0u32; FINE];
            let span = (max - min).max(f32::EPSILON);
            for v in vals {
                let i = (((v - min) / span) * (FINE - 1) as f32) as usize;
                fine[i.min(FINE - 1)] += 1;
            }
            let pct = |p: f64| -> f32 {
                let target = (n as f64 * p) as u64;
                let mut acc = 0u64;
                for (i, &c) in fine.iter().enumerate() {
                    acc += c as u64;
                    if acc > target {
                        return min + span * i as f32 / (FINE - 1) as f32;
                    }
                }
                max
            };
            // Integer data with a small range gets one bin per value, avoiding empty
            // in-between bins that make the plot look like a comb.
            let integral = r.data.iter().skip(b).step_by(r.nbands).take(10_000).all(|v| !v.is_finite() || v.fract() == 0.0);
            let bins = if integral && span < HIST_BINS as f32 { span as usize + 1 } else { HIST_BINS };
            let nbins = bins.max(2);
            let mut hist = vec![0u32; nbins];
            for v in r.data.iter().skip(b).step_by(r.nbands).copied().filter(|v| v.is_finite()) {
                let i = (((v - min) / span) * (nbins - 1) as f32).round() as usize;
                hist[i.min(nbins - 1)] += 1;
            }
            BandStats { min, max, mean: sum / n as f64, p2: pct(0.02), p98: pct(0.98), hist }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stretch {
    /// 2nd to 98th percentile.
    Auto,
    MinMax,
    /// The full range the bit depth allows.
    BitDepth,
}

impl Stretch {
    pub const ALL: [Stretch; 3] = [Stretch::Auto, Stretch::MinMax, Stretch::BitDepth];
    pub fn label(self) -> &'static str {
        match self {
            Stretch::Auto => "Auto (2–98%)",
            Stretch::MinMax => "Min – max",
            Stretch::BitDepth => "Full bit depth",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplaySettings {
    pub color: bool,
    pub rgb: [usize; 3],
    pub gray: usize,
    pub stretch: Stretch,
    pub use_lut: bool,
    pub gamma: f32,
    pub invert: bool,
}

impl DisplaySettings {
    pub fn defaults_for(info: &ImageInfo, raster: &Raster) -> Self {
        let nb = raster.nbands;
        let find = |code: &str| info.bands.iter().position(|b| b.irepband.trim() == code);
        let has_lut = info.bands.first().is_some_and(|b| !b.luts.is_empty());
        let (color, rgb) = match (find("R"), find("G"), find("B")) {
            (Some(r), Some(g), Some(b)) => (true, [r, g, b]),
            _ if raster.is_rgb || (nb >= 3 && info.irep.starts_with("RGB")) => (true, [0, 1, 2]),
            _ if nb >= 3 && info.irep == "MULTI" => (true, [0, 1, 2]),
            _ => (false, [0, 0, 0]),
        };
        if !raster.derived.is_empty() {
            return Self {
                color: false,
                rgb: [0, 0, 0],
                gray: nb - 1,
                stretch: Stretch::Auto,
                use_lut: false,
                gamma: 1.8,
                invert: false,
            };
        }
        let high_bit = info.abpp > 8 || info.nbpp > 8 || info.pvtype == "R" || info.pvtype == "C" || info.pvtype == "SI";
        Self {
            color: color && nb >= 3,
            rgb: rgb.map(|b| b.min(nb - 1)),
            gray: 0,
            stretch: if high_bit { Stretch::Auto } else { Stretch::BitDepth },
            use_lut: has_lut,
            gamma: 1.0,
            invert: false,
        }
    }
}

pub fn range_for(s: Stretch, st: &BandStats, info: &ImageInfo) -> (f32, f32) {
    match s {
        Stretch::Auto if st.p98 > st.p2 => (st.p2, st.p98),
        Stretch::Auto | Stretch::MinMax => (st.min, st.max),
        Stretch::BitDepth => {
            let bits = if info.abpp > 0 { info.abpp } else { info.nbpp }.min(32);
            match info.pvtype.as_str() {
                "INT" | "B" => (0.0, ((1u64 << bits) - 1) as f32),
                "SI" => (-((1u64 << (bits - 1)) as f32), ((1u64 << (bits - 1)) - 1) as f32),
                _ => (st.min, st.max),
            }
        }
    }
}

pub fn render(r: &Raster, stats: &[BandStats], info: &ImageInfo, d: &DisplaySettings) -> ColorImage {
    let nb = r.nbands;
    let lut_band = if d.color { None } else { info.bands.get(d.gray).filter(|b| d.use_lut && !b.luts.is_empty()) };

    // Precompute per-channel (band, lo, scale) for the three output channels.
    let chans: [usize; 3] = if d.color { d.rgb } else { [d.gray; 3] };
    let params: Vec<(usize, f32, f32)> = chans
        .iter()
        .map(|&b| {
            let b = b.min(nb - 1);
            let (lo, hi) = range_for(d.stretch, &stats[b], info);
            (b, lo, 1.0 / (hi - lo).max(f32::EPSILON))
        })
        .collect();

    // A 1024-entry gamma table on the normalised value.
    let gamma_lut: Vec<u8> = (0..1024)
        .map(|i| {
            let mut t = i as f32 / 1023.0;
            if (d.gamma - 1.0).abs() > 1e-3 {
                t = t.powf(1.0 / d.gamma);
            }
            if d.invert {
                t = 1.0 - t;
            }
            (t * 255.0 + 0.5) as u8
        })
        .collect();

    let mut pixels = vec![Color32::TRANSPARENT; r.width * r.height];
    pixels.par_chunks_mut(r.width).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let px = r.pixel(x, y);
            if let Some(band) = lut_band {
                let v = px[d.gray.min(nb - 1)];
                if !v.is_finite() {
                    continue;
                }
                let i = (v.max(0.0) as usize).min(band.luts[0].len().saturating_sub(1));
                *out = if band.luts.len() >= 3 {
                    Color32::from_rgb(band.luts[0][i], band.luts[1][i], band.luts[2][i])
                } else {
                    let g = band.luts[0][i];
                    Color32::from_gray(g)
                };
                continue;
            }
            let mut c = [0u8; 3];
            let mut any = false;
            for (k, &(b, lo, scale)) in params.iter().enumerate() {
                let v = px[b];
                if v.is_finite() {
                    any = true;
                    let t = ((v - lo) * scale).clamp(0.0, 1.0);
                    c[k] = gamma_lut[(t * 1023.0) as usize];
                }
            }
            if any {
                *out = Color32::from_rgb(c[0], c[1], c[2]);
            }
        }
    });
    ColorImage::new([r.width, r.height], pixels)
}
