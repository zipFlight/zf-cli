#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Writes THIRD-PARTY-NOTICES.md: everything that ships inside ZipFlight's installers that
is not ZipFlight's own, with its licence and the licence texts found in its source.

  tools/notices.py            write the file
  tools/notices.py --check    only check: fails when a licence is not one `deny.toml` allows,
                              or when the file in the repository is out of date

Covered: the Rust crates the app and `zf` are linked from (for every platform, so the list is
a little longer than what one installer holds), the JavaScript packages in the app's bundle,
the built-in font, and ffmpeg with x264. Needs `cargo` and, for the JavaScript part,
`npm install` done in `app/`.
"""
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-NOTICES.md"
ROOTS = ["zipflight-app", "zf-cli"]
TEXT_NAMES = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.I)
# Bundled by hand: (name, version, licence, where from, folder with its licence text).
OTHERS = [
    ("DejaVu Sans Bold (font)", "2.37", "Bitstream Vera and Arev licences, public-domain changes",
     "https://dejavu-fonts.github.io", ROOT / "crates/zf-render/assets"),
]


def allowed_licences():
    # Read by hand: Python before 3.11 has no TOML reader of its own.
    text = (ROOT / "deny.toml").read_text(encoding="utf-8")
    block = re.search(r"^allow\s*=\s*\[(.*?)\]", text, re.S | re.M)
    if not block:
        sys.exit("deny.toml has no list of allowed licences")
    return set(re.findall(r'"([^"]+)"', block.group(1)))


def permitted(expression, allow):
    """Whether an SPDX expression can be met with allowed licences alone. Handles the forms
    crates use: names joined by OR, AND and `/`, WITH exceptions, and brackets."""
    text = expression.replace("/", " OR ")
    tokens = re.findall(r"\(|\)|[^\s()]+", text)
    pos = 0

    def atom():
        nonlocal pos
        if tokens[pos] == "(":
            pos += 1
            value = either()
            pos += 1  # the closing bracket
            return value
        name = tokens[pos]
        pos += 1
        if pos + 1 < len(tokens) and tokens[pos].upper() == "WITH":
            name = f"{name} WITH {tokens[pos + 1]}"
            pos += 2
        return name in allow or name.removesuffix("+") in allow

    def both():
        nonlocal pos
        value = atom()
        while pos < len(tokens) and tokens[pos].upper() == "AND":
            pos += 1
            value = atom() and value
        return value

    def either():
        nonlocal pos
        value = both()
        while pos < len(tokens) and tokens[pos].upper() == "OR":
            pos += 1
            value = both() or value
        return value

    try:
        return either() and pos == len(tokens)
    except IndexError:
        return False


def texts_in(folder):
    found = []
    for path in sorted(pathlib.Path(folder).iterdir()) if pathlib.Path(folder).is_dir() else []:
        if path.is_file() and TEXT_NAMES.match(path.name) and path.stat().st_size < 200_000:
            found.append(path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip())
    return found


def rust_packages():
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8").stdout)
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [p["id"] for p in meta["packages"] if p["name"] in ROOTS]
    seen = set()
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            # What is linked in: not build scripts' or tests' dependencies.
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    packages = []
    for pid in seen:
        p = by_id[pid]
        if p["source"] is None:  # ZipFlight's own crates
            continue
        folder = pathlib.Path(p["manifest_path"]).parent
        packages.append((p["name"], p["version"], p["license"] or "see its licence file",
                         p["repository"] or p["homepage"] or "", folder))
    return packages


def js_packages():
    modules = ROOT / "app/node_modules"
    if not modules.is_dir():
        sys.exit("app/node_modules is missing: run `npm install` in app/ first")
    listed = json.loads(subprocess.run(
        [shutil.which("npm") or "npm", "ls", "--omit=dev", "--all", "--json"],
        cwd=ROOT / "app", capture_output=True, text=True, encoding="utf-8").stdout)
    names = set()

    def walk(node):
        for name, dep in (node.get("dependencies") or {}).items():
            if name not in names:
                names.add(name)
                walk(dep)

    walk(listed)
    packages = []
    for name in names:
        folder = modules / name
        if not (folder / "package.json").is_file():
            continue
        info = json.loads((folder / "package.json").read_text(encoding="utf-8"))
        licence = info.get("license") or "see its licence file"
        if isinstance(licence, dict):
            licence = licence.get("type", "see its licence file")
        repo = info.get("repository") or info.get("homepage") or ""
        if isinstance(repo, dict):
            repo = repo.get("url", "")
        repo = re.sub(r"^git\+|\.git$", "", repo)
        packages.append((name, info.get("version", ""), licence, repo, folder))
    return packages


def main():
    check = "--check" in sys.argv[1:]
    allow = allowed_licences()
    rust, js = rust_packages(), js_packages()
    refused = [f"{n} {v}: {l}" for n, v, l, _, _ in rust + js if not permitted(l, allow)]
    if refused:
        print("Licences that deny.toml does not allow:", *refused, sep="\n  ", file=sys.stderr)
        sys.exit(1)

    lines = [
        "# Third-party notices",
        "",
        "ZipFlight itself is licensed under AGPL-3.0-or-later (see `LICENSE`). Its installers also",
        "hold the work of others, listed here with their licences. The licence texts found in their",
        "sources follow the lists. This file is written by `tools/notices.py`; do not edit it.",
        "",
        "## ffmpeg and x264",
        "",
        "The installers hold `ffmpeg` and `ffprobe` as separate programs, built by",
        "`tools/build-ffmpeg.sh` from the sources that script names by commit:",
        "FFmpeg (https://ffmpeg.org, source https://github.com/FFmpeg/FFmpeg) under the GNU General",
        "Public License version 3 or later in this configuration, with x264",
        "(https://www.videolan.org/developers/x264.html, source https://github.com/mirror/x264)",
        "under the GNU General Public License version 2 or later. `FFMPEG-BUILD.txt` beside the",
        "programs gives the exact commits and build options. The text of the GPL version 3 is in",
        "`licenses/GPL-3.0.txt`.",
        "",
    ]
    texts = {}  # hash -> (text, [who])

    def table(title, packages):
        lines.extend([f"## {title}", "", "| Name | Version | Licence | Source |", "|---|---|---|---|"])
        for name, version, licence, repo, folder in sorted(packages, key=lambda p: (p[0].lower(), p[1])):
            lines.append(f"| {name} | {version} | {licence} | {repo} |")
            for text in texts_in(folder):
                key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
                texts.setdefault(key, (text, []))[1].append(f"{name} {version}")
        lines.append("")

    table("Other bundled files", OTHERS)
    table("Rust crates", rust)
    table("JavaScript packages", js)
    lines.extend(["## Licence texts", ""])
    for text, who in sorted(texts.values(), key=lambda t: (-len(t[1]), t[1][0].lower())):
        lines.extend([f"### {', '.join(sorted(set(who), key=str.lower))}", "", "```text", text.replace("```", "'''"), "```", ""])
    content = "\n".join(lines)

    if check:
        if not OUT.is_file() or OUT.read_text(encoding="utf-8") != content:
            sys.exit("THIRD-PARTY-NOTICES.md is out of date: run tools/notices.py")
        print(f"ok: {len(rust)} crates, {len(js)} JavaScript packages, all licences allowed")
    else:
        OUT.write_text(content, encoding="utf-8", newline="\n")
        print(f"wrote {OUT.name}: {len(rust)} crates, {len(js)} JavaScript packages, {len(texts)} licence texts")


if __name__ == "__main__":
    main()
