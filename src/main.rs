// Hide the console window on Windows release builds.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod nitf;
mod render;

use std::path::PathBuf;

/// println! that exits quietly when stdout is closed (e.g. piped into `head`) instead of panicking.
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        if writeln!(std::io::stdout(), $($t)*).is_err() {
            std::process::exit(0);
        }
    }};
}

const HELP: &str = "\
View NITF 2.0 / 2.1 and NSIF 1.0 imagery and metadata.

Usage:
  nitf-viewer [FILE]               Open the viewer, optionally with FILE loaded
  nitf-viewer --dump FILE          Print FILE's segments, TREs and an image decode check, then exit
  nitf-viewer --decode-tres FILE   Decode a raw stream of TREs (tag, length, data, ...) and exit

Options:
  -h, --help       Show this help
  -V, --version    Show the version

Environment:
  NITF_DUMP_FIELDS=1   With --dump or --decode-tres, also print every decoded TRE field

In the viewer, press ? for keyboard and mouse shortcuts.";

enum Command {
    Gui(Option<PathBuf>),
    Dump(PathBuf),
    DecodeTres(PathBuf),
    Help,
    Version,
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut file = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--dump" | "--decode-tres" => {
                let Some(path) = it.next() else { return Err(format!("{a} needs a FILE")) };
                let path = PathBuf::from(path);
                return Ok(if a == "--dump" { Command::Dump(path) } else { Command::DecodeTres(path) });
            }
            // macOS may pass a process serial number when the app is launched from Finder.
            s if s.starts_with("-psn_") => {}
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if file.is_none() => file = Some(PathBuf::from(s)),
            s => return Err(format!("unexpected extra argument {s}; only one FILE can be opened")),
        }
    }
    Ok(Command::Gui(file))
}

/// Release builds on Windows have no console of their own; borrow the terminal's so
/// command-line output is visible.
#[cfg(windows)]
fn attach_console() {
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: AttachConsole has no preconditions; failure (no parent console) is harmless.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            attach_console();
            eprintln!("nitf-viewer: {e}\n\nRun nitf-viewer --help for usage.");
            std::process::exit(2);
        }
    };
    let path = match command {
        Command::Gui(path) => path,
        other => {
            attach_console();
            match other {
                Command::Help => out!("NITF Viewer {}\n{HELP}", env!("CARGO_PKG_VERSION")),
                Command::Version => out!("nitf-viewer {}", env!("CARGO_PKG_VERSION")),
                Command::Dump(p) => return dump(Some(p)),
                Command::DecodeTres(p) => decode_tres(&p),
                Command::Gui(_) => unreachable!(),
            }
            return Ok(());
        }
    };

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

/// `--decode-tres FILE`: decode a raw stream of TREs (CETAG + CEL + data, back to back).
fn decode_tres(path: &std::path::Path) {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("nitf-viewer: cannot read {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let mut g = nitf::Group::new("TREs");
    g.groups = nitf::tre::parse_tres(&data, 0);
    let mut root = nitf::Group::new("root");
    root.groups.push(g);
    print_tres(&root);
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
    out!("{} · {} segments", f.version_label, f.segments.len());
    for s in &f.segments {
        out!(
            "- {} \"{}\": {} fields, {} TREs, data {} bytes",
            s.label(),
            s.title,
            s.header.field_count(),
            s.tre_count,
            s.data_len
        );
        if let Some(note) = &s.header.note {
            out!("    note: {note}");
        }
        print_tres(&s.header);
        if let Some(info) = &s.image {
            match nitf::image::decode(info, &f.data, 8192, 48 << 20) {
                Ok(r) => {
                    let stats = render::band_stats(&r);
                    let ranges: Vec<String> = stats.iter().map(|s| format!("{}..{} mean {:.3}", s.min, s.max, s.mean)).collect();
                    out!(
                        "    decoded {}x{} (step {}) {} bands, ranges [{}] {}",
                        r.width,
                        r.height,
                        r.step,
                        r.nbands,
                        ranges.join(", "),
                        r.notes.join("; ")
                    );
                }
                Err(e) => out!("    decode failed: {e}"),
            }
        }
    }
    for w in &f.warnings {
        out!("warning: {w}");
    }
    Ok(())
}

fn print_tres(g: &nitf::Group) {
    for sub in &g.groups {
        if sub.title.starts_with("TREs") {
            for t in &sub.groups {
                out!(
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
        out!("      {}={}", f.tag, f.raw);
    }
    for s in &g.groups {
        print_fields(s);
    }
}
