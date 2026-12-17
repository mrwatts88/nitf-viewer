//! Table-driven TRE decoding from GDAL's `nitf_spec.xml` (bundled in `assets/gdal/`, MIT).
//!
//! The XML describes each TRE as fields, loops (with a counter field, a fixed count, or a
//! formula), conditional blocks and "if bytes remain" blocks. This module parses that once
//! and interprets it against TRE bytes, recording every field through the shared `Reader`
//! so values keep their byte offsets in the inspector.
//!
//! Condition semantics follow GDAL's `NITFEvaluateCond`: `VAR=VAL`, `VAR!=VAL`, `VAR>=VAL`
//! (string comparison), `VAR:BIT` (bit test on an integer), joined by ` AND ` or ` OR `.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::model::Field;
use super::reader::Reader;

static SPEC_XML: &str = include_str!("../../assets/gdal/nitf_spec.xml");

/// Loops larger than this are cut short so a corrupt counter can't stall the UI.
const MAX_ITERATIONS: usize = 100_000;
/// Total loop iterations allowed per TRE, so nested loops over a corrupt count stay bounded.
const MAX_STEPS: usize = 1_000_000;

#[derive(Debug)]
pub struct TreSpec {
    pub name: String,
    nodes: Vec<Node>,
}

#[derive(Debug)]
enum Node {
    Field { name: String, label: String, len: Len, ty: Ty },
    Loop { label: String, count: Count, nodes: Vec<Node> },
    If { cond: String, nodes: Vec<Node> },
    IfRemaining { nodes: Vec<Node> },
}

#[derive(Debug)]
enum Len {
    Fixed(usize),
    Var(String),
}

#[derive(Debug)]
enum Count {
    Counter(String),
    Fixed(usize),
    Formula(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ty {
    Text,
    UnsignedBe,
    F32Be,
    F64Be,
}

pub fn lookup(tag: &str) -> Option<&'static TreSpec> {
    static SPECS: OnceLock<HashMap<String, TreSpec>> = OnceLock::new();
    SPECS.get_or_init(load).get(tag)
}

fn load() -> HashMap<String, TreSpec> {
    let mut out = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(SPEC_XML) else { return out };
    for tre in doc.descendants().filter(|n| n.has_tag_name("tre")) {
        let Some(name) = tre.attribute("name") else { continue };
        // RPF frame headers use a different structure that this viewer doesn't need.
        if tre.children().any(|c| c.has_tag_name("rpf_component")) {
            continue;
        }
        out.insert(name.to_string(), TreSpec { name: name.to_string(), nodes: parse_nodes(tre) });
    }
    out
}

fn parse_nodes(parent: roxmltree::Node) -> Vec<Node> {
    let mut nodes = Vec::new();
    for c in parent.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "field" => {
                let name = c
                    .attribute("name")
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| c.attribute("longname"))
                    .unwrap_or("VALUE")
                    .to_string();
                let len = match (c.attribute("length"), c.attribute("length_var")) {
                    (Some(l), _) => Len::Fixed(l.trim().parse().unwrap_or(0)),
                    (None, Some(v)) => Len::Var(v.to_string()),
                    _ => Len::Fixed(0),
                };
                let ty = match c.attribute("type") {
                    Some("UnsignedInt_BigEndian") | Some("bitmask") => Ty::UnsignedBe,
                    Some("IEEE754_Float32_BigEndian") => Ty::F32Be,
                    Some("IEEE754_Float64_BigEndian") => Ty::F64Be,
                    _ => Ty::Text,
                };
                let mut label = c.attribute("longname").map(str::to_string).unwrap_or_else(|| friendly(&name));
                if let Some(u) = c.attribute("unit").filter(|u| !u.trim().is_empty()) {
                    label.push_str(&format!(" ({u})"));
                }
                nodes.push(Node::Field { name, label, len, ty });
            }
            "loop" => {
                let count = if let Some(v) = c.attribute("counter") {
                    Count::Counter(v.to_string())
                } else if let Some(v) = c.attribute("iterations") {
                    Count::Fixed(v.trim().parse().unwrap_or(0))
                } else if let Some(v) = c.attribute("formula") {
                    Count::Formula(v.to_string())
                } else {
                    Count::Fixed(0)
                };
                let label = c
                    .attribute("name")
                    .map(str::to_string)
                    .or_else(|| c.attribute("md_prefix").map(prefix_label))
                    .or_else(|| c.attribute("counter").map(str::to_string))
                    .unwrap_or_else(|| "Entries".into());
                nodes.push(Node::Loop { label: friendly(&label), count, nodes: parse_nodes(c) });
            }
            "if" => nodes.push(Node::If { cond: c.attribute("cond").unwrap_or("").to_string(), nodes: parse_nodes(c) }),
            "if_remaining_bytes" => nodes.push(Node::IfRemaining { nodes: parse_nodes(c) }),
            _ => {}
        }
    }
    nodes
}

/// "ACHZ_%02d_" -> "ACHZ"
fn prefix_label(p: &str) -> String {
    p.split('%').next().unwrap_or(p).trim_end_matches('_').to_string()
}

const ACRONYMS: &[&str] = &[
    "ID", "UUID", "GSD", "NIIRS", "UTC", "DES", "TRE", "ECEF", "ECF", "ECI", "RPC", "LOS", "SAR", "RSM", "GPS", "INS",
    "IMU", "LAT", "LON", "UTM", "MGRS", "CE", "LE", "CE90", "LE90", "DT", "XYZ", "RGB", "IR", "EO", "NUC", "FOV",
    "JPEG", "J2K", "MTI", "CRS", "DEM", "PRF", "HAE", "MSL", "WGS", "AP", "UE", "UL", "UR", "LR", "LL",
];

/// "TIME_FIRST_LINE_IMAGE" -> "Time first line image", keeping well-known acronyms upper case.
pub fn friendly(name: &str) -> String {
    let words: Vec<String> = name
        .split('_')
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            if ACRONYMS.contains(&w) || w.len() == 1 || w.chars().any(|c| c.is_ascii_digit()) && w.len() <= 4 {
                w.to_string()
            } else if i == 0 {
                let lower = w.to_ascii_lowercase();
                let mut c = lower.chars();
                c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
            } else {
                w.to_ascii_lowercase()
            }
        })
        .collect();
    if words.is_empty() { name.to_string() } else { words.join(" ") }
}

struct Ctx {
    /// Most recent value of each field name, for counters, lengths and conditions.
    vals: HashMap<String, String>,
    end: usize,
    truncated_loops: bool,
    steps: usize,
}

impl Ctx {
    fn int(&self, name: &str) -> Option<i64> {
        self.vals.get(name).and_then(|v| v.trim().parse::<f64>().ok()).map(|f| f as i64)
    }
}

/// Decode the TRE body (the bytes after CETAG/CEL) that `r` is positioned at.
/// Returns how many body bytes were not consumed by the definition.
pub fn decode(spec: &TreSpec, r: &mut Reader, body_end: usize) -> Result<usize, String> {
    let mut ctx = Ctx { vals: HashMap::new(), end: body_end, truncated_loops: false, steps: 0 };
    run(&spec.nodes, r, &mut ctx).map_err(|e| e.to_string())?;
    if ctx.truncated_loops {
        r.current_mut().note = Some(format!("Some {} loops were cut short at {MAX_ITERATIONS} entries.", spec.name));
    }
    Ok(body_end.saturating_sub(r.pos()))
}

fn run(nodes: &[Node], r: &mut Reader, ctx: &mut Ctx) -> Result<(), String> {
    for node in nodes {
        match node {
            Node::Field { name, label, len, ty } => {
                let n = match len {
                    Len::Fixed(n) => *n,
                    Len::Var(v) => ctx.int(v).filter(|n| *n >= 0).ok_or_else(|| format!("{name}: length field {v} is missing or invalid"))?
                        as usize,
                };
                if r.pos() + n > ctx.end {
                    return Err(format!("{name} needs {n} bytes but the extension ends first"));
                }
                let value = read_field(r, name, label, n, *ty)?;
                ctx.vals.insert(name.clone(), value);
            }
            Node::Loop { label, count, nodes } => {
                let n = match count {
                    Count::Counter(c) => ctx.int(c).ok_or_else(|| format!("loop counter {c} is missing"))?,
                    Count::Fixed(n) => *n as i64,
                    Count::Formula(f) => eval_formula(f, ctx).ok_or_else(|| format!("cannot evaluate loop formula {f}"))?,
                };
                let mut n = n.max(0) as usize;
                if n > MAX_ITERATIONS {
                    n = MAX_ITERATIONS;
                    ctx.truncated_loops = true;
                }
                if n == 0 {
                    continue;
                }
                r.begin_collapsed(format!("{label} ({n})"));
                let single = matches!(nodes.as_slice(), [Node::Field { .. }]);
                for i in 1..=n {
                    ctx.steps += 1;
                    if ctx.steps > MAX_STEPS {
                        r.end();
                        return Err("too many loop entries; the counts look corrupt".into());
                    }
                    if r.pos() >= ctx.end && !nodes.is_empty() {
                        r.end();
                        return Err(format!("{label}: data ends after {} of {n} entries", i - 1));
                    }
                    if single {
                        // Number single-field loops inline instead of a group per entry.
                        let before = r.current_mut().fields.len();
                        run(nodes, r, ctx)?;
                        if let Some(f) = r.current_mut().fields.get_mut(before) {
                            number_field(f, i);
                        }
                    } else {
                        r.begin(format!("{label} {i}"));
                        let res = run(nodes, r, ctx);
                        r.end();
                        res?;
                    }
                }
                r.end();
            }
            Node::If { cond, nodes } => {
                if eval_cond(cond, ctx) {
                    run(nodes, r, ctx)?;
                }
            }
            Node::IfRemaining { nodes } => {
                if r.pos() < ctx.end {
                    run(nodes, r, ctx)?;
                }
            }
        }
    }
    Ok(())
}

fn number_field(f: &mut Field, i: usize) {
    f.tag = format!("{}_{i}", f.tag);
    f.name = format!("{} {i}", f.name);
}

fn read_field(r: &mut Reader, name: &str, label: &str, n: usize, ty: Ty) -> Result<String, String> {
    match ty {
        Ty::Text => r.f(name, label, n).map_err(|e| e.to_string()),
        _ => r
            .custom(name, label, n, |b| {
                let v = match ty {
                    Ty::UnsignedBe if b.len() <= 8 => b.iter().fold(0u64, |acc, &x| (acc << 8) | x as u64).to_string(),
                    Ty::F32Be if b.len() == 4 => format!("{}", f32::from_be_bytes([b[0], b[1], b[2], b[3]])),
                    Ty::F64Be if b.len() == 8 => format!("{}", f64::from_be_bytes(b.try_into().unwrap())),
                    _ => String::new(),
                };
                let hex: String = b.iter().take(32).map(|x| format!("{x:02x}")).collect();
                (if v.is_empty() { hex.clone() } else { v }, Some(format!("binary 0x{hex}")))
            })
            .map_err(|e| e.to_string()),
    }
}

fn eval_cond(cond: &str, ctx: &Ctx) -> bool {
    if cond.contains(" AND ") {
        return cond.split(" AND ").all(|c| eval_cond(c, ctx));
    }
    if cond.contains(" OR ") {
        return cond.split(" OR ").any(|c| eval_cond(c, ctx));
    }
    if let Some(eq) = cond.find('=') {
        let (lhs, expected) = (&cond[..eq], &cond[eq + 1..]);
        let (var, op) = if let Some(v) = lhs.strip_suffix('!') {
            (v, "!=")
        } else if let Some(v) = lhs.strip_suffix('>') {
            (v, ">=")
        } else {
            (lhs, "=")
        };
        let Some(val) = ctx.vals.get(var) else { return false };
        // Values are stored trimmed, so compare against the trimmed expectation too
        // ("UNIAAH!=   " means "is not blank").
        let (val, expected) = (val.trim(), expected.trim());
        return match op {
            "!=" => val != expected,
            ">=" => val >= expected,
            _ => val == expected,
        };
    }
    if let Some(colon) = cond.find(':') {
        let (var, bit) = (&cond[..colon], &cond[colon + 1..]);
        let Some(v) = ctx.vals.get(var).and_then(|v| v.trim().parse::<u64>().ok()) else { return false };
        return bit.trim().parse::<u32>().ok().is_some_and(|b| b < 64 && v & (1u64 << b) != 0);
    }
    false
}

/// Evaluate a loop formula: integers, field names, + - * / and parentheses.
fn eval_formula(f: &str, ctx: &Ctx) -> Option<i64> {
    let tokens: Vec<char> = f.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { t: &tokens, i: 0, ctx };
    let v = p.expr()?;
    (p.i == tokens.len()).then_some(v)
}

struct Parser<'a> {
    t: &'a [char],
    i: usize,
    ctx: &'a Ctx,
}

impl Parser<'_> {
    fn expr(&mut self) -> Option<i64> {
        let mut v = self.term()?;
        while let Some(&c) = self.t.get(self.i) {
            match c {
                '+' => {
                    self.i += 1;
                    v = v.checked_add(self.term()?)?;
                }
                '-' => {
                    self.i += 1;
                    v = v.checked_sub(self.term()?)?;
                }
                _ => break,
            }
        }
        Some(v)
    }
    fn term(&mut self) -> Option<i64> {
        let mut v = self.atom()?;
        while let Some(&c) = self.t.get(self.i) {
            match c {
                '*' => {
                    self.i += 1;
                    v = v.checked_mul(self.atom()?)?;
                }
                '/' => {
                    self.i += 1;
                    v = v.checked_div(self.atom()?)?;
                }
                _ => break,
            }
        }
        Some(v)
    }
    fn atom(&mut self) -> Option<i64> {
        let c = *self.t.get(self.i)?;
        if c == '(' {
            self.i += 1;
            let v = self.expr()?;
            (self.t.get(self.i) == Some(&')')).then(|| self.i += 1)?;
            return Some(v);
        }
        let start = self.i;
        while self.t.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
            self.i += 1;
        }
        let word: String = self.t[start..self.i].iter().collect();
        if word.is_empty() {
            return None;
        }
        word.parse().ok().or_else(|| self.ctx.int(&word))
    }
}

/// Human titles for TREs whose definitions come from the spec file.
pub fn title(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "ACCHZB" => "Horizontal Accuracy",
        "ACCPOB" => "Positional Accuracy",
        "ACCVTB" => "Vertical Accuracy",
        "ACFTB" => "Aircraft Information",
        "AIMIDB" => "Additional Image Identification",
        "BANDSB" => "Band Information",
        "BNDPLB" => "Bounding Polygon",
        "CCINFA" => "Country Code Information",
        "CSCCGA" => "Cloud Cover Grid",
        "CSCRNA" => "Corner Footprint",
        "CSDIDA" => "Dataset Identification",
        "CSEPHA" => "Ephemeris",
        "CSEXRA" => "Exploitation Reference Data",
        "CSEXRB" => "Exploitation Reference Data (B)",
        "CSPROA" => "Processing Information",
        "CSRLSB" => "Rolling Shutter",
        "CSSFAA" => "Sensor Field Alignment",
        "CSWRPB" => "Warp Information",
        "ENGRDA" => "Engineering Data",
        "EXPLTB" => "Exploitation Related Information",
        "GEOPSB" => "Geopositioning Information",
        "GRDPSB" => "Grid Information",
        "HISTOA" => "Softcopy History",
        "ILLUMB" => "Illumination",
        "IMASDA" => "Image Support Data (Adjustable)",
        "IMRFCA" => "Image Reference Correction",
        "J2KLRA" => "JPEG 2000 Layers",
        "MAPLOB" => "Map Location",
        "MATESA" => "Mates (Related Files)",
        "MENSRB" => "SAR Mensuration",
        "MSTGTA" => "Mission Target",
        "MTIRPB" => "Moving Target Report",
        "PATCHB" => "SAR Patch Information",
        "PIAIMB" | "PIAIMC" => "Profile for Imagery Access: Image",
        "PIAPEA" => "Profile for Imagery Access: Person",
        "PIAPRC" | "PIAPRD" => "Profile for Imagery Access: Product",
        "PIATGB" => "Profile for Imagery Access: Target",
        "PIXMTA" => "Pixel Metric",
        "PIXQLA" => "Pixel Quality",
        "PRJPSB" => "Projection Parameters",
        "RSMAPA" | "RSMAPB" => "RSM Adjustable Parameters",
        "RSMDCA" | "RSMDCB" => "RSM Direct Error Covariance",
        "RSMECA" | "RSMECB" => "RSM Indirect Error Covariance",
        "RSMGGA" => "RSM Ground-to-Image Grid",
        "RSMGIA" => "RSM Ground-to-Image Grid Identification",
        "RSMIDA" => "RSM Identification",
        "RSMPCA" => "RSM Polynomial Coefficients",
        "RSMPIA" => "RSM Polynomial Identification",
        "SECURA" => "Security Markings",
        "SENSRB" => "General Electro-Optical Sensor Parameters",
        "SNSPSB" => "Sensor Parameters",
        "SOURCB" => "Source Information",
        "STREOB" => "Stereo Information",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_loads() {
        for tag in ["CSEXRA", "CSEXRB", "SENSRB", "ACCHZB", "RSMPCA", "MATESA", "BANDSB"] {
            assert!(lookup(tag).is_some(), "{tag} missing");
        }
    }

    #[test]
    fn conditions_and_formulas() {
        let mut vals = HashMap::new();
        vals.insert("A".to_string(), "Y".to_string());
        vals.insert("U".to_string(), "".to_string());
        vals.insert("M".to_string(), "5".to_string());
        vals.insert("N".to_string(), "3".to_string());
        vals.insert("V".to_string(), "02".to_string());
        let ctx = Ctx { vals, end: 0, truncated_loops: false, steps: 0 };
        assert!(eval_cond("A=Y", &ctx));
        assert!(!eval_cond("U!=   ", &ctx));
        assert!(eval_cond("M:0 AND M:2", &ctx));
        assert!(!eval_cond("M:1", &ctx));
        assert!(eval_cond("A=N OR V>=02", &ctx));
        assert_eq!(eval_formula("(N+1)*(N)/2", &ctx), Some(6));
        assert_eq!(eval_formula("N*M-1", &ctx), Some(14));
    }

    #[test]
    fn friendly_names() {
        assert_eq!(friendly("TIME_FIRST_LINE_IMAGE"), "Time first line image");
        assert_eq!(friendly("MAX_GSD"), "Max GSD");
        assert_eq!(friendly("IMAGE_UUID"), "Image UUID");
    }

    #[test]
    fn decodes_csexra() {
        let body = "EO    0000000000000000000000.12345000.300.310.300.300.310.30045.002047000100000100 045.00025.00180.0005010.0045.00 3.511 22 ";
        let mut data = format!("CSEXRA{:05}", body.len()).into_bytes();
        data.extend_from_slice(body.as_bytes());
        let g = super::super::tre::parse_tres(&data, 0);
        assert_eq!(g[0].subtitle, "Exploitation Reference Data");
        assert_eq!(g[0].find("SENSOR").unwrap().raw, "EO");
    }
}
