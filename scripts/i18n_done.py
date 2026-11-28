"""Remove converted files from PENDING in crates/sumi-app/src/i18n/tests.rs.

  python -I scripts/i18n_done.py app/labels.rs app/tools.rs ...

Paths are relative to crates/sumi-app/src. A file is removed only when
`scripts/i18n.py todo` finds nothing left in it.
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, "..", "crates", "sumi-app", "src")
TESTS = os.path.join(SRC, "i18n", "tests.rs")

sys.path.insert(0, HERE)
import i18n  # noqa: E402  (scripts/i18n.py)


def left(path):
    """Chinese literals still not going through tr in `path` (before a
    trailing test module, as the Rust source scan reads it)."""
    lines = open(path, encoding="utf-8").read().split("\n")
    found, prev = [], ""
    for n, line in enumerate(lines):
        if line == "#[cfg(test)]" and n + 1 < len(lines) and lines[n + 1].startswith("mod "):
            break
        if line.lstrip().startswith("//"):
            continue
        found += [t for _s, _e, t, _ok in i18n.candidates(line, prev)]
        if line.strip():
            prev = i18n.code_part(line)
    return found


def main():
    text = open(TESTS, encoding="utf-8").read()
    for rel in sys.argv[1:]:
        rest = left(os.path.join(SRC, rel))
        line = f'    "{rel}",\n'
        if rest:
            print(f"{rel}: {len(rest)} left, kept in PENDING")
        elif line in text:
            text = text.replace(line, "", 1)
            print(f"{rel}: removed from PENDING")
        else:
            print(f"{rel}: not in PENDING")
    with open(TESTS, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


if __name__ == "__main__":
    main()
