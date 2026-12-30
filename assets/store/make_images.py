"""Images du paquet du Store, à partir de assets/icon-512.png : python make_images.py <dossier>"""
import os
import sys

from PIL import Image

ici = os.path.dirname(os.path.abspath(__file__))
source = Image.open(os.path.join(ici, "..", "icon-512.png")).convert("RGBA")
sortie = sys.argv[1]
os.makedirs(sortie, exist_ok=True)


def faire(nom, l, h, part):
    c = round(min(l, h) * part)
    im = Image.new("RGBA", (l, h), (0, 0, 0, 0))
    im.alpha_composite(source.resize((c, c), Image.LANCZOS), ((l - c) // 2, (h - c) // 2))
    im.save(os.path.join(sortie, nom + ".png"), optimize=True)


for nom, l, h, part in [
    ("StoreLogo", 50, 50, 1.0),
    ("Square44x44Logo", 44, 44, 1.0),
    ("Square71x71Logo", 71, 71, 0.8),
    ("Square150x150Logo", 150, 150, 0.66),
    ("Wide310x150Logo", 310, 150, 0.66),
    ("Square310x310Logo", 310, 310, 0.66),
]:
    for e in (100, 200):
        faire(f"{nom}.scale-{e}", l * e // 100, h * e // 100, part)
# Barre des tâches, menu Démarrer, Alt+Tab : sans plaque de couleur derrière.
for t in (16, 24, 32, 48, 256):
    for forme in ("", "_altform-unplated", "_altform-lightunplated"):
        faire(f"Square44x44Logo.targetsize-{t}{forme}", t, t, 1.0)
