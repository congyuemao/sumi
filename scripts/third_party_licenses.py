"""Write the license texts of every third-party crate compiled into the
shipped programs (sumi.exe, sumi-mcp.exe) to THIRD-PARTY-LICENSES.txt.

Works offline: `cargo metadata --offline` gives the dependency graph and the
crates' manifest paths; the license files come from the crates' sources in
the local Cargo registry. Only normal (non-dev, non-build) dependencies of
sumi-app and sumi-mcp for x86_64-pc-windows-msvc are included.

    python -I scripts/third_party_licenses.py [output] [--check]

--check: exit 1 if some crate has no license file and no known SPDX text
fallback, listing them (run before packaging).

    python -I scripts/third_party_licenses.py --embed
    python -I scripts/third_party_licenses.py --check-embed

--embed: (re)write crates/sumi-app/third-party-licenses.txt.gz, the copy
sumi.exe shows in 其他 > 关于 sumi (run after adding or updating a crate).
--check-embed: exit 1 if that copy is out of date.
"""
import gzip
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# scripts/linux/package.sh sets it for the Linux programs
TARGET = os.environ.get("SUMI_LICENSE_TARGET", "x86_64-pc-windows-msvc")
SHIPPED = ("sumi-app", "sumi-mcp")
LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense", "copyright")


def metadata():
    out = subprocess.run(
        ["cargo", "metadata", "--offline", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT, capture_output=True, check=True)
    return json.loads(out.stdout)


def runtime_crates(m):
    """The third-party packages of `m` that end up in the shipped programs.

    The graph in `cargo metadata` turns on the features of all dependencies
    at once, those only the tests use included, and so lists crates that no
    program contains. `cargo tree` resolves them as the release build does.
    """
    out = subprocess.run(
        ["cargo", "tree", "--offline", "--target", TARGET, "--edges", "normal",
         "--prefix", "none", "--format", "{p}"] + [a for n in SHIPPED for a in ("-p", n)],
        cwd=ROOT, capture_output=True, check=True, encoding="utf-8")
    # "name v1.2.3", then "(proc-macro)", "(path)" or "(*)" for a repeated one
    shipped = {tuple(line.split()[:2]) for line in out.stdout.splitlines() if line.strip()}
    ws = set(m["workspace_members"])
    found = [p for p in m["packages"]
             if p["id"] not in ws and (p["name"], "v" + p["version"]) in shipped]
    own = {(p["name"], "v" + p["version"]) for p in m["packages"] if p["id"] in ws}
    missing = shipped - own - {(p["name"], "v" + p["version"]) for p in found}
    if missing or len(found) < 100:
        sys.exit(f"cargo tree and cargo metadata disagree: {len(found)} crates, missing {sorted(missing)}")
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def license_files(pkg):
    d = os.path.dirname(pkg["manifest_path"])
    files = []
    if pkg.get("license_file"):
        files.append(os.path.join(d, pkg["license_file"]))
    for name in sorted(os.listdir(d)):
        full = os.path.join(d, name)
        if os.path.isfile(full) and name.lower().startswith(LICENSE_PREFIXES) and full not in files:
            files.append(full)
    # Bundled fonts carry their licenses next to them (epaint_default_fonts).
    fonts = os.path.join(d, "fonts")
    if os.path.isdir(fonts):
        files += [os.path.join(fonts, n) for n in sorted(os.listdir(fonts)) if n.lower().endswith(".txt")]
    return files


MIT_TEMPLATE = """Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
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
SOFTWARE."""


def canonical_texts(crates):
    """Standard license texts taken from other crates' sources, for crates
    published without a license file."""
    found = {}
    for p in crates:
        for f in license_files(p):
            try:
                head = open(f, encoding="utf-8", errors="replace").read(400)
            except OSError:
                continue
            if "Apache-2.0" not in found and head.lstrip().startswith("Apache License") and "Version 2.0" in head:
                found["Apache-2.0"] = f
            if "BSL-1.0" not in found and "Boost Software License - Version 1.0" in head:
                found["BSL-1.0"] = f
    return found


def fallback(pkg, canon):
    """Texts for a crate without a license file: its declared licenses."""
    lic = pkg.get("license") or ""
    out = []
    if "MIT" in lic:
        holders = ", ".join(a.split("<")[0].strip() for a in pkg.get("authors") or []) or f"the {pkg['name']} authors"
        out.append(("MIT (standard text; holders from the crate's authors field)",
                    MIT_TEMPLATE.format(holders=holders)))
    for spdx in ("Apache-2.0", "BSL-1.0"):
        if spdx in lic and spdx in canon:
            with open(canon[spdx], encoding="utf-8", errors="replace") as fh:
                out.append((f"{spdx} (standard text)", fh.read().strip()))
    return out


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    check = "--check" in sys.argv
    out_path = args[0] if args else os.path.join(ROOT, "THIRD-PARTY-LICENSES.txt")
    crates = runtime_crates(metadata())
    canon = canonical_texts(crates)
    missing = []
    parts = [
        "Third-party licenses\n"
        "====================\n\n"
        f"sumi.exe and sumi-mcp.exe include the {len(crates)} Rust crates listed below.\n"
        "Each section gives the crate, its declared license and the license\n"
        "text(s) shipped with its source. Code adapted from GrazySAI is listed\n"
        "separately in THIRD-PARTY-NOTICES.md.\n\n",
        "Index\n-----\n",
    ]
    for p in crates:
        parts.append(f"{p['name']} {p['version']}  ({p.get('license') or 'see text'})\n")
    parts.append("\n")
    for p in crates:
        files = license_files(p)
        texts = [] if files else fallback(p, canon)
        if not files and not texts:
            missing.append(f"{p['name']} {p['version']} ({p.get('license')})")
        parts.append("=" * 78 + "\n")
        parts.append(f"{p['name']} {p['version']}\nLicense: {p.get('license') or '-'}\n")
        if p.get("repository"):
            parts.append(f"Source: {p['repository']}\n")
        for f in files:
            with open(f, encoding="utf-8", errors="replace") as fh:
                text = fh.read().strip()
            parts.append("-" * 78 + f"\n{os.path.basename(f)}\n\n{text}\n")
        for title, text in texts:
            parts.append("-" * 78 + f"\n{title}\n\n{text}\n")
        if not files and not texts:
            parts.append("\n(No license file in the published crate; the declared SPDX license applies.)\n")
        parts.append("\n")
    text = "".join(parts)
    embedded = os.path.join(ROOT, "crates", "sumi-app", "third-party-licenses.txt.gz")
    if "--check-embed" in sys.argv:
        try:
            with gzip.open(embedded, "rt", encoding="utf-8", newline="") as fh:
                current = fh.read()
        except OSError:
            current = None
        if current != text:
            print(f"{embedded} is out of date: run with --embed")
            sys.exit(1)
        print(f"{embedded} is up to date ({len(crates)} crates)")
        return
    if "--embed" in sys.argv:
        # mtime 0: the same crates give the same bytes
        with open(embedded, "wb") as fh:
            fh.write(gzip.compress(text.encode("utf-8"), compresslevel=9, mtime=0))
        print(f"{len(crates)} crates -> {embedded}")
        return
    with open(out_path, "w", encoding="utf-8", newline="\r\n") as fh:
        fh.write(text)
    print(f"{len(crates)} crates, {len(crates) - len(missing)} with license files -> {out_path}")
    for x in missing:
        print("  no license file:", x)
    if check and missing:
        sys.exit(1)


if __name__ == "__main__":
    main()
