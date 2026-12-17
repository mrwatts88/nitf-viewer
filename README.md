# NITF Viewer

[![Build & Release](https://github.com/mrwatts88/nitf-viewer/actions/workflows/release.yml/badge.svg)](https://github.com/mrwatts88/nitf-viewer/actions/workflows/release.yml)
[![Latest release](https://img.shields.io/github/v/release/mrwatts88/nitf-viewer)](https://github.com/mrwatts88/nitf-viewer/releases/latest)

A fast, native desktop viewer for **NITF 2.0 / 2.1** and **NSIF 1.0** files. It shows the imagery
and every header field together. The fields are organized into sections, not dumped as a wall of text.

![NITF Viewer showing a terrain image, display controls and decoded metadata](docs/screenshot.png)

## Download

**[Get the latest release →](https://github.com/mrwatts88/nitf-viewer/releases/latest)**

| Platform | File | Notes |
|---|---|---|
| macOS (Apple silicon + Intel) | `NITF-Viewer-<ver>-macos.dmg` | Drag to Applications. The app isn't notarized, so the first launch needs right-click → **Open**. |
| Windows 10/11 (x64) | `NITF-Viewer-<ver>-windows-x64.exe` | Single file, no installer. SmartScreen may ask you to click **More info → Run anyway**. |
| Linux (x64) | `NITF-Viewer-<ver>-linux-x64.tar.gz` | Single binary plus a `.desktop` file and icon. Runs on X11 and Wayland. |

## Features

- **Imagery**: pan, zoom and fit, with a readout of raw band values and approximate lat/lon under
  the pointer.
- **Display controls** in the sidebar: color or single-band views with any band on any channel,
  stretch (2–98% auto, min–max, or full bit depth), gamma, invert, and the file's own lookup
  tables. A histogram marks the current stretch range.
- **Metadata inspector**: collapsible groups (Identification, Security, Pixels, Geolocation, Bands,
  Blocking, Extensions…) with plain-English field names, decoded values (dates, code tables,
  coordinates, colors) and the original NITF tag underneath. Filter by name, tag or value. Hover a
  value to see its byte offset and raw text, click it to copy, and use **Copy all** for the whole
  segment.
- **TREs**: about 65 extension types are decoded field by field, including the sensor and
  exploitation ones (SENSRB, CSEXRA/CSEXRB, CSEPHA, the RSM sensor-model family, PIAIMC, ACFTB,
  AIMIDB, BANDSB, MATESA, CCINFA…), with loops and conditional fields handled. TREs in a
  `TRE_OVERFLOW` data extension are decoded too. Unknown TREs are shown as text or a hex dump.
- **Every segment type**: images, graphics/symbols, labels, text, data extensions (XML such as SICD
  metadata gets indented) and reserved extensions.
- **Pixel statistics**: per-band histogram, min, max, mean and percentiles.
- A classification banner, drag-and-drop to open, and light and dark themes.

### Supported image data

| Compression | Status |
|---|---|
| Uncompressed (`NC`, `NM` with block masks) | ✅ 1–64 bits per sample including packed 12-bit, unsigned/signed integer, float, complex; all interleave modes (B, P, R, S); blocked images |
| JPEG (`C3`, `M3`) | ✅ 8-bit baseline, blocked |
| JPEG 2000 (`C8`, `M8`) | ✅ pure-Rust decoder |
| 12-bit JPEG, lossless JPEG (`C5`), bi-level (`C1`), VQ (`C4`), `C7`, `I1` | ❌ metadata only, with a message in place of the image |

Complex SAR data stored as I/Q band pairs (e.g. SICD) gets a derived **Magnitude** band.
Very large images are previewed at reduced resolution (up to 8192 px on the long side). The status
bar always reports full-resolution coordinates.

## Using it

Open a file with **Open…**, by dragging it onto the window, or from the command line. Press **?**
in the app for this list.

| | Mouse | Keyboard |
|---|---|---|
| Open a file | **Open…** button, or drag & drop | ⌘O / Ctrl+O |
| Previous / next segment | Click in the Contents list | ↑ / ↓ |
| Pan | Drag the image | |
| Zoom | Scroll or pinch (zooms at the pointer) | + / − |
| Fit to window | Double-click, or **Fit** | F |
| Actual size (1 image px : 1 screen px) | **1:1** | 1 |
| Read pixel values and lat/lon | Hover the image (status bar) | |
| Filter metadata fields | Filter box | ⌘F / Ctrl+F |
| Copy a value | Click it (right-click for raw value or tag) | |
| Shortcuts panel | **?** button | ? or F1, Esc to close |

To save what you're looking at, use **Save as PNG…** in the Display section. It keeps your band,
stretch, gamma and invert settings.

### Command line

```text
nitf-viewer [FILE]                    Open the viewer, optionally with FILE loaded
nitf-viewer --json FILE               Print the full structure as JSON
nitf-viewer --render FILE [OPTIONS]   Render an image segment to PNG
nitf-viewer --dump FILE               Short human-readable summary and decode check
nitf-viewer --decode-tres FILE        Decode a raw stream of TREs
```

Render options: `-o out.png`, `--image N`, `--bands 3,2,1` (or one band for grayscale),
`--stretch auto|minmax|full`, `--gamma 1.5`, `--invert`, `--no-lut`, `--max-size 2048`.
Run `nitf-viewer --help` for details. On macOS the binary is inside the app bundle:
`"/Applications/NITF Viewer.app/Contents/MacOS/nitf-viewer" --json image.ntf`.

### For scripts and agents

The viewer is read-only, and these two modes expose everything it shows without opening a window:

- **`--json`** prints the parsed file as JSON. Every header field and decoded TRE field is there,
  with its tag, plain-English name, decoded value, raw value and byte offset. An agent can answer
  questions like "which sensor collected this?" with no NITF knowledge:

  ```sh
  nitf-viewer --json image.ntf | jq '.segments[].tres[] | select(.title=="CSEXRA")'
  nitf-viewer --json image.ntf | jq -r '.segments[] | select(.kind=="image") | "\(.title): \(.image.columns)x\(.image.rows) \(.image.compression_name)"'
  ```

  The layout: top-level `format`, `title`, `classification` and `warnings`, plus `segments[]`.
  Each segment has `kind`, `title`, offsets and lengths, `image` (size, bands, pixel type,
  compression, corner lat/lon) for image segments, `text` for text and XML payloads, `tres[]` with
  the segment's decoded TREs, and `header`. `header` is the full field tree as the inspector shows
  it: groups with `title`, `fields[]` and nested `groups[]`. Each field has `tag`, `name`, `value`,
  `offset` and `length`, plus `raw` when the decoded value differs. `tres[]` is a convenience copy
  of the TRE groups that also appear inside `header`, so scope recursive searches to one or the
  other. `schema_version` changes if the layout changes incompatibly.

- **`--render`** writes the imagery as a PNG, so an agent that can look at images sees what a
  person would, e.g. `nitf-viewer --render image.ntf --bands 4,3,2 --max-size 1024 -o look.png`.

Exit status is 0 on success, 1 when a file can't be read or rendered, and 2 for usage errors, with
the reason on stderr.

## Sample files

[`samples/`](samples/) has synthetic files covering each decoder: uncompressed RGB with TREs, text
and XML; blocked 16-bit; JPEG; JPEG 2000; 12-bit multispectral; a palette map; masked blocks;
NITF 2.0; and float32 elevation marked Confidential to show the banner.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, testing, adding TRE definitions and releasing.

## License

MIT. See [LICENSE](LICENSE). The bundled TRE definitions in `assets/gdal/` are from GDAL, also MIT;
see [assets/gdal/NOTICE.md](assets/gdal/NOTICE.md).
