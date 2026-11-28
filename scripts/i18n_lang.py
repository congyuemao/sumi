"""Language-file helper for sumi-app.

  python -I scripts/i18n_lang.py draft LANG GRAZY_LANG_DIR OUT.tsv
      One row per key of en.txt, in en.txt's order:
        key <TAB> English <TAB> GrazySAI's LANG text for the same Chinese
        (empty when GrazySAI has none) <TAB> LANG text already in LANG.txt
      GrazySAI (MIT) keys its files by Russian text; its zh.txt gives the
      Chinese, matched here after dropping mnemonics, ellipses and spaces.
      For ru the Russian key itself is the text. GrazySAI writes mnemonics
      as "(F)" without "&" and placeholders as {0}: rows need fixing.

  python -I scripts/i18n_lang.py check LANG
      Format, duplicate keys, empty texts, {placeholders} and "&" count per
      line (as the Rust tests check them), keys en.txt lacks (stale), and
      how many of en.txt's keys LANG.txt translates.
"""

import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LANG_DIR = os.path.join(HERE, "..", "crates", "sumi-app", "src", "i18n", "lang")


def entries(path):
    """[(line number, key, text)] of a `key = text` file (quotes kept)."""
    out = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            if " = " not in line:
                out.append((n, None, line))
                continue
            k, v = line.split(" = ", 1)
            out.append((n, k.strip(), v.strip()))
    return out


def unquote(v):
    return v[1:-1] if len(v) >= 2 and v[0] == '"' and v[-1] == '"' else v


def placeholders(s):
    return sorted(re.findall(r"\{([A-Za-z0-9_]+)\}", s))


def mnemonics(s):
    return s.replace("&&", "").count("&")


def norm(s):
    s = re.sub(r"\(&?\w\)|&", "", s)
    s = s.replace("…", "").replace("...", "")
    s = s.replace("（", "(").replace("）", ")").replace("：", ":")
    return re.sub(r"\s+", "", s)


def grazy_table(dir_, code):
    t = {}
    path = os.path.join(dir_, code + ".txt")
    if not os.path.exists(path):
        return t
    for _n, k, v in entries(path):
        if k is not None:
            t[k] = v
    return t


def draft(code, grazy_dir, out):
    en = [(k, v) for _n, k, v in entries(os.path.join(LANG_DIR, "en.txt")) if k]
    have_path = os.path.join(LANG_DIR, code + ".txt")
    have = {k: v for _n, k, v in entries(have_path) if k} if os.path.exists(have_path) else {}
    zh = grazy_table(grazy_dir, "zh")
    by_zh = {}
    for ru, z in zh.items():
        by_zh.setdefault(norm(z), ru)
    target = {} if code == "ru" else grazy_table(grazy_dir, code)
    found = 0
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("key\tenglish\tgrazysai\tcurrent\n")
        for k, v in en:
            plain = k.split("|", 1)[1] if "|" in k else k
            ru = by_zh.get(norm(plain))
            g = ""
            if ru is not None:
                g = ru if code == "ru" else target.get(ru, "")
            if g:
                found += 1
            row = [k, v, g, have.get(k, "")]
            f.write("\t".join(x.replace("\t", " ") for x in row) + "\n")
    print(f"{code}: {len(en)} keys, GrazySAI text for {found}, already translated {len(have)}")


def check(code):
    en_keys = {k for _n, k, _v in entries(os.path.join(LANG_DIR, "en.txt")) if k}
    path = os.path.join(LANG_DIR, code + ".txt")
    problems, seen = [], set()
    for n, k, v in entries(path):
        if k is None:
            problems.append(f"{code}.txt:{n}: not `key = text`: {v}")
            continue
        text = unquote(v)
        shown = k.split("|", 1)[1] if "|" in k else k
        if k in seen:
            problems.append(f"{code}.txt:{n}: {k} listed twice")
        seen.add(k)
        if not text.strip():
            problems.append(f"{code}.txt:{n}: empty text for {k}")
        if placeholders(shown) != placeholders(text):
            problems.append(f"{code}.txt:{n}: placeholders differ: {k} / {text}")
        if mnemonics(shown) != mnemonics(text):
            problems.append(f"{code}.txt:{n}: & count differs: {k} / {text}")
        if k not in en_keys and code != "en":
            problems.append(f"{code}.txt:{n}: key not in en.txt: {k}")
    for p in problems:
        print(p)
    covered = len(seen & en_keys)
    print(f"{code}: {covered} / {len(en_keys)} keys of en.txt, {len(problems)} problems")
    return not problems


def main():
    if len(sys.argv) < 3:
        print(__doc__)
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "draft" and len(sys.argv) == 5:
        draft(sys.argv[2], sys.argv[3], sys.argv[4])
    elif cmd == "check":
        sys.exit(0 if check(sys.argv[2]) else 1)
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main()
