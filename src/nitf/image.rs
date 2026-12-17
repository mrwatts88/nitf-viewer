//! Decoding image segment pixels into a floating-point raster.
//!
//! Large images are decoded at a reduced resolution (every `step`-th pixel) so the
//! preview fits in memory and on the GPU; the hover readout maps back to full-resolution
//! coordinates.

use rayon::prelude::*;

use super::model::ImageInfo;

pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub nbands: usize,
    /// Pixel-interleaved samples, `NaN` where no data exists (missing blocks).
    pub data: Vec<f32>,
    /// Decimation factor: raster pixel (x, y) is full-resolution pixel (x*step, y*step).
    pub step: usize,
    /// True when the decoder already converted the bands to RGB (JPEG YCbCr, etc).
    pub is_rgb: bool,
    pub notes: Vec<String>,
    /// Names of bands computed by the viewer and appended after the file's own bands.
    pub derived: Vec<String>,
}

impl Raster {
    fn new(width: usize, height: usize, nbands: usize, step: usize) -> Self {
        Self {
            width,
            height,
            nbands,
            data: vec![f32::NAN; width * height * nbands],
            step,
            is_rgb: false,
            notes: Vec::new(),
            derived: Vec::new(),
        }
    }

    pub fn pixel(&self, x: usize, y: usize) -> &[f32] {
        let i = (y * self.width + x) * self.nbands;
        &self.data[i..i + self.nbands]
    }

    /// Copy a decoded block (interleaved, `dw` x `dh`, possibly at reduced resolution) that
    /// covers the full-resolution rectangle starting at (x0, y0) of size (fw, fh).
    #[allow(clippy::too_many_arguments)]
    fn place(&mut self, x0: usize, y0: usize, fw: usize, fh: usize, dw: usize, dh: usize, nb: usize, src: &[f32], band_offset: usize) {
        let s = self.step;
        let ox0 = x0.div_ceil(s);
        let oy0 = y0.div_ceil(s);
        let ox1 = (x0 + fw).div_ceil(s).min(self.width);
        let oy1 = (y0 + fh).div_ceil(s).min(self.height);
        let copy = nb.min(self.nbands - band_offset);
        for oy in oy0..oy1 {
            let sy = ((oy * s - y0) * dh / fh.max(1)).min(dh.saturating_sub(1));
            for ox in ox0..ox1 {
                let sx = ((ox * s - x0) * dw / fw.max(1)).min(dw.saturating_sub(1));
                let si = (sy * dw + sx) * nb;
                let di = (oy * self.width + ox) * self.nbands + band_offset;
                if si + copy <= src.len() {
                    self.data[di..di + copy].copy_from_slice(&src[si..si + copy]);
                }
            }
        }
    }
}

/// Choose the decimation step so the preview stays within the given limits.
pub fn choose_step(cols: usize, rows: usize, nbands: usize, max_side: usize, max_samples: usize) -> usize {
    let mut s = 1;
    loop {
        let w = cols.div_ceil(s);
        let h = rows.div_ceil(s);
        if w <= max_side && h <= max_side && w * h * nbands.max(1) <= max_samples {
            return s;
        }
        s += 1;
    }
}

pub fn decode(info: &ImageInfo, file: &[u8], max_side: usize, max_samples: usize) -> Result<Raster, String> {
    if info.ncols == 0 || info.nrows == 0 {
        return Err("This image has no pixels (zero rows or columns).".into());
    }
    if info.bands.is_empty() {
        return Err("This image declares no bands.".into());
    }
    let start = info.data_offset as usize;
    let end = (info.data_offset + info.data_len) as usize;
    if start > file.len() {
        return Err("The image data starts past the end of the file.".into());
    }
    let data = &file[start..end.min(file.len())];
    let truncated = end > file.len();

    let step = choose_step(info.ncols, info.nrows, info.nbands(), max_side, max_samples);
    let mut raster = match info.ic.as_str() {
        "NC" | "NM" => decode_uncompressed(info, data, step),
        "C3" | "M3" => decode_jpeg(info, data, step),
        "C8" | "M8" => decode_j2k(info, data, step),
        other => Err(format!(
            "Pixel decoding for {} ({other}) is not supported yet. The metadata is still fully available.",
            info.compression_name()
        )),
    }?;
    let subcats: Vec<&str> = info.bands.iter().map(|b| b.isubcat.trim()).collect();
    if subcats == ["I", "Q"] {
        raster = with_magnitude(raster);
    }
    if truncated {
        raster.notes.push("The file ends before this image's data does; missing pixels are shown as empty.".into());
    }
    Ok(raster)
}

fn is_masked(ic: &str) -> bool {
    ic == "NM" || ic.starts_with('M')
}

/// Append sqrt(I² + Q²) as an extra band for complex SAR data stored as I/Q band pairs.
fn with_magnitude(r: Raster) -> Raster {
    let mut out = Raster::new(r.width, r.height, 3, r.step);
    for (dst, src) in out.data.chunks_exact_mut(3).zip(r.data.chunks_exact(2)) {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[0].hypot(src[1]);
    }
    out.notes = r.notes;
    out.derived = vec!["Magnitude".into()];
    out
}

/// Block mask table present at the start of masked (M*) image data.
struct Mask {
    data_offset: usize,
    /// Byte offset of each block (per band for IMODE S), `None` for blocks not recorded.
    block_offsets: Option<Vec<Option<usize>>>,
}

fn read_mask(info: &ImageInfo, data: &[u8]) -> Result<Mask, String> {
    let be32 = |p: usize| -> Option<u32> { data.get(p..p + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])) };
    let be16 = |p: usize| -> Option<u16> { data.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]])) };
    let bad = || "The image's block mask table is truncated.".to_string();
    let imdatoff = be32(0).ok_or_else(bad)? as usize;
    let bmrlnth = be16(4).ok_or_else(bad)?;
    let _tmrlnth = be16(6).ok_or_else(bad)?;
    let tpxcdlnth = be16(8).ok_or_else(bad)?;
    let mut p = 10 + (tpxcdlnth as usize).div_ceil(8);
    let mut offsets = None;
    if bmrlnth > 0 {
        let per_band = if info.imode == 'S' { info.nbands() } else { 1 };
        let n = info.nbpr * info.nbpc * per_band;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let o = be32(p).ok_or_else(bad)?;
            v.push((o != 0xFFFF_FFFF).then_some(o as usize));
            p += 4;
        }
        offsets = Some(v);
    }
    Ok(Mask { data_offset: imdatoff, block_offsets: offsets })
}

fn decode_uncompressed(info: &ImageInfo, data: &[u8], step: usize) -> Result<Raster, String> {
    let nb = info.nbands();
    let nbpp = info.nbpp as usize;
    if nbpp == 0 || nbpp > 64 {
        return Err(format!("Unsupported bits per pixel: {nbpp}."));
    }
    let pv = info.pvtype.as_str();
    if pv == "C" && nbpp != 64 && nbpp != 128 {
        return Err("Complex pixels must be 64 or 128 bits.".into());
    }
    let (bw, bh) = (info.nppbh, info.nppbv);
    let nblocks = info.nbpr * info.nbpc;
    let mode = if nb == 1 { 'B' } else { info.imode };
    let pix_per_block = bw * bh;
    let band_block_bytes = (pix_per_block * nbpp).div_ceil(8);
    let block_bytes = if mode == 'S' { band_block_bytes } else { (pix_per_block * nb * nbpp).div_ceil(8) };

    let (base, offsets) = if is_masked(&info.ic) {
        let m = read_mask(info, data)?;
        (m.data_offset, m.block_offsets)
    } else {
        (0, None)
    };
    let data = data.get(base..).unwrap_or(&[]);

    // Byte offset of the block holding `band` of block `blk`, or None when it is masked out.
    let block_start = |blk: usize, band: usize| -> Option<usize> {
        let idx = if mode == 'S' { band * nblocks + blk } else { blk };
        match &offsets {
            Some(o) => o.get(idx).copied().flatten(),
            None => Some(idx * block_bytes),
        }
    };

    let w = info.ncols.div_ceil(step);
    let h = info.nrows.div_ceil(step);
    let mut raster = Raster::new(w, h, nb, step);
    let pvc = pv.chars().next().unwrap_or('I');

    raster.data.par_chunks_mut(w * nb).enumerate().for_each(|(oy, row)| {
        let fy = oy * step;
        let (br, r) = (fy / bh, fy % bh);
        for ox in 0..w {
            let fx = ox * step;
            let (bc, c) = (fx / bw, fx % bw);
            let blk = br * info.nbpr + bc;
            for b in 0..nb {
                let Some(start) = block_start(blk, b) else { continue };
                let idx = match mode {
                    'S' => r * bw + c,
                    'P' => (r * bw + c) * nb + b,
                    'R' => (r * nb + b) * bw + c,
                    _ => b * pix_per_block + r * bw + c,
                };
                if let Some(v) = read_sample(data, start, idx * nbpp, nbpp, pvc) {
                    row[ox * nb + b] = v;
                }
            }
        }
    });
    if offsets.as_ref().is_some_and(|o| o.iter().any(Option::is_none)) {
        raster.notes.push("Some blocks are masked out (no data) and are shown as empty.".into());
    }
    Ok(raster)
}

/// Read one big-endian sample at a bit offset within a block.
fn read_sample(data: &[u8], block_start: usize, bit: usize, nbpp: usize, pv: char) -> Option<f32> {
    if nbpp % 8 == 0 {
        let p = block_start + bit / 8;
        let b = data.get(p..p + nbpp / 8)?;
        return Some(match (pv, nbpp) {
            ('R', 32) => f32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            ('R', 64) => f64::from_be_bytes(b.try_into().ok()?) as f32,
            ('C', 64) => {
                let re = f32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                let im = f32::from_be_bytes([b[4], b[5], b[6], b[7]]);
                re.hypot(im)
            }
            ('S', n) => {
                let mut v: i64 = 0;
                for &x in b {
                    v = (v << 8) | x as i64;
                }
                let shift = 64 - n;
                ((v << shift) >> shift) as f32
            }
            _ => {
                let mut v: u64 = 0;
                for &x in b {
                    v = (v << 8) | x as u64;
                }
                v as f32
            }
        });
    }
    // Packed sub-byte or odd widths (1, 12, ...), MSB first.
    let first = block_start * 8 + bit;
    let mut v: u64 = 0;
    for i in 0..nbpp {
        let pos = first + i;
        let byte = *data.get(pos / 8)?;
        v = (v << 1) | ((byte >> (7 - pos % 8)) & 1) as u64;
    }
    if pv == 'S' {
        let shift = 64 - nbpp;
        return Some((((v << shift) as i64) >> shift) as f32);
    }
    Some(v as f32)
}

/// Split concatenated JPEG streams (each SOI..EOI) by walking the marker structure.
fn split_jpeg_streams(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut p = 0;
    while p + 1 < data.len() {
        // Find the next SOI.
        let Some(start) = (p..data.len() - 1).find(|&i| data[i] == 0xFF && data[i + 1] == 0xD8) else { break };
        let mut i = start + 2;
        let mut end = None;
        while i + 3 < data.len() {
            if data[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = data[i + 1];
            match m {
                0xD9 => {
                    end = Some(i + 2);
                    break;
                }
                0xFF => i += 1,
                0x00 | 0xD0..=0xD7 | 0x01 => i += 2,
                0xDA => {
                    // Skip the scan header, then entropy-coded data until a real marker.
                    let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                    i += 2 + len;
                    while i + 1 < data.len() {
                        if data[i] == 0xFF && !matches!(data[i + 1], 0x00 | 0xD0..=0xD7 | 0xFF) {
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                    i += 2 + len;
                }
            }
        }
        let e = end.unwrap_or(data.len());
        out.push(&data[start..e]);
        p = e;
    }
    out
}

fn decode_jpeg(info: &ImageInfo, data: &[u8], step: usize) -> Result<Raster, String> {
    let nb = info.nbands();
    let nblocks = info.nbpr * info.nbpc;
    let (base, offsets) = if is_masked(&info.ic) {
        let m = read_mask(info, data)?;
        (m.data_offset, m.block_offsets)
    } else {
        (0, None)
    };
    let body = data.get(base..).unwrap_or(&[]);

    // (block index, band offset, stream bytes)
    let mut jobs: Vec<(usize, usize, &[u8])> = Vec::new();
    match &offsets {
        Some(offs) => {
            for (i, o) in offs.iter().enumerate() {
                let Some(o) = o else { continue };
                if let Some(s) = body.get(*o..).and_then(|b| split_jpeg_streams(b).into_iter().next()) {
                    let (blk, band) = if offs.len() > nblocks { (i % nblocks, i / nblocks) } else { (i, 0) };
                    jobs.push((blk, band, s));
                }
            }
        }
        None => {
            let streams = split_jpeg_streams(body);
            let per_band = streams.len() >= nblocks * nb && nb > 1;
            for (i, s) in streams.into_iter().enumerate() {
                let (blk, band) = if per_band {
                    if info.imode == 'S' { (i % nblocks, i / nblocks) } else { (i / nb, i % nb) }
                } else {
                    (i, 0)
                };
                if blk < nblocks {
                    jobs.push((blk, band, s));
                }
            }
        }
    }
    if jobs.is_empty() {
        return Err("No JPEG data was found in this image segment.".into());
    }

    let njobs = jobs.len();
    let decoded: Vec<_> = jobs
        .par_iter()
        .map(|&(blk, band, s)| {
            let mut d = jpeg_decoder::Decoder::new(s);
            let px = d.decode().map_err(|e| e.to_string())?;
            let meta = d.info().ok_or("missing JPEG header")?;
            let (w, h) = (meta.width as usize, meta.height as usize);
            let samples: Vec<f32> = match meta.pixel_format {
                jpeg_decoder::PixelFormat::L16 => px.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]) as f32).collect(),
                _ => px.iter().map(|&v| v as f32).collect(),
            };
            let comps = samples.len() / (w * h).max(1);
            Ok::<_, String>((blk, band, w, h, comps, samples))
        })
        .collect();

    let w = info.ncols.div_ceil(step);
    let h = info.nrows.div_ceil(step);
    let mut raster = Raster::new(w, h, nb, step);
    let mut failures = 0;
    let mut last_err = String::new();
    for d in decoded {
        match d {
            Ok((blk, band, dw, dh, comps, samples)) => {
                let x0 = (blk % info.nbpr) * info.nppbh;
                let y0 = (blk / info.nbpr) * info.nppbv;
                raster.place(x0, y0, dw, dh, dw, dh, comps, &samples, band.min(nb - 1));
                if comps == 3 && nb == 3 {
                    raster.is_rgb = true;
                }
            }
            Err(e) => {
                failures += 1;
                last_err = e;
            }
        }
    }
    if failures == njobs {
        return Err(format!("The JPEG data could not be decoded: {last_err}"));
    }
    if failures > 0 {
        raster.notes.push(format!("{failures} JPEG block(s) could not be decoded ({last_err})."));
    }
    Ok(raster)
}

fn decode_j2k(info: &ImageInfo, data: &[u8], step: usize) -> Result<Raster, String> {
    use hayro_jpeg2000::{DecodeSettings, DecoderContext, Image};
    let nb = info.nbands();
    let (base, _) = if is_masked(&info.ic) {
        let m = read_mask(info, data)?;
        (m.data_offset, m.block_offsets)
    } else {
        (0, None)
    };
    let body = data.get(base..).unwrap_or(&[]);

    // Usually one codestream for the whole image; blocked files may carry one per block.
    let mut streams = Vec::new();
    let mut p = 0;
    while let Some(s) = find(&body[p..], &[0xFF, 0x4F, 0xFF, 0x51]).map(|i| i + p) {
        let e = find(&body[s..], &[0xFF, 0xD9]).map(|i| s + i + 2).unwrap_or(body.len());
        streams.push(&body[s..e]);
        p = e;
        if p >= body.len() {
            break;
        }
    }
    if streams.is_empty() {
        return Err("No JPEG 2000 codestream was found in this image segment.".into());
    }
    let single = streams.len() == 1;

    let w = info.ncols.div_ceil(step);
    let h = info.nrows.div_ceil(step);
    let mut raster = Raster::new(w, h, nb, step);
    let mut notes = Vec::new();
    for (i, s) in streams.iter().enumerate() {
        let (x0, y0, fw, fh) = if single {
            (0, 0, info.ncols, info.nrows)
        } else {
            ((i % info.nbpr) * info.nppbh, (i / info.nbpr) * info.nppbv, info.nppbh, info.nppbv)
        };
        let settings = DecodeSettings {
            resolve_palette_indices: false,
            target_resolution: (step > 1).then(|| (fw.div_ceil(step) as u32, fh.div_ceil(step) as u32)),
            ..Default::default()
        };
        let img = Image::new(s, &settings).map_err(|e| format!("JPEG 2000: {e:?}"))?;
        let mut ctx = DecoderContext::default();
        let dec = img.decode(&mut ctx).map_err(|e| format!("JPEG 2000 decode failed: {e:?}"))?;
        let comps = dec.components();
        if comps.is_empty() {
            continue;
        }
        let n = comps[0].samples().len();
        // Infer decoded size from the sample count and aspect ratio.
        let (dw, dh) = decoded_dims(n, fw, fh);
        let nc = comps.len();
        let mut inter = vec![0f32; n * nc];
        for (c, comp) in comps.iter().enumerate() {
            for (j, v) in comp.samples().iter().enumerate().take(n) {
                inter[j * nc + c] = v.round();
            }
        }
        raster.place(x0, y0, fw, fh, dw, dh, nc, &inter, 0);
        if nc != nb {
            notes.push(format!("The codestream has {nc} components but the subheader declares {nb} bands."));
        }
    }
    raster.notes.extend(notes);
    raster.notes.dedup();
    Ok(raster)
}

/// The decoder may return a reduced resolution; recover (w, h) from the sample count.
fn decoded_dims(n: usize, fw: usize, fh: usize) -> (usize, usize) {
    if n == fw * fh {
        return (fw, fh);
    }
    for k in 0..8 {
        let w = fw.div_ceil(1 << k);
        let h = fh.div_ceil(1 << k);
        if w * h == n {
            return (w, h);
        }
    }
    let w = ((n as f64) * fw as f64 / fh.max(1) as f64).sqrt().round().max(1.0) as usize;
    (w, n / w)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_12bit() {
        // Two 12-bit samples: 0xABC, 0x123
        let d = [0xAB, 0xC1, 0x23];
        assert_eq!(read_sample(&d, 0, 0, 12, 'I'), Some(0xABC as f32));
        assert_eq!(read_sample(&d, 0, 12, 12, 'I'), Some(0x123 as f32));
    }

    #[test]
    fn signed_16() {
        let d = [0xFF, 0xFE];
        assert_eq!(read_sample(&d, 0, 0, 16, 'S'), Some(-2.0));
    }

    #[test]
    fn steps() {
        assert_eq!(choose_step(1000, 1000, 1, 8192, 1 << 26), 1);
        assert_eq!(choose_step(20000, 10000, 1, 8192, 1 << 30), 3);
    }
}
