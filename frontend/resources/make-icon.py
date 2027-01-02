"""Draw the TinyASR Desktop icon and write it as a Windows .ico.

The application's own tray and window icons are drawn at run time in C++ (`icons.cpp`); this file exists
because the *executable* needs an icon baked into it, and that has to be a real resource.

Only needed to change the icon - the built `app.ico` is the deliverable. Requires Pillow:

    python -I make-icon.py            # writes app.ico beside this script
"""
import os

from PIL import Image, ImageDraw

SIZE = 256
# Sizes Windows asks for: the taskbar, the alt-tab switcher, the desktop at large zoom, Explorer's list view.
SIZES = (16, 24, 32, 48, 64, 128, 256)

BACK_TOP = (22, 44, 74)      # deep indigo
BACK_BOTTOM = (9, 20, 34)    # near-black blue
MINT = (53, 208, 165)        # the accent: sound, and the green of a live recording
WHITE = (236, 243, 255)


def gradient(size: int) -> Image.Image:
    """A vertical gradient, drawn once at full size and cropped for the smaller ones."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    for y in range(size):
        t = y / max(1, size - 1)
        c = tuple(int(BACK_TOP[i] + (BACK_BOTTOM[i] - BACK_TOP[i]) * t) for i in range(3))
        d.line([(0, y), (size, y)], fill=c + (255,))
    return img


def mask(size: int) -> Image.Image:
    """The rounded-square silhouette, so the corners are transparent rather than black."""
    img = Image.new("L", (size, size), 0)
    ImageDraw.Draw(img).rounded_rectangle([0, 0, size - 1, size - 1], radius=int(size * 0.22), fill=255)
    return img


def mark(size: int) -> Image.Image:
    """The microphone and the sound around it, drawn at `size` so small icons stay legible."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    u = size / 256.0  # every coordinate below is written against the 256 px design

    # Sound leaving the microphone: bars of decreasing height, either side, drawn behind the capsule.
    bar_w = 11 * u
    for i, (dx, h) in enumerate([(58, 46), (82, 78), (106, 108)]):
        alpha = 150 - i * 45
        for sign in (-1, 1):
            x = 128 + sign * dx * u
            y0 = 118 * u - h * u / 2
            y1 = 118 * u + h * u / 2
            d.rounded_rectangle([x - bar_w / 2, y0, x + bar_w / 2, y1], radius=bar_w / 2, fill=MINT + (alpha,))

    # The capsule.
    cap_w, cap_h = 62 * u, 108 * u
    left, top = 128 * u - cap_w / 2, 52 * u
    d.rounded_rectangle([left, top, left + cap_w, top + cap_h], radius=cap_w / 2, fill=WHITE + (255,))

    # The cradle around it, then the stem and foot.
    stroke = 15 * u
    d.arc([left - 26 * u, top + 16 * u, left + cap_w + 26 * u, top + cap_h + 26 * u],
          start=0, end=180, fill=MINT + (255,), width=int(stroke))
    d.line([128 * u, top + cap_h + 26 * u, 128 * u, 206 * u], fill=MINT + (255,), width=int(stroke))
    d.rounded_rectangle([96 * u, 200 * u, 160 * u, 214 * u], radius=7 * u, fill=MINT + (255,))
    return img


def compose(size: int) -> Image.Image:
    """One icon size: gradient, silhouette, then the mark scaled to it."""
    base = gradient(SIZE).resize((size, size), Image.LANCZOS)
    base.putalpha(mask(SIZE).resize((size, size), Image.LANCZOS))
    base.alpha_composite(mark(size))
    return base


def main() -> None:
    icons = [compose(s) for s in SIZES]
    # 256 goes in as PNG (Vista and later compress it), the rest as BMP so even the oldest loader is happy.
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "app.ico")
    icons[-1].save(path, format="ICO", append_images=icons[:-1])
    print(f"wrote {path} with {len(icons)} sizes: {', '.join(str(s) for s in SIZES)}")


if __name__ == "__main__":
    main()