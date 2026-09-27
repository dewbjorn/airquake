"""Draws the Airquake icon. Run: python3 assets/make_icon.py (needs Pillow)."""
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).parent
S = 1024
BG_TOP, BG_BOTTOM = (30, 41, 72), (13, 19, 38)
PANEL_TOP, PANEL_BOTTOM = (165, 229, 253), (56, 189, 248)
INK = (13, 19, 38)
CHEVRON = (224, 242, 254)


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


def rounded_mask(size, box, radius, corners=(True, True, True, True)):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius, fill=255, corners=corners)
    return mask


def draw(detailed):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.paste(vertical_gradient((S, S), BG_TOP, BG_BOTTOM), (0, 0), rounded_mask((S, S), (0, 0, S - 1, S - 1), 220))

    panel = (150, 0, S - 150, 500) if detailed else (130, 0, S - 130, 520)
    panel_mask = rounded_mask((S, S), panel, 90, corners=(False, False, True, True))
    # keep the panel inside the icon's rounded outline
    panel_mask = Image.composite(panel_mask, Image.new("L", (S, S), 0), rounded_mask((S, S), (0, 0, S - 1, S - 1), 220))
    img.paste(vertical_gradient((S, S), PANEL_TOP, PANEL_BOTTOM), (0, 0), panel_mask)

    d = ImageDraw.Draw(img)
    if detailed:
        w = 56
        d.line([(250, 190), (350, 270), (250, 350)], fill=INK, width=w, joint="curve")
        d.line([(410, 360), (560, 360)], fill=INK, width=w)

    cw = 96 if detailed else 130
    top = 640 if detailed else 650
    d.line([(330, top), (S // 2, top + 150), (S - 330, top)], fill=CHEVRON, width=cw, joint="curve")
    return img


def main():
    big, small = draw(True), draw(False)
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
