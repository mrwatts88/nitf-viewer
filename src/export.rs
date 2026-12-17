//! Machine-readable output: the whole parsed file as JSON, and rendered images as PNG.
//! Used by the `--json` / `--render` command-line modes and by the app's "Save as PNG…".

use std::path::Path;

use eframe::egui::ColorImage;
use serde_json::{json, Map, Value};

use crate::nitf::model::{Field, Group, ImageInfo, SegKind, Segment};
use crate::nitf::NitfFile;
use crate::render::{self, DisplaySettings, Stretch};

/// Bumped when the JSON layout changes incompatibly.
pub const JSON_SCHEMA_VERSION: u32 = 1;

pub fn file_to_json(f: &NitfFile) -> Value {
    json!({
        "schema_version": JSON_SCHEMA_VERSION,
        "generator": format!("nitf-viewer {}", env!("CARGO_PKG_VERSION")),
        "file": f.path.display().to_string(),
        "format": f.version_label,
        "size_bytes": f.file_len(),
        "title": f.title,
        "classification": f.classification,
        "warnings": f.warnings,
        "segments": f.segments.iter().enumerate().map(|(i, s)| segment_json(i, s)).collect::<Vec<_>>(),
    })
}

fn kind_name(k: SegKind) -> &'static str {
    match k {
        SegKind::FileHeader => "file_header",
        SegKind::Image => "image",
        SegKind::Graphic => "graphic",
        SegKind::Label => "label",
        SegKind::Text => "text",
        SegKind::DataExtension => "data_extension",
        SegKind::ReservedExtension => "reserved_extension",
    }
}

fn segment_json(i: usize, s: &Segment) -> Value {
    let mut o = Map::new();
    o.insert("index".into(), json!(i));
    o.insert("kind".into(), json!(kind_name(s.kind)));
    o.insert("number".into(), json!(s.index));
    o.insert("label".into(), json!(s.label()));
    o.insert("title".into(), json!(s.title));
    o.insert("header_offset".into(), json!(s.header_offset));
    o.insert("header_length".into(), json!(s.header_len));
    o.insert("data_offset".into(), json!(s.data_offset));
    o.insert("data_length".into(), json!(s.data_len));
    if let Some(img) = &s.image {
        o.insert("image".into(), image_json(img));
    }
    if let Some(t) = &s.text {
        o.insert("text".into(), json!(t));
    }
    o.insert("tres".into(), json!(collect_tres(&s.header).into_iter().map(group_json).collect::<Vec<_>>()));
    o.insert("header".into(), group_json(&s.header));
    Value::Object(o)
}

fn image_json(i: &ImageInfo) -> Value {
    json!({
        "rows": i.nrows,
        "columns": i.ncols,
        "bands": i.bands.iter().map(|b| json!({
            "representation": b.irepband.trim(),
            "subcategory": b.isubcat.trim(),
            "lookup_tables": b.luts.len(),
        })).collect::<Vec<_>>(),
        "pixel_type": i.pvtype,
        "bits_per_pixel": i.nbpp,
        "actual_bits_per_pixel": i.abpp,
        "representation": i.irep,
        "compression": i.ic,
        "compression_name": i.compression_name(),
        "interleave": i.imode.to_string(),
        "blocks": { "per_row": i.nbpr, "per_column": i.nbpc, "width": i.nppbh, "height": i.nppbv },
        "corners": i.corners.map(|c| {
            ["upper_left", "upper_right", "lower_right", "lower_left"]
                .iter()
                .zip(c.iter())
                .map(|(n, (lat, lon))| json!({ "corner": n, "lat": lat, "lon": lon }))
                .collect::<Vec<_>>()
        }),
    })
}

/// Every TRE group under a segment header, in file order.
fn collect_tres(g: &Group) -> Vec<&Group> {
    let mut out = Vec::new();
    for sub in &g.groups {
        if sub.title.starts_with("TREs") {
            out.extend(sub.groups.iter());
        } else {
            out.extend(collect_tres(sub));
        }
    }
    out
}

fn field_json(f: &Field) -> Value {
    let mut o = Map::new();
    o.insert("tag".into(), json!(f.tag));
    o.insert("name".into(), json!(f.name));
    o.insert("value".into(), json!(f.display()));
    if f.pretty.is_some() && f.raw != f.display() {
        o.insert("raw".into(), json!(f.raw));
    }
    o.insert("offset".into(), json!(f.offset));
    o.insert("length".into(), json!(f.len));
    Value::Object(o)
}

fn group_json(g: &Group) -> Value {
    let mut o = Map::new();
    o.insert("title".into(), json!(g.title));
    if !g.subtitle.is_empty() {
        o.insert("subtitle".into(), json!(g.subtitle));
    }
    if let Some(n) = &g.note {
        o.insert("note".into(), json!(n));
    }
    if !g.fields.is_empty() {
        o.insert("fields".into(), json!(g.fields.iter().map(field_json).collect::<Vec<_>>()));
    }
    if !g.groups.is_empty() {
        o.insert("groups".into(), json!(g.groups.iter().map(group_json).collect::<Vec<_>>()));
    }
    Value::Object(o)
}

pub fn write_png(path: &Path, img: &ColorImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width() as u32, img.height() as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(img.as_raw()).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())
}

/// Options for `--render`; `None` fields keep the viewer's defaults for the image.
#[derive(Default, Debug)]
pub struct RenderOpts {
    pub image: Option<usize>,
    pub bands: Option<Vec<usize>>,
    pub stretch: Option<Stretch>,
    pub gamma: Option<f32>,
    pub invert: bool,
    pub no_lut: bool,
    pub max_size: Option<usize>,
}

pub struct Rendered {
    pub image: ColorImage,
    pub step: usize,
    pub source_size: (usize, usize),
}

/// Decode and render an image segment the way the viewer would, with overrides.
pub fn render_file(f: &NitfFile, o: &RenderOpts) -> Result<Rendered, String> {
    let images: Vec<&Segment> = f.images().map(|(_, s)| s).collect();
    if images.is_empty() {
        return Err("this file has no image segments".into());
    }
    let n = o.image.unwrap_or(1);
    let seg = images
        .get(n.wrapping_sub(1))
        .ok_or_else(|| format!("image {n} does not exist; the file has {} image(s)", images.len()))?;
    let info = seg.image.as_ref().expect("image segment");
    let max_side = o.max_size.unwrap_or(8192).clamp(16, 16384);
    // Up to 256M samples (1 GiB of f32): enough for an 8192 px RGB render.
    let raster = crate::nitf::image::decode(info, &f.data, max_side, 256 << 20)?;
    let stats = render::band_stats(&raster);
    let mut d = DisplaySettings::defaults_for(info, &raster);
    let nb = raster.nbands;
    if let Some(b) = &o.bands {
        let check = |x: usize| {
            if x == 0 || x > nb {
                Err(format!("band {x} does not exist; image {n} has {nb} band(s), numbered from 1"))
            } else {
                Ok(x - 1)
            }
        };
        match b.as_slice() {
            [g] => {
                d.color = false;
                d.gray = check(*g)?;
            }
            [r, g, bl] => {
                d.color = true;
                d.rgb = [check(*r)?, check(*g)?, check(*bl)?];
            }
            _ => return Err("--bands takes one band (grayscale) or three (R,G,B), e.g. --bands 3,2,1".into()),
        }
        // An explicit band choice means the caller wants those values, not the palette.
        d.use_lut = false;
    }
    if o.no_lut {
        d.use_lut = false;
    }
    if let Some(s) = o.stretch {
        d.stretch = s;
    }
    if let Some(g) = o.gamma {
        d.gamma = g;
    }
    d.invert = o.invert;
    Ok(Rendered {
        image: render::render(&raster, &stats, info, &d),
        step: raster.step,
        source_size: (info.ncols, info.nrows),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> NitfFile {
        NitfFile::open(&Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(name)).unwrap()
    }

    #[test]
    fn json_includes_decoded_tres() {
        let v = file_to_json(&sample("rgb_uncompressed.ntf"));
        let img = &v["segments"][1];
        assert_eq!(img["kind"], "image");
        assert_eq!(img["image"]["columns"], 640);
        let csexra = img["tres"].as_array().unwrap().iter().find(|t| t["title"] == "CSEXRA").unwrap();
        let sensor = csexra["fields"].as_array().unwrap().iter().find(|f| f["tag"] == "SENSOR").unwrap();
        assert_eq!(sensor["value"], "EO");
    }

    #[test]
    fn render_options() {
        let f = sample("multispectral_12bit.ntf");
        let r = render_file(&f, &RenderOpts { bands: Some(vec![4]), max_size: Some(100), ..Default::default() }).unwrap();
        assert_eq!(r.step, 3);
        assert_eq!(r.image.size(), [100, 67]);
        assert!(render_file(&f, &RenderOpts { bands: Some(vec![5]), ..Default::default() }).is_err());
        assert!(render_file(&f, &RenderOpts { image: Some(2), ..Default::default() }).is_err());
    }
}
