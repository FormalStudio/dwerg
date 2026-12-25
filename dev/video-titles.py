#!/usr/bin/env python3
"""Writes crates/dwerg-comp/src/wm/video-titles.txt: what Chromium and Firefox call a video in a window of its own."""

import hashlib
import json
import re
import subprocess
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from html import unescape
from pathlib import Path

OUT = Path(__file__).parent.parent / "crates/dwerg-comp/src/wm/video-titles.txt"
# Chromium has another one for macOS.
CHROMIUM = "Picture in picture"
FIREFOX = re.compile(r"^pictureinpicture-player-title = *(\S.*)$", re.M)


def fetch(url):
    with urllib.request.urlopen(url, timeout=60) as answer:
        return answer.read().decode()


def head(repo):
    said = subprocess.run(["git", "ls-remote", f"https://github.com/{repo}", "refs/heads/main"], check=True, capture_output=True)
    revision = said.stdout.decode().split()[0]
    return f"{repo} {revision}", f"https://raw.githubusercontent.com/{repo}/{revision}/"


def chromium(at):
    app = at + "chrome/app/"
    # The name of a translation is made of the English text, as in tools/grit/grit/extern/tclib.py.
    name = int(hashlib.md5(CHROMIUM.encode()).hexdigest()[:16], 16) & 0x7FFF_FFFF_FFFF_FFFF
    text = re.compile(f'<translation id="{name}">([^<]+)</translation>')
    files = re.findall(r'<file path="(resources/generated_resources_[^"]+)"', fetch(app + "generated_resources.grd"))
    return files, lambda file: [unescape(said) for said in text.findall(fetch(app + file))]


def firefox(at, repo):
    listed = fetch(f"https://api.github.com/repos/{repo}/contents?ref={at.split('/')[-2]}")
    places = [entry["name"] for entry in json.loads(listed) if entry["type"] == "dir"]

    def read(place):
        try:
            return [said.strip() for said in FIREFOX.findall(fetch(f"{at}{place}/toolkit/toolkit/pictureinpicture/pictureinpicture.ftl"))]
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise
            return []

    return places, read


titles, sources = {CHROMIUM, "Picture-in-Picture"}, []
with ThreadPoolExecutor(8) as pool:
    for repo, look in [("chromium/chromium", chromium), ("mozilla-l10n/firefox-l10n", lambda at: firefox(at, repo))]:
        source, at = head(repo)
        places, read = look(at)
        found = list(pool.map(read, places))
        print(f"{repo}: {sum(map(bool, found))} of {len(places)} languages", file=sys.stderr)
        titles.update(title for said in found for title in said)
        sources.append(source)
header = [f"# By dev/video-titles.py from {source}" for source in sources]
OUT.write_text("\n".join([*header, *sorted(titles)]) + "\n")
