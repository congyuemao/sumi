"""Make a translation file for a new interface language.

    python -I scripts/i18n_new.py source <dir>
        writes <dir>/source-1.tsv ... : number, Chinese key, English text
    python -I scripts/i18n_new.py check <dir> <code>
        reads <dir>/<code>-*.tsv (number TAB translation) and lists mistakes
    python -I scripts/i18n_new.py build <dir> <code> <language name>
        the same check, then writes lang/<code>.txt laid out like en.txt

The rules it checks are those of `i18n::tests`, and one stricter: a menu
mnemonic keeps the letter of the Chinese key, `&File` or `Tep(&F)`, which
keeps the letters of one menu different from each other.
"""
import glob
import re
import sys

LANG = "crates/sumi-app/src/i18n/lang/"
PARTS = 4


def entries():
    """(line number in en.txt, key, English), numbered by position."""
    out = []
    for n, line in enumerate(open(LANG + "en.txt", encoding="utf8").read().splitlines()):
        if line.strip() and not line.lstrip().startswith("#"):
            key, text = line.split(" = ", 1)
            out.append((n, key.strip(), text.strip()))
    return out


def mnemonics(text):
    return [c.upper() for c in re.findall(r"&(.)", text.replace("&&", ""))]


def problems(key, english, text):
    shown = key.split("|", 1)[-1]
    names = lambda s: sorted(re.findall(r"\{(\w+)\}", s))
    if not text:
        yield "empty"
    if names(shown) != names(text):
        yield "placeholders differ"
    if mnemonics(shown) != mnemonics(text):
        yield f"mnemonic must be {mnemonics(shown)}"
    if shown.count("\\n") != text.count("\\n"):
        yield "number of \\n differs"
    if re.search("[\u3000-\u30ff\u4e00-\u9fff\uff00-\uffef]", text):
        yield "Chinese character or punctuation left"
    if english.startswith('"') != text.startswith('"') and english.endswith('"'):
        yield "quotes around the text differ from the English"
    if shown.startswith("⚠") != text.startswith("⚠"):
        yield "the leading ⚠ differs"


def read(folder, code):
    found, bad = {}, 0
    for path in sorted(glob.glob(f"{folder}/{code}-*.tsv")):
        for n, line in enumerate(open(path, encoding="utf-8-sig").read().splitlines(), 1):
            if not line.strip():
                continue
            number, tab, text = line.partition("\t")
            if not tab or not number.strip().isdigit():
                print(f"{path}:{n}: not number TAB text: {line[:60]}")
                bad += 1
            elif int(number) in found:
                print(f"{path}:{n}: number {number} twice")
                bad += 1
            else:
                found[int(number)] = text.strip()
    return found, bad


def check(folder, code):
    found, bad = read(folder, code)
    source = entries()
    for i, (_, key, english) in enumerate(source, 1):
        if i not in found:
            continue
        for why in problems(key, english, found[i]):
            print(f"{i}: {why}: {key} | {english} | {found[i]}")
            bad += 1
    missing = [i for i in range(1, len(source) + 1) if i not in found]
    print(f"{code}: {len(found)} of {len(source)} translated, {bad} mistakes; missing: {missing[:20]}")
    return found, bad + len(missing)


def main():
    mode, folder = sys.argv[1:3]
    source = entries()
    if mode == "source":
        size = -(-len(source) // PARTS)
        for part in range(PARTS):
            with open(f"{folder}/source-{part + 1}.tsv", "w", encoding="utf8", newline="\n") as f:
                for i in range(part * size, min((part + 1) * size, len(source))):
                    f.write(f"{i + 1}\t{source[i][1]}\t{source[i][2]}\n")
        print(len(source), "texts in", PARTS, "parts")
        return
    code = sys.argv[3]
    found, bad = check(folder, code)
    if mode == "build":
        if bad:
            sys.exit("not written")
        lines = open(LANG + "en.txt", encoding="utf8").read().splitlines()
        for i, (n, key, _) in enumerate(source, 1):
            lines[n] = f"{key} = {found[i]}"
        lines[:2] = [f"# sumi — {sys.argv[4]}. Translated with AI, not yet reviewed by native speakers."]
        with open(f"{LANG}{code}.txt", "w", encoding="utf8", newline="\n") as f:
            f.write("\n".join(lines) + "\n")
        print("written", f"{LANG}{code}.txt")


main()
