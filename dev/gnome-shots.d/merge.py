"""merge.py <geometry.json> <measured.json>...: puts the measured scenes in the first file, one actor per line."""
import json
import os
import sys

target, *sources = sys.argv[1:]
scenes = {}
for path in ([target] if os.path.exists(target) else []) + sources:
    with open(path) as f:
        scenes.update(json.load(f))
row = json.JSONEncoder(ensure_ascii=False, separators=(",", ":")).encode
with open(target, "w") as f:
    f.write("{\n" + ",\n".join(f"{row(name)}: [\n" + ",\n".join(map(row, rows)) + "\n]"
                              for name, rows in scenes.items()) + "\n}\n")
