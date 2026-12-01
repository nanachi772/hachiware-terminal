"""prod76: build assets/hachiware.ico from the existing mascot head (CAT in src/anim.rs) - the same picture the window icon uses (white 245 on black). python scripts/make-ico.py"""
import re, os
from PIL import Image
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
src = open(os.path.join(R, "src/anim.rs"), encoding="utf-8").read()
rows = re.findall(r'^\s*"([.X]{16})",?\]?;?', src.split("pub const CAT")[1].split("];")[0], re.M)
assert len(rows) == 16, rows
im = Image.new("RGB", (16, 16), (0, 0, 0))
for y, r in enumerate(rows):
    for x, c in enumerate(r):
        if c == "X": im.putpixel((x, y), (245, 245, 245))
big = im.resize((256, 256), Image.NEAREST)
os.makedirs(os.path.join(R, "assets"), exist_ok=True)
big.save(os.path.join(R, "assets/hachiware.ico"), sizes=[(s, s) for s in (16, 24, 32, 48, 64, 128, 256)], bitmap_format="png")
