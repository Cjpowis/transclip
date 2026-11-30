#!/usr/bin/env python3
"""Print the licence notices for everything built into the Transclip binary.

Run from the repository root after the build (so Cargo has the sources):

    python3 .github/scripts/notices.py > THIRD-PARTY-NOTICES.txt

It lists the Rust libraries `cargo tree` says are compiled into the binary for
Apple Silicon Macs, each with its licence, followed by every distinct licence
text found in those libraries' packages (shared texts are printed once). It
then adds ONNX Runtime, the speech engine that ort-sys links in as a
prebuilt library, with its own LICENSE and ThirdPartyNotices.txt for the
exact version linked. Those are kept in .github/notices/onnxruntime-<version>/
(SOURCE.txt there says where they came from), so nothing is downloaded; a
version with no folder there is an error.

Uses only Python's standard library. Fails (exit 1) rather than print a
partial list.
"""

import hashlib
import json
import os
import re
import subprocess
import sys

TARGET = "aarch64-apple-darwin"
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.I)
# The MIT permission notice, for a crate that says "MIT" but ships no file.
MIT_TEXT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def built_in():
    """(name, version) of every crate compiled into the binary, the root too."""
    out = run(
        "cargo", "tree", "--locked", "--target", TARGET, "-e", "normal",
        "--prefix", "none", "--format", "{p}",
    )
    crates = set()
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[1].startswith("v"):
            crates.add((parts[0], parts[1][1:]))
    return crates


def packages():
    meta = json.loads(run(
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--filter-platform", TARGET,
    ))
    root = meta["resolve"]["root"]
    by_key = {(p["name"], p["version"]): p for p in meta["packages"]}
    root_pkg = next(p for p in meta["packages"] if p["id"] == root)
    return by_key, root_pkg


def licence_files(pkg):
    folder = os.path.dirname(pkg["manifest_path"])
    names = sorted(
        f for f in os.listdir(folder)
        if LICENCE_FILE.match(f) and os.path.isfile(os.path.join(folder, f))
    )
    # A -sys crate can bundle C code with its own licence one folder down
    # (onig_sys's oniguruma/COPYING, say): include those too.
    if pkg["name"].endswith(("-sys", "_sys")):
        for sub in sorted(os.listdir(folder)):
            inner = os.path.join(folder, sub)
            if os.path.isdir(inner) and not sub.startswith("."):
                names += sorted(
                    os.path.join(sub, f) for f in os.listdir(inner)
                    if LICENCE_FILE.match(f) and os.path.isfile(os.path.join(inner, f))
                )
    if pkg.get("license_file"):
        extra = os.path.normpath(os.path.join(folder, pkg["license_file"]))
        if os.path.isfile(extra) and os.path.basename(extra) not in names:
            names.append(os.path.relpath(extra, folder))
    texts = []
    for name in names:
        with open(os.path.join(folder, name), encoding="utf-8", errors="replace") as f:
            texts.append((name, f.read().strip() + "\n"))
    return texts


def onnxruntime_version(by_key):
    """The ONNX Runtime version ort-sys downloads for this target."""
    ort = [p for (n, _), p in by_key.items() if n == "ort-sys"]
    if len(ort) != 1:
        sys.exit("notices: expected exactly one ort-sys in the build")
    table = os.path.join(os.path.dirname(ort[0]["manifest_path"]), "build", "download", "dist.tsv")
    found = set()
    with open(table, encoding="utf-8") as f:
        for line in f:
            if line.startswith(TARGET + "\t"):
                m = re.search(r"/ms@(\d+\.\d+\.\d+)/", line)
                if m:
                    found.add(m.group(1))
    if len(found) != 1:
        sys.exit(f"notices: could not tell the ONNX Runtime version from {table}: {sorted(found)}")
    return found.pop()


def onnxruntime_texts(version):
    """ONNX Runtime's LICENSE and ThirdPartyNotices.txt, kept in the repo."""
    folder = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "notices", f"onnxruntime-{version}")
    texts = []
    for name in ("LICENSE", "ThirdPartyNotices.txt"):
        path = os.path.normpath(os.path.join(folder, name))
        if not os.path.isfile(path):
            sys.exit(f"notices: the build links ONNX Runtime {version}, but {path} is missing. "
                     "Add that version's LICENSE and ThirdPartyNotices.txt, as Microsoft ships them.")
        with open(path, encoding="utf-8") as f:
            texts.append((name, f.read().strip() + "\n"))
    return texts


def main():
    if sys.argv[1:]:
        sys.exit(f"notices: takes no arguments (got {' '.join(sys.argv[1:])})")
    crates = built_in()
    by_key, root_pkg = packages()
    crates.discard((root_pkg["name"], root_pkg["version"]))

    missing = sorted(c for c in crates if c not in by_key)
    if missing:
        sys.exit(f"notices: cargo metadata does not know {missing}")

    texts = {}  # sha256 of the text -> (number, text, [crates])
    rows = []
    for key in sorted(crates, key=lambda c: (c[0].lower(), c[1])):
        pkg = by_key[key]
        expr = pkg.get("license") or "(no licence field)"
        refs = []
        for name, text in licence_files(pkg):
            digest = hashlib.sha256(" ".join(text.split()).encode()).hexdigest()
            if digest not in texts:
                texts[digest] = (len(texts) + 1, name, text, [])
            texts[digest][3].append(f"{key[0]} {key[1]}")
            refs.append(str(texts[digest][0]))
        if not refs:
            # Only a crate that may be used under MIT alone can take the
            # standard text: "MIT AND X" would need X's text too.
            if "MIT" not in expr or " AND " in expr:
                sys.exit(f"notices: {key[0]} {key[1]} ({expr}) ships no licence text")
            holders = ", ".join(pkg.get("authors") or []) or f"the {key[0]} developers"
            refs.append(f"MIT (standard text, at the end); Copyright (c) {holders}")
        rows.append((f"{key[0]} {key[1]}", expr, pkg.get("repository") or "", ", ".join(refs)))

    out = sys.stdout
    out.write(f"Third-party notices for Transclip {root_pkg['version']}\n")
    out.write("=" * 60 + "\n\n")
    out.write(
        "Transclip is MIT-licensed (see LICENSE). The program includes the\n"
        "open-source software listed here. Each library's licence text, as it\n"
        "ships with the library, follows the list; identical texts are printed\n"
        "once and numbered.\n\n"
        "SQLite, built in through libsqlite3-sys, is in the public domain.\n"
        "The speech model is not part of this download: Homebrew installs it\n"
        "separately, and it is licensed by NVIDIA Corporation under the NVIDIA\n"
        "Open Model License.\n\n"
    )

    ort_version = onnxruntime_version(by_key)
    out.write(f"Part 1: ONNX Runtime {ort_version}\n" + "-" * 60 + "\n\n")
    out.write(
        f"Transclip links ONNX Runtime {ort_version} (Copyright (c) Microsoft\n"
        "Corporation, MIT License), the engine that runs the speech model.\n\n"
    )
    for name, text in onnxruntime_texts(ort_version):
        out.write(f"ONNX Runtime {name}:\n\n{text}\n")

    out.write(f"Part 2: Rust libraries ({len(rows)})\n" + "-" * 60 + "\n\n")
    for name, expr, repo, refs in rows:
        out.write(f"{name}\n  Licence: {expr}\n")
        if repo:
            out.write(f"  Source: {repo}\n")
        out.write(f"  Licence text: {refs}\n")
    out.write("\n")

    out.write(f"Part 3: Licence texts ({len(texts)})\n" + "-" * 60 + "\n\n")
    for number, name, text, users in sorted(texts.values()):
        out.write(f"[{number}] {name}, from: {', '.join(users)}\n\n{text}\n")
    out.write("[MIT (standard text)] for a library whose package has no licence file\n\n" + MIT_TEXT)

    print(f"notices: {len(rows)} libraries, {len(texts)} distinct texts, "
          f"ONNX Runtime {ort_version}", file=sys.stderr)


if __name__ == "__main__":
    main()
