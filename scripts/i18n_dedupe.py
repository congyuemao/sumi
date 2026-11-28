"""Find keys listed twice in a language file (after merging batches).

  python -I scripts/i18n_dedupe.py en          list duplicates with both texts
  python -I scripts/i18n_dedupe.py en --drop   keep the first line of each key,
                                               only where both texts agree

Duplicates whose texts differ are left in place and listed: pick one by hand.
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LANG = os.path.join(HERE, "..", "crates", "sumi-app", "src", "i18n", "lang")


def main():
    code = sys.argv[1]
    drop = "--drop" in sys.argv
    path = os.path.join(LANG, code + ".txt")
    lines = open(path, encoding="utf-8").read().split("\n")
    first = {}
    out, differ, dropped = [], [], 0
    for n, line in enumerate(lines, 1):
        if line.lstrip().startswith("#") or " = " not in line:
            out.append(line)
            continue
        key, text = (s.strip() for s in line.split(" = ", 1))
        if key not in first:
            first[key] = (n, text)
            out.append(line)
            continue
        n0, text0 = first[key]
        if text0 == text:
            if drop:
                dropped += 1
                continue
            print(f"same  {key}: line {n0} and {n}: {text}")
        else:
            differ.append(f"DIFF  {key}: line {n0} = {text0} | line {n} = {text}")
        out.append(line)
    for d in differ:
        print(d)
    if drop:
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(out))
        print(f"dropped {dropped} same-text duplicates; {len(differ)} differing left")


if __name__ == "__main__":
    main()
