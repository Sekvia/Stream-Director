"""Builds every app icon from the logo.

Run from the repo root:  python3 scripts/make_icons.py
Needs: Pillow, potrace and rsvg-convert (apt-get install potrace librsvg2-bin).

1. Traces branding/logo-source.png (the "D" with the face) into a clean vector, branding/logo.svg,
   so every size is sharp (the source picture is only ~600 px).
2. Renders the icons the app and installer use:
   src-tauri/icons/{32x32,128x128,128x128@2x,icon}.png, icon.ico (desktop shortcut, taskbar,
   installer), tray.png, and ui/icon.png (the app's header).
3. Makes branding/logo-wordmark.png (trimmed "D Stream Director" for the README).
"""
import io, pathlib, subprocess, tempfile
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parents[1]
BRAND = ROOT / "branding"
ICONS = ROOT / "src-tauri" / "icons"
COLOR = "#de4829"  # the logo's orange
UPSCALE = 4  # trace a smoothed 4x mask: smoother curves


def trace_svg():
    src = Image.open(BRAND / "logo-source.png").convert("RGBA")
    alpha = src.getchannel("A")
    alpha = alpha.crop(alpha.getbbox())
    w, h = alpha.size
    big = alpha.resize((w * UPSCALE, h * UPSCALE), Image.LANCZOS)
    mask = big.point(lambda a: 0 if a >= 128 else 255).convert("1")  # potrace traces black
    with tempfile.TemporaryDirectory() as tmp:
        pbm = pathlib.Path(tmp) / "logo.pbm"
        mask.save(pbm)
        svg = subprocess.check_output(
            ["potrace", str(pbm), "-s", "-o", "-", "--turdsize", "8", "--alphamax", "1.0",
             "--opttolerance", "0.2", "--color", COLOR])
    (BRAND / "logo.svg").write_bytes(svg)
    return big.size


def render(size, margin):
    """The logo centred in a transparent square, `margin` = share of the side left empty on each side."""
    svg = BRAND / "logo.svg"
    inner = round(size * (1 - 2 * margin))
    png = subprocess.check_output(["rsvg-convert", "-a", "-h", str(inner), str(svg)])
    logo = Image.open(io.BytesIO(png)).convert("RGBA")
    if logo.width > inner:  # keep it inside the square whichever side is longer
        png = subprocess.check_output(["rsvg-convert", "-a", "-w", str(inner), str(svg)])
        logo = Image.open(io.BytesIO(png)).convert("RGBA")
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.alpha_composite(logo, ((size - logo.width) // 2, (size - logo.height) // 2))
    return out


def main():
    trace_svg()
    # App icons: a little breathing room like other Windows icons. Small sizes get less margin
    # so the letter stays readable on the taskbar and in the tray.
    render(32, 0.03).save(ICONS / "32x32.png")
    render(128, 0.05).save(ICONS / "128x128.png")
    render(256, 0.05).save(ICONS / "128x128@2x.png")
    render(1024, 0.05).save(ICONS / "icon.png")
    render(64, 0.02).save(ICONS / "tray.png")
    render(128, 0.0).save(ROOT / "ui" / "icon.png")
    # .ico with one hand-rendered image per size (sharper than letting Windows shrink 256 px).
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [render(s, 0.02 if s <= 32 else 0.05) for s in sizes]
    frames[-1].save(ICONS / "icon.ico", format="ICO", sizes=[(s, s) for s in sizes],
                    append_images=frames[:-1])

    word = Image.open(BRAND / "logo-wordmark-source.png").convert("RGBA")
    word = word.crop(word.getchannel("A").getbbox())
    word.thumbnail((1200, 1200), Image.LANCZOS)
    word.save(BRAND / "logo-wordmark.png", optimize=True)
    print("icons written")


if __name__ == "__main__":
    main()
