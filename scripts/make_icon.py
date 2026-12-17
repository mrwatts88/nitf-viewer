"""Draw the app icon (assets/icon.png, 1024x1024). Requires Pillow."""
import sys
from PIL import Image, ImageDraw, ImageFilter

S = 1024
out = sys.argv[1] if len(sys.argv) > 1 else "assets/icon.png"

img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
# Background: rounded square with a vertical gradient.
grad = Image.new("RGBA", (S, S))
gd = ImageDraw.Draw(grad)
for y in range(S):
    t = y / S
    c = (int(18 + 10 * t), int(32 + 20 * t), int(64 + 40 * t), 255)
    gd.line([(0, y), (S, y)], fill=c)
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([64, 64, S - 64, S - 64], radius=200, fill=255)
img.paste(grad, (0, 0), mask)

d = ImageDraw.Draw(img)
# "Terrain" inside a frame: stylised imagery tile.
x0, y0, x1, y1 = 250, 270, 774, 754
tile = Image.new("RGBA", (x1 - x0, y1 - y0), (40, 90, 150, 255))
td = ImageDraw.Draw(tile)
w, h = tile.size
td.polygon([(0, h * 0.70), (w * 0.30, h * 0.38), (w * 0.52, h * 0.58), (w * 0.72, h * 0.30), (w, h * 0.62), (w, h), (0, h)], fill=(76, 154, 255, 255))
td.polygon([(0, h * 0.86), (w * 0.4, h * 0.66), (w * 0.7, h * 0.82), (w, h * 0.72), (w, h), (0, h)], fill=(140, 200, 255, 255))
td.ellipse([w * 0.66, h * 0.10, w * 0.84, h * 0.28], fill=(255, 214, 102, 255))
tmask = Image.new("L", tile.size, 0)
ImageDraw.Draw(tmask).rounded_rectangle([0, 0, w, h], radius=28, fill=255)
img.paste(tile, (x0, y0), tmask)

# Corner brackets (viewfinder).
c = (255, 255, 255, 255)
L, T = 92, 26
for (cx, cy, sx, sy) in [(x0 - 40, y0 - 40, 1, 1), (x1 + 40, y0 - 40, -1, 1), (x1 + 40, y1 + 40, -1, -1), (x0 - 40, y1 + 40, 1, -1)]:
    d.rounded_rectangle(sorted_box := [min(cx, cx + sx * L), min(cy, cy + sy * T), max(cx, cx + sx * L), max(cy, cy + sy * T)], radius=10, fill=c)
    d.rounded_rectangle([min(cx, cx + sx * T), min(cy, cy + sy * L), max(cx, cx + sx * T), max(cy, cy + sy * L)], radius=10, fill=c)

img.save(out)
print("wrote", out)
