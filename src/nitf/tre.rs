//! Tagged Record Extensions (TREs): splitting extension areas into records and decoding
//! the common ones into named fields.

use super::fields::{preview_bytes, Table};
use super::model::{Group, Kind};
use super::reader::Reader;

enum Item {
    F(&'static str, &'static str, usize),
    E(&'static str, &'static str, usize, Table),
    /// A fixed number of repetitions of the inner items.
    Repeat(&'static str, usize, &'static [Item]),
}
use Item::*;

struct Def {
    tag: &'static str,
    name: &'static str,
    items: &'static [Item],
}

const SUCCESS: Table = &[("1", "Valid"), ("0", "Not valid")];

const COEFFS: &[Item] = &[F("COEF", "Coefficient", 12)];

static DEFS: &[Def] = &[
    Def {
        tag: "BLOCKA",
        name: "Image Block Information",
        items: &[
            F("BLOCK_INSTANCE", "Block number", 2),
            F("N_GRAY", "Gray fill pixels", 5),
            F("L_LINES", "Rows in block", 5),
            F("LAYOVER_ANGLE", "Layover angle", 3),
            F("SHADOW_ANGLE", "Shadow angle", 3),
            F("RESERVED-001", "Reserved", 16),
            F("FRLC_LOC", "First row, last column location", 21),
            F("LRLC_LOC", "Last row, last column location", 21),
            F("LRFC_LOC", "Last row, first column location", 21),
            F("FRFC_LOC", "First row, first column location", 21),
            F("RESERVED-002", "Reserved", 5),
        ],
    },
    Def {
        tag: "GEOLOB",
        name: "Local Geographic Coordinate System",
        items: &[
            F("ARV", "Longitude density (pixels / 360°)", 9),
            F("BRV", "Latitude density (pixels / 360°)", 9),
            F("LSO", "Longitude of origin", 15),
            F("PSO", "Latitude of origin", 15),
        ],
    },
    Def {
        tag: "ICHIPB",
        name: "Image Chip Support Data",
        items: &[
            E("XFRM_FLAG", "Non-linear transform", 2, &[("00", "None"), ("01", "Present")]),
            F("SCALE_FACTOR", "Scale factor", 10),
            E("ANAMRPH_CORR", "Anamorphic correction", 2, &[("00", "None"), ("01", "Applied")]),
            F("SCANBLK_NUM", "Scan block number", 2),
            F("OP_ROW_11", "Output row, corner 1,1", 12),
            F("OP_COL_11", "Output column, corner 1,1", 12),
            F("OP_ROW_12", "Output row, corner 1,2", 12),
            F("OP_COL_12", "Output column, corner 1,2", 12),
            F("OP_ROW_21", "Output row, corner 2,1", 12),
            F("OP_COL_21", "Output column, corner 2,1", 12),
            F("OP_ROW_22", "Output row, corner 2,2", 12),
            F("OP_COL_22", "Output column, corner 2,2", 12),
            F("FI_ROW_11", "Full-image row, corner 1,1", 12),
            F("FI_COL_11", "Full-image column, corner 1,1", 12),
            F("FI_ROW_12", "Full-image row, corner 1,2", 12),
            F("FI_COL_12", "Full-image column, corner 1,2", 12),
            F("FI_ROW_21", "Full-image row, corner 2,1", 12),
            F("FI_COL_21", "Full-image column, corner 2,1", 12),
            F("FI_ROW_22", "Full-image row, corner 2,2", 12),
            F("FI_COL_22", "Full-image column, corner 2,2", 12),
            F("FI_ROW", "Full-image rows", 8),
            F("FI_COL", "Full-image columns", 8),
        ],
    },
    Def {
        tag: "STDIDC",
        name: "Standard ID",
        items: &[
            F("ACQUISITION_DATE", "Acquisition date", 14),
            F("MISSION", "Mission", 14),
            F("PASS", "Pass", 2),
            F("OP_NUM", "Operation number", 3),
            F("START_SEGMENT", "Start segment", 2),
            F("REPRO_NUM", "Reprocess number", 2),
            F("REPLAY_REGEN", "Replay / regeneration", 3),
            F("BLANK_FILL", "Blank fill", 1),
            F("START_COLUMN", "Start column", 3),
            F("START_ROW", "Start row", 5),
            F("END_SEGMENT", "End segment", 2),
            F("END_COLUMN", "End column", 3),
            F("END_ROW", "End row", 5),
            F("COUNTRY", "Country code", 2),
            F("WAC", "World Aeronautical Chart", 4),
            F("LOCATION", "Location", 11),
            F("RESERVED-001", "Reserved", 5),
            F("RESERVED-002", "Reserved", 8),
        ],
    },
    Def {
        tag: "USE00A",
        name: "Exploitation Usability",
        items: &[
            F("ANGLE_TO_NORTH", "Angle to north (°)", 3),
            F("MEAN_GSD", "Mean ground sample distance (in)", 5),
            F("RESERVED-001", "Reserved", 1),
            F("DYNAMIC_RANGE", "Dynamic range", 5),
            F("RESERVED-002", "Reserved", 3),
            F("RESERVED-003", "Reserved", 1),
            F("RESERVED-004", "Reserved", 3),
            F("OBL_ANG", "Obliquity angle (°)", 5),
            F("ROLL_ANG", "Roll angle (°)", 6),
            F("RESERVED-005", "Reserved", 12),
            F("RESERVED-006", "Reserved", 15),
            F("RESERVED-007", "Reserved", 4),
            F("RESERVED-008", "Reserved", 1),
            F("RESERVED-009", "Reserved", 3),
            F("RESERVED-010", "Reserved", 1),
            F("RESERVED-011", "Reserved", 1),
            F("N_REF", "Reference number", 2),
            F("REV_NUM", "Revolution number", 5),
            F("N_SEG", "Segment number", 3),
            F("MAX_LP_SEG", "Max lines per segment", 6),
            F("RESERVED-012", "Reserved", 6),
            F("RESERVED-013", "Reserved", 6),
            F("SUN_EL", "Sun elevation (°)", 5),
            F("SUN_AZ", "Sun azimuth (°)", 5),
        ],
    },
    Def {
        tag: "RPC00B",
        name: "Rational Polynomial Coefficients",
        items: RPC_ITEMS,
    },
    Def {
        tag: "RPC00A",
        name: "Rational Polynomial Coefficients (A)",
        items: RPC_ITEMS,
    },
];

const RPC_ITEMS: &[Item] = &[
    E("SUCCESS", "Success", 1, SUCCESS),
    F("ERR_BIAS", "Error, bias (m)", 7),
    F("ERR_RAND", "Error, random (m)", 7),
    F("LINE_OFF", "Line offset", 6),
    F("SAMP_OFF", "Sample offset", 5),
    F("LAT_OFF", "Latitude offset", 8),
    F("LONG_OFF", "Longitude offset", 9),
    F("HEIGHT_OFF", "Height offset", 5),
    F("LINE_SCALE", "Line scale", 6),
    F("SAMP_SCALE", "Sample scale", 5),
    F("LAT_SCALE", "Latitude scale", 8),
    F("LONG_SCALE", "Longitude scale", 9),
    F("HEIGHT_SCALE", "Height scale", 5),
    Repeat("Line numerator coefficients", 20, COEFFS),
    Repeat("Line denominator coefficients", 20, COEFFS),
    Repeat("Sample numerator coefficients", 20, COEFFS),
    Repeat("Sample denominator coefficients", 20, COEFFS),
];

fn def_len(items: &[Item]) -> usize {
    items
        .iter()
        .map(|i| match i {
            F(_, _, n) | E(_, _, n, _) => *n,
            Repeat(_, count, inner) => count * def_len(inner),
        })
        .sum()
}

fn read_items(r: &mut Reader, items: &[Item]) -> super::reader::Result<()> {
    for item in items {
        match item {
            F(tag, name, n) => {
                r.f(tag, name, *n)?;
            }
            E(tag, name, n, t) => {
                r.fk(tag, name, *n, Kind::Enum(t))?;
            }
            Repeat(title, count, inner) => {
                r.begin_collapsed(format!("{title} ({count})"));
                for i in 0..*count {
                    // Number single-field repeats inline instead of nesting a group per entry.
                    if inner.len() == 1 {
                        if let F(tag, name, n) = inner[0] {
                            r.f(&format!("{tag}_{}", i + 1), &format!("{name} {}", i + 1), n)?;
                            continue;
                        }
                    }
                    r.begin(format!("{} {}", title, i + 1));
                    read_items(r, inner)?;
                    r.end();
                }
                r.end();
            }
        }
    }
    Ok(())
}

/// Split an extension area (UDHD/XHD/UDID/IXSHD/DES data) into decoded TRE groups.
pub fn parse_tres(data: &[u8], base: u64) -> Vec<Group> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        if data.len() - pos < 11 {
            let mut g = Group::new("Trailing bytes");
            g.note = Some(preview_bytes(&data[pos..], 256));
            out.push(g);
            break;
        }
        let tag = String::from_utf8_lossy(&data[pos..pos + 6]).trim().to_string();
        let len_str = String::from_utf8_lossy(&data[pos + 6..pos + 11]).to_string();
        let Ok(len) = len_str.trim().parse::<usize>() else {
            let mut g = Group::new("Unreadable extension");
            g.note = Some(format!(
                "Expected a 5-digit length after tag \"{tag}\" but found \"{len_str}\".\n\n{}",
                preview_bytes(&data[pos..], 256)
            ));
            out.push(g);
            break;
        };
        let end = (pos + 11 + len).min(data.len());
        let body = &data[pos + 11..end];
        out.push(parse_one(&tag, &data[pos..end], body.len() < len, base + pos as u64));
        pos = end;
    }
    out
}

fn parse_one(tag: &str, rec: &[u8], truncated: bool, base: u64) -> Group {
    let def = DEFS.iter().find(|d| d.tag == tag);
    let mut r = Reader::new(rec, base, tag);
    let _ = r.f("CETAG", "Extension tag", 6);
    let _ = r.num("CEL", "Data length", 5);
    let body_len = rec.len() - 11;
    let mut note = None;

    let spec = super::tre_spec::lookup(tag);
    match def {
        Some(d) if def_len(d.items) == body_len => {
            if let Err(e) = read_items(&mut r, d.items) {
                note = Some(format!("Decoding stopped: {e}"));
            }
        }
        _ if spec.is_some() => {
            match super::tre_spec::decode(spec.unwrap(), &mut r, rec.len()) {
                Ok(0) => {}
                Ok(n) => {
                    note = Some(format!("{n} byte(s) at the end are not covered by the {tag} definition."));
                    let _ = r.blob("(extra)", "Trailing bytes", n);
                }
                Err(e) => {
                    note = Some(format!("Decoding stopped: {e}. The full record is shown raw below."));
                    let mut raw = Reader::new(rec, base, "raw");
                    let _ = raw.bytes(11);
                    let _ = raw.blob("CEDATA", "Data (raw)", body_len);
                    let g = raw.finish(None);
                    r.current_mut().fields.extend(g.fields);
                }
            }
        }
        Some(d) => {
            note = Some(format!(
                "Expected {} bytes of {} data, found {body_len}; showing raw bytes.",
                def_len(d.items),
                d.tag
            ));
            let _ = r.blob("CEDATA", "Data", body_len);
        }
        None => {
            let _ = r.blob("CEDATA", "Data", body_len);
        }
    }
    if truncated {
        note = Some("This extension runs past the end of its container.".into());
    }
    let note_from_decoder = r.current_mut().note.take();
    let mut g = r.finish(None);
    if note.is_none() {
        note = note_from_decoder;
    }
    g.subtitle = def
        .map(|d| d.name.to_string())
        .or_else(|| super::tre_spec::title(tag).map(str::to_string))
        .unwrap_or_default();
    g.note = note;
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_lengths() {
        let want = [
            ("BLOCKA", 123),
            ("GEOLOB", 48),
            ("ICHIPB", 224),
            ("STDIDC", 89),
            ("USE00A", 107),
            ("RPC00B", 1041),
        ];
        for (tag, n) in want {
            let d = DEFS.iter().find(|d| d.tag == tag).unwrap();
            assert_eq!(def_len(d.items), n, "{tag}");
        }
    }

    #[test]
    fn splits_records() {
        let mut data = b"GEOLOB00048".to_vec();
        data.extend_from_slice(b"000360000000360000+000.000000000+00.000000000000");
        data.extend_from_slice(b"FOOBAR00003abc");
        let g = parse_tres(&data, 0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].subtitle, "Local Geographic Coordinate System");
        assert_eq!(g[0].find("ARV").unwrap().raw, "000360000");
        assert_eq!(g[1].title, "FOOBAR");
    }
}
