#!/usr/bin/env python3
"""Packs imkr-desktop for handing out: the program, the README and the licence
texts of everything in it.

    python3 package.py [--licences FILE]

Builds the release and writes out/imkr-desktop-VERSION-PLATFORM.tar.gz. With
--licences only the texts are written, to FILE. It stops if the licence of
something in the program is not covered.
"""

import json
import os
import platform
import re
import subprocess
import sys
import tarfile
from collections import defaultdict
from io import BytesIO
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
TEXTS = re.compile(r"(un)?licen[cs]e|copying|notice|copyright", re.IGNORECASE)
MIT = """\
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""
RULE = "=" * 80


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=HERE, check=True, capture_output=True, text=True).stdout


def target():
    version = subprocess.run(["rustc", "-vV"], check=True, capture_output=True, text=True).stdout
    return re.search(r"^host: (.+)$", version, re.MULTILINE)[1]


def in_the_program():
    """Every package that ends up in the program, and what is used to build those."""
    told = json.loads(cargo("metadata", "--locked", "--format-version", "1", "--filter-platform", target()))
    nodes = {node["id"]: node for node in told["resolve"]["nodes"]}
    seen, rest = set(), [told["resolve"]["root"]]
    while rest:
        name = rest.pop()
        if name in seen:
            continue
        seen.add(name)
        for dep in nodes[name]["deps"]:
            # Not what only tests or build scripts need.
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                rest.append(dep["pkg"])
    packages = [package for package in told["packages"] if package["id"] in seen]
    # imkr's own texts are files beside this one.
    return sorted((p for p in packages if p["source"]), key=lambda p: (p["name"], p["version"]))


def own_texts(package):
    folder = Path(package["manifest_path"]).parent
    files = [f for f in folder.iterdir() if TEXTS.match(f.name)]
    files += [f for d in files if d.is_dir() for f in d.iterdir()]
    if package["license_file"]:
        files.append(folder / package["license_file"])
    # A package names the file itself: nothing else of this machine goes into the archive.
    inside = {f.resolve() for f in files if f.is_file() and f.resolve().is_relative_to(folder.resolve())}
    texts = [f.read_text(encoding="utf-8", errors="replace").strip() for f in sorted(inside)]
    return [text for text in texts if text]


def standard_text(package):
    """For one published without a text: that of the licence it names."""
    names = re.split(r"\s+OR\s+|/", package["license"] or "")
    if "MIT" in names:
        authors = ", ".join(re.sub(r"\s*<.*?>", "", a) for a in package["authors"])
        return f"MIT License\n\nCopyright (c) {authors or 'the authors of ' + package['name']}\n\n{MIT}".strip()
    if "Apache-2.0" in names:
        return (ROOT / "LICENSE-APACHE").read_text().strip()
    return None


def licences():
    users, uncovered, sources = defaultdict(list), [], []
    packages = in_the_program()
    for package in packages:
        name = f"{package['name']} {package['version']}"
        texts = own_texts(package) or [standard_text(package)]
        if None in texts:
            uncovered.append(f"{name}: {package['license']}")
            continue
        for text in texts:
            users[text].append(name)
        if "MPL" in (package["license"] or "") and " OR " not in package["license"]:
            sources.append(f"{name}: https://crates.io/api/v1/crates/{package['name']}/{package['version']}/download")
    if uncovered:
        sys.exit("no licence text for\n  " + "\n  ".join(uncovered))
    # What imkr's web page is made of is in imkr, and so in here.
    for file in sorted((ROOT / "web/vendor").glob("LICENSE-*")):
        users[file.read_text().strip()].append(f"{file.name.removeprefix('LICENSE-')}, in imkr's web page")
    users[(ROOT / "LICENSE-APACHE").read_text().strip()].append("the Rust standard library")
    parts = [
        "imkr-desktop is under the licences in LICENSE-MIT and LICENSE-APACHE. It contains the\n"
        f"{len(packages)} packages below and a few other things, each group followed by its licence.",
        "Under the Mozilla Public License 2.0, used unchanged. Their source:\n" + "\n".join(sources),
    ]
    parts += ["\n".join(names) + "\n\n" + text for text, names in sorted(users.items(), key=lambda i: i[1])]
    return f"\n\n{RULE}\n".join(parts) + "\n"


def main():
    if sys.argv[1:2] == ["--licences"] and len(sys.argv) == 3:
        Path(sys.argv[2]).write_text(licences(), encoding="utf-8")
        return
    if sys.argv[1:]:
        sys.exit(__doc__)
    texts = licences()
    subprocess.run(["cargo", "build", "--release", "--locked"], cwd=HERE, check=True)
    told = json.loads(cargo("metadata", "--locked", "--no-deps", "--format-version", "1"))
    version = told["packages"][0]["version"]
    name = f"imkr-desktop-{version}-{platform.system().lower()}-{platform.machine()}"
    archive = ROOT / "out" / f"{name}.tar.gz"
    archive.parent.mkdir(exist_ok=True)
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(Path(told["target_directory"]) / "release/imkr-desktop", f"{name}/imkr-desktop")
        tar.add(HERE / "README.md", f"{name}/README.md")
        for licence in ("LICENSE-MIT", "LICENSE-APACHE"):
            tar.add(ROOT / licence, f"{name}/{licence}")
        entry = tarfile.TarInfo(f"{name}/THIRD-PARTY.txt")
        entry.size = len(texts.encode())
        entry.mtime = int(os.environ.get("SOURCE_DATE_EPOCH", archive.parent.stat().st_mtime))
        tar.addfile(entry, BytesIO(texts.encode()))
    print(archive)


if __name__ == "__main__":
    main()
