"""LabSetup logo, option C "atom array": writes every logo file to target/logo.

Copy app-icon.* to crates/lab-ui/ui/assets, and app-icon.svg (as icon.svg) and the logos to docs/images.
Usage: python scripts/dev/make_logo.py      (needs: pip install resvg_py pillow fonttools brotli)
All shapes are plain numbers below. The font is used only for small captions on the
social image and the preview sheet, and is written as outlines.
Optional: --font path/to/ibm-plex-sans-latin-wght-normal.woff2 (without it, those two are skipped).
"""
import argparse, base64, io, math
from pathlib import Path
import resvg_py
from PIL import Image

OUT = Path(__file__).resolve().parents[2] / "target/logo"
RED, BLACK, WHITE, GREY = "#DC0000", "#000", "#fff", "#A6A6AC"
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
SMALL = (16, 20, 24, 32)

def svg(w, h, body, title=None):
    t = f"<title>{title}</title>" if title else ""
    role = ' role="img"' if title else ""
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w:g} {h:g}"{role}>{t}{body}</svg>\n'

def rect(x, y, w, h, r, c):
    return f'<rect x="{x:g}" y="{y:g}" width="{w:g}" height="{h:g}" rx="{r:g}" fill="{c}"/>'

def atoms(n, first, pitch, red, grey, grey_col):
    """n x n atoms; the first column and the last row are red and make the L."""
    out = {RED: "", grey_col: ""}
    for i in range(n):
        for j in range(n):
            on = i == 0 or j == n - 1
            out[RED if on else grey_col] += f'<circle cx="{first+pitch*i:g}" cy="{first+pitch*j:g}" r="{(red if on else grey):g}"/>'
    return "".join(f'<g fill="{c}">{b}</g>' for c, b in out.items())

# ---- icon, 780 units. The white rim keeps the black frame visible on dark; on white it vanishes.
def master():
    return rect(0, 0, 780, 780, 76, WHITE) + rect(14, 14, 752, 752, 62, BLACK) + rect(58, 58, 664, 664, 44, WHITE) + atoms(4, 162, 152, 58, 40, GREY)

# ---- small icon: 3 x 3 atoms, placed on whole pixels for each size.
#      size: frame, pitch, red radius, grey radius, corner radius
HINT = {16: (1, 4, 2, 1, 2), 20: (1, 5, 2.5, 1.5, 2.5), 24: (1, 7, 3, 2, 3), 32: (2, 8, 4, 3, 4)}
SGREY = "#8E8E95"
def small(n=16):
    f, p, r, g, c = HINT[n]
    return rect(0, 0, n, n, c, BLACK) + rect(f, f, n-2*f, n-2*f, max(c-f, .5), WHITE) + atoms(3, n/2-p, p, r, g, SGREY)

# ---- "LabSetup" lettering, one line weight (58), cap height 455
def bowl(stem, fx=1, fy=1):
    """a, b, p are one shape, flipped: ring with an open end beside the stem."""
    dx = 73
    yo, yi = 163*math.sqrt(1-(dx/149)**2), 105*math.sqrt(1-(dx/91)**2)
    X = lambda x: f"{149+fx*(x-149):.1f}"
    Y = lambda y: f"{292+fy*(y-292):.1f}"
    a, b = (0, 1) if fx*fy > 0 else (1, 0)
    return (f'<path d="M{X(240)} {Y(292+stem)}V{Y(292)}A91 105 0 0 {a} {X(58)} {Y(292)}A91 105 0 0 {a} {X(222)} {Y(292+yi)}'
            f'V{Y(292+yo)}A149 163 0 0 {b} {X(0)} {Y(292)}A149 163 0 0 {b} {X(298)} {Y(292)}V{Y(292+stem)}Z"/>')

def word(colour, x, y):
    line = lambda d: f'<path d="{d}" fill="none" stroke="{colour}" stroke-width="58"/>'
    letters = [
        (line("M29 0V346A80 80 0 0 0 109 426H235"), 215),
        (bowl(163), 298),
        (bowl(292, -1, -1), 298),
        (line("M245 29H115C65 29 30 65 30 110C30 155 55 180 85 198L205 271C240 293 253 318 253 346C253 392 215 426 168 426H0"), 283),
        (line("M50 292H269A120 134 0 0 0 29 292A120 134 0 0 0 149 426H252"), 288),
        (line("M70 30V346A80 80 0 0 0 150 426H205M0 159H205"), 205),
        (line("M29 130V306A120 120 0 0 0 269 306V130"), 298),
        (bowl(298, -1, 1), 298)]
    out = ""
    for b, w in letters:
        out += f'<g transform="translate({x:g} {y})">{b}</g>'
        x += w + 70
    return f'<g fill="{colour}">{out}</g>', x - 70

def logo(dark):
    w_, x1 = word(WHITE, 850, 124)
    w = x1 + 124
    if dark:   # white rim outside the black plate
        plate = rect(0, 0, w, 780, 76, WHITE) + rect(14, 14, w-28, 752, 62, BLACK)
    else:
        plate = rect(0, 0, w, 780, 76, BLACK)
    return plate + rect(58, 58, 664, 664, 44, WHITE) + atoms(4, 162, 152, 58, 40, GREY) + w_, w

def png(s, w):
    return Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=s, width=w, skip_system_fonts=True)))).convert("RGBA")

def raster(n):
    return png(svg(n, n, small(n)) if n in SMALL else svg(780, 780, master()), n)

def uri(im):
    b = io.BytesIO(); im.save(b, "PNG")
    return "data:image/png;base64," + base64.b64encode(b.getvalue()).decode()

def captions(path):
    from fontTools.ttLib import TTFont
    from fontTools.varLib.instancer import instantiateVariableFont
    from fontTools.pens.svgPathPen import SVGPathPen
    from fontTools.pens.transformPen import TransformPen
    fonts = {w: instantiateVariableFont(TTFont(path), {"wght": w}) for w in (400, 600)}
    def text(s, x, y, size, fill, w=400, mid=False):
        f = fonts[w]; gs = f.getGlyphSet(); cm = f.getBestCmap(); k = size/f["head"].unitsPerEm; d = ""
        if mid: x -= sum(gs[cm[ord(c)]].width for c in s)*k/2
        for c in s:
            g = gs[cm[ord(c)]]; p = SVGPathPen(gs, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
            g.draw(TransformPen(p, (k, 0, 0, -k, x, y))); d += p.getCommands(); x += g.width*k
        return f'<path fill="{fill}" d="{d}"/>'
    return text

def social(T):
    body, w = logo(False); s = 1000/w
    b = rect(0, 0, 1280, 640, 0, "#fbfaf7") + f'<g transform="translate(140 176) scale({s:.5f})">{body}</g>'
    y = 176 + 780*s
    return svg(1280, 640, b + T("Design quantum-optics lab setups in 3D and 2D", 640, y+88, 38, "#17171b", 600, True)
               + T("qSIM Laboratory, Chiang Mai University", 640, y+138, 26, "#57575f", 400, True))

def sheet(T, rs):
    b = rect(0, 0, 1600, 1560, 0, "#fbfaf7") + T("LabSetup logo, final files", 60, 84, 40, "#17171b", 600)
    b += T("Option C, atom array. 16 to 32 px use the simple 3 x 3 version, 40 px and up use the full 4 x 4 version.", 60, 120, 19, "#57575f")
    def im(i, x, y, z=1): return f'<image x="{x}" y="{y}" width="{i.width*z}" height="{i.height*z}" href="{uri(i.resize((i.width*z, i.height*z), 0) if z > 1 else i)}"/>'
    for k, (bg, fg) in enumerate((("#ffffff", "#57575f"), ("#15161A", "#B4B4BA"))):
        y = 146 + k*334; b += rect(60, y, 1480, 322, 14, bg) + T("Real size", 88, y+36, 17, fg, 600); x = 88
        for n in SIZES:
            b += im(rs[n], x, y+292-n-20) + T(str(n), x, y+296, 14, fg); x += n + 58
    b += T("Small sizes, enlarged so you can see every pixel", 60, 850, 20, "#17171b", 600)
    for k, (bg, fg) in enumerate((("#ffffff", "#57575f"), ("#15161A", "#B4B4BA"))):
        x0 = 60 + k*750; b += rect(x0, 870, 730, 250, 14, bg); x = x0 + 24
        for n, z in ((16, 10), (20, 8), (24, 7), (32, 5)):
            b += im(rs[n], x, 896, z) + T(f"{n} px", x, 1096, 15, fg); x += n*z + 12
    b += T("Full logo", 60, 1168, 20, "#17171b", 600)
    for k, bg in enumerate(("#ffffff", "#15161A")):
        body, w = logo(k == 1); s = 640/w
        b += rect(60+k*750, 1188, 730, 240, 14, bg) + f'<g transform="translate({105+k*750} {1308-390*s:.1f}) scale({s:.5f})">{body}</g>'
    b += T("For light backgrounds", 60, 1460, 16, "#57575f") + T("For dark backgrounds", 810, 1460, 16, "#57575f")
    return svg(1600, 1490, b)

if __name__ == "__main__":
    ap = argparse.ArgumentParser(); ap.add_argument("--font"); font = ap.parse_args().font
    OUT.mkdir(parents=True, exist_ok=True)
    wr = lambda n, s: (OUT/n).write_text(s, encoding="utf-8", newline="\n")
    wr("app-icon.svg", svg(780, 780, master(), "LabSetup"))
    wr("app-icon-small.svg", svg(16, 16, small(16), "LabSetup"))
    for dark in (False, True):
        body, w = logo(dark); wr(f"labsetup-logo-{'dark' if dark else 'light'}.svg", svg(w, 780, body, "LabSetup"))
    rs = {n: raster(n) for n in SIZES}
    rs[256].save(OUT/"app-icon.png", optimize=True)
    rs[256].save(OUT/"app-icon.ico", sizes=[(n, n) for n in SIZES], append_images=[rs[n] for n in SIZES[:-1]])
    if font:
        T = captions(font)
        png(social(T), 1280).convert("RGB").save(OUT/"social-preview.png", optimize=True)
        png(sheet(T, rs), 1600).convert("RGB").save(OUT/"preview-sheet.png", optimize=True)
