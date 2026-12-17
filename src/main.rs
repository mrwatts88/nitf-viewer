// Hide the console window on Windows release builds.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod nitf;
mod render;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("nitf-viewer {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("NITF Viewer {}\n\nUsage: nitf-viewer [FILE]\n\nOpens a NITF 2.0 / 2.1 or NSIF 1.0 file and shows its imagery and metadata.", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--decode-tres") {
        // Decode a raw stream of TREs (CETAG + CEL + data, back to back) from a file.
        let Some(data) = args.get(i + 1).and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("Usage: nitf-viewer --decode-tres FILE");
            std::process::exit(2);
        };
        let mut g = nitf::Group::new("TREs");
        g.groups = nitf::tre::parse_tres(&data, 0);
        let mut root = nitf::Group::new("root");
        root.groups.push(g);
        print_tres(&root);
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--dump") {
        return dump(args.get(i + 1).map(PathBuf::from));
    }
    let path = args.iter().find(|a| !a.starts_with('-')).map(PathBuf::from);

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("NITF Viewer")
        .with_inner_size([1400.0, 880.0])
        .with_min_inner_size([800.0, 500.0])
        .with_drag_and_drop(true);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("NITF Viewer", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, path)))))
}

/// `--dump FILE`: print the parsed structure and decode every image, without opening a window.
/// Handy for scripting and for checking files the GUI can't open.
fn dump(path: Option<PathBuf>) -> eframe::Result<()> {
    let Some(path) = path else {
        eprintln!("Usage: nitf-viewer --dump FILE");
        std::process::exit(2);
    };
    let f = match nitf::NitfFile::open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("{} · {} segments", f.version_label, f.segments.len());
    for s in &f.segments {
        println!(
            "- {} \"{}\": {} fields, {} TREs, data {} bytes",
            s.label(),
            s.title,
            s.header.field_count(),
            s.tre_count,
            s.data_len
        );
        if let Some(note) = &s.header.note {
            println!("    note: {note}");
        }
        print_tres(&s.header);
        if let Some(info) = &s.image {
            match nitf::image::decode(info, &f.data, 8192, 48 << 20) {
                Ok(r) => {
                    let stats = render::band_stats(&r);
                    let ranges: Vec<String> = stats.iter().map(|s| format!("{}..{} mean {:.3}", s.min, s.max, s.mean)).collect();
                    println!(
                        "    decoded {}x{} (step {}) {} bands, ranges [{}] {}",
                        r.width,
                        r.height,
                        r.step,
                        r.nbands,
                        ranges.join(", "),
                        r.notes.join("; ")
                    );
                }
                Err(e) => println!("    decode failed: {e}"),
            }
        }
    }
    for w in &f.warnings {
        println!("warning: {w}");
    }
    Ok(())
}

fn print_tres(g: &nitf::Group) {
    for sub in &g.groups {
        if sub.title.starts_with("TREs") {
            for t in &sub.groups {
                println!(
                    "    TRE {} ({}): {} fields{}",
                    t.title,
                    if t.subtitle.is_empty() { "no definition" } else { &t.subtitle },
                    t.field_count(),
                    t.note.as_ref().map(|n| format!(" — {n}")).unwrap_or_default()
                );
                if std::env::var_os("NITF_DUMP_FIELDS").is_some() {
                    print_fields(t);
                }
            }
        } else {
            print_tres(sub);
        }
    }
}

fn print_fields(g: &nitf::Group) {
    for f in &g.fields {
        println!("      {}={}", f.tag, f.raw);
    }
    for s in &g.groups {
        print_fields(s);
    }
}
