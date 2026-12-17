//! NITF 2.0 / 2.1 and NSIF 1.0 parsing.

pub mod fields;
pub mod image;
pub mod model;
pub mod reader;
pub mod tre;
pub mod tre_spec;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fields::*;
use model::*;
use reader::{Reader, Result};

pub use model::{Group, ImageInfo, SegKind, Segment};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Version {
    V20,
    V21,
}

pub struct NitfFile {
    pub path: PathBuf,
    pub data: Arc<memmap2::Mmap>,
    pub version_label: String,
    pub title: String,
    pub classification: String,
    pub segments: Vec<Segment>,
    pub warnings: Vec<String>,
}

impl NitfFile {
    pub fn open(path: &Path) -> std::result::Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Could not open file: {e}"))?;
        // SAFETY: the map is read-only; if another process truncates the file while it is open,
        // reads may fault, which is the accepted trade-off for viewing very large files.
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("Could not read file: {e}"))?;
        let data = Arc::new(map);
        let mut parsed = parse(&data)?;
        parsed.path = path.to_path_buf();
        parsed.data = data;
        Ok(parsed)
    }

    pub fn file_len(&self) -> u64 {
        self.data.len() as u64
    }

    pub fn images(&self) -> impl Iterator<Item = (usize, &Segment)> {
        self.segments.iter().enumerate().filter(|(_, s)| s.kind == SegKind::Image)
    }
}

struct SegDir {
    kind: SegKind,
    header_len: u64,
    data_len: u64,
}

/// Parse a complete file held in memory. The returned value's `data` and `path` are placeholders
/// that `NitfFile::open` fills in.
fn parse(data: &Arc<memmap2::Mmap>) -> std::result::Result<NitfFile, String> {
    let bytes: &[u8] = data;
    if bytes.len() < 9 {
        return Err("This file is too small to be a NITF file.".into());
    }
    let magic = &bytes[..9];
    let (version, label) = match magic {
        b"NITF02.10" => (Version::V21, "NITF 2.1"),
        b"NSIF01.00" => (Version::V21, "NSIF 1.0"),
        b"NITF02.00" => (Version::V20, "NITF 2.0"),
        _ => {
            return Err(format!(
                "Not a NITF file: expected it to start with \"NITF02.10\", \"NITF02.00\" or \"NSIF01.00\", found \"{}\".",
                String::from_utf8_lossy(magic).escape_debug()
            ))
        }
    };

    let mut warnings = Vec::new();
    let mut r = Reader::new(bytes, 0, "File Header");
    let mut dir = Vec::new();
    let mut title = String::new();
    let mut clas = String::new();
    let res = parse_file_header(&mut r, version, &mut dir, &mut title, &mut clas);
    let header_len = r.pos() as u64;
    let mut header = r.finish(res.as_ref().err());
    if let Err(e) = &res {
        warnings.push(format!("File header: {e}"));
    }
    // Pull extension TREs out into their own groups, which parse_file_header has already done.
    let tre_count = count_tres(&header);
    header.subtitle = label.to_string();

    let mut segments = vec![Segment {
        kind: SegKind::FileHeader,
        index: 0,
        title: title.clone(),
        header,
        header_offset: 0,
        header_len,
        data_offset: header_len,
        data_len: 0,
        image: None,
        text: None,
        tre_count,
    }];

    // Use the declared header length (HL) to find the first segment, falling back to what we read.
    let hl = segments[0]
        .header
        .find("HL")
        .and_then(|f| f.raw.trim().parse::<u64>().ok())
        .unwrap_or(header_len);
    let mut offset = hl;
    let mut counters = std::collections::HashMap::new();

    for d in dir {
        let idx = counters.entry(d.kind).or_insert(0usize);
        *idx += 1;
        let hdr_start = offset;
        let data_start = offset + d.header_len;
        let end = data_start + d.data_len;
        if end > bytes.len() as u64 {
            warnings.push(format!(
                "{} {} claims to end at byte {end}, past the end of the file ({} bytes).",
                d.kind.noun(),
                idx,
                bytes.len()
            ));
        }
        let hdr_end = (data_start as usize).min(bytes.len());
        let hdr_bytes = &bytes[(hdr_start as usize).min(bytes.len())..hdr_end];
        let data_slice = &bytes[hdr_end..(end as usize).min(bytes.len())];
        let seg = parse_segment(d.kind, *idx, version, hdr_bytes, hdr_start, data_start, d.data_len, data_slice);
        if let Some(note) = &seg.header.note {
            warnings.push(format!("{}: {note}", seg.label()));
        }
        segments.push(seg);
        offset = end;
    }

    Ok(NitfFile {
        path: PathBuf::new(),
        data: data.clone(),
        version_label: label.to_string(),
        title,
        classification: clas,
        segments,
        warnings,
    })
}

fn count_tres(g: &Group) -> usize {
    g.groups.iter().filter(|x| x.title.starts_with("TREs")).map(|x| x.groups.len()).sum::<usize>()
        + g.groups.iter().filter(|x| !x.title.starts_with("TREs")).map(count_tres).sum::<usize>()
}

fn security_21(r: &mut Reader, p: &str) -> Result<String> {
    r.begin("Security");
    let clas = r.fk(&format!("{p}CLAS"), "Classification", 1, Kind::Classification)?;
    r.f(&format!("{p}CLSY"), "Classification system", 2)?;
    r.f(&format!("{p}CODE"), "Codewords", 11)?;
    r.f(&format!("{p}CTLH"), "Control and handling", 2)?;
    r.f(&format!("{p}REL"), "Releasing instructions", 20)?;
    r.fe(&format!("{p}DCTP"), "Declassification type", 2, DCTP)?;
    r.fk(&format!("{p}DCDT"), "Declassification date", 8, Kind::Date8)?;
    r.f(&format!("{p}DCXM"), "Declassification exemption", 4)?;
    r.fe(&format!("{p}DG"), "Downgrade", 1, DG)?;
    r.fk(&format!("{p}DGDT"), "Downgrade date", 8, Kind::Date8)?;
    r.f(&format!("{p}CLTX"), "Classification text", 43)?;
    r.fe(&format!("{p}CATP"), "Classification authority type", 1, CATP)?;
    r.f(&format!("{p}CAUT"), "Classification authority", 40)?;
    r.f(&format!("{p}CRSN"), "Classification reason", 1)?;
    r.fk(&format!("{p}SRDT"), "Security source date", 8, Kind::Date8)?;
    r.f(&format!("{p}CTLN"), "Security control number", 15)?;
    r.end();
    Ok(clas)
}

fn security_20(r: &mut Reader, p: &str) -> Result<String> {
    r.begin("Security");
    let clas = r.fk(&format!("{p}CLAS"), "Classification", 1, Kind::Classification)?;
    r.f(&format!("{p}CODE"), "Codewords", 40)?;
    r.f(&format!("{p}CTLH"), "Control and handling", 40)?;
    r.f(&format!("{p}REL"), "Releasing instructions", 40)?;
    r.f(&format!("{p}CAUT"), "Classification authority", 20)?;
    r.f(&format!("{p}CTLN"), "Security control number", 20)?;
    let dwng = r.f(&format!("{p}DWNG"), "Downgrade", 6)?;
    if dwng == "999998" {
        r.f(&format!("{p}DEVT"), "Downgrade event", 40)?;
    }
    r.end();
    Ok(clas)
}

fn security(r: &mut Reader, v: Version, p: &str) -> Result<String> {
    match v {
        Version::V21 => security_21(r, p),
        Version::V20 => security_20(r, p),
    }
}

/// Read a length-prefixed extension area (UDHDL/XHDL style) and decode its TREs.
fn extension_area(r: &mut Reader, len_tag: &str, ofl_tag: &str, data_tag: &str, title: &str) -> Result<()> {
    let len = r.num_k(len_tag, &format!("{title} length"), 5, Kind::Int)? as usize;
    if len >= 3 {
        r.f(ofl_tag, "Overflow DES index", 3)?;
        let at = r.abs_pos();
        let body = r.bytes(len - 3)?;
        let tres = tre::parse_tres(body, at);
        let mut g = Group::new(format!("TREs: {title}"));
        g.subtitle = data_tag.to_string();
        g.groups = tres;
        r.attach(g);
    }
    Ok(())
}

fn parse_file_header(
    r: &mut Reader,
    v: Version,
    dir: &mut Vec<SegDir>,
    title: &mut String,
    clas: &mut String,
) -> Result<()> {
    r.begin("Identification");
    r.f("FHDR", "File profile name", 4)?;
    r.f("FVER", "File version", 5)?;
    r.f("CLEVEL", "Complexity level", 2)?;
    r.f("STYPE", "Standard type", 4)?;
    r.f("OSTAID", "Originating station", 10)?;
    r.fk("FDT", "File date & time", 14, Kind::Date14)?;
    *title = r.f("FTITLE", "File title", 80)?;
    r.end();

    *clas = security(r, v, "FS")?;

    r.begin("File Properties");
    r.f("FSCOP", "Copy number", 5)?;
    r.f("FSCPYS", "Number of copies", 5)?;
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    if v == Version::V21 {
        r.fk("FBKGC", "Background color", 3, Kind::Rgb)?;
    }
    r.f("ONAME", "Originator name", if v == Version::V21 { 24 } else { 27 })?;
    r.f("OPHONE", "Originator phone", 18)?;
    r.num_k("FL", "File length", 12, Kind::Bytes)?;
    r.num_k("HL", "Header length", 6, Kind::Bytes)?;
    r.end();

    r.begin("Segment Directory");
    let mut list = |r: &mut Reader, kind: SegKind, ntag: &str, nname: &str, sh: (&str, usize), dl: (&str, usize)| -> Result<()> {
        let n = r.num(ntag, nname, 3)?;
        if n > 0 {
            r.begin(format!("{} segments ({n})", kind.noun()));
            for i in 1..=n {
                let h = r.num_k(&format!("{}{:03}", sh.0, i), &format!("{} {i} subheader length", kind.noun()), sh.1, Kind::Bytes)?;
                let d = r.num_k(&format!("{}{:03}", dl.0, i), &format!("{} {i} data length", kind.noun()), dl.1, Kind::Bytes)?;
                dir.push(SegDir { kind, header_len: h, data_len: d });
            }
            r.end();
        }
        Ok(())
    };
    list(r, SegKind::Image, "NUMI", "Image segments", ("LISH", 6), ("LI", 10))?;
    list(r, SegKind::Graphic, "NUMS", if v == Version::V21 { "Graphic segments" } else { "Symbol segments" }, ("LSSH", 4), ("LS", 6))?;
    if v == Version::V21 {
        r.num("NUMX", "Reserved for future use", 3)?;
    } else {
        list(r, SegKind::Label, "NUML", "Label segments", ("LLSH", 4), ("LL", 3))?;
    }
    list(r, SegKind::Text, "NUMT", "Text segments", ("LTSH", 4), ("LT", 5))?;
    list(r, SegKind::DataExtension, "NUMDES", "Data extension segments", ("LDSH", 4), ("LD", 9))?;
    list(r, SegKind::ReservedExtension, "NUMRES", "Reserved extension segments", ("LRESH", 4), ("LRE", 7))?;
    r.end();

    r.begin("Extensions");
    extension_area(r, "UDHDL", "UDHOFL", "UDHD", "User-defined header")?;
    extension_area(r, "XHDL", "XHDLOFL", "XHD", "Extended header")?;
    r.end();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_segment(
    kind: SegKind,
    index: usize,
    v: Version,
    hdr: &[u8],
    hdr_offset: u64,
    data_offset: u64,
    data_len: u64,
    data: &[u8],
) -> Segment {
    let mut r = Reader::new(hdr, hdr_offset, &format!("{} {index}", kind.noun()));
    let mut seg = Segment {
        kind,
        index,
        title: String::new(),
        header: Group::default(),
        header_offset: hdr_offset,
        header_len: hdr.len() as u64,
        data_offset,
        data_len,
        image: None,
        text: None,
        tre_count: 0,
    };
    let res = match kind {
        SegKind::Image => image_subheader(&mut r, v, &mut seg),
        SegKind::Graphic if v == Version::V21 => graphic_subheader(&mut r, &mut seg),
        SegKind::Graphic => symbol_subheader(&mut r, &mut seg),
        SegKind::Label => label_subheader(&mut r, &mut seg),
        SegKind::Text => text_subheader(&mut r, v, &mut seg, data),
        SegKind::DataExtension => des_subheader(&mut r, v, &mut seg, data, data_offset),
        SegKind::ReservedExtension => res_subheader(&mut r, v, &mut seg),
        SegKind::FileHeader => Ok(()),
    };
    if res.is_ok() && r.remaining() > 0 {
        let n = r.remaining();
        let _ = r.blob("(extra)", "Unparsed subheader bytes", n);
    }
    seg.header = r.finish(res.as_ref().err());
    seg.header.subtitle = seg.title.clone();
    seg.tre_count = count_tres(&seg.header);
    if let Some(img) = &mut seg.image {
        img.data_offset = data_offset;
        img.data_len = data_len;
    }
    seg
}

fn image_subheader(r: &mut Reader, v: Version, seg: &mut Segment) -> Result<()> {
    r.begin("Identification");
    r.f("IM", "Segment type", 2)?;
    let iid1 = r.f(if v == Version::V21 { "IID1" } else { "IID" }, "Image identifier", 10)?;
    r.fk("IDATIM", "Image date & time", 14, Kind::Date14)?;
    r.f("TGTID", "Target identifier", 17)?;
    let iid2 = r.f(if v == Version::V21 { "IID2" } else { "ITITLE" }, "Image title", 80)?;
    r.end();
    seg.title = if iid2.is_empty() { iid1 } else { iid2 };

    security(r, v, "IS")?;

    r.begin("Source & Pixels");
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    r.f("ISORCE", "Image source", 42)?;
    let nrows = r.num("NROWS", "Rows", 8)? as usize;
    let ncols = r.num("NCOLS", "Columns", 8)? as usize;
    let pvtype = r.fe("PVTYPE", "Pixel value type", 3, PVTYPE)?;
    let irep = r.fe("IREP", "Image representation", 8, IREP)?;
    r.fe("ICAT", "Image category", 8, ICAT)?;
    let abpp = r.num("ABPP", "Actual bits per pixel", 2)? as u32;
    r.fe("PJUST", "Pixel justification", 1, PJUST)?;
    r.end();

    r.begin("Geolocation");
    let icords_table = if v == Version::V21 { ICORDS_21 } else { ICORDS_20 };
    let icords = r.fe("ICORDS", "Coordinate system", 1, icords_table)?;
    let has_geo = match v {
        Version::V21 => !icords.is_empty(),
        Version::V20 => icords != "N" && !icords.is_empty(),
    };
    let mut corners = None;
    let ic_char = icords.chars().next().unwrap_or(' ');
    if has_geo {
        let at = r.abs_pos();
        let raw = r.fk("IGEOLO", "Corner coordinates", 60, Kind::Geolo)?;
        corners = parse_igeolo(ic_char, &raw);
        let g = r.current_mut();
        let f = g.fields.last_mut().unwrap();
        let names = ["Upper left", "Upper right", "Lower right", "Lower left"];
        f.pretty = Some(match corners {
            Some(c) => names
                .iter()
                .zip(c.iter())
                .map(|(n, (lat, lon))| format!("{n}: {}", format_latlon(*lat, *lon)))
                .collect::<Vec<_>>()
                .join("\n"),
            None if raw.len() == 60 => names
                .iter()
                .enumerate()
                .map(|(i, n)| format!("{n}: {}", &raw[i * 15..i * 15 + 15]))
                .collect::<Vec<_>>()
                .join("\n"),
            None => raw.clone(),
        });
        let _ = at;
    }
    r.end();

    r.begin("Comments");
    let nicom = r.num("NICOM", "Number of comments", 1)?;
    for i in 1..=nicom {
        r.f(&format!("ICOM{i}"), &format!("Comment {i}"), 80)?;
    }
    r.end();

    r.begin("Compression");
    let ic = r.fe("IC", "Compression", 2, IC)?;
    if ic != "NC" && ic != "NM" {
        r.f("COMRAT", "Compression rate code", 4)?;
    }
    r.end();

    r.begin("Bands");
    let mut nbands = r.num("NBANDS", "Number of bands", 1)? as usize;
    if nbands == 0 && v == Version::V21 {
        nbands = r.num("XBANDS", "Number of bands (extended)", 5)? as usize;
    }
    let mut bands = Vec::with_capacity(nbands);
    for i in 1..=nbands {
        if nbands > 1 {
            r.begin(format!("Band {i}"));
        }
        let irepband = r.fe(&format!("IREPBAND{i}"), "Representation", 2, IREPBAND)?;
        let isubcat = r.f(&format!("ISUBCAT{i}"), "Subcategory", 6)?;
        r.fe(&format!("IFC{i}"), "Filter condition", 1, IFC)?;
        r.f(&format!("IMFLT{i}"), "Standard filter code", 3)?;
        let nluts = r.num(&format!("NLUTS{i}"), "Lookup tables", 1)? as usize;
        let mut luts = Vec::new();
        if nluts > 0 {
            let nelut = r.num(&format!("NELUT{i}"), "Lookup table entries", 5)? as usize;
            for j in 1..=nluts {
                luts.push(r.blob(&format!("LUTD{i}{j}"), &format!("Lookup table {j}"), nelut)?.to_vec());
            }
        }
        if nbands > 1 {
            r.end();
        }
        bands.push(BandInfo { irepband, isubcat, luts });
    }
    r.end();

    r.begin("Blocking & Layout");
    r.f("ISYNC", "Image sync code", 1)?;
    let imode = r.fe("IMODE", "Interleave mode", 1, IMODE)?;
    let nbpr = r.num("NBPR", "Blocks per row", 4)? as usize;
    let nbpc = r.num("NBPC", "Blocks per column", 4)? as usize;
    let nppbh = r.num("NPPBH", "Pixels per block, horizontal", 4)? as usize;
    let nppbv = r.num("NPPBV", "Pixels per block, vertical", 4)? as usize;
    let nbpp = r.num("NBPP", "Bits per pixel per band", 2)? as u32;
    r.end();

    r.begin("Display & Placement");
    r.f("IDLVL", "Display level", 3)?;
    r.f("IALVL", "Attachment level", 3)?;
    r.fk("ILOC", "Location", 10, Kind::Location)?;
    r.f("IMAG", "Magnification", 4)?;
    r.end();

    seg.image = Some(ImageInfo {
        nrows,
        ncols,
        pvtype,
        irep,
        abpp,
        nbpp,
        ic,
        imode: imode.chars().next().unwrap_or('B'),
        bands,
        nbpr: nbpr.max(1),
        nbpc: nbpc.max(1),
        nppbh: if nppbh == 0 { ncols.div_ceil(nbpr.max(1)) } else { nppbh },
        nppbv: if nppbv == 0 { nrows.div_ceil(nbpc.max(1)) } else { nppbv },
        data_offset: 0,
        data_len: 0,
        corners,
    });

    r.begin("Extensions");
    extension_area(r, "UDIDL", "UDOFL", "UDID", "User-defined image data")?;
    extension_area(r, "IXSHDL", "IXSOFL", "IXSHD", "Image extended subheader")?;
    r.end();
    Ok(())
}

fn graphic_subheader(r: &mut Reader, seg: &mut Segment) -> Result<()> {
    r.begin("Identification");
    r.f("SY", "Segment type", 2)?;
    let sid = r.f("SID", "Graphic identifier", 10)?;
    let sname = r.f("SNAME", "Graphic name", 20)?;
    r.end();
    seg.title = if sname.is_empty() { sid } else { sname };
    security_21(r, "SS")?;
    r.begin("Graphic");
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    r.fe("SFMT", "Graphic format", 1, SFMT)?;
    r.f("SSTRUCT", "Reserved", 13)?;
    r.f("SDLVL", "Display level", 3)?;
    r.f("SALVL", "Attachment level", 3)?;
    r.fk("SLOC", "Location", 10, Kind::Location)?;
    r.fk("SBND1", "Bounding box, first corner", 10, Kind::Location)?;
    r.fe("SCOLOR", "Color", 1, &[("C", "Color"), ("M", "Monochrome")])?;
    r.fk("SBND2", "Bounding box, second corner", 10, Kind::Location)?;
    r.f("SRES2", "Reserved", 2)?;
    r.end();
    r.begin("Extensions");
    extension_area(r, "SXSHDL", "SXSOFL", "SXSHD", "Graphic extended subheader")?;
    r.end();
    Ok(())
}

fn symbol_subheader(r: &mut Reader, seg: &mut Segment) -> Result<()> {
    r.begin("Identification");
    r.f("SY", "Segment type", 2)?;
    let sid = r.f("SID", "Symbol identifier", 10)?;
    let sname = r.f("SNAME", "Symbol name", 20)?;
    r.end();
    seg.title = if sname.is_empty() { sid } else { sname };
    security_20(r, "SS")?;
    r.begin("Symbol");
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    r.fe("STYPE", "Symbol type", 1, STYPE_20)?;
    r.num("NLIPS", "Lines per symbol", 4)?;
    r.num("NPIXPL", "Pixels per line", 4)?;
    r.num("NWDTH", "Line width", 4)?;
    r.num("NBPP", "Bits per pixel", 1)?;
    r.f("SDLVL", "Display level", 3)?;
    r.f("SALVL", "Attachment level", 3)?;
    r.fk("SLOC", "Location", 10, Kind::Location)?;
    r.fk("SLOC2", "Second location", 10, Kind::Location)?;
    r.f("SCOLOR", "Color", 1)?;
    r.f("SNUM", "Object number", 6)?;
    r.f("SROT", "Rotation", 3)?;
    let nelut = r.num("NELUT", "Lookup table entries", 3)? as usize;
    if nelut > 0 {
        r.blob("DLUT", "Lookup table", nelut * 3)?;
    }
    r.end();
    r.begin("Extensions");
    extension_area(r, "SXSHDL", "SXSOFL", "SXSHD", "Symbol extended subheader")?;
    r.end();
    Ok(())
}

fn label_subheader(r: &mut Reader, seg: &mut Segment) -> Result<()> {
    r.begin("Identification");
    r.f("LA", "Segment type", 2)?;
    seg.title = r.f("LID", "Label identifier", 10)?;
    r.end();
    security_20(r, "LS")?;
    r.begin("Label");
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    r.f("LFS", "Font style", 1)?;
    r.num("LCW", "Cell width", 2)?;
    r.num("LCH", "Cell height", 2)?;
    r.f("LDLVL", "Display level", 3)?;
    r.f("LALVL", "Attachment level", 3)?;
    r.fk("LLOC", "Location", 10, Kind::Location)?;
    r.fk("LTC", "Text color", 3, Kind::Rgb)?;
    r.fk("LBC", "Background color", 3, Kind::Rgb)?;
    r.end();
    r.begin("Extensions");
    extension_area(r, "LXSHDL", "LXSOFL", "LXSHD", "Label extended subheader")?;
    r.end();
    Ok(())
}

fn text_subheader(r: &mut Reader, v: Version, seg: &mut Segment, data: &[u8]) -> Result<()> {
    r.begin("Identification");
    r.f("TE", "Segment type", 2)?;
    let id = r.f("TEXTID", "Text identifier", if v == Version::V21 { 7 } else { 10 })?;
    if v == Version::V21 {
        r.f("TXTALVL", "Attachment level", 3)?;
    }
    r.fk("TXTDT", "Text date & time", 14, Kind::Date14)?;
    let title = r.f("TXTITL", "Text title", 80)?;
    r.end();
    seg.title = if title.is_empty() { id } else { title };
    security(r, v, "TS")?;
    r.begin("Format");
    r.fe("ENCRYP", "Encryption", 1, ENCRYP)?;
    r.fe("TXTFMT", "Text format", 3, TXTFMT)?;
    r.end();
    seg.text = Some(String::from_utf8_lossy(data).replace("\r\n", "\n"));
    r.begin("Extensions");
    extension_area(r, "TXSHDL", "TXSOFL", "TXSHD", "Text extended subheader")?;
    r.end();
    Ok(())
}

fn des_subheader(r: &mut Reader, v: Version, seg: &mut Segment, data: &[u8], data_offset: u64) -> Result<()> {
    r.begin("Identification");
    r.f("DE", "Segment type", 2)?;
    let id = r.f(if v == Version::V21 { "DESID" } else { "DESTAG" }, "Type identifier", 25)?;
    r.f("DESVER", "Version", 2)?;
    r.end();
    seg.title = id.clone();
    security(r, v, "DE")?;
    let overflow = matches!(id.as_str(), "TRE_OVERFLOW" | "Registered Extensions" | "Controlled Extensions");
    if overflow {
        r.begin("Overflow");
        r.f("DESOFLW", "Overflowed header type", 6)?;
        r.num("DESITEM", "Overflowed segment number", 3)?;
        r.end();
    }
    r.begin("User-defined Subheader");
    let shl = r.num("DESSHL", "User-defined subheader length", 4)? as usize;
    if shl > 0 {
        r.blob("DESSHF", "User-defined subheader fields", shl)?;
    }
    r.end();
    if overflow {
        let mut g = Group::new("TREs: Overflow data");
        g.groups = tre::parse_tres(data, data_offset);
        r.attach(g);
    } else if looks_textual(data) {
        seg.text = Some(String::from_utf8_lossy(data).into_owned());
    }
    Ok(())
}

fn res_subheader(r: &mut Reader, v: Version, seg: &mut Segment) -> Result<()> {
    r.begin("Identification");
    r.f("RE", "Segment type", 2)?;
    seg.title = r.f("RESID", "Type identifier", 25)?;
    r.f("RESVER", "Version", 2)?;
    r.end();
    security(r, v, "RE")?;
    r.begin("User-defined Subheader");
    let shl = r.num("RESSHL", "User-defined subheader length", 4)? as usize;
    if shl > 0 {
        r.blob("RESSHF", "User-defined subheader fields", shl)?;
    }
    r.end();
    Ok(())
}

fn looks_textual(data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let sample = &data[..data.len().min(4096)];
    let ok = sample
        .iter()
        .filter(|&&b| b == b'\n' || b == b'\r' || b == b'\t' || b >= 0x20)
        .count();
    ok * 100 / sample.len() >= 98 && std::str::from_utf8(&data[..data.len().min(4096)]).is_ok()
}
