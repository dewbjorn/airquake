"""Draws the Airquake icons. Run: python3 assets/make_icon.py (needs Pillow)."""
import math
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).parent
S = 1024
BG_TOP, BG_BOTTOM = (30, 41, 72), (13, 19, 38)
BREEZE_TOP, BREEZE_BOTTOM = (224, 242, 254), (56, 189, 248)
PERIOD = 560


def vertical_gradient(size, top, bottom):
    w, h = size
    img = Image.new("RGB", size)
    px = img.load()
    for y in range(h):
        t = y / max(h - 1, 1)
        c = tuple(round(a + (b - a) * t) for a, b in zip(top, bottom))
        for x in range(w):
            px[x, y] = c
    return img


def rounded_mask(size, box, radius):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius, fill=255)
    return mask


def gust(d, y, x0, x1, amp, width, thin):
    # all gusts share one wave, so they stay parallel; each is thin at its ends, like air fading
    steps = 120
    pts = [(x0 + (x1 - x0) * k / steps, 0.0) for k in range(steps + 1)]
    pts = [(x, y + amp * math.sin(2 * math.pi * x / PERIOD)) for x, _ in pts]
    for k in range(steps):
        w = thin + (width - thin) * math.sin(math.pi * k / steps) ** 0.6
        (ax, ay), (bx, by) = pts[k], pts[k + 1]
        n = max(1, int(math.hypot(bx - ax, by - ay) / 3))
        for j in range(n + 1):
            x, y2 = ax + (bx - ax) * j / n, ay + (by - ay) * j / n
            d.ellipse((x - w / 2, y2 - w / 2, x + w / 2, y2 + w / 2), fill=255)


def breeze(bold):
    """Three gusts, the middle one rising and dipping the most, as a mask filling the square."""
    mask = Image.new("L", (S, S), 0)
    d = ImageDraw.Draw(mask)
    grow = 1.25 if bold else 1.0
    gust(d, 290, 200, 940, 40, 88 * grow, 40 * grow)
    gust(d, 512, 74, 950, 90, 104 * grow, 40 * grow)
    gust(d, 734, 200, 830, 40, 88 * grow, 40 * grow)
    return mask


def draw(bold):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.paste(vertical_gradient((S, S), BG_TOP, BG_BOTTOM), (0, 0), rounded_mask((S, S), (0, 0, S - 1, S - 1), 220))
    inset = 140 if bold else 170
    mark = breeze(bold).resize((S - 2 * inset, S - 2 * inset), Image.LANCZOS)
    mask = Image.new("L", (S, S), 0)
    mask.paste(mark, (inset, inset))
    img.paste(vertical_gradient((S, S), BREEZE_TOP, BREEZE_BOTTOM), (0, 0), mask)
    return img


def draw_menu_bar():
    """Black on clear: macOS takes only the shape of a menu bar icon and tints it to match."""
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.putalpha(breeze(False))
    return img


def main():
    draw_menu_bar().resize((44, 44), Image.LANCZOS).save(HERE / "airquake-menubar.png")
    big, small = draw(False), draw(True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    frames = [(small if s <= 24 else big).resize((s, s), Image.LANCZOS) for s in sizes]
    frames[-1].save(HERE / "airquake.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    big.resize((256, 256), Image.LANCZOS).save(HERE / "airquake.png")
    preview = Image.new("RGBA", (256 + 128 + 64 + 48 + 32 + 24 + 16 + 80, 256), (240, 240, 240, 255))
    x = 0
    for s in [256, 128, 64, 48, 32, 24, 16]:
        f = (small if s <= 24 else big).resize((s, s), Image.LANCZOS)
        preview.paste(f, (x, 256 - s), f)
        x += s + 10
    preview.save(HERE / "preview.png")


if __name__ == "__main__":
    main()
