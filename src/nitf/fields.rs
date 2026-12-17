//! Code tables and human-friendly formatting for NITF field values.

use super::model::Kind;

pub type Table = &'static [(&'static str, &'static str)];

pub const CLAS: Table = &[
    ("U", "Unclassified"),
    ("R", "Restricted"),
    ("C", "Confidential"),
    ("S", "Secret"),
    ("T", "Top Secret"),
];

pub const DCTP: Table = &[
    ("DD", "Declassify on date"),
    ("DE", "Declassify on event"),
    ("GD", "Downgrade on date"),
    ("GE", "Downgrade on event"),
    ("O", "OADR"),
    ("X", "Exempt from declassification"),
];

pub const DG: Table = &[("S", "Secret"), ("C", "Confidential"), ("R", "Restricted")];

pub const CATP: Table = &[("O", "Original"), ("D", "Derivative"), ("M", "Multiple")];

pub const ENCRYP: Table = &[("0", "Not encrypted"), ("1", "Encrypted")];

pub const PVTYPE: Table = &[
    ("INT", "Unsigned integer"),
    ("SI", "Signed integer"),
    ("R", "Real (floating point)"),
    ("C", "Complex"),
    ("B", "Bi-level"),
];

pub const IREP: Table = &[
    ("MONO", "Monochrome"),
    ("RGB", "Red / Green / Blue"),
    ("RGB/LUT", "RGB via lookup table"),
    ("MULTI", "Multiband"),
    ("NODISPLY", "Not intended for display"),
    ("NVECTOR", "Cartesian vectors"),
    ("POLAR", "Polar vectors"),
    ("VPH", "SAR video phase history"),
    ("YCbCr601", "YCbCr (ITU-R BT.601)"),
];

pub const ICAT: Table = &[
    ("VIS", "Visible imagery"),
    ("SL", "Side-looking radar"),
    ("TI", "Thermal infrared"),
    ("FL", "Forward-looking infrared"),
    ("RD", "Radar"),
    ("EO", "Electro-optical"),
    ("OP", "Optical"),
    ("HR", "High-resolution radar"),
    ("HS", "Hyperspectral"),
    ("CP", "Color frame photography"),
    ("BP", "Black/white frame photography"),
    ("SARIQ", "SAR in-phase / quadrature"),
    ("SAR", "Synthetic aperture radar"),
    ("IR", "Infrared"),
    ("MS", "Multispectral"),
    ("FP", "Fingerprints"),
    ("MRI", "Magnetic resonance imagery"),
    ("XRAY", "X-ray"),
    ("CAT", "CAT scan"),
    ("VD", "Video"),
    ("BARO", "Barometric pressure"),
    ("CURRENT", "Water current"),
    ("DEPTH", "Water depth"),
    ("MAP", "Raster map"),
    ("PAT", "Color patch"),
    ("LEG", "Legend"),
    ("DTEM", "Elevation model"),
    ("MATR", "Matrix data"),
    ("LOCG", "Location grid"),
    ("WIND", "Wind"),
];

pub const IC: Table = &[
    ("NC", "Uncompressed"),
    ("NM", "Uncompressed (masked)"),
    ("C1", "Bi-level (CCITT T.4)"),
    ("C3", "JPEG"),
    ("C4", "Vector quantization"),
    ("C5", "Lossless JPEG"),
    ("C6", "Reserved"),
    ("C7", "Complex SAR compression"),
    ("C8", "JPEG 2000"),
    ("I1", "Downsampled JPEG"),
    ("M1", "Bi-level (masked)"),
    ("M3", "JPEG (masked)"),
    ("M4", "Vector quantization (masked)"),
    ("M5", "Lossless JPEG (masked)"),
    ("M8", "JPEG 2000 (masked)"),
];

pub const IMODE: Table = &[
    ("B", "Band interleaved by block"),
    ("P", "Band interleaved by pixel"),
    ("R", "Band interleaved by row"),
    ("S", "Band sequential"),
];

pub const ICORDS_21: Table = &[
    ("U", "UTM (MGRS)"),
    ("G", "Geographic (degrees-minutes-seconds)"),
    ("N", "UTM, northern hemisphere"),
    ("S", "UTM, southern hemisphere"),
    ("D", "Decimal degrees"),
];

pub const ICORDS_20: Table = &[
    ("U", "UTM"),
    ("G", "Geographic (degrees-minutes-seconds)"),
    ("C", "Geocentric"),
    ("N", "None"),
];

pub const PJUST: Table = &[("R", "Right-justified"), ("L", "Left-justified")];

pub const IREPBAND: Table = &[
    ("R", "Red"),
    ("G", "Green"),
    ("B", "Blue"),
    ("M", "Monochrome"),
    ("LU", "Lookup table"),
    ("Y", "Luminance (Y)"),
    ("Cb", "Chroma blue (Cb)"),
    ("Cr", "Chroma red (Cr)"),
];

pub const IFC: Table = &[("N", "None")];

pub const TXTFMT: Table = &[
    ("STA", "Standard ASCII"),
    ("UT1", "Extended character set"),
    ("U8S", "UTF-8"),
    ("MTF", "USMTF message"),
];

pub const SFMT: Table = &[("C", "Computer Graphics Metafile (CGM)")];

pub const STYPE_20: Table = &[("B", "Bit-mapped"), ("C", "CGM"), ("O", "Object")];

pub fn lookup(table: Table, code: &str) -> Option<&'static str> {
    let code = code.trim();
    table.iter().find(|(k, _)| *k == code).map(|(_, v)| *v)
}

/// Produce a friendly rendering of `raw` according to `kind`; `None` when the raw value
/// is already as readable as it gets.
pub fn prettify(kind: Kind, raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    match kind {
        Kind::Text | Kind::Rgb => None,
        Kind::Int => {
            let n: i64 = t.parse().ok()?;
            let s = group_thousands(n);
            (s != t).then_some(s)
        }
        Kind::Bytes => {
            let n: u64 = t.parse().ok()?;
            Some(human_bytes(n))
        }
        Kind::Date14 => date14(t),
        Kind::Date8 => date8(t),
        Kind::Classification | Kind::Enum(_) => {
            let table = if let Kind::Enum(tb) = kind { tb } else { CLAS };
            lookup(table, t).map(|v| format!("{v} ({t})"))
        }
        Kind::Location => {
            if t.len() == 10 && t.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
                let r: i64 = t[..5].parse().ok()?;
                let c: i64 = t[5..].parse().ok()?;
                Some(format!("row {r}, column {c}"))
            } else {
                None
            }
        }
        Kind::Geolo => None,
    }
}

pub fn group_thousands(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{} bytes", group_thousands(n as i64));
    }
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    format!("{v:.1} {} ({} bytes)", UNITS[u], group_thousands(n as i64))
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// CCYYMMDDhhmmss, allowing '-' for unknown trailing parts.
fn date14(t: &str) -> Option<String> {
    if t.len() != 14 || !t.is_ascii() || t.as_bytes()[8] == b'Z' {
        return date_20(t);
    }
    let date = date8(&t[..8])?;
    let (h, m, s) = (&t[8..10], &t[10..12], &t[12..14]);
    if [h, m, s].iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())) {
        Some(format!("{date}  {h}:{m}:{s} UTC"))
    } else {
        Some(date)
    }
}

fn date8(t: &str) -> Option<String> {
    if t.len() != 8 || !t[..4].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y = &t[..4];
    let mo: usize = t[4..6].parse().ok().filter(|m| (1..=12).contains(m)).unwrap_or(0);
    let d = &t[6..8];
    if mo == 0 {
        return Some(y.to_string());
    }
    if !d.bytes().all(|b| b.is_ascii_digit()) {
        return Some(format!("{} {y}", MONTHS[mo - 1]));
    }
    Some(format!("{} {} {y}", d.trim_start_matches('0'), MONTHS[mo - 1]))
}

/// NITF 2.0 dates: DDhhmmssZMONYY.
fn date_20(t: &str) -> Option<String> {
    if t.len() != 14 || !t.is_ascii() || &t[8..9] != "Z" {
        return None;
    }
    let mon = &t[9..12];
    let yy: u32 = t[12..14].parse().ok()?;
    let year = if yy >= 70 { 1900 + yy } else { 2000 + yy };
    Some(format!(
        "{} {} {year}  {}:{}:{} UTC",
        t[..2].trim_start_matches('0'),
        title_case(mon),
        &t[2..4],
        &t[4..6],
        &t[6..8]
    ))
}

fn title_case(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut c = lower.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// Parse IGEOLO into four (lat, lon) corners for geographic or decimal coordinates.
pub fn parse_igeolo(icords: char, s: &str) -> Option<[(f64, f64); 4]> {
    if s.len() != 60 || !s.is_ascii() {
        return None;
    }
    let mut out = [(0.0, 0.0); 4];
    for (i, corner) in out.iter_mut().enumerate() {
        let c = &s[i * 15..i * 15 + 15];
        *corner = match icords {
            'G' => (dms(&c[..7], 2)?, dms(&c[7..], 3)?),
            'D' => (c[..7].trim().parse().ok()?, c[7..].trim().parse().ok()?),
            _ => return None,
        };
    }
    Some(out)
}

/// ddmmssH / dddmmssH
fn dms(s: &str, deg_digits: usize) -> Option<f64> {
    let d: f64 = s[..deg_digits].parse().ok()?;
    let m: f64 = s[deg_digits..deg_digits + 2].parse().ok()?;
    let sec: f64 = s[deg_digits + 2..deg_digits + 4].parse().ok()?;
    let v = d + m / 60.0 + sec / 3600.0;
    match s.as_bytes()[deg_digits + 4] {
        b'N' | b'E' | b'n' | b'e' => Some(v),
        b'S' | b'W' | b's' | b'w' => Some(-v),
        _ => None,
    }
}

pub fn format_latlon(lat: f64, lon: f64) -> String {
    format!(
        "{:.5}° {}, {:.5}° {}",
        lat.abs(),
        if lat >= 0.0 { 'N' } else { 'S' },
        lon.abs(),
        if lon >= 0.0 { 'E' } else { 'W' }
    )
}

/// A printable preview of arbitrary bytes: text if it looks like text, else a hex dump.
pub fn preview_bytes(data: &[u8], limit: usize) -> String {
    let shown = &data[..data.len().min(limit)];
    let printable = shown
        .iter()
        .filter(|&&b| b == b'\n' || b == b'\r' || b == b'\t' || (0x20..0x7f).contains(&b))
        .count();
    let mut s = if !shown.is_empty() && printable * 100 / shown.len() >= 95 {
        String::from_utf8_lossy(shown).into_owned()
    } else {
        hex_dump(shown)
    };
    if data.len() > limit {
        s.push_str(&format!("\n… {} more bytes", data.len() - limit));
    }
    s
}

pub fn hex_dump(data: &[u8]) -> String {
    let mut out = String::new();
    for (i, chunk) in data.chunks(16).enumerate() {
        out.push_str(&format!("{:06x}  ", i * 16));
        for j in 0..16 {
            match chunk.get(j) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if j == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &b in chunk {
            out.push(if (0x20..0x7f).contains(&b) { b as char } else { '·' });
        }
        out.push('\n');
    }
    out.pop();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date14("20240305123456").unwrap(), "5 Mar 2024  12:34:56 UTC");
        assert_eq!(date14("2024----------").unwrap(), "2024");
        assert_eq!(date14("05123456ZMAR97").unwrap(), "5 Mar 1997  12:34:56 UTC");
    }

    #[test]
    fn geolo() {
        let g = "321030N1171530W321030N1171000W320000N1171000W320000N1171530W";
        let c = parse_igeolo('G', g).unwrap();
        assert!((c[0].0 - 32.175).abs() < 1e-9);
        assert!((c[0].1 + 117.25833333).abs() < 1e-6);
        let d = "+32.123-117.123+32.123-117.000+32.000-117.000+32.000-117.123";
        let c = parse_igeolo('D', d).unwrap();
        assert_eq!(c[1], (32.123, -117.0));
    }

    #[test]
    fn numbers() {
        assert_eq!(group_thousands(1234567), "1,234,567");
        assert_eq!(prettify(Kind::Int, "00000512").unwrap(), "512");
        assert_eq!(prettify(Kind::Int, "512"), None);
    }
}
