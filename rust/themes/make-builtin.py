"""Draws the built-in themes' 9-slice images (night/ and day/). Run: python3 make-builtin.py

Each part is a small box drawn pixel by pixel: a 1-pixel outline with cut corners, a bevel
(light top-left, dark bottom-right) and a flat centre. Edges are uniform along their length,
so they can be stretched without changing the pixel size; the app scales them by whole numbers.
"""
from pathlib import Path
from PIL import Image

HERE = Path(__file__).parent


def hexc(s):
    s = s.lstrip("#")
    return tuple(int(s[i:i + 2], 16) for i in (0, 2, 4)) + (255,)


def box(size, outline, fill, light=None, dark=None, depth=0, inset=False, lip=0, lip_color=None):
    """size x size box. depth: bevel thickness. lip: extra rows at the bottom (a raised button)."""
    w, h = size, size + lip
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    px = img.load()
    body_h = size
    for y in range(h):
        for x in range(w):
            corner = (x in (0, w - 1)) and (y in (0, h - 1))
            if corner:
                continue
            edge = x in (0, w - 1) or y in (0, h - 1)
            if edge:
                px[x, y] = hexc(outline)
            elif y >= body_h - 1:
                px[x, y] = hexc(lip_color or dark or outline)
            else:
                c = fill
                if depth:
                    top_left = x <= depth or y <= depth
                    bottom_right = x >= w - 1 - depth or y >= body_h - 1 - depth
                    if top_left and not bottom_right:
                        c = (dark if inset else light) or fill
                    elif bottom_right and not top_left:
                        c = (light if inset else dark) or fill
                px[x, y] = hexc(c)
    return img


def save(theme, name, img):
    d = HERE / theme
    d.mkdir(exist_ok=True)
    img.save(d / f"{name}.png")


def make(theme, c):
    save(theme, "panel", box(12, c["outline"], c["panel"], c["panelLight"], c["panelDark"], depth=1))
    save(theme, "card", box(12, c["outline"], c["card"], c["cardLight"], c["cardDark"], depth=1))
    save(theme, "card-focus", box(12, c["accent"], c["card"], c["accentLight"], c["accentDark"], depth=1))
    save(theme, "button", box(10, c["outline"], c["button"], c["buttonLight"], c["buttonDark"], depth=1, lip=2, lip_color=c["outline"]))
    save(theme, "button-focus", box(10, c["accent"], c["button"], c["accentLight"], c["accentDark"], depth=1, lip=2, lip_color=c["accentDark"]))
    save(theme, "button-active", box(10, c["outline"], c["buttonDark"], c["buttonDark"], c["button"], depth=1, inset=True, lip=2, lip_color=c["outline"]))
    save(theme, "button-primary", box(10, c["accentDark"], c["accent"], c["accentLight"], c["accentDark"], depth=1, lip=2, lip_color=c["accentDark"]))
    save(theme, "input", box(10, c["outline"], c["input"], c["panelLight"], c["panelDark"], depth=1, inset=True))
    save(theme, "pill", box(7, c["outline"], c["pill"]))
    save(theme, "meter", box(7, c["outline"], c["accent"], c["accentLight"], c["accentDark"], depth=1))
    # 16x16 background tile: flat with a faint dot grid.
    bg = Image.new("RGBA", (16, 16), hexc(c["background"]))
    for (x, y) in [(0, 0), (8, 8)]:
        bg.putpixel((x, y), hexc(c["backgroundDot"]))
    save(theme, "background", bg)


NIGHT = dict(
    background="#14141c", backgroundDot="#1d1d28",
    outline="#07070b", panel="#232330", panelLight="#323244", panelDark="#191922",
    card="#2a2a3a", cardLight="#3a3a50", cardDark="#1f1f2b",
    button="#34344a", buttonLight="#4a4a66", buttonDark="#262636",
    input="#101018", pill="#2a2a3a",
    accent="#ff8c1a", accentLight="#ffb35c", accentDark="#9c4500",
)
DAY = dict(
    background="#8fd3ff", backgroundDot="#a6dcff",
    outline="#3b2a1a", panel="#fff3d6", panelLight="#ffffff", panelDark="#e8cfa0",
    card="#fffaf0", cardLight="#ffffff", cardDark="#ecdcbb",
    button="#ffe2a8", buttonLight="#fff4d8", buttonDark="#e0b870",
    input="#ffffff", pill="#fff3d6",
    accent="#2a9df4", accentLight="#7cc4ff", accentDark="#135f9c",
)

if __name__ == "__main__":
    make("night", NIGHT)
    make("day", DAY)
    print("ok")
