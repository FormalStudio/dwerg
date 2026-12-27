"""Fetches the makers' product pictures and prepares the set the headphones panel draws.

    prepare.py CACHE OUT [SET ...]
    prepare.py --table
    prepare.py --sheet OUT NAME

models.json lists every model and colour, the ids that tell them apart, and the address and SHA-256 of each picture.
A download that does not match its checksum stops the run. "crop" takes the first or last of several things in one
picture. "white" is the level that is white in that source: Apple exported the older AirPods a step darker. CACHE keeps the originals between runs.

OUT gets <set>_<part>.webp and index.json (width and height of the thing in pixels, its real height in millimetres).
Each file has a border of RIM pixels around the thing that holds a soft shadow of its outline, which is what keeps white
plastic readable on the light surface. Parts:
left, right and case, all at the same 4 pixels per millimetre, so they stand next to each other at their true size;
duo, both buds in one small picture; whole, a headphone in one piece.

--table prints the table of docs/research/earbuds.md. --sheet draws the prepared set as NAME-dark.png and
NAME-light.png.
"""

import concurrent.futures
import hashlib
import json
import os
import re
import sys
import tempfile
import urllib.request

from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
# Everything is twice its largest logical size in docs/design/earbuds/spec.md.
PER_MM = 4
WHOLE = 280
DUO = 96
QUALITY = 90
RIM = 8
SHADE = 0.42


def load():
    with open(os.path.join(HERE, "models.json")) as file:
        return json.load(file)


def original(cache, part):
    path = os.path.join(cache, part["sha256"])
    if not os.path.exists(path):
        request = urllib.request.Request(part["url"], headers={"User-Agent": "Mozilla/5.0"})
        with urllib.request.urlopen(request, timeout=60) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != part["sha256"]:
            raise SystemExit(f"earbuds-art: the picture at {part['url']} has changed")
        # Several parts can use the same original. Only the final cache name is shared.
        with tempfile.TemporaryDirectory(dir=cache) as folder:
            pending = os.path.join(folder, "picture")
            with open(pending, "wb") as file:
                file.write(data)
            os.replace(pending, path)
    return path


def solid(alpha):
    return alpha.point(lambda a: 255 if a > 8 else 0)


def columns(image):
    """The things that stand side by side in one picture, as (left, right) pixel columns."""
    row = solid(image.getchannel("A")).reduce((1, image.height)).tobytes()
    runs = [m.span() for m in re.finditer(rb"[^\0]+", row)]
    return [run for run in runs if run[1] - run[0] > image.width / 20]


def picture(cache, name, part):
    image = Image.open(original(cache, part)).convert("RGBA")
    if crop := part.get("crop"):
        left, right = columns(image)[0 if crop == "first" else -1]
        image = image.crop((left, 0, right, image.height))
    image = image.crop(solid(image.getchannel("A")).getbbox())
    height = {"duo": DUO, "whole": WHOLE}.get(name) or round(part["mm"] * PER_MM)
    height = min(height, image.height)
    image = image.resize((round(image.width * height / image.height), height), Image.LANCZOS, reducing_gap=3)
    if white := part.get("white"):
        image = Image.merge("RGBA", [
            *(band.point(lambda v: min(255, round(v * 250 / white))) for band in image.split()[:3]),
            image.getchannel("A"),
        ])
    return image


def shaded(image):
    """The picture on its own shadow, RIM pixels larger on every side."""
    size = (image.width + 2 * RIM, image.height + 2 * RIM)
    front = Image.new("RGBA", size)
    front.paste(image, (RIM, RIM))
    shade = Image.new("L", size)
    shade.paste(image.getchannel("A"), (RIM, RIM + 1))
    back = Image.new("RGBA", size)
    back.putalpha(shade.filter(ImageFilter.GaussianBlur(2.2)).point(lambda a: round(a * SHADE)))
    return Image.alpha_composite(back, front)


def build(cache, out, wanted):
    os.makedirs(cache, exist_ok=True)
    os.makedirs(out, exist_ok=True)
    models = [m for m in load() if not wanted or m["set"] in wanted]
    jobs = [(m["set"], name, part) for m in models for name, part in m["parts"].items()]

    def one(job):
        name, part_name, part = job
        image = picture(cache, part_name, part)
        shaded(image).save(os.path.join(out, f"{name}_{part_name}.webp"), "WEBP", quality=QUALITY, method=6)
        return name, part_name, {"w": image.width, "h": image.height, **({"mm": part["mm"]} if "mm" in part else {})}

    index = {}
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for name, part_name, entry in pool.map(one, jobs):
            index.setdefault(name, {})[part_name] = entry
    with open(os.path.join(out, "index.json"), "w") as file:
        json.dump(index, file, indent=1, sort_keys=True)
    print(f"earbuds-art: {len(jobs)} pictures of {len(models)} models and colours")


def source(model):
    names = {
        "raw.githubusercontent.com": "librepods" if model["maker"] == "Apple" else "ear-web",
        "store.storeimages.cdn-apple.com": "Apple Store",
        "cdn.shopify.com": "nothing.tech",
    }
    links = {}
    for part in model["parts"].values():
        links.setdefault(names.get(part["url"].split("/")[2], "Nothing X"), part["url"])
    return ", ".join(f"[{name}]({url})" for name, url in links.items())


def table():
    lines = ["| Model | Number | Colour | Id | Parts | Source | Set |", "| --- | --- | --- | --- | --- | --- | --- |"]
    for m in load():
        ids = " ".join(f"`{i}`" for i in m.get("product_id") or m["fast_pair"])
        parts = ", ".join(m["parts"])
        if gone := m.get("no_picture"):
            parts += "; no " + ", ".join(gone)
        lines.append(f"| {m['maker'] + ' ' if m['maker'] != 'Apple' else ''}{m['model']} | {m['number']} | {m['color']} "
                     f"| {ids} | {parts} | {source(m)} | `{m['set']}` |")
    return "\n".join(lines)


def sheet(folder, dark):
    """Every model and colour at one scale, for a look at the edges."""
    ground, ink = ("#36363a", "#ffffff") if dark else ("#fafafb", "#222226")
    models = load()
    cell, label, across = (236, 132), 20, 9
    rows = -(-len(models) // across)
    page = Image.new("RGB", (cell[0] * across, (cell[1] + label) * rows), ground)
    font = ImageFont.load_default(11)
    for i, m in enumerate(models):
        x, y = i % across * cell[0], i // across * (cell[1] + label)
        names = [n for n in ("left", "right", "case", "whole") if n in m["parts"]]
        images = [Image.open(os.path.join(folder, f"{m['set']}_{n}.webp")) for n in names]
        gap = 4
        scale = min(0.42, (cell[0] - 24 - gap * (len(images) - 1)) / sum(im.width for im in images))
        images = [im.resize((round(im.width * scale), round(im.height * scale)), Image.LANCZOS) for im in images]
        left = x + (cell[0] - sum(im.width for im in images) - gap * (len(images) - 1)) // 2
        for im in images:
            page.paste(im, (left, y + cell[1] - 3 - im.height), im)
            left += im.width + gap
        text = f"{m['model']} {m['color']} {'' if m['maker'] == 'Apple' else m['number']}".replace(" with Wireless Charging Case", " wireless")
        ImageDraw.Draw(page).text((x + cell[0] // 2, y + cell[1]), text, ink, font, anchor="ma")
    return page


if __name__ == "__main__":
    if sys.argv[1:] == ["--table"]:
        print(table())
    elif sys.argv[1:2] == ["--sheet"] and len(sys.argv) == 4:
        for name in ("dark", "light"):
            sheet(sys.argv[2], name == "dark").save(f"{sys.argv[3]}-{name}.png", optimize=True)
    elif len(sys.argv) >= 3:
        build(sys.argv[1], sys.argv[2], set(sys.argv[3:]))
    else:
        sys.exit(__doc__)
