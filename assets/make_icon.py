"""Génère l'icône de Ferrisdesk : un petit crabe orange (clin d'œil à Rust) assis
sur un bureau, dans un carré arrondi sombre.

    python -I assets/make_icon.py

Python pur, sans dépendance : le dessin est décrit une seule fois (liste `OPS`,
en unités 256 x 256) puis rendu en pixels (rasteriseur maison, lissage par
sous-échantillonnage) et en SVG. Sorties, dans assets/ et docs/ :

    assets/ferrisdesk.ico   icône de l'exe et de la zone de notification (16 à 256 px)
    assets/ferrisdesk.svg   le dessin vectoriel
    assets/icon-512.png     pour le README et les réseaux
    docs/favicon.ico        favicon de la page GitHub Pages (16, 32, 48 px)
    docs/favicon.svg        favicon vectoriel
    docs/icon-192.png       icône d'écran d'accueil / apple-touch-icon
"""
import math
import operator
import pathlib
import struct
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
DOCS = ROOT / "docs"

BG = "#1c1c24"      # fond du carré
RUST = "#e6501f"    # corps et pinces
RUST_D = "#bf3f16"  # pattes et bras (un cran plus sombre)
RUST_L = "#f47a45"  # reflet
DESK = "#5b5b78"    # bureau
DESK_L = "#74749a"  # tranche du bureau
WHITE = "#ffffff"

# (type, paramètres..., couleur) — unités 256 x 256
OPS = [
    ("rrect", 0, 0, 256, 256, 58, BG),
    # bureau
    ("rrect", 26, 214, 230, 240, 9, DESK),
    ("rrect", 26, 214, 230, 222, 4, DESK_L),
    # pattes (trois de chaque côté)
    ("line", 70, 164, 36, 186, 11, RUST_D),
    ("line", 80, 178, 52, 206, 11, RUST_D),
    ("line", 96, 188, 80, 212, 11, RUST_D),
    ("line", 186, 164, 220, 186, 11, RUST_D),
    ("line", 176, 178, 204, 206, 11, RUST_D),
    ("line", 160, 188, 176, 212, 11, RUST_D),
    # bras
    ("line", 62, 138, 44, 104, 15, RUST_D),
    ("line", 194, 138, 212, 104, 15, RUST_D),
    # pinces : un disque entaillé en V
    ("ellipse", 40, 82, 25, 25, RUST),
    ("poly", [(40, 84), (22, 46), (58, 46)], BG),
    ("ellipse", 216, 82, 25, 25, RUST),
    ("poly", [(216, 84), (198, 46), (234, 46)], BG),
    # tiges des yeux
    ("line", 102, 112, 98, 78, 11, RUST_D),
    ("line", 154, 112, 158, 78, 11, RUST_D),
    # corps
    ("ellipse", 128, 146, 80, 52, RUST),
    ("ellipse", 106, 124, 34, 13, RUST_L),
    # yeux
    ("ellipse", 97, 70, 17, 17, WHITE),
    ("ellipse", 159, 70, 17, 17, WHITE),
    ("ellipse", 99, 71, 7, 8, BG),
    ("ellipse", 157, 71, 7, 8, BG),
]

# ---------------------------------------------------------------- rendu en pixels
S = 1536          # taille du rendu maître (divisible par 16, 24, 32, 48, 64, 128, 192, 256, 512)
K = S / 256.0


def rgba(h):
    return bytes([int(h[i:i + 2], 16) for i in (1, 3, 5)]) + b"\xff"


class Canvas:
    def __init__(self):
        self.buf = bytearray(S * S * 4)

    def fill(self, y, x0, x1, c):
        if y < 0 or y >= S:
            return
        a = max(0, math.ceil(x0 - 0.5))
        b = min(S, math.floor(x1 - 0.5) + 1)
        if b > a:
            self.buf[(y * S + a) * 4:(y * S + b) * 4] = c * (b - a)

    def ellipse(self, cx, cy, rx, ry, c):
        cx, cy, rx, ry = cx * K, cy * K, rx * K, ry * K
        for y in range(max(0, int(cy - ry)), min(S, int(cy + ry) + 1)):
            dy = (y + 0.5 - cy) / ry
            if abs(dy) <= 1:
                dx = rx * math.sqrt(1 - dy * dy)
                self.fill(y, cx - dx, cx + dx, c)

    def poly(self, pts, c):  # convexe
        pts = [(x * K, y * K) for x, y in pts]
        ys = [p[1] for p in pts]
        for y in range(max(0, int(min(ys))), min(S, int(max(ys)) + 1)):
            yc = y + 0.5
            xs = []
            for i in range(len(pts)):
                (xa, ya), (xb, yb) = pts[i], pts[(i + 1) % len(pts)]
                if (ya <= yc < yb) or (yb <= yc < ya):
                    xs.append(xa + (yc - ya) * (xb - xa) / (yb - ya))
            if len(xs) >= 2:
                self.fill(y, min(xs), max(xs), c)

    def line(self, x0, y0, x1, y1, w, c):  # capsule
        r = w / 2.0
        self.ellipse(x0, y0, r, r, c)
        self.ellipse(x1, y1, r, r, c)
        d = math.hypot(x1 - x0, y1 - y0)
        nx, ny = -(y1 - y0) / d * r, (x1 - x0) / d * r
        self.poly([(x0 + nx, y0 + ny), (x0 - nx, y0 - ny), (x1 - nx, y1 - ny), (x1 + nx, y1 + ny)], c)

    def rrect(self, x0, y0, x1, y1, r, c):
        x0, y0, x1, y1, r = x0 * K, y0 * K, x1 * K, y1 * K, r * K
        for y in range(max(0, int(y0)), min(S, int(y1) + 1)):
            yc = y + 0.5
            if yc < y0 or yc > y1:
                continue
            inset = 0.0
            if yc < y0 + r:
                inset = r - math.sqrt(max(0.0, r * r - (y0 + r - yc) ** 2))
            elif yc > y1 - r:
                inset = r - math.sqrt(max(0.0, r * r - (yc - (y1 - r)) ** 2))
            self.fill(y, x0 + inset, x1 - inset, c)


def render():
    cv = Canvas()
    for op in OPS:
        kind, *a = op
        c = rgba(a[-1])
        args = a[:-1]
        getattr(cv, kind)(*args, c)
    return cv.buf


def down(src, n, f):
    """Réduit une image RGBA (n x n, alpha droit) d'un facteur entier f, en moyennant
    les blocs f x f en alpha prémultiplié."""
    m = n // f
    out = bytearray(m * m * 4)
    mul = operator.mul
    for ty in range(m):
        for tx in range(m):
            sr = sg = sb = sa = 0
            for dy in range(f):
                off = ((ty * f + dy) * n + tx * f) * 4
                row = src[off:off + f * 4]
                A = row[3::4]
                sa += sum(A)
                sr += sum(map(mul, row[0::4], A))
                sg += sum(map(mul, row[1::4], A))
                sb += sum(map(mul, row[2::4], A))
            o = (ty * m + tx) * 4
            if sa:
                out[o] = round(sr / sa)
                out[o + 1] = round(sg / sa)
                out[o + 2] = round(sb / sa)
                out[o + 3] = round(sa / (f * f))
    return out, m


# ---------------------------------------------------------------- formats
def png(pix, n):
    raw = b"".join(b"\x00" + bytes(pix[y * n * 4:(y + 1) * n * 4]) for y in range(n))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def dib(pix, n):
    """Image d'icône classique (BMP 32 bits + masque) : acceptée partout."""
    head = struct.pack("<IiiHHIIiiII", 40, n, n * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    rows = []
    for y in range(n - 1, -1, -1):  # de bas en haut, BGRA
        r = bytearray()
        for x in range(n):
            o = (y * n + x) * 4
            r += bytes((pix[o + 2], pix[o + 1], pix[o], pix[o + 3]))
        rows.append(bytes(r))
    mask = b"\x00" * (((n + 31) // 32) * 4 * n)
    return head + b"".join(rows) + mask


def ico(frames):
    """frames : liste de (taille, pixels). PNG pour 64 px et plus, BMP en dessous."""
    datas = [(n, png(p, n) if n >= 64 else dib(p, n)) for n, p in frames]
    out = struct.pack("<HHH", 0, 1, len(datas))
    off = 6 + 16 * len(datas)
    body = b""
    for n, d in datas:
        out += struct.pack("<BBBBHHII", 0 if n >= 256 else n, 0 if n >= 256 else n, 0, 0, 1, 32, len(d), off + len(body))
        body += d
    return out + body


def svg():
    parts = ['<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256" role="img" aria-label="Ferrisdesk">']
    for kind, *a in OPS:
        c = a[-1]
        p = a[:-1]
        if kind == "rrect":
            parts.append(f'<rect x="{p[0]}" y="{p[1]}" width="{p[2] - p[0]}" height="{p[3] - p[1]}" rx="{p[4]}" fill="{c}"/>')
        elif kind == "ellipse":
            parts.append(f'<ellipse cx="{p[0]}" cy="{p[1]}" rx="{p[2]}" ry="{p[3]}" fill="{c}"/>')
        elif kind == "poly":
            parts.append('<polygon points="' + " ".join(f"{x},{y}" for x, y in p[0]) + f'" fill="{c}"/>')
        elif kind == "line":
            parts.append(f'<line x1="{p[0]}" y1="{p[1]}" x2="{p[2]}" y2="{p[3]}" stroke="{c}" stroke-width="{p[4]}" stroke-linecap="round"/>')
    parts.append("</svg>")
    return "\n".join(parts) + "\n"


def main():
    ASSETS.mkdir(exist_ok=True)
    DOCS.mkdir(exist_ok=True)
    print("rendu maître…")
    master = render()
    sizes = {}
    sizes[512], _ = down(master, S, 3)
    sizes[256], _ = down(master, S, 6)
    sizes[192], _ = down(master, S, 8)
    sizes[128], _ = down(sizes[256], 256, 2)
    sizes[64], _ = down(sizes[128], 128, 2)
    sizes[32], _ = down(sizes[64], 64, 2)
    sizes[16], _ = down(sizes[32], 32, 2)
    sizes[48], _ = down(master, S, 32)
    sizes[24], _ = down(sizes[48], 48, 2)

    (ASSETS / "ferrisdesk.ico").write_bytes(ico([(n, sizes[n]) for n in (16, 24, 32, 48, 64, 128, 256)]))
    (ASSETS / "icon-512.png").write_bytes(png(sizes[512], 512))
    (ASSETS / "ferrisdesk.svg").write_text(svg(), encoding="utf-8")
    (DOCS / "favicon.ico").write_bytes(ico([(n, sizes[n]) for n in (16, 32, 48)]))
    (DOCS / "favicon.svg").write_text(svg(), encoding="utf-8")
    (DOCS / "icon-192.png").write_bytes(png(sizes[192], 192))
    print("ok")


if __name__ == "__main__":
    main()
