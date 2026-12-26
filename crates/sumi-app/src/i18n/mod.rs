//! Interface languages.
//!
//! Interface text is written in Chinese in the code and looked up with
//! [`tr`]: the Chinese text is the key. Each other language has a file
//! `lang/<code>.txt` of `key = translation` lines (`#` starts a comment, a
//! translation in double quotes keeps its spaces,
//! `\n` is a line break; a key needing its own translation in one place is
//! written `context|key` and looked up with [`trc`]). In Chinese `tr`
//! returns the key itself. A key a language lacks falls back to English,
//! then to the Chinese key, and is recorded ([`take_missing`]).
//!
//! ```ignore
//! ui.label(tr("新建图层"));
//! ui.label(trf("导入的 SAI 工具：{n}", &[("n", &count)]));
//! ```
//!
//! The layout follows GrazySAI's `i18n.rs` (MIT): source-language text as
//! keys, one text file per language, English as the fallback.

mod notice;

pub use notice::{error_text, notice, notices};

use std::collections::{BTreeSet, HashMap};
use std::fmt::Display;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
pub use sumi_core::names::Lang;

/// The translation files, one per language other than (Simplified) Chinese.
pub const FILES: [(Lang, &str); 12] = [
    (Lang::En, include_str!("lang/en.txt")),
    (Lang::ZhTw, include_str!("lang/zh-tw.txt")),
    (Lang::Ja, include_str!("lang/ja.txt")),
    (Lang::Ko, include_str!("lang/ko.txt")),
    (Lang::Ru, include_str!("lang/ru.txt")),
    (Lang::Uk, include_str!("lang/uk.txt")),
    (Lang::De, include_str!("lang/de.txt")),
    (Lang::Fr, include_str!("lang/fr.txt")),
    (Lang::Es, include_str!("lang/es.txt")),
    (Lang::Pt, include_str!("lang/pt.txt")),
    (Lang::Id, include_str!("lang/id.txt")),
    (Lang::Vi, include_str!("lang/vi.txt")),
];

/// Languages whose file must translate every key (the unit test checks
/// it; the self-test fails on any missing text in them). All of them since
/// 2026-11-26: new interface text needs a line in every `lang/*.txt`.
pub const COMPLETE: &[Lang] = &[
    Lang::En,
    Lang::ZhTw,
    Lang::Ja,
    Lang::Ko,
    Lang::Ru,
    Lang::Uk,
    Lang::De,
    Lang::Fr,
    Lang::Es,
    Lang::Pt,
    Lang::Id,
    Lang::Vi,
];

/// 设置 → 首选项 → 语言: a language, or the system's. Stored in `ui.json`
/// as `"auto"` or a language code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LanguageSetting {
    #[default]
    Auto,
    Fixed(Lang),
}

impl LanguageSetting {
    pub fn resolve(self) -> Lang {
        match self {
            Self::Auto => Lang::system(),
            Self::Fixed(lang) => lang,
        }
    }

    /// The choices of the language list, in order.
    pub fn choices() -> impl Iterator<Item = LanguageSetting> {
        std::iter::once(Self::Auto).chain(Lang::ALL.into_iter().map(Self::Fixed))
    }

    /// The name in the language list: languages by their own name, so a
    /// user who can't read the current language still finds theirs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => tr("跟随系统"),
            Self::Fixed(lang) => lang.native_name(),
        }
    }
}

impl Serialize for LanguageSetting {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            Self::Auto => "auto",
            Self::Fixed(lang) => lang.code(),
        })
    }
}

impl<'de> Deserialize<'de> for LanguageSetting {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let code = String::deserialize(d)?;
        // an unknown code (a language a later version dropped) is "auto"
        Ok(Lang::ALL
            .into_iter()
            .find(|l| l.code() == code)
            .map_or(Self::Auto, Self::Fixed))
    }
}

/// The interface language.
pub fn lang() -> Lang {
    sumi_core::names::lang()
}

/// Switches the interface language (and the language of default names).
pub fn set_lang(lang: Lang) {
    sumi_core::names::set_lang(lang);
}

type Table = HashMap<&'static str, &'static str>;

/// A translation in double quotes keeps its spaces (`， = ", "`); without
/// quotes the spaces around it are dropped.
fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .filter(|_| value.len() >= 2)
        .unwrap_or(value)
}

/// Parses a translation file. Text with `\n` is unescaped once and kept
/// for the whole run.
fn parse(text: &'static str) -> Table {
    let unescape = |s: &'static str| -> &'static str {
        if s.contains("\\n") {
            Box::leak(s.replace("\\n", "\n").into_boxed_str())
        } else {
            s
        }
    };
    let mut table = Table::new();
    for line in text.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        table.insert(unescape(key.trim()), unescape(unquote(value.trim())));
    }
    table
}

fn table(lang: Lang) -> Option<&'static Table> {
    static TABLES: LazyLock<Vec<(Lang, Table)>> = LazyLock::new(|| {
        FILES
            .iter()
            .map(|&(lang, text)| (lang, parse(text)))
            .collect()
    });
    TABLES.iter().find(|(l, _)| *l == lang).map(|(_, t)| t)
}

/// The translation of `key` in `lang`'s file, if it has one (for tests of
/// text that reaches `tr` through a variable).
#[cfg(test)]
pub fn translation(lang: Lang, key: &str) -> Option<&'static str> {
    table(lang).and_then(|t| t.get(key).copied())
}

static MISSING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn note_missing(lang: Lang, key: &str) {
    if let Ok(mut missing) = MISSING.lock()
        && missing.len() < 10_000
    {
        let entry = format!("{}: {key}", lang.code());
        if !missing.contains(&entry) {
            missing.insert(entry);
        }
    }
}

/// `key` (a plain key or `context|key`) in `lang`; `shown` is what Chinese
/// shows.
fn lookup_in<'a>(lang: Lang, key: &str, shown: &'a str) -> &'a str {
    if lang == Lang::Zh {
        return shown;
    }
    if let Some(text) = table(lang).and_then(|t| t.get(key)) {
        return text;
    }
    note_missing(lang, key);
    if lang != Lang::En
        && let Some(text) = table(Lang::En).and_then(|t| t.get(key))
    {
        return text;
    }
    shown
}

/// `key` in `lang`, whatever the interface language is (self-test).
pub fn tr_in(lang: Lang, key: &'static str) -> &'static str {
    lookup_in(lang, key, key)
}

/// The interface text for the Chinese text `key`.
pub fn tr(key: &str) -> &str {
    pseudo(lookup_in(lang(), key, key))
}

static PSEUDO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test language: every non-Chinese text about 40 % longer, in brackets
/// (`[Opacity äää]`), so text that would overflow in long languages such
/// as German or Russian shows up before those translations exist; a cut
/// end bracket shows the cut. `SUMI_PSEUDO=1` turns it on at start.
pub fn set_pseudo(on: bool) {
    PSEUDO.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn pseudo(text: &str) -> &str {
    if !PSEUDO.load(std::sync::atomic::Ordering::Relaxed) || lang() == Lang::Zh {
        return text;
    }
    static LONG: LazyLock<Mutex<HashMap<String, &'static str>>> = LazyLock::new(Default::default);
    let Ok(mut long) = LONG.lock() else {
        return text;
    };
    if let Some(&done) = long.get(text) {
        return done;
    }
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let n = line.chars().filter(|c| *c != '&').count();
            if n == 0 {
                return String::new();
            }
            format!("[{line} {}]", "ä".repeat(n.div_ceil(3).max(1)))
        })
        .collect();
    let done: &'static str = Box::leak(lines.join("\n").into_boxed_str());
    long.insert(text.to_owned(), done);
    done
}

/// Like [`tr`] for text that needs its own translation in `context` (an
/// entry `context|key` in the language files). A language without that
/// entry uses its plain translation of `key` (so a context can also be an
/// optional override, like the short tool-cell names `格子|…`).
pub fn trc<'a>(context: &str, key: &'a str) -> &'a str {
    let lang = lang();
    if lang == Lang::Zh {
        return key;
    }
    let full = format!("{context}|{key}");
    if let Some(text) = table(lang).and_then(|t| t.get(full.as_str())) {
        return pseudo(text);
    }
    if table(lang).is_some_and(|t| t.contains_key(key)) {
        return tr(key);
    }
    pseudo(lookup_in(lang, &full, key))
}

/// [`tr`] with named placeholders: `{name}` in the text is replaced by the
/// value given for `name`. With numbers, word the text so the noun doesn't
/// change with the number ("导入的工具：{n}"), as Russian and Ukrainian
/// have three plural forms.
pub fn trf(key: &str, args: &[(&str, &dyn Display)]) -> String {
    fill(tr(key), args)
}

fn fill(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after
            .find('}')
            .and_then(|close| Some((close, args.iter().find(|(n, _)| *n == &after[..close])?)));
        match value {
            Some((close, (_, value))) => {
                out.push_str(&value.to_string());
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `"<code>: <key>"` for each key looked up since the last call that the
/// language's file lacks.
pub fn take_missing() -> Vec<String> {
    MISSING
        .lock()
        .map(|mut m| std::mem::take(&mut *m).into_iter().collect())
        .unwrap_or_default()
}

/// The `{name}` placeholders of a text, sorted.
#[cfg(test)]
fn placeholders(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if !after[..close].is_empty()
                    && after[..close]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                names.push(&after[..close]);
                rest = &after[close + 1..];
            }
            _ => rest = after,
        }
    }
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests;
