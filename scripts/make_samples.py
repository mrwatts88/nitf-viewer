"""Generate synthetic NITF sample files that exercise the viewer's parser and decoders.

Usage: python scripts/make_samples.py [OUTDIR]     (needs numpy and Pillow)
"""
import io
import os
import sys

import numpy as np
from PIL import Image

OUT = sys.argv[1] if len(sys.argv) > 1 else "samples"
os.makedirs(OUT, exist_ok=True)


def s(v, n):
    v = str(v)
    assert len(v) <= n, (v, n)
    return v.ljust(n).encode("latin-1")


def num(v, n):
    t = str(int(v)).zfill(n)
    assert len(t) == n, (v, n)
    return t.encode()


def tre(tag, data):
    if isinstance(data, str):
        data = data.encode()
    return s(tag, 6) + num(len(data), 5) + data


def sec21(clas="U"):
    return s(clas, 1) + s("US", 2) + b" " * 164


def sec20(clas="U"):
    return s(clas, 1) + b" " * 40 * 3 + b" " * 20 * 2 + s("", 6)


def ext(tres_bytes):
    if not tres_bytes:
        return b"00000"
    return num(len(tres_bytes) + 3, 5) + b"000" + tres_bytes


# ─────────────────────────── synthetic imagery ───────────────────────────


def terrain(h, w, seed=1):
    rng = np.random.default_rng(seed)
    y, x = np.mgrid[0:h, 0:w].astype(np.float64)
    z = np.zeros((h, w))
    for k in range(1, 7):
        fx, fy, ph = rng.uniform(0.5, 3) * k, rng.uniform(0.5, 3) * k, rng.uniform(0, 6.28)
        z += np.sin(x / w * fx * 3.1 + ph) * np.cos(y / h * fy * 3.1 - ph) / k
    z = (z - z.min()) / (z.max() - z.min())
    return z


def colorize(z):
    # water -> sand -> grass -> rock -> snow
    stops = [(0.0, (20, 60, 140)), (0.35, (40, 110, 190)), (0.40, (220, 205, 150)), (0.5, (90, 160, 70)),
             (0.7, (50, 110, 50)), (0.85, (120, 110, 100)), (1.0, (250, 250, 250))]
    out = np.zeros(z.shape + (3,))
    for (a, ca), (b, cb) in zip(stops, stops[1:]):
        m = (z >= a) & (z <= b)
        t = ((z - a) / (b - a))[m][:, None]
        out[m] = np.array(ca) * (1 - t) + np.array(cb) * t
    # simple hillshade
    gy, gx = np.gradient(z)
    shade = np.clip(1.0 - (gx - gy) * 40, 0.6, 1.25)
    return np.clip(out * shade[..., None], 0, 255).astype(np.uint8)


# ─────────────────────────── NITF 2.1 writer ───────────────────────────


def image_subheader(rows, cols, *, pvtype="INT", irep="MONO", icat="VIS", abpp=8, nbpp=8, ic="NC", bands=None,
                    imode="B", nbpr=1, nbpc=1, nppbh=None, nppbv=None, icords=" ", igeolo="", comments=(),
                    iid1="IMAGE1", iid2="", idatim="20240611093015", tres=b"", isorce="Synthetic", tgtid="",
                    v20=False, comrat="00.0"):
    bands = bands or [("M", "", [])]
    h = b"IM" + s(iid1, 10) + s(idatim, 14) + s(tgtid, 17) + s(iid2, 80)
    h += sec20() if v20 else sec21()
    h += b"0" + s(isorce, 42) + num(rows, 8) + num(cols, 8) + s(pvtype, 3) + s(irep, 8) + s(icat, 8)
    h += num(abpp, 2) + b"R" + s(icords, 1)
    if (icords.strip() and not v20) or (v20 and icords != "N"):
        h += s(igeolo, 60)
    h += num(len(comments), 1) + b"".join(s(c, 80) for c in comments)
    h += s(ic, 2)
    if ic not in ("NC", "NM"):
        h += s(comrat, 4)
    if len(bands) <= 9:
        h += num(len(bands), 1)
    else:
        h += b"0" + num(len(bands), 5)
    for rep, sub, luts in bands:
        h += s(rep, 2) + s(sub, 6) + b"N" + b"   " + num(len(luts), 1)
        if luts:
            h += num(len(luts[0]), 5) + b"".join(bytes(l) for l in luts)
    h += b"0" + s(imode, 1) + num(nbpr, 4) + num(nbpc, 4)
    h += num(nppbh if nppbh is not None else cols, 4) + num(nppbv if nppbv is not None else rows, 4)
    h += num(nbpp, 2) + b"001" + b"000" + b"0000000000" + b"1.0 "
    h += b"00000" + ext(tres)
    return h


def text_subheader(title, body_fmt="STA"):
    return b"TE" + s("TXT001", 7) + b"000" + s("20240611093500", 14) + s(title, 80) + sec21() + b"0" + s(body_fmt, 3) + b"00000"


def des_subheader(desid):
    return b"DE" + s(desid, 25) + b"01" + sec21() + b"0000"


def write_nitf(path, images=(), texts=(), des=(), title="", xhd=b"", clas="U", v20=False):
    """images/texts/des: lists of (subheader bytes, data bytes)."""
    def header(fl):
        if v20:
            h = b"NITF02.00" + b"03" + b"BF01" + s("SYNTH", 10) + s("11093015ZJUN24", 14) + s(title, 80)
            h += sec20(clas) + b"00000" + b"00000" + b"0" + s("Sample Generator", 27) + s("", 18)
        else:
            h = b"NITF02.10" + b"03" + b"BF01" + s("SYNTH", 10) + s("20240611093015", 14) + s(title, 80)
            h += sec21(clas) + b"00000" + b"00000" + b"0" + bytes([0x10, 0x18, 0x30]) + s("Sample Generator", 24) + s("+1 555 0100", 18)
        h += num(fl, 12) + b"{HL}"
        h += num(len(images), 3) + b"".join(num(len(a), 6) + num(len(b), 10) for a, b in images)
        h += b"000"  # NUMS
        h += b"000"  # NUMX (2.1) / NUML (2.0)
        h += num(len(texts), 3) + b"".join(num(len(a), 4) + num(len(b), 5) for a, b in texts)
        h += num(len(des), 3) + b"".join(num(len(a), 4) + num(len(b), 9) for a, b in des)
        h += b"000"  # NUMRES
        h += b"00000" + ext(xhd)
        hl = len(h) - 4 + 6
        return h.replace(b"{HL}", num(hl, 6))

    body = b"".join(a + b for a, b in list(images) + list(texts) + list(des))
    h0 = header(0)
    fl = len(h0) + len(body)
    data = header(fl) + body
    assert len(data) == fl
    with open(path, "wb") as f:
        f.write(data)
    print(f"wrote {path} ({fl:,} bytes)")


def dms(v, lat):
    h = ("N" if v >= 0 else "S") if lat else ("E" if v >= 0 else "W")
    v = abs(v)
    d = int(v)
    m = int((v - d) * 60)
    sec = int(round(((v - d) * 60 - m) * 60))
    if sec == 60:
        m, sec = m + 1, 0
    return f"{d:0{2 if lat else 3}d}{m:02d}{sec:02d}{h}"


def igeolo_g(corners):
    return "".join(dms(a, True) + dms(b, False) for a, b in corners)


def igeolo_d(corners):
    return "".join(f"{a:+07.3f}{b:+08.3f}" for a, b in corners)


CORNERS = [(36.15, -115.30), (36.15, -115.05), (35.95, -115.05), (35.95, -115.30)]

BLOCKA = ("01" + "00000" + "00480" + "   " + "   " + " " * 16 + igeolo_g(CORNERS[1:2]).ljust(21) + igeolo_g(CORNERS[2:3]).ljust(21)
          + igeolo_g(CORNERS[3:4]).ljust(21) + igeolo_g(CORNERS[0:1]).ljust(21) + "010.0")
USE00A = ("090" + "00031" + " " + "02047" + "   " + " " + "   " + "21.03" + "+05.21" + " " * 12 + " " * 15 + " " * 4 + " " + "   "
          + " " + " " + "00" + "12345" + "001" + "000480" + " " * 6 + " " * 6 + "+62.4" + "143.2")
STDIDC = ("20240611093015" + "SYNTHSAT-1".ljust(14) + "01" + "042" + "AA" + "00" + "000" + " " + "001" + "00001" + "AA" + "001"
          + "00480" + "US" + "0123" + "36N115W".ljust(11) + " " * 5 + " " * 8)


# CSEXRA (Exploitation Reference Data), 132 bytes, field widths per STDI-0002 / GDAL nitf_spec.xml.
CSEXRA = ("EO".ljust(6) + "34215.123456" + "000002.75000" + "001.2" + "000.8" + "000.9" + "000.8" + "000.9" + "001.0"
          + "000.9" + "045.0" + "02047" + "0000480" + "00640" + "090.000" + "21.030" + "143.200" + "1" + "0"
          + "143.200" + "062.400" + "4.5" + "007" + "005")
assert len(CSEXRA) == 132, len(CSEXRA)


def rpc00b():
    def c(v):
        return f"{v:+.6E}".replace("E+0", "E+").replace("E-0", "E-")[:12].rjust(12)
    d = "1" + "0001.50" + "0000.75" + "000350" + "00500" + "+36.0500" + "-115.1750" + "+0700" + "000350" + "00500"
    d += "+00.1000" + "+000.1250" + "+0300"
    rng = np.random.default_rng(3)
    for _ in range(4):
        d += "".join(c(x) for x in rng.normal(0, 0.01, 20))
    return d


def jpeg_bytes(arr, quality=88):
    b = io.BytesIO()
    Image.fromarray(arr).save(b, format="JPEG", quality=quality)
    return b.getvalue()


def main():
    # 1. Uncompressed RGB, pixel interleaved, geographic corners, TREs, text and XML DES.
    h, w = 480, 640
    rgb = colorize(terrain(h, w))
    tres = tre("BLOCKA", BLOCKA) + tre("CSEXRA", CSEXRA) + tre("USE00A", USE00A) + tre("STDIDC", STDIDC) + tre("ACMEXA", "vendor-specific payload 12345")
    sub = image_subheader(h, w, irep="RGB", icat="VIS", bands=[("R", "", []), ("G", "", []), ("B", "", [])], imode="P",
                          icords="G", igeolo=igeolo_g(CORNERS), iid1="SCENE001", iid2="Synthetic terrain, true color",
                          comments=["Generated by make_samples.py", "Uncompressed, pixel interleaved"], tres=tres,
                          tgtid="TGT-ALPHA")
    xml = b'<?xml version="1.0"?><Collection><Platform>SYNTHSAT-1</Platform><Sensor mode="spot">EO</Sensor><GSD units="m">0.8</GSD><Weather><Cloud>3</Cloud></Weather></Collection>'
    write_nitf(f"{OUT}/rgb_uncompressed.ntf",
               images=[(sub, rgb.tobytes())],
               texts=[(text_subheader("Mission notes"), b"MISSION NOTES\r\nCollected over the test range.\r\nNo anomalies reported.\r\n")],
               des=[(des_subheader("XML_DATA_CONTENT"), xml)],
               title="Synthetic RGB scene with TREs, text and XML",
               xhd=tre("GEOLOB", "000360000000360000-115.3000000000+36.15000000000"))

    # 2. 16-bit (11 significant) mono, blocked 256x256 with padding, band interleaved by block, decimal corners, RPC.
    h, w = 700, 1000
    z = terrain(h, w, seed=7)
    mono = (z ** 1.6 * 1800 + 120).astype(">u2")
    bs = 256
    nbpr, nbpc = -(-w // bs), -(-h // bs)
    padded = np.zeros((nbpc * bs, nbpr * bs), dtype=">u2")
    padded[:h, :w] = mono
    blocks = b"".join(padded[r * bs:(r + 1) * bs, c * bs:(c + 1) * bs].tobytes() for r in range(nbpc) for c in range(nbpr))
    sub = image_subheader(h, w, abpp=11, nbpp=16, icat="EO", nbpr=nbpr, nbpc=nbpc, nppbh=bs, nppbv=bs, icords="D",
                          igeolo=igeolo_d(CORNERS), iid1="PAN001", iid2="Panchromatic, 11-bit in 16, blocked",
                          tres=tre("RPC00B", rpc00b()))
    write_nitf(f"{OUT}/mono16_blocked.ntf", images=[(sub, blocks)], title="Blocked 16-bit panchromatic image")

    # 3. JPEG (C3), RGB, 2x2 blocks.
    h, w = 512, 512
    rgb = colorize(terrain(h, w, seed=11))
    bs = 256
    streams = b"".join(jpeg_bytes(rgb[r * bs:(r + 1) * bs, c * bs:(c + 1) * bs]) for r in range(2) for c in range(2))
    sub = image_subheader(h, w, irep="YCbCr601", icat="VIS", ic="C3", bands=[("Y", "", []), ("Cb", "", []), ("Cr", "", [])],
                          imode="P", nbpr=2, nbpc=2, nppbh=bs, nppbv=bs, iid1="JPEG001", iid2="JPEG compressed, 2x2 blocks")
    write_nitf(f"{OUT}/jpeg_blocked.ntf", images=[(sub, streams)], title="JPEG compressed RGB")

    # 4. JPEG 2000 (C8), RGB, single codestream.
    h, w = 600, 800
    rgb = colorize(terrain(h, w, seed=21))
    b = io.BytesIO()
    Image.fromarray(rgb).save(b, format="JPEG2000", irreversible=True, quality_mode="rates", quality_layers=[10], no_jp2=True)
    sub = image_subheader(h, w, irep="RGB", icat="VIS", ic="C8", bands=[("R", "", []), ("G", "", []), ("B", "", [])],
                          imode="B", iid1="J2K001", iid2="JPEG 2000 codestream", comrat="N001", icords="G",
                          igeolo=igeolo_g(CORNERS))
    write_nitf(f"{OUT}/jpeg2000.ntf", images=[(sub, b.getvalue())], title="JPEG 2000 compressed RGB")

    # 5. Four-band 12-bit packed multispectral, band sequential.
    h, w = 200, 300
    bandsdata = [(terrain(h, w, seed=30 + i) * (4095 - i * 600)).astype(np.uint16) for i in range(4)]
    bits = []
    for band in bandsdata:
        flat = band.ravel()
        packed = bytearray()
        for i in range(0, len(flat), 2):
            a = int(flat[i])
            bb = int(flat[i + 1]) if i + 1 < len(flat) else 0
            packed += bytes([a >> 4, ((a & 0xF) << 4) | (bb >> 8), bb & 0xFF])
        if len(flat) % 2:
            packed = packed[:-1]
        bits.append(bytes(packed))
    sub = image_subheader(h, w, irep="MULTI", icat="MS", abpp=12, nbpp=12, imode="S",
                          bands=[("B", "0.48", []), ("G", "0.56", []), ("R", "0.66", []), ("", "0.83", [])],
                          iid1="MSI001", iid2="Multispectral, 12-bit packed, band sequential")
    write_nitf(f"{OUT}/multispectral_12bit.ntf", images=[(sub, b"".join(bits))], title="12-bit 4-band multispectral")

    # 6. Palette (RGB/LUT) image plus a second mono image in the same file.
    h, w = 256, 256
    idx = (terrain(h, w, seed=40) * 15).astype(np.uint8)
    pal = colorize(np.tile(np.linspace(0, 1, 16), (3, 1)))[1]
    luts = [list(pal[:, 0]), list(pal[:, 1]), list(pal[:, 2])]
    sub1 = image_subheader(h, w, irep="RGB/LUT", icat="MAP", bands=[("LU", "", luts)], iid1="MAP001", iid2="16-color palette map")
    z = (terrain(128, 192, seed=41) * 255).astype(np.uint8)
    sub2 = image_subheader(128, 192, iid1="THUMB01", iid2="Second image: 8-bit grayscale")
    write_nitf(f"{OUT}/palette_and_second_image.ntf", images=[(sub1, idx.tobytes()), (sub2, z.tobytes())],
               title="Two images: palette map and grayscale")

    # 7. Masked uncompressed (NM) with one missing block.
    h, w = 256, 256
    z = (terrain(h, w, seed=50) * 255).astype(np.uint8)
    bs = 128
    blocks, offsets, off = [], [], 0
    for r in range(2):
        for c in range(2):
            if (r, c) == (0, 1):
                offsets.append(0xFFFFFFFF)
                continue
            blk = z[r * bs:(r + 1) * bs, c * bs:(c + 1) * bs].tobytes()
            offsets.append(off)
            off += len(blk)
            blocks.append(blk)
    mask_hdr_len = 4 + 2 + 2 + 2 + 4 * 4
    mask = mask_hdr_len.to_bytes(4, "big") + (4).to_bytes(2, "big") + (0).to_bytes(2, "big") + (0).to_bytes(2, "big")
    mask += b"".join(o.to_bytes(4, "big") for o in offsets)
    sub = image_subheader(h, w, ic="NM", nbpr=2, nbpc=2, nppbh=bs, nppbv=bs, iid1="MASK001", iid2="Masked image, one block missing")
    write_nitf(f"{OUT}/masked_missing_block.ntf", images=[(sub, mask + b"".join(blocks))], title="Masked blocks")

    # 8. NITF 2.0 file.
    h, w = 240, 320
    z = (terrain(h, w, seed=60) * 255).astype(np.uint8)
    sub = image_subheader(h, w, icords="N", iid1="OLD001", iid2="NITF 2.0 grayscale", idatim="11093015ZJUN24", v20=True)
    write_nitf(f"{OUT}/legacy_nitf20.ntf", images=[(sub, z.tobytes())], title="A NITF 2.0 file", v20=True)

    # 9. 32-bit float elevation, Confidential marking to show the banner.
    h, w = 300, 400
    z = (terrain(h, w, seed=70) * 2400 - 150).astype(">f4")
    sub = image_subheader(h, w, pvtype="R", abpp=32, nbpp=32, icat="DTEM", iid1="DEM001", iid2="Float32 elevation (m)")
    write_nitf(f"{OUT}/float_elevation.ntf", images=[(sub, z.tobytes())], title="Synthetic DEM, float32", clas="C")


if __name__ == "__main__":
    main()
