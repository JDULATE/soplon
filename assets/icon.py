"""Draws Soplón's icon: a speech bubble with an eye in it ("it tells you what it saw").

Run from the repository root:  python assets/icon.py
Writes crates/soplon-gui/ui/icon.png (256 px), icon.ico (16-256 px) and
assets/logo.png (1024 px).
"""
from PIL import Image, ImageDraw, ImageFilter

S = 1024  # drawn large, scaled down for smoothness
TEAL = (38, 178, 160)
TEAL_DARK = (20, 112, 104)
BG_TOP = (30, 36, 44)
BG_BOTTOM = (16, 19, 24)


def draw(size=S):
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    k = size / 1024
    # Rounded square with a vertical gradient.
    grad = Image.new("RGBA", (size, size))
    gd = ImageDraw.Draw(grad)
    for y in range(size):
        t = y / (size - 1)
        c = tuple(round(a + (b - a) * t) for a, b in zip(BG_TOP, BG_BOTTOM))
        gd.line([(0, y), (size, y)], fill=c + (255,))
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle((40 * k, 40 * k, 984 * k, 984 * k), radius=220 * k, fill=255)
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)
    # Speech bubble with its tail at the bottom left.
    bubble = (170 * k, 230 * k, 854 * k, 720 * k)
    d.rounded_rectangle(bubble, radius=200 * k, fill=(245, 247, 248, 255))
    d.polygon([(290 * k, 650 * k), (250 * k, 850 * k), (470 * k, 700 * k)], fill=(245, 247, 248, 255))
    # The eye: almond, iris, pupil and a highlight.
    cx, cy = 512 * k, 475 * k
    w, h = 250 * k, 150 * k
    almond = Image.new("L", (size, size), 0)
    ImageDraw.Draw(almond).ellipse((cx - w, cy - h, cx + w, cy + h), fill=255)
    img.paste((*TEAL_DARK, 255), (0, 0), almond)
    inner = Image.new("L", (size, size), 0)
    ImageDraw.Draw(inner).ellipse((cx - w + 44 * k, cy - h + 38 * k, cx + w - 44 * k, cy + h - 38 * k), fill=255)
    img.paste((245, 247, 248, 255), (0, 0), inner)
    r = 100 * k
    d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=TEAL + (255,))
    r2 = 42 * k
    d.ellipse((cx - r2, cy - r2, cx + r2, cy + r2), fill=(16, 19, 24, 255))
    r3 = 18 * k
    d.ellipse((cx + 28 * k - r3, cy - 34 * k - r3, cx + 28 * k + r3, cy - 34 * k + r3), fill=(255, 255, 255, 255))
    return img


if __name__ == "__main__":
    big = draw()
    big.save("assets/logo.png")
    big.resize((256, 256), Image.LANCZOS).save("crates/soplon-gui/ui/icon.png")
    big.save("crates/soplon-gui/ui/icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print("ok")
