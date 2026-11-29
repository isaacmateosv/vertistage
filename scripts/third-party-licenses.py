#!/usr/bin/env python3
"""Generate THIRD_PARTY_LICENSES.md: every third-party component compiled into or shipped with
VertiStage, with its full licence text.

  python3 scripts/third-party-licenses.py           # regenerate
  python3 scripts/third-party-licenses.py --check   # exit 1 when the committed file is stale

Sources:
* Rust crates: `cargo metadata` — runtime (normal + build) dependencies of every workspace crate,
  for every platform. Licence files come from each crate's own package.
* JavaScript: the production dependencies of the UI plus the dev packages whose code ends up in
  the bundle (Svelte runtime, Tailwind preflight, Vite's preload polyfill).
* Native components: the vendored texts under licenses/.
* Packages that ship no licence file get the standard SPDX text (cached in licenses/spdx/).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "THIRD_PARTY_LICENSES.md"
SPDX_DIR = ROOT / "licenses" / "spdx"
SPDX_URL = "https://raw.githubusercontent.com/spdx/license-list-data/main/text/{}.txt"
UI_DIR = ROOT / "apps" / "desktop" / "ui"
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)([-_.].*)?$", re.I)
SPDX_OPERATORS = {"AND", "OR", "WITH"}

# devDependencies whose code is part of the built UI: name → include its dependencies too.
UI_BUNDLED_DEV = {"svelte": True, "tailwindcss": False, "vite": False}

NATIVE = [
    {
        "name": "ONNX Runtime",
        "version": "1.23",
        "license": "MIT",
        "url": "https://onnxruntime.ai",
        "use": "Inference engine linked into VertiStage (loaded as a library on Intel Macs).",
        "files": ["licenses/onnxruntime/LICENSE", "licenses/onnxruntime/ThirdPartyNotices.txt"],
    },
    {
        "name": "Syphon Framework",
        "version": "5",
        "license": "BSD-style (Syphon licence)",
        "url": "https://github.com/Syphon/Syphon-Framework",
        "use": "macOS GPU texture sharing, bundled as Syphon.framework.",
        "files": ["licenses/syphon/License.txt"],
    },
    {
        "name": "FFmpeg",
        "version": "latest stable at build time",
        "license": "LGPL-3.0-or-later (configured with --enable-version3)",
        "url": "https://ffmpeg.org",
        "use": "Bundled as the separate programs vertistage-ffmpeg and vertistage-ffprobe, built "
        "without GPL or non-free components (see BUILD-INFO.txt next to them). Corresponding "
        "source: https://ffmpeg.org/releases/ plus scripts/build-ffmpeg.sh.",
        "files": [
            "licenses/ffmpeg/COPYING.LGPLv2.1",
            "licenses/ffmpeg/COPYING.LGPLv3",
            "licenses/ffmpeg/COPYING.GPLv3",
        ],
    },
    {
        "name": "dav1d",
        "version": "1.5.5",
        "license": "BSD-2-Clause",
        "url": "https://code.videolan.org/videolan/dav1d",
        "use": "AV1 decoder inside the bundled FFmpeg.",
        "files": ["licenses/ffmpeg/dav1d-COPYING"],
    },
    {
        "name": "OpenH264",
        "version": "2.7.0",
        "license": "BSD-2-Clause",
        "url": "https://github.com/cisco/openh264",
        "use": "Software H.264 encoder inside the bundled FFmpeg (fallback when no GPU encoder).",
        "files": ["licenses/ffmpeg/openh264-LICENSE"],
    },
    {
        "name": "Mbed TLS",
        "version": "3.6.8",
        "license": "Apache-2.0 (used under Apache-2.0; dual-licensed with GPL-2.0-or-later)",
        "url": "https://github.com/Mbed-TLS/mbedtls",
        "use": "SRT stream encryption inside the bundled FFmpeg (via libsrt).",
        "files": ["licenses/ffmpeg/mbedtls-LICENSE"],
    },
    {
        "name": "OpenSSL",
        "version": "3.5.9",
        "license": "Apache-2.0",
        "url": "https://www.openssl.org",
        "use": "TLS for HTTPS, HLS and RTMPS inside the Linux FFmpeg build (macOS and Windows "
        "builds use the operating system's SecureTransport / Schannel).",
        "files": ["licenses/ffmpeg/openssl-LICENSE.txt"],
    },
    {
        "name": "SRT (libsrt)",
        "version": "1.5.7",
        "license": "MPL-2.0",
        "url": "https://github.com/Haivision/srt",
        "use": "SRT input and output inside the bundled FFmpeg (source: the linked repository).",
        "files": ["licenses/ffmpeg/srt-LICENSE"],
    },
    {
        "name": "nv-codec-headers",
        "version": "12.1.14.0",
        "license": "MIT",
        "url": "https://github.com/FFmpeg/nv-codec-headers",
        "use": "NVIDIA NVENC interface headers (Windows and Linux FFmpeg builds).",
        "files": ["licenses/ffmpeg/nv-codec-headers-LICENSE"],
    },
    {
        "name": "AMD AMF headers",
        "version": "1.5.3",
        "license": "MIT",
        "url": "https://github.com/GPUOpen-LibrariesAndSDKs/AMF",
        "use": "AMD AMF interface headers (Windows FFmpeg builds).",
        "files": ["licenses/ffmpeg/AMF-LICENSE"],
    },
    {
        "name": "yt-dlp",
        "version": "managed, latest",
        "license": "Unlicense",
        "url": "https://github.com/yt-dlp/yt-dlp",
        "use": "Not bundled: downloaded on request (SHA-256 verified) and run as a separate program.",
        "files": [],
        "spdx": ["Unlicense"],
    },
]


def read(path: pathlib.Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()


def license_files(directory: pathlib.Path) -> list[pathlib.Path]:
    if not directory.is_dir():
        return []
    return sorted(p for p in directory.iterdir() if p.is_file() and LICENSE_FILE.match(p.name))


def spdx_ids(expression: str) -> list[str]:
    tokens = re.findall(r"[A-Za-z0-9.+\-]+", expression.replace("/", " OR "))
    return [t for t in tokens if t not in SPDX_OPERATORS]


def spdx_text(identifier: str) -> str | None:
    SPDX_DIR.mkdir(parents=True, exist_ok=True)
    path = SPDX_DIR / f"{identifier}.txt"
    if not path.exists():
        try:
            with urllib.request.urlopen(SPDX_URL.format(identifier), timeout=30) as response:
                path.write_bytes(response.read())
        except OSError as err:
            print(f"warning: no standard text for {identifier}: {err}", file=sys.stderr)
            return None
    return read(path)


class Texts:
    """Deduplicated licence texts, referenced by id."""

    def __init__(self) -> None:
        self.by_hash: dict[str, str] = {}
        self.items: list[tuple[str, str, str]] = []

    def add(self, title: str, text: str) -> str:
        key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
        if key not in self.by_hash:
            ident = f"L{len(self.items) + 1}"
            self.by_hash[key] = ident
            self.items.append((ident, title, text))
        return self.by_hash[key]


def cargo_packages() -> list[dict]:
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])
    seen: set[str] = set()
    stack = list(members)
    while stack:
        node = stack.pop()
        if node in seen:
            continue
        seen.add(node)
        for dep in nodes[node]["deps"]:
            if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    packages = [by_id[i] for i in seen - members]
    return sorted(packages, key=lambda p: (p["name"].lower(), p["version"]))


def resolve_node_module(name: str, start: pathlib.Path) -> pathlib.Path | None:
    directory = start
    while True:
        base = directory if directory.name == "node_modules" else directory / "node_modules"
        candidate = base / name
        if (candidate / "package.json").exists():
            return candidate.resolve()
        if directory.parent == directory:
            return None
        directory = directory.parent


def js_packages() -> list[dict]:
    manifest = json.loads((UI_DIR / "package.json").read_text())
    roots = [(name, True) for name in manifest.get("dependencies", {})]
    roots += list(UI_BUNDLED_DEV.items())
    found: dict[tuple[str, str], dict] = {}

    def visit(name: str, start: pathlib.Path, recurse: bool) -> None:
        path = resolve_node_module(name, start)
        if path is None:
            raise SystemExit(f"{name} is not installed: run `pnpm install` first")
        pkg = json.loads((path / "package.json").read_text())
        key = (pkg["name"], pkg["version"])
        if key in found:
            return
        repository = pkg.get("repository")
        if isinstance(repository, dict):
            repository = repository.get("url")
        author = pkg.get("author")
        if isinstance(author, dict):
            author = author.get("name")
        found[key] = {
            "name": pkg["name"],
            "version": pkg["version"],
            "license": pkg.get("license") or "see repository",
            "url": pkg.get("homepage") or repository or "",
            "authors": [author] if author else [],
            "dir": path,
        }
        if recurse:
            for dep in pkg.get("dependencies", {}):
                visit(dep, path, True)

    for name, recurse in roots:
        visit(name, UI_DIR, recurse)
    return sorted(found.values(), key=lambda p: (p["name"].lower(), p["version"]))


def attach_texts(entry: dict, files: list[pathlib.Path], texts: Texts) -> list[str]:
    refs = [texts.add(f"{entry['name']} — {f.name}", read(f)) for f in files]
    if not refs:
        for ident in spdx_ids(entry["license"]):
            text = spdx_text(ident)
            if text:
                refs.append(texts.add(f"{ident} (standard text)", text))
    return refs


def render() -> str:
    texts = Texts()
    rust = cargo_packages()
    js = js_packages()
    out: list[str] = [
        "# Third-party licences",
        "",
        "VertiStage includes the third-party software listed below. Each entry names the licence "
        "and points to its full text at the end of this file. Generated by "
        "`scripts/third-party-licenses.py` — do not edit by hand.",
        "",
        "See [LICENSING.md](LICENSING.md) for how VertiStage's own licences fit together.",
        "",
    ]

    summary: dict[str, int] = {}
    for p in rust:
        summary[p.get("license") or "see package"] = summary.get(p.get("license") or "see package", 0) + 1
    for p in js:
        summary[p["license"]] = summary.get(p["license"], 0) + 1
    out += ["## Summary", "", "| Licence | Packages |", "|---|---|"]
    for licence, count in sorted(summary.items(), key=lambda kv: (-kv[1], kv[0])):
        out.append(f"| {licence} | {count} |")
    out += [f"| Native components | {len(NATIVE)} |", ""]

    out += ["## Native components", ""]
    for n in NATIVE:
        files = [ROOT / f for f in n["files"]]
        missing = [f for f in files if not f.exists()]
        if missing:
            raise SystemExit(f"missing licence file(s): {', '.join(map(str, missing))}")
        refs = [texts.add(f"{n['name']} — {f.name}", read(f)) for f in files]
        for ident in n.get("spdx", []):
            text = spdx_text(ident)
            if text:
                refs.append(texts.add(f"{ident} (standard text)", text))
        out += [
            f"### {n['name']} ({n['version']}) — {n['license']}",
            "",
            f"{n['use']} <{n['url']}>",
            "",
            "Licence text: " + ", ".join(f"[{r}](#{r.lower()})" for r in refs),
            "",
        ]

    out += ["## Rust crates", ""]
    for p in rust:
        directory = pathlib.Path(p["manifest_path"]).parent
        files = license_files(directory)
        if p.get("license_file"):
            extra = directory / p["license_file"]
            if extra.exists() and extra not in files:
                files.append(extra)
        entry = {"name": p["name"], "license": p.get("license") or "see package"}
        refs = attach_texts(entry, files, texts)
        link = p.get("repository") or p.get("homepage") or f"https://crates.io/crates/{p['name']}"
        authors = ", ".join(a.split(" <")[0] for a in p.get("authors", [])) or "the authors"
        out.append(
            f"* **{p['name']} {p['version']}** — {entry['license']} — {authors} — <{link}> — "
            + (", ".join(f"[{r}](#{r.lower()})" for r in refs) or "licence text not provided")
        )
    out.append("")

    out += ["## JavaScript packages (UI bundle)", ""]
    for p in js:
        refs = attach_texts(p, license_files(p["dir"]), texts)
        authors = ", ".join(p["authors"]) or "the authors"
        url = p["url"].removeprefix("git+") if p["url"] else ""
        out.append(
            f"* **{p['name']} {p['version']}** — {p['license']} — {authors}"
            + (f" — <{url}>" if url else "")
            + " — "
            + (", ".join(f"[{r}](#{r.lower()})" for r in refs) or "licence text not provided")
        )
    out.append("")

    out += ["## Licence texts", ""]
    for ident, title, text in texts.items:
        fence = "````" if "```" in text else "```"
        out += [f"### {ident}", "", f"*{title}*", "", f"{fence}text", text, fence, ""]
    return "\n".join(out).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--check", action="store_true", help="fail if THIRD_PARTY_LICENSES.md is stale")
    args = parser.parse_args()
    content = render()
    if args.check:
        current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else ""
        if current != content:
            print("THIRD_PARTY_LICENSES.md is out of date: run scripts/third-party-licenses.py", file=sys.stderr)
            return 1
        print("THIRD_PARTY_LICENSES.md is up to date")
        return 0
    OUTPUT.write_text(content, encoding="utf-8")
    print(f"wrote {OUTPUT.relative_to(ROOT)} ({len(content) / 1024:.0f} KiB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
