//! The parsed representation of a NITF file: a tree of named, typed fields that the
//! UI can render as an inspector, plus the structured facts needed to decode images.

use std::fmt;

/// How a raw field value should be shown to a human.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Int,
    Bytes,
    Date14,
    Date8,
    Classification,
    Enum(&'static [(&'static str, &'static str)]),
    Rgb,
    Location,
    Geolo,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub tag: String,
    pub name: String,
    /// The value as stored in the file, trailing padding removed (hex for binary fields).
    pub raw: String,
    /// A friendlier rendering, when one exists.
    pub pretty: Option<String>,
    /// Absolute byte offset in the file.
    pub offset: u64,
    pub len: usize,
}

impl Field {
    pub fn display(&self) -> &str {
        self.pretty.as_deref().unwrap_or(&self.raw)
    }
    pub fn is_empty(&self) -> bool {
        self.raw.trim().is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Group {
    pub title: String,
    pub subtitle: String,
    pub fields: Vec<Field>,
    pub groups: Vec<Group>,
    /// A free-form note, e.g. a parse error or a hex preview of an unknown TRE.
    pub note: Option<String>,
    /// Groups that should start collapsed (bulky or rarely useful).
    pub collapsed: bool,
}

impl Group {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), ..Default::default() }
    }

    pub fn field_count(&self) -> usize {
        self.fields.len() + self.groups.iter().map(Group::field_count).sum::<usize>()
    }

    pub fn find(&self, tag: &str) -> Option<&Field> {
        self.fields
            .iter()
            .find(|f| f.tag == tag)
            .or_else(|| self.groups.iter().find_map(|g| g.find(tag)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SegKind {
    FileHeader,
    Image,
    Graphic,
    Label,
    Text,
    DataExtension,
    ReservedExtension,
}

impl SegKind {
    pub fn noun(self) -> &'static str {
        match self {
            SegKind::FileHeader => "File Header",
            SegKind::Image => "Image",
            SegKind::Graphic => "Graphic",
            SegKind::Label => "Label",
            SegKind::Text => "Text",
            SegKind::DataExtension => "Data Extension",
            SegKind::ReservedExtension => "Reserved Extension",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BandInfo {
    pub irepband: String,
    pub isubcat: String,
    /// Lookup tables for this band (1 for mono, 3 for RGB/LUT).
    pub luts: Vec<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct ImageInfo {
    pub nrows: usize,
    pub ncols: usize,
    pub pvtype: String,
    pub irep: String,
    pub abpp: u32,
    pub nbpp: u32,
    pub ic: String,
    pub imode: char,
    pub bands: Vec<BandInfo>,
    pub nbpr: usize,
    pub nbpc: usize,
    pub nppbh: usize,
    pub nppbv: usize,
    pub data_offset: u64,
    pub data_len: u64,
    /// Corner coordinates (lat, lon) in degrees, UL, UR, LR, LL order.
    pub corners: Option<[(f64, f64); 4]>,
}

impl ImageInfo {
    pub fn nbands(&self) -> usize {
        self.bands.len()
    }
    pub fn compression_name(&self) -> &'static str {
        crate::nitf::fields::lookup(crate::nitf::fields::IC, &self.ic).unwrap_or("Unknown")
    }
}

#[derive(Clone, Debug)]
pub struct Segment {
    pub kind: SegKind,
    /// 1-based index within its kind (0 for the file header).
    pub index: usize,
    pub title: String,
    pub header: Group,
    pub header_offset: u64,
    pub header_len: u64,
    pub data_offset: u64,
    pub data_len: u64,
    pub image: Option<ImageInfo>,
    /// Text content for text segments and textual DES payloads (e.g. XML).
    pub text: Option<String>,
    pub tre_count: usize,
}

impl Segment {
    pub fn label(&self) -> String {
        if self.kind == SegKind::FileHeader {
            "File Header".into()
        } else {
            format!("{} {}", self.kind.noun(), self.index)
        }
    }
}

#[derive(Debug)]
pub struct ParseError {
    pub msg: String,
    pub offset: u64,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at byte {})", self.msg, self.offset)
    }
}
