// Hide the console window on Windows release builds.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;
mod export;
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
  nitf-viewer [FILE]                    Open the viewer, optionally with FILE loaded
  nitf-viewer --json FILE               Print FILE's full structure as JSON: segments, every
                                        header field, decoded TREs, image facts, warnings
  nitf-viewer --render FILE [OPTIONS]   Render an image segment to PNG, as the viewer shows it
  nitf-viewer --dump FILE               Print a short human-readable summary and decode check
  nitf-viewer --decode-tres FILE        Decode a raw stream of TREs (tag, length, data, ...)

Render options:
  -o, --output PATH      PNG to write (default: <file name>_image<N>.png in the current folder)
  --image N              Which image segment, counting from 1 (default: 1)
  --bands R,G,B | N      Bands to show, counting from 1: three for color, one for grayscale
  --stretch MODE         auto (2-98%), minmax, or full (the bit depth's range)
  --gamma G              Gamma, e.g. 1.5 to brighten mid-tones (default: 1)
  --invert               Invert the output
  --no-lut               Ignore the file's lookup tables
  --max-size PX          Longest side of the output; larger images are downsampled (default: 8192)

Options:
  -h, --help       Show this help
  -V, --version    Show the version

Environment:
  NITF_DUMP_FIELDS=1   With --dump or --decode-tres, also print every decoded TRE field

Exit status: 0 on success, 1 if the file can't be read or rendered, 2 for usage errors.
In the viewer, press ? for keyboard and mouse shortcuts.";

enum Command {
    Gui(Option<PathBuf>),
    Json(PathBuf),
    Render(PathBuf, Option<PathBuf>, export::RenderOpts),
    Dump(PathBuf),
    DecodeTres(PathBuf),
    Help,
    Version,
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut mode: Option<&str> = None;
    let mut file = None;
    let mut output = None;
    let mut opts = export::RenderOpts::default();
    let mut render_only = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or_else(|| format!("{name} needs a value"));
        match a.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--json" | "--render" | "--dump" | "--decode-tres" => {
                if let Some(m) = mode {
                    return Err(format!("{a} cannot be combined with {m}"));
                }
                mode = Some(a.as_str());
            }
            "-o" | "--output" => output = Some(PathBuf::from(value(a)?)),
            "--image" => {
                let v = value(a)?;
                opts.image = Some(v.parse().map_err(|_| format!("--image expects a number, got {v}"))?);
                render_only.push(a.clone());
            }
            "--bands" => {
                let v = value(a)?;
                let bands = v
                    .split(',')
                    .map(|b| b.trim().parse::<usize>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| format!("--bands expects numbers like 3,2,1 or 4, got {v}"))?;
                opts.bands = Some(bands);
                render_only.push(a.clone());
            }
            "--stretch" => {
                let v = value(a)?;
                opts.stretch = Some(match v.as_str() {
                    "auto" => render::Stretch::Auto,
                    "minmax" => render::Stretch::MinMax,
                    "full" => render::Stretch::BitDepth,
                    _ => return Err(format!("--stretch expects auto, minmax or full, got {v}")),
                });
                render_only.push(a.clone());
            }
            "--gamma" => {
                let v = value(a)?;
                let g: f32 = v.parse().map_err(|_| format!("--gamma expects a number, got {v}"))?;
                if !(0.05..=10.0).contains(&g) {
                    return Err("--gamma must be between 0.05 and 10".into());
                }
                opts.gamma = Some(g);
                render_only.push(a.clone());
            }
            "--max-size" => {
                let v = value(a)?;
                opts.max_size = Some(v.parse().map_err(|_| format!("--max-size expects a number of pixels, got {v}"))?);
                render_only.push(a.clone());
            }
            "--invert" => {
                opts.invert = true;
                render_only.push(a.clone());
            }
            "--no-lut" => {
                opts.no_lut = true;
                render_only.push(a.clone());
            }
            // macOS may pass a process serial number when the app is launched from Finder.
            s if s.starts_with("-psn_") => {}
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if file.is_none() => file = Some(PathBuf::from(s)),
            s => return Err(format!("unexpected extra argument {s}; only one FILE can be given")),
        }
    }
    if mode != Some("--render") {
        if let Some(o) = render_only.first() {
            return Err(format!("{o} only applies to --render"));
        }
        if output.is_some() {
            return Err("--output only applies to --render".into());
        }
    }
    let need_file = |m: &str| file.clone().ok_or_else(|| format!("{m} needs a FILE"));
    Ok(match mode {
        None => Command::Gui(file),
        Some("--json") => Command::Json(need_file("--json")?),
        Some("--render") => Command::Render(need_file("--render")?, output, opts),
        Some("--dump") => Command::Dump(need_file("--dump")?),
        Some(_) => Command::DecodeTres(need_file("--decode-tres")?),
    })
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
                Command::Json(p) => json_mode(&p),
                Command::Render(p, out, opts) => render_mode(&p, out, &opts),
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

fn open_or_exit(path: &std::path::Path) -> nitf::NitfFile {
    nitf::NitfFile::open(path).unwrap_or_else(|e| {
        eprintln!("nitf-viewer: {}: {e}", path.display());
        std::process::exit(1);
    })
}

/// `--json FILE`
fn json_mode(path: &std::path::Path) {
    let f = open_or_exit(path);
    let text = serde_json::to_string_pretty(&export::file_to_json(&f)).expect("JSON serialization");
    out!("{text}");
}

/// `--render FILE [-o OUT] [options]`
fn render_mode(path: &std::path::Path, output: Option<PathBuf>, opts: &export::RenderOpts) {
    let f = open_or_exit(path);
    let r = export::render_file(&f, opts).unwrap_or_else(|e| {
        eprintln!("nitf-viewer: {}: {e}", path.display());
        std::process::exit(1);
    });
    let output = output.unwrap_or_else(|| {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
        PathBuf::from(format!("{stem}_image{}.png", opts.image.unwrap_or(1)))
    });
    if let Err(e) = export::write_png(&output, &r.image) {
        eprintln!("nitf-viewer: {e}");
        std::process::exit(1);
    }
    let scale = if r.step == 1 { "full resolution".to_string() } else { format!("1/{} of {}×{}", r.step, r.source_size.0, r.source_size.1) };
    out!("Wrote {} ({}×{}, {scale})", output.display(), r.image.width(), r.image.height());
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
