"""python3 -m unittest discover dev/earbuds-art

No network. With EARBUDS_ART set to a prepared folder it also checks the files in it.
"""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import os
import re
import tempfile
import threading
import unittest
from unittest.mock import patch

import prepare

DOC = os.path.join(prepare.HERE, "../../docs/research/earbuds.md")
BUDS = {"left", "right", "case", "duo"}
# Colours nobody can show in full yet. A new entry here is a decision, not a fix.
KNOWN_GAPS = {"b191_black": ["case"]}


class Models(unittest.TestCase):
    def setUp(self):
        self.models = prepare.load()

    def test_two_parts_can_fetch_the_same_original_at_once(self):
        data = b"one source for two parts"
        part = {"url": "https://example.invalid/photo", "sha256": hashlib.sha256(data).hexdigest()}
        ready = threading.Barrier(2, timeout=5)
        replace = os.replace

        def together(source, target):
            ready.wait()
            replace(source, target)

        with tempfile.TemporaryDirectory() as cache, ThreadPoolExecutor(2) as pool:
            with patch.object(prepare.urllib.request, "urlopen", side_effect=lambda *a, **k: io.BytesIO(data)), \
                    patch.object(os, "replace", together):
                paths = list(pool.map(lambda _: prepare.original(cache, part), range(2)))
            self.assertEqual(paths[0], paths[1])
            self.assertEqual(os.listdir(cache), [part["sha256"]])
            with open(paths[0], "rb") as file:
                self.assertEqual(file.read(), data)

    def test_every_model_and_colour_has_its_pictures(self):
        gaps = {}
        for m in self.models:
            want = {"whole"} if "whole" in m["parts"] else BUDS
            if missing := sorted(want - set(m["parts"])):
                gaps[m["set"]] = missing
        self.assertEqual(gaps, KNOWN_GAPS)

    def test_every_picture_has_an_address_and_a_checksum(self):
        for m in self.models:
            for name, part in m["parts"].items():
                with self.subTest(set=m["set"], part=name):
                    self.assertTrue(part["url"].startswith("https://"))
                    self.assertRegex(part["sha256"], r"^[0-9a-f]{64}$")
                    self.assertEqual("mm" in part, name in ("left", "right", "case"))

    def test_an_id_names_one_colour(self):
        seen = {}
        for m in self.models:
            for i in m.get("fast_pair", []):
                self.assertNotIn(i, seen)
                seen[i] = m["set"]
        self.assertEqual(len({m["set"] for m in self.models}), len(self.models))

    def test_the_document_shows_this_table(self):
        with open(DOC) as file:
            rows = [line for line in file.read().splitlines() if re.search(r"\| `[a-z0-9_]+` \|$", line)]
        self.assertEqual(rows, prepare.table().splitlines()[2:])

    @unittest.skipUnless("EARBUDS_ART" in os.environ, "EARBUDS_ART is not set")
    def test_the_prepared_set_is_whole(self):
        for m in self.models:
            for name in m["parts"]:
                path = os.path.join(os.environ["EARBUDS_ART"], f"{m['set']}_{name}.webp")
                with self.subTest(path=path), prepare.Image.open(path) as image:
                    self.assertEqual(image.mode, "RGBA")
                    self.assertLess(image.getchannel("A").getextrema()[0], 8)


if __name__ == "__main__":
    unittest.main()
