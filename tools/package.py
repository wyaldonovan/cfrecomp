"""Builds the player package for this computer's system:
out/package/ClayFighter-<build>-<windows|linux>/ and its archive (a .zip
on Windows, a .tar.gz on Linux, which keeps the program executable).

    python tools/package.py

The folder holds the game (cfgame.exe on Windows, with the C runtime
linked in; cfgame on Linux), the player
read-me, this program's licence, and THIRD-PARTY-LICENSES.txt with the
licence text of every library compiled into the executable and of the
fonts it embeds. Nothing from the game's ROM is in it.

Both online players must run the same executable (the handshake compares
build IDs), so build from a clean, committed tree and share the zip.
"""

import json
import os
import re
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LINUX = sys.platform.startswith("linux")
TARGET = "x86_64-unknown-linux-gnu" if LINUX else "x86_64-pc-windows-msvc"
SYSTEM = "linux" if LINUX else "windows"
EXE = "cfgame" if LINUX else "cfgame.exe"
LICENCE_FILES = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|COPYRIGHT)", re.I)
# Licences fine to ship in a binary (no copyleft).
ALLOWED = {"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "Zlib", "ISC", "Unicode-3.0",
           "Unicode-DFS-2016", "BSL-1.0", "CC0-1.0", "Unlicense", "MIT-0", "Apache-2.0 WITH LLVM-exception",
           "0BSD", "BSD-1-Clause", "OFL-1.1"}


def run(*args, **kw):
    return subprocess.run(args, cwd=ROOT, check=True, **kw)


def runtime_packages(meta):
    """Packages compiled into cfgame.exe: normal (not dev, not build)
    dependencies, transitively, for the Windows target."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    pkgs = {p["id"]: p for p in meta["packages"]}
    root = next(p["id"] for p in meta["packages"] if p["name"] == "cfgame")
    seen, todo = set(), [root]
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]):
                todo.append(d["pkg"])
    members = set(meta["workspace_members"])
    return sorted((pkgs[i] for i in seen if i not in members), key=lambda p: (p["name"], p["version"]))


def licence_ok(expr):
    """True when some choice in the SPDX expression is on the allowed list."""
    if not expr:
        return False
    for alt in re.split(r"\s+OR\s+|/", expr.replace("(", " ").replace(")", " ")):
        parts = [x.strip() for x in re.split(r"\s+AND\s+", alt.strip()) if x.strip()]
        if parts and all(x in ALLOWED for x in parts):
            return True
    return False


def third_party(meta):
    out, problems = [], []
    for p in runtime_packages(meta):
        d = os.path.dirname(p["manifest_path"])
        expr = p.get("license") or ""
        if not licence_ok(expr):
            problems.append(f"{p['name']} {p['version']}: {expr or p.get('license_file') or 'no licence stated'}")
        out.append("=" * 78)
        out.append(f"{p['name']} {p['version']}   licence: {expr or 'see below'}")
        if p.get("repository"):
            out.append(p["repository"])
        out.append("=" * 78)
        files = sorted(f for f in os.listdir(d) if LICENCE_FILES.match(f) and os.path.isfile(os.path.join(d, f)))
        if p.get("license_file"):
            lf = os.path.normpath(os.path.join(d, p["license_file"]))
            if os.path.isfile(lf) and os.path.basename(lf) not in files:
                files.append(os.path.relpath(lf, d))
        for f in files:
            out.append(f"--- {f} ---")
            out.append(open(os.path.join(d, f), encoding="utf-8", errors="replace").read().rstrip())
        if not files:
            out.append(f"(No licence file ships with this crate; it is licensed {expr}. The standard texts of those licences apply.)")
        out.append("")
    fonts = [
        ("Archivo Black (sharp game text)", "crates/render/fonts/OFL-ArchivoBlack.txt"),
        ("Almendra (sharp game text)", "crates/render/fonts/OFL-Almendra.txt"),
        ("Noto Sans Math (move list arrows)", "crates/cfgame/fonts/OFL-NotoSansMath.txt"),
    ]
    out.append("=" * 78)
    out.append("SDL_GameControllerDB (controller layouts)   licence: zlib")
    out.append("=" * 78)
    out.append(open(os.path.join(ROOT, "crates/cfgame/controllers/LICENSE-SDL_GameControllerDB.txt"), encoding="utf-8").read().rstrip())
    out.append("")
    for name, path in fonts:
        out.append("=" * 78)
        out.append(f"Font: {name}   licence: SIL Open Font License 1.1")
        out.append("=" * 78)
        out.append(open(os.path.join(ROOT, path), encoding="utf-8").read().rstrip())
        out.append("")
    head = ("Third-party software in cfgame.exe\n\n"
            "cfgame.exe is built from these Rust libraries and embeds these fonts.\n"
            "Each is listed with its licence text.\n\n")
    return head + "\n".join(out) + "\n", problems


def main():
    dirty = subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=ROOT,
                           capture_output=True, text=True).stdout.strip()
    if dirty:
        print("warning: uncommitted changes; this build's ID ends in -dirty.", file=sys.stderr)
    run("cargo", "build", "--release", "-p", "cfgame")
    exe = os.path.join(ROOT, "target", "release", EXE)
    m = re.search(rb"\d+\.\d+\.\d+-[0-9a-f]{12}(?:-dirty)?", open(exe, "rb").read())
    build = m.group(0).decode() if m else "unknown"
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET],
                                     cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    notices, problems = third_party(meta)
    if problems:
        print("licences to check before sharing:", *problems, sep="\n  ", file=sys.stderr)
    name = f"ClayFighter-{build}-{SYSTEM}"
    dest = os.path.join(ROOT, "out", "package", name)
    shutil.rmtree(dest, ignore_errors=True)
    os.makedirs(dest)
    shutil.copy2(exe, os.path.join(dest, EXE))
    shutil.copy2(os.path.join(ROOT, "dist", "README.txt"), os.path.join(dest, "README.txt"))
    shutil.copy2(os.path.join(ROOT, "LICENSE"), os.path.join(dest, "LICENSE.txt"))
    with open(os.path.join(dest, "THIRD-PARTY-LICENSES.txt"), "w", encoding="utf-8", newline="\r\n") as f:
        f.write(notices)
    base = os.path.join(ROOT, "out", "package", name)
    fmt, ext = ("gztar", ".tar.gz") if LINUX else ("zip", ".zip")
    if os.path.exists(base + ext):
        os.remove(base + ext)
    shutil.make_archive(base, fmt, os.path.join(ROOT, "out", "package"), name)
    print(f"build {build}")
    print(f"folder {dest}")
    print(f"archive {base}{ext}")
    print(f"{len(runtime_packages(meta))} libraries, {len(problems)} licence(s) to check")


if __name__ == "__main__":
    main()
