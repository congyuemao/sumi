"""Interface-text helper for sumi-app.

  python -I scripts/i18n.py wrap FILE...   wrap plain Chinese literals in tr("...")
  python -I scripts/i18n.py todo FILE...   list Chinese literals not yet wrapped
  python -I scripts/i18n.py missing [LANG] keys used in tr/trf/trc that lang/LANG.txt lacks (default en)
  python -I scripts/i18n.py coverage       translated / used keys per language

`wrap` only touches literals it can wrap safely: not format templates (with
`{`), not match patterns, not const/static items, not already wrapped. The
rest is listed by `todo` and done by hand (trf for templates). Chinese that
is data rather than interface text (saved to a file, compared with, a file
name) stays as it is with `// i18n: keep` at the end of its line; `todo` and
the Rust source scan then skip the line. Data that is also shown, through
`tr(variable)`, is marked `// i18n: key` instead: its Chinese then counts as
a key that every complete language must translate.
"""

import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "sumi-app", "src")
LANG_DIR = os.path.join(ROOT, "i18n", "lang")
CJK = re.compile(r"[぀-ヿ一-鿿＀-￯]")
LIT = re.compile(r'"((?:[^"\\]|\\.)*)"')
CALL = re.compile(r'\b(tr|trf)\(\s*"((?:[^"\\]|\\.)*)"')
CALL_CTX = re.compile(r'\btrc\(\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"')


def code_part(line):
    """The line without a trailing // comment (outside string literals)."""
    i, in_str = 0, False
    while i < len(line):
        c = line[i]
        if in_str:
            if c == "\\":
                i += 2
                continue
            if c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif line.startswith("//", i):
            return line[:i]
        i += 1
    return line


def candidates(line, prev=""):
    """(start, end, text, wrappable) for each Chinese literal in a code line.
    `prev` is the previous code line (a call may open there)."""
    code = code_part(line)
    stripped = code.lstrip()
    # the same lines the Rust source scan skips (i18n/tests.rs raw_literals)
    if stripped.startswith("#[") or "// i18n: keep" in line or "// i18n: key" in line:
        return []
    # const / static items can't call tr: listed, not wrapped
    in_item = stripped.startswith(("const ", "static ", "pub const ", "pub static ", "pub(crate) const ", "pub(crate) static "))
    out = []
    for m in LIT.finditer(code):
        text = m.group(1)
        if not CJK.search(text):
            continue
        before = code[: m.start()].rstrip()
        if not before.strip():
            before = prev.rstrip()
        after = code[m.end():].lstrip()
        wrapped = before.endswith(("tr(", "trf(", "trc(")) or (
            before.endswith(",") and re.search(r"\btrc\(\s*\"[^\"]*\"\s*,$", before)
        )
        if wrapped:
            continue
        ok = (
            not in_item
            and "{" not in text
            and not after.startswith(("=>", "|"))
            and not re.search(r"\b(format|write|writeln|println|eprintln|panic|assert\w*|concat)!\($", before)
        )
        out.append((m.start(), m.end(), text, ok))
    return out


def test_module_start(lines):
    """Index of a trailing `#[cfg(test)]` + `mod …` (test data, not
    interface text: the Rust source scan stops there too), else len."""
    for n, line in enumerate(lines):
        if line.rstrip("\r\n") == "#[cfg(test)]" and n + 1 < len(lines) and lines[n + 1].startswith("mod "):
            return n
    return len(lines)


def wrap(path):
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    changed = 0
    prev = ""
    stop = test_module_start(lines)
    for n, line in enumerate(lines):
        if n >= stop:
            break
        if line.lstrip().startswith("//"):
            continue
        found = candidates(line, prev)
        prev = code_part(line) if line.strip() else prev
        for start, end, _text, ok in reversed(found):
            if ok:
                line = line[:start] + "tr(" + line[start:end] + ")" + line[end:]
                changed += 1
        lines[n] = line
    if changed and not any(re.match(r"\s*use crate::i18n::.*\btr\b", l) for l in lines):
        # after the last top-level `use` line, else after the leading //! docs
        at = 0
        for i, l in enumerate(lines):
            if l.startswith("use ") or l.startswith("pub use "):
                at = i + 1
                while at < len(lines) and not lines[at - 1].rstrip().endswith(";"):
                    at += 1
            elif l.startswith(("fn ", "pub ", "impl", "struct", "enum", "mod ", "#[")) and at:
                break
        if at == 0:
            while at < len(lines) and lines[at].startswith("//!"):
                at += 1
        lines.insert(at, "use crate::i18n::tr;")
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    print(f"{path}: wrapped {changed}")


def todo(path):
    prev = ""
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    for n, line in enumerate(lines[: test_module_start(lines)], 1):
        if line.lstrip().startswith("//"):
            continue
        found = candidates(line, prev)
        prev = code_part(line) if line.strip() else prev
        for _s, _e, text, ok in found:
            print(f"{path}:{n}: {'wrappable ' if ok else ''}{text}")


def lang_keys(code):
    """Keys of lang/<code>.txt (`key = translation`, `#` comments)."""
    keys = set()
    with open(os.path.join(LANG_DIR, code + ".txt"), encoding="utf-8") as f:
        for line in f:
            if line.lstrip().startswith("#") or " = " not in line:
                continue
            keys.add(line.split(" = ", 1)[0].strip())
    return keys


def used_keys():
    """Key -> first file using it (`ctx|key` for trc)."""
    used = {"跟随系统": "i18n/mod.rs"}
    for d, _, files in os.walk(ROOT):
        if os.path.abspath(d).startswith(os.path.abspath(os.path.join(ROOT, "i18n", "lang"))):
            continue
        for name in sorted(files):
            if not name.endswith(".rs"):
                continue
            if os.path.abspath(d) == os.path.abspath(os.path.join(ROOT, "i18n")) and name in ("mod.rs", "tests.rs"):
                continue
            p = os.path.join(d, name)
            with open(p, encoding="utf-8") as f:
                text = f.read()
            rel = os.path.relpath(p, ROOT).replace(os.sep, "/")
            for m in CALL.finditer(text):
                used.setdefault(m.group(2), rel)
            for m in CALL_CTX.finditer(text):
                used.setdefault(m.group(1) + "|" + m.group(2), rel)
            # stored as Chinese, shown through tr(variable)
            for line in text.split("\n"):
                if "// i18n: key" in line:
                    for m in LIT.finditer(code_part(line)):
                        if CJK.search(m.group(1)):
                            used.setdefault(m.group(1), rel)
    # sumi-core / sumi-format: Notice::keyed("中文", "English", ...)
    crates = os.path.join(ROOT, "..", "..")
    keyed = re.compile(r'Notice::keyed\(\s*"([^"]*)"')
    for krate in ("sumi-core", "sumi-format"):
        for d, _, files in os.walk(os.path.join(crates, krate, "src")):
            for name in sorted(files):
                if name.endswith(".rs"):
                    with open(os.path.join(d, name), encoding="utf-8") as f:
                        for m in keyed.finditer(f.read()):
                            if CJK.search(m.group(1)):
                                used.setdefault(m.group(1), f"{krate}/{name}")
    return used


def missing(code):
    have = lang_keys(code)
    used = used_keys()
    # a context key (trc) is covered by its own entry or by the plain key
    gone = sorted(
        (f, k)
        for k, f in used.items()
        if k not in have and not ("|" in k and k.split("|", 1)[1] in have)
    )
    for f, k in gone:
        print(f"{f}: {k}")
    print(f"{len(gone)} missing from {code}.txt")


def coverage():
    used = used_keys()
    for name in sorted(os.listdir(LANG_DIR)):
        if name.endswith(".txt"):
            have = lang_keys(name[:-4])
            # as `missing`: a context key is covered by the plain key too
            done = sum(1 for k in used if k in have or ("|" in k and k.split("|", 1)[1] in have))
            print(f"{name[:-4]}: {done} / {len(used)}")


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        sys.exit(2)
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "wrap":
        for p in args:
            wrap(p)
    elif cmd == "todo":
        for p in args:
            todo(p)
    elif cmd == "missing":
        missing(args[0] if args else "en")
    elif cmd == "coverage":
        coverage()
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main()
