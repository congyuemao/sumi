use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::*;

/// (key, translation) lines of a language file, in file order.
fn lines_of(text: &'static str) -> Vec<(&'static str, &'static str)> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once(" = "))
        .map(|(k, v)| (k.trim(), unquote(v.trim())))
        .collect()
}

#[test]
fn files_are_well_formed() {
    let mnemonic = |s: &str| s.replace("&&", "").matches('&').count();
    for (lang, text) in FILES {
        let mut seen = HashSet::new();
        for (n, line) in text.lines().enumerate() {
            let t = line.trim();
            assert!(
                t.is_empty() || t.starts_with('#') || t.contains(" = "),
                "{}.txt:{}: not `key = translation`: {line}",
                lang.code(),
                n + 1
            );
        }
        for (key, text) in lines_of(text) {
            assert!(seen.insert(key), "{}.txt lists {key} twice", lang.code());
            assert!(
                !text.is_empty(),
                "{}.txt: empty translation of {key}",
                lang.code()
            );
            let shown = key.split_once('|').map_or(key, |(_, k)| k);
            assert_eq!(
                placeholders(shown),
                placeholders(text),
                "{}.txt: placeholders differ: {key} / {text}",
                lang.code()
            );
            assert_eq!(
                mnemonic(shown),
                mnemonic(text),
                "{}.txt: & mnemonic: {key} / {text}",
                lang.code()
            );
        }
    }
}

#[test]
fn lookup_falls_back_to_english_then_chinese() {
    assert_eq!(lookup_in(Lang::Zh, "文件(&F)", "文件(&F)"), "文件(&F)");
    assert_eq!(lookup_in(Lang::En, "文件(&F)", "文件(&F)"), "&File");
    assert_eq!(lookup_in(Lang::Ja, "文件(&F)", "文件(&F)"), "ファイル(&F)");
    // in no file at all: the Chinese text, recorded as missing
    assert_eq!(
        lookup_in(Lang::En, "没有这一条", "没有这一条"),
        "没有这一条"
    );
    let missing = take_missing();
    assert!(missing.iter().any(|k| k == "en: 没有这一条"), "{missing:?}");
    // a language without the key shows English (pick a key ko.txt lacks)
    let ko: HashSet<&str> = lines_of(FILES[3].1).into_iter().map(|(k, _)| k).collect();
    assert_eq!(FILES[3].0, Lang::Ko);
    if !ko.contains("文件(&F)") {
        assert_eq!(lookup_in(Lang::Ko, "文件(&F)", "文件(&F)"), "&File");
    }
    let parsed = parse("# comment\n甲 = A\\nB\n乙 = x = y\n丙 = \", \"\n丁 = \"\n");
    assert_eq!(parsed.get("甲"), Some(&"A\nB"));
    assert_eq!(parsed.get("乙"), Some(&"x = y"));
    // quotes keep spaces; a lone quote is just a quote
    assert_eq!(parsed.get("丙"), Some(&", "));
    assert_eq!(parsed.get("丁"), Some(&"\""));
    assert_eq!(
        fill(
            "已导出 {path}（{notes}）",
            &[("path", &"a.psd"), ("notes", &3)]
        ),
        "已导出 a.psd（3）"
    );
    // braces that aren't a given placeholder stay as they are
    assert_eq!(fill("{x} {} {y", &[("x", &1)]), "1 {} {y");
    assert_eq!(placeholders("{b} 和 {a}，{} {0}"), ["0", "a", "b"]);
}

#[test]
fn language_setting_round_trips() {
    for setting in LanguageSetting::choices() {
        let json = serde_json::to_string(&setting).unwrap();
        assert_eq!(
            serde_json::from_str::<LanguageSetting>(&json).unwrap(),
            setting
        );
    }
    assert_eq!(
        serde_json::from_str::<LanguageSetting>("\"xx\"").unwrap(),
        LanguageSetting::Auto
    );
    assert_eq!(LanguageSetting::choices().count(), 1 + Lang::ALL.len());
}

#[test]
fn english_layer_menu_mnemonics_identify_one_action() {
    let key = |label| {
        crate::ui::paint::split_mnemonic(tr_in(Lang::En, label))
            .1
            .expect("layer menu action has a mnemonic")
            .1
    };
    assert_ne!(key("复制图层(&C)"), key("顺时针旋转图层 90 度(&G)"));
    assert_ne!(key("合并可见图层(&V)"), key("垂直翻转图层(&V)"));
}

/// Read the sibling lists from the menu constructors without starting an editor.
/// Brackets outside literals delimit the entry vectors (including submenus).
#[test]
fn sibling_menu_mnemonics_are_unique_in_every_language() {
    use crate::ui::paint::split_mnemonic;
    const NUMBERS: [&str; 10] = ["&1", "&2", "&3", "&4", "&5", "&6", "&7", "&8", "&9", "&0"];
    let mut groups: Vec<Vec<&str>> = vec![Vec::new()];
    let mut stack = Vec::new();
    for line in include_str!("../app/menus/entries.rs")
        .lines()
        .take_while(|line| *line != "#[cfg(test)]")
    {
        let code = code_part(line).trim();
        if code.starts_with("fn ") || code.starts_with("pub fn ") {
            stack.clear();
            stack.push(groups.len());
            groups.push(Vec::new());
        }
        if stack.is_empty() {
            continue;
        }
        for (i, part) in code.split('"').enumerate() {
            if i % 2 == 0 {
                for (at, c) in part.char_indices() {
                    match c {
                        '[' if part[..at].ends_with("entries: vec!") => stack.push(stack[0]),
                        '[' => {
                            stack.push(groups.len());
                            groups.push(Vec::new());
                        }
                        ']' if stack.len() > 1 => {
                            stack.pop();
                        }
                        _ => {}
                    }
                }
            } else if code.starts_with("title: tr(") {
                groups[0].push(part);
            } else if part.contains('&') {
                let siblings = &mut groups[*stack.last().unwrap()];
                match part {
                    // A recent file or view may occupy each numbered slot.
                    "&{n} {}" => siblings.extend_from_slice(&NUMBERS[..9]),
                    "&{} {}{} ({:.0}%)" => siblings.extend(NUMBERS),
                    _ => siblings.push(part),
                }
            }
        }
    }
    assert_eq!(groups[0].len(), 10);
    for lang in Lang::ALL {
        for siblings in &groups {
            let mut used = HashMap::new();
            for &key in siblings {
                let label = if lang != Lang::Zh && key.chars().any(is_cjk) {
                    translation(lang, key)
                        .unwrap_or_else(|| panic!("{lang:?} lacks menu label {key}"))
                } else {
                    key
                };
                if let Some((_, mnemonic)) = split_mnemonic(label).1 {
                    assert!(
                        used.insert(mnemonic, key).is_none(),
                        "{lang:?}: duplicate {mnemonic} in {siblings:?}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Source scan: interface text must go through tr / trf / trc.

/// Files that still have Chinese text not yet moved to the tables. Remove a
/// file from the list once it is converted; the test fails both when a
/// listed file has no raw text left and when an unlisted file has some.
const PENDING: &[&str] = &[];

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

/// The line without a `//` comment outside string literals.
fn code_part(line: &str) -> &str {
    let bytes = line.as_bytes();
    let (mut i, mut in_str) = (0, false);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'/' if !in_str && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

/// The Chinese literals of a line marked `// i18n: key`: stored as Chinese,
/// shown through `tr(variable)`, so they are keys the files must translate.
fn marked_keys(line: &str) -> Vec<String> {
    if !line.contains("// i18n: key") {
        return Vec::new();
    }
    code_part(line)
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| s.chars().any(is_cjk))
        .map(str::to_owned)
        .collect()
}

/// Chinese string literals in a line that don't go through tr/trf/trc.
/// `prev` is the previous code line, where a call may open.
fn raw_literals<'a>(line: &'a str, prev: &str) -> Vec<&'a str> {
    let code = code_part(line);
    let trimmed = code.trim_start();
    // Chinese that is data, not interface text (saved to a file, compared
    // with, a file name): the line says so. `// i18n: key` marks data that
    // is also shown, through `tr(variable)` (see `marked_keys`).
    if trimmed.starts_with("#[") || line.contains("// i18n: keep") || line.contains("// i18n: key")
    {
        return Vec::new();
    }
    let mut found = Vec::new();
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len() && bytes[i] != b'"' {
            if bytes[i] == b'\\' {
                i += 1;
            }
            i += 1;
        }
        let end = (i + 1).min(code.len());
        i += 1;
        let text = &code[start..end];
        if !text.chars().any(is_cjk) {
            continue;
        }
        let mut before = code[..start].trim_end();
        if before.is_empty() {
            before = prev.trim_end();
        }
        let wrapped = before.ends_with("tr(")
            || before.ends_with("trf(")
            || before.ends_with("trc(")
            || (before.ends_with(',')
                && before
                    .rfind("trc(")
                    .is_some_and(|at| !before[at..].contains(')')));
        if !wrapped {
            found.push(text);
        }
    }
    found
}

fn source_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            source_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The keys used in a source file: `tr("…")`, `trf("…"`, `trc("ctx", "…")`
/// (as `ctx|…`).
/// (Chinese, English, file) of each `Notice::keyed("…", "…", …)` in
/// sumi-core and sumi-format (string literals without `\"` inside).
fn keyed_notices() -> Vec<(String, String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for krate in ["sumi-core", "sumi-format"] {
        let mut files = Vec::new();
        source_files(&crates.join(krate).join("src"), &mut files);
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            let file = format!(
                "{krate}/{}",
                path.strip_prefix(crates.join(krate)).unwrap().display()
            );
            for (at, _) in text.match_indices("Notice::keyed(") {
                let rest = &text[at + "Notice::keyed(".len()..];
                let mut literals = rest.split('"').skip(1).step_by(2);
                let (Some(zh), Some(en)) = (literals.next(), literals.next()) else {
                    continue;
                };
                // the definition in notice.rs has no literals
                if zh.chars().any(is_cjk) {
                    found.push((zh.to_owned(), en.replace("\\\"", "\""), file.clone()));
                }
            }
        }
    }
    found
}

/// Marks a key `keys_in` found only as a `trc` fallback.
const FALLBACK: char = '\u{1}';

fn keys_in(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for (call, context) in [("tr(", false), ("trf(", false), ("trc(", true)] {
        for (at, _) in text.match_indices(call) {
            let before = text[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            // the key may be on the next line
            let Some(rest) = text[at + call.len()..].trim_start().strip_prefix('"') else {
                continue;
            };
            let Some(close) = rest.find('"') else {
                continue;
            };
            let first = &rest[..close];
            if !context {
                keys.push(first.to_owned());
                continue;
            }
            let after = rest[close + 1..].trim_start();
            let Some(after) = after.strip_prefix(',') else {
                continue;
            };
            let Some(after) = after.trim_start().strip_prefix('"') else {
                continue;
            };
            let Some(end) = after.find('"') else { continue };
            keys.push(format!("{first}|{}", &after[..end]));
            // `trc` falls back to the plain key: used (not stale) but not
            // required; marked with FALLBACK
            keys.push(format!("{FALLBACK}{}", &after[..end]));
        }
    }
    keys
}

#[test]
fn interface_text_goes_through_the_tables() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    source_files(&src, &mut files);
    let mut raw = Vec::new();
    let mut converted_but_listed = Vec::new();
    // key → first file using it
    let mut used: HashMap<String, String> = HashMap::new();
    for path in files {
        let rel = path
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&path).unwrap();
        // the module's own docs and tests are examples, the self-test's
        // Chinese is test data (i18n/notice.rs holds real keys)
        if rel == "i18n/mod.rs" || rel == "i18n/tests.rs" {
            continue;
        }
        for key in keys_in(&text) {
            used.entry(key).or_insert_with(|| rel.clone());
        }
        if rel.starts_with("selftest/") {
            continue;
        }
        let mut file_raw = 0;
        let mut prev = String::new();
        let lines: Vec<&str> = text.lines().collect();
        for (n, &line) in lines.iter().enumerate() {
            // a test module at the end of the file holds test data
            if line == "#[cfg(test)]" && lines.get(n + 1).is_some_and(|l| l.starts_with("mod ")) {
                break;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            for key in marked_keys(line) {
                used.entry(key).or_insert_with(|| rel.clone());
            }
            let found = raw_literals(line, &prev);
            if !line.trim().is_empty() {
                prev = code_part(line).to_owned();
            }
            file_raw += found.len();
            if !PENDING.contains(&rel.as_str()) {
                raw.extend(found.iter().map(|t| format!("{rel}:{}: {t}", n + 1)));
            }
        }
        if PENDING.contains(&rel.as_str()) && file_raw == 0 {
            converted_but_listed.push(rel.clone());
        }
    }
    // LanguageSetting::label's key lives in the i18n module itself
    used.entry("跟随系统".into())
        .or_insert_with(|| "i18n/mod.rs".into());
    // sumi-core / sumi-format word their notices with Notice::keyed: the
    // Chinese is a key, and en.txt must give the same English as the code
    let mut english_differs = Vec::new();
    let en: HashMap<&str, &str> = lines_of(FILES[0].1).into_iter().collect();
    for (zh, english, file) in keyed_notices() {
        if let Some(text) = en.get(zh.as_str())
            && *text != english
        {
            english_differs.push(format!("{zh}: en.txt has {text:?}, {file} has {english:?}"));
        }
        used.entry(zh).or_insert(file);
    }
    assert!(english_differs.is_empty(), "{}", english_differs.join("\n"));
    let mut untranslated = Vec::new();
    let mut unused = Vec::new();
    for (lang, text) in FILES {
        let keys: HashSet<&str> = lines_of(text).into_iter().map(|(k, _)| k).collect();
        if COMPLETE.contains(&lang) {
            let mut lacking: Vec<_> = used
                .iter()
                // a context key is covered by its own entry or, as `trc`
                // falls back to it, by the plain key
                .filter(|(k, _)| {
                    !k.starts_with(FALLBACK)
                        && !keys.contains(k.as_str())
                        && !k
                            .split_once('|')
                            .is_some_and(|(_, plain)| keys.contains(plain))
                })
                .map(|(k, file)| format!("{}.txt lacks {k} (used in {file})", lang.code()))
                .collect();
            lacking.sort();
            untranslated.extend(lacking);
        }
        let mut stale: Vec<_> = keys
            .iter()
            .filter(|k| !used.contains_key(**k) && !used.contains_key(&format!("{FALLBACK}{k}")))
            .map(|k| format!("{}.txt: {k}", lang.code()))
            .collect();
        stale.sort();
        unused.extend(stale);
    }
    assert!(
        raw.is_empty(),
        "Chinese interface text outside tr/trf/trc (wrap it and add it to lang/en.txt):\n{}",
        raw.join("\n")
    );
    assert!(
        converted_but_listed.is_empty(),
        "converted files still in PENDING (remove them): {converted_but_listed:?}"
    );
    let gone: Vec<_> = PENDING.iter().filter(|f| !src.join(f).is_file()).collect();
    assert!(
        gone.is_empty(),
        "PENDING lists files that don't exist: {gone:?}"
    );
    assert!(untranslated.is_empty(), "{}", untranslated.join("\n"));
    assert!(
        unused.is_empty(),
        "translations of keys no code uses (keys must appear literally in tr/trf/trc):\n{}",
        unused.join("\n")
    );
}
