//! Editable SAI 2 (2024-08-14) shortcuts, independent of command dispatch.
//! The 88 command slots are grouped into 67 stable IDs in first-appearance order.

mod actions;

use crate::settings_file;
use actions::ACTIONS;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Canonical egui key names keep saved bindings readable and portable.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Chord {
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Chord {
    pub fn new(key: egui::Key, mods: egui::Modifiers) -> Chord {
        Self {
            key: key.name().into(),
            ctrl: mods.command || mods.ctrl,
            shift: mods.shift,
            alt: mods.alt,
        }
    }

    /// The modifiers to match this chord with egui. Only `ctrl`: egui sets
    /// `command` along with it on Windows, but a match does not need it.
    pub fn modifiers(&self) -> egui::Modifiers {
        egui::Modifiers {
            ctrl: self.ctrl,
            shift: self.shift,
            alt: self.alt,
            ..Default::default()
        }
    }

    pub fn egui_key(&self) -> Option<egui::Key> {
        egui::Key::from_name(&self.key)
    }

    /// Uses Ctrl, Shift, Alt order and Del for Delete. Punctuation uses literal
    /// ASCII symbols: brackets, braces, slash, backslash, quote, backtick,
    /// comma, period, colon, semicolon, minus, plus, equals, pipe, ? and !.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(match self.key.as_str() {
            "Delete" => "Del",
            "OpenBracket" => "[",
            "CloseBracket" => "]",
            "OpenCurlyBracket" => "{",
            "CloseCurlyBracket" => "}",
            "Backslash" => "\\",
            "Slash" => "/",
            "Quote" => "'",
            "Backtick" => "`",
            "Comma" => ",",
            "Period" => ".",
            "Colon" => ":",
            "Semicolon" => ";",
            "Minus" => "-",
            "Plus" => "+",
            "Equals" => "=",
            "Pipe" => "|",
            "Questionmark" => "?",
            "Exclamationmark" => "!",
            other => other,
        });
        parts.join("+")
    }

    /// Maps OEM punctuation by its US physical key (OEM_PLUS is Equals),
    /// retaining Shift separately rather than guessing a keyboard layout.
    /// Unsupported VKs return None; modifier bits beyond SAI's low three are ignored.
    // used by the tests; kept for reading SAI's own key files later
    #[allow(dead_code)]
    pub fn from_vk(vk: u32, mods: u32) -> Option<Chord> {
        let name = match vk {
            0x30..=0x39 | 0x41..=0x5a => char::from_u32(vk)?.to_string(),
            0x60..=0x69 => (vk - 0x60).to_string(),
            0x70..=0x87 => format!("F{}", vk - 0x6f),
            _ => match vk {
                0x08 => "Backspace",
                0x09 => "Tab",
                0x0d => "Enter",
                0x1b => "Escape",
                0x20 => "Space",
                0x21 => "PageUp",
                0x22 => "PageDown",
                0x23 => "End",
                0x24 => "Home",
                0x25 => "Left",
                0x26 => "Up",
                0x27 => "Right",
                0x28 => "Down",
                0x2d => "Insert",
                0x2e => "Delete",
                0x5b => "SuperLeft",
                0x5c => "SuperRight",
                0x6b => "Plus",
                0x6d => "Minus",
                0x6e => "Period",
                0x6f => "Slash",
                0xa0 => "ShiftLeft",
                0xa1 => "ShiftRight",
                0xa2 => "ControlLeft",
                0xa3 => "ControlRight",
                0xa4 => "AltLeft",
                0xa5 => "AltRight",
                0xa6 => "BrowserBack",
                0xa7 => "BrowserForward",
                0xa8 => "BrowserRefresh",
                0xa9 => "BrowserStop",
                0xaa => "BrowserSearch",
                0xab => "BrowserFavorites",
                0xac => "BrowserHome",
                0xad => "AudioVolumeMute",
                0xae => "AudioVolumeDown",
                0xaf => "AudioVolumeUp",
                0xb0 => "MediaTrackNext",
                0xb1 => "MediaTrackPrevious",
                0xb2 => "MediaStop",
                0xb3 => "MediaPlayPause",
                0xb4 => "LaunchMail",
                0xb6 => "LaunchApp1",
                0xb7 => "LaunchApp2",
                0xba => "Semicolon",
                0xbb => "Equals",
                0xbc => "Comma",
                0xbd => "Minus",
                0xbe => "Period",
                0xbf => "Slash",
                0xc0 => "Backtick",
                0xdb => "OpenBracket",
                0xdc => "Backslash",
                0xdd => "CloseBracket",
                0xde => "Quote",
                0xe2 => "IntlBackslash",
                _ => return None,
            }
            .into(),
        };
        Some(Self::new(
            egui::Key::from_name(&name)?,
            egui::Modifiers {
                ctrl: mods & 2 != 0,
                shift: mods & 1 != 0,
                alt: mods & 4 != 0,
                ..Default::default()
            },
        ))
    }
}

/// Borrowed names allow the factory table to live in const storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DefaultChord {
    pub key: &'static str,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl DefaultChord {
    const fn new(key: &'static str, mods: u32) -> Self {
        Self {
            key,
            ctrl: mods & 2 != 0,
            shift: mods & 1 != 0,
            alt: mods & 4 != 0,
        }
    }
}

impl From<&DefaultChord> for Chord {
    fn from(chord: &DefaultChord) -> Self {
        Self {
            key: chord.key.into(),
            ctrl: chord.ctrl,
            shift: chord.shift,
            alt: chord.alt,
        }
    }
}

/// Resolve the label when it is displayed, including in migration previews.
#[derive(Clone, Copy, Debug)]
pub struct ActionText(fn() -> &'static str);

impl std::fmt::Display for ActionText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str((self.0)())
    }
}

/// The action's label in SAI 2 shortcut files is its stable ID, independent
/// of translated menu text.
#[derive(Clone, Debug)]
pub struct Action {
    pub id: &'static str,
    pub text: ActionText,
    pub default: &'static [DefaultChord],
}

pub fn custom_uid(id: &str) -> Option<u64> {
    id.strip_prefix("Tool_cell_")?
        .parse::<u64>()
        .ok()
        .filter(|n| *n != 0 && *n < u64::MAX)
}

pub fn actions() -> &'static [Action] {
    ACTIONS
}

/// Unknown IDs survive serialization so older versions do not erase newer settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keymap {
    pub bindings: BTreeMap<String, Vec<Chord>>,
}

impl Keymap {
    pub fn defaults() -> Keymap {
        Self {
            bindings: actions()
                .iter()
                .map(|a| (a.id.into(), a.default.iter().map(Chord::from).collect()))
                .collect(),
        }
    }

    pub fn get(&self, id: &str) -> &[Chord] {
        self.bindings.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Moves ownership, returning displaced IDs in sorted order. Repeated input
    /// chords are collapsed while preserving the user's preferred display order.
    pub fn set(&mut self, id: &str, chords: Vec<Chord>) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let chords: Vec<_> = chords
            .into_iter()
            .filter(|c| seen.insert(c.clone()))
            .collect();
        let mut displaced = Vec::new();
        for (other, bindings) in &mut self.bindings {
            if other == id {
                continue;
            }
            let before = bindings.len();
            bindings.retain(|c| !seen.contains(c));
            if before != bindings.len() {
                displaced.push(other.clone());
            }
        }
        self.bindings.insert(id.into(), chords);
        displaced
    }

    /// Replace one action's keys without touching any other action (the
    /// shortcut editor decides itself which owners give a key up).
    pub fn assign(&mut self, id: &str, chords: Vec<Chord>) {
        let mut seen = BTreeSet::new();
        let chords = chords
            .into_iter()
            .filter(|c| seen.insert(c.clone()))
            .collect();
        self.bindings.insert(id.into(), chords);
    }

    /// Restoring defaults also moves keys back from their current owners.
    /// Unknown actions have no factory definition and are left unchanged.
    pub fn reset(&mut self, id: &str) {
        if let Some(action) = actions().iter().find(|a| a.id == id) {
            self.set(id, action.default.iter().map(Chord::from).collect());
        } else if custom_uid(id).is_some() {
            self.bindings.remove(id);
        }
    }

    /// Unknown actions and invalid key names never dispatch. If a hand-edited
    /// file has conflicts, the first action in SAI order wins deterministically.
    pub fn lookup(&self, chord: &Chord) -> Option<&str> {
        chord.egui_key()?;
        actions()
            .iter()
            .find(|a| self.get(a.id).contains(chord))
            .map(|a| a.id)
    }

    pub fn lookup_cells(&self, chord: &Chord, available: impl Fn(u64) -> bool) -> Option<&str> {
        chord.egui_key()?;
        self.lookup(chord).or_else(|| {
            self.bindings.iter().find_map(|(id, keys)| {
                (keys.contains(chord) && custom_uid(id).is_some_and(&available))
                    .then_some(id.as_str())
            })
        })
    }

    /// Reports active conflicts in deterministic chord/ID order. Repeated entries
    /// within one action and unknown actions are not competing command owners.
    /// (The shortcut editor uses its own category-aware check.)
    #[cfg(test)]
    pub fn conflicts_for<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(Chord, Vec<String>)> {
        let mut owners: BTreeMap<Chord, BTreeSet<String>> = BTreeMap::new();
        for id in ids {
            for chord in self.get(id) {
                if chord.egui_key().is_some() {
                    owners.entry(chord.clone()).or_default().insert(id.into());
                }
            }
        }
        owners
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|(chord, ids)| (chord, ids.into_iter().collect()))
            .collect()
    }

    /// Shares UI config overrides as well as the APPDATA/temp fallback folder.
    pub fn path() -> PathBuf {
        crate::ui::config::UiConfig::path().with_file_name("keys.json")
    }

    /// Saved entries, including explicit empty lists, win over factory defaults.
    /// Missing actions receive all defaults; any resulting conflicts remain
    /// visible to the editor instead of silently deleting user assignments.
    /// A key that cannot be read costs only itself; an action left without
    /// any readable key gets its defaults back.
    pub fn load(path: &Path) -> Keymap {
        let mut result = Self::defaults();
        let Ok(Some(bytes)) = settings_file::read(path) else {
            return result;
        };
        let bytes = settings_file::json_text(&bytes);
        if let Ok(saved) = serde_json::from_slice::<Self>(bytes) {
            result.bindings.extend(saved.bindings);
            return result;
        }
        settings_file::mark_partly_read(path);
        let mut repair = settings_file::Repair::new(Some("keys.json"));
        match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(mut json) => {
                if let Some(bindings) = json.get_mut("bindings") {
                    let ids: Vec<String> = bindings
                        .as_object()
                        .map(|b| b.keys().cloned().collect())
                        .unwrap_or_default();
                    for id in ids {
                        let lost = repair.list::<Chord>(bindings, &id);
                        let Ok(chords) = serde_json::from_value::<Vec<Chord>>(bindings[&id].take())
                        else {
                            continue;
                        };
                        // An empty list means "no key" only when the user
                        // left it empty.
                        if !chords.is_empty() || lost.is_empty() {
                            result.bindings.insert(id, chords);
                        }
                    }
                }
            }
            Err(error) => repair.note(format_args!("(whole file)"), &error),
        }
        result
    }

    /// The old table stays if writing fails, and one that could not be read
    /// completely is copied first (see [`settings_file`]).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        settings_file::replace(path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(vk: u32, mods: u32) -> Chord {
        Chord::from_vk(vk, mods).expect("supported test key")
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "sumi-keymap-{}-{time}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("test directory");
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).expect("remove test directory");
        }
    }

    #[test]
    fn all_defaults_are_present_and_conflict_free() {
        let map = Keymap::defaults();
        // The first 67 actions are SAI 2's default key table (88 chords) and
        // must stay as they are. Actions sumi adds after them are not counted
        // here on purpose: a fixed total made every feature that adds an
        // action conflict on this line. Duplicate IDs are still caught (the
        // binding map would be shorter), and so are clashing default keys.
        assert!(actions().len() > 67);
        assert_eq!(map.bindings.len(), actions().len());
        assert_eq!(
            actions()[..67]
                .iter()
                .map(|a| a.default.len())
                .sum::<usize>(),
            88
        );
        assert!(map.conflicts_for(actions().iter().map(|a| a.id)).is_empty());
        for action in actions() {
            assert!(!action.text.to_string().is_empty());
            for binding in map.get(action.id) {
                assert_eq!(
                    binding.egui_key().expect("valid default").name(),
                    binding.key
                );
                assert_eq!(map.lookup(binding), Some(action.id));
            }
        }
        assert_eq!(map.lookup(&chord(90, 2)), Some("Edit_Undo"));
        assert_eq!(map.lookup(&chord(90, 6)), Some("Edit_UndoBatch"));
        assert_eq!(map.lookup(&chord(89, 6)), Some("Edit_RedoBatch"));
        assert_eq!(map.lookup(&chord(9, 0)), Some("Window_ShowPanels"));
        assert_eq!(map.lookup(&chord(48, 6)), Some("View_Scale100"));
        assert_eq!(map.lookup(&chord(78, 0)), Some("Tool_pencil"));
        assert_eq!(map.get("Window_FullScreen"), &[chord(122, 0), chord(9, 1)]);
        assert!(map.get("Tool_marker").is_empty());
        assert!(map.get("Window_OpenReferenceImage").is_empty());
        assert_eq!(map.lookup(&chord(88, 0)), Some("Color_ExchgFgBg"));
        assert_eq!(map.lookup(&chord(90, 3)), None);
    }

    #[test]
    fn set_moves_keys_and_reset_reclaims_defaults() {
        let mut map = Keymap::defaults();
        let undo = chord(90, 2);
        assert_eq!(
            map.set("Edit_Redo", vec![undo.clone(), undo.clone()]),
            vec!["Edit_Undo"]
        );
        assert_eq!(map.get("Edit_Redo"), std::slice::from_ref(&undo));
        assert!(map.get("Edit_Undo").is_empty());
        assert_eq!(map.lookup(&undo), Some("Edit_Redo"));
        map.reset("Edit_Undo");
        assert_eq!(map.lookup(&undo), Some("Edit_Undo"));
        assert!(map.get("Edit_Redo").is_empty());
        map.reset("Edit_Redo");
        assert_eq!(map, Keymap::defaults());
        map.set("Tool_marker", vec![chord(81, 0)]);
        map.reset("Tool_marker");
        assert!(map.get("Tool_marker").is_empty());
        map.reset("unknown");
        assert!(!map.bindings.contains_key("unknown"));
    }

    #[test]
    fn conflicts_report_multiple_owners_once_and_ignore_unknown_ids() {
        let mut map = Keymap::defaults();
        let undo = chord(90, 2);
        map.bindings
            .insert("Edit_Redo".into(), vec![undo.clone(), undo.clone()]);
        map.bindings
            .insert("Future_Action".into(), vec![undo.clone(), chord(81, 0)]);
        assert_eq!(
            map.conflicts_for(actions().iter().map(|a| a.id)),
            vec![(undo.clone(), vec!["Edit_Redo".into(), "Edit_Undo".into()])]
        );
        assert_eq!(map.lookup(&undo), Some("Edit_Redo"));
        assert_eq!(map.lookup(&chord(81, 0)), None);
        assert_eq!(
            map.set("Tool_marker", vec![undo]),
            vec!["Edit_Redo", "Edit_Undo", "Future_Action"]
        );
        assert!(map.conflicts_for(actions().iter().map(|a| a.id)).is_empty());
    }

    #[test]
    fn custom_cells_follow_conflict_reset_and_availability_rules() {
        let mut map = Keymap::defaults();
        let binding = chord(78, 0);
        assert_eq!(
            map.set("Tool_cell_42", vec![binding.clone()]),
            vec!["Tool_pencil"]
        );
        assert_eq!(
            map.lookup_cells(&binding, |uid| uid == 42),
            Some("Tool_cell_42")
        );
        assert_eq!(map.lookup_cells(&binding, |_| false), None);
        map.reset("Tool_cell_42");
        assert!(map.get("Tool_cell_42").is_empty());
    }

    #[test]
    fn missing_and_broken_files_use_defaults() {
        let temp = TempDir::new();
        let path = temp.0.join("keys.json");
        assert_eq!(Keymap::load(&path), Keymap::defaults());
        for bytes in [
            "not json",
            "{}",
            r#"{"bindings":{"Edit_Undo":[{"key":7}]}}"#,
        ] {
            std::fs::write(&path, bytes).expect("write broken file");
            assert_eq!(Keymap::load(&path), Keymap::defaults());
        }
    }

    #[test]
    fn save_load_round_trip_and_replace_existing_file() {
        let temp = TempDir::new();
        let path = temp.0.join("nested/keys.json");
        let mut map = Keymap::defaults();
        map.save(&path).expect("first save");
        map.set("Edit_Undo", vec![chord(90, 3), chord(81, 2)]);
        map.set("Tool_pencil", vec![]);
        map.bindings
            .insert("Future_Action".into(), vec![chord(81, 0)]);
        map.save(&path).expect("replace save");
        assert_eq!(Keymap::load(&path), map);
        let json = std::fs::read_to_string(&path).expect("read JSON");
        assert!(json.contains('\n'));
        assert_eq!(
            std::fs::read_dir(path.parent().expect("parent"))
                .expect("directory")
                .count(),
            1
        );
    }

    #[test]
    fn load_merges_missing_actions_and_preserves_empty_and_unknown_entries() {
        let temp = TempDir::new();
        let path = temp.0.join("keys.json");
        let undo = chord(90, 2);
        let saved = Keymap {
            bindings: BTreeMap::from([
                ("Edit_Redo".into(), vec![undo.clone()]),
                ("Tool_pencil".into(), vec![]),
                ("Future_Action".into(), vec![chord(81, 0)]),
            ]),
        };
        saved.save(&path).expect("save partial table");
        let loaded = Keymap::load(&path);
        assert_eq!(loaded.get("Edit_Undo"), &[undo]);
        assert!(loaded.get("Tool_pencil").is_empty());
        assert_eq!(loaded.get("Future_Action"), saved.get("Future_Action"));
        assert_eq!(loaded.lookup(&chord(81, 0)), None);
        assert_eq!(
            loaded.conflicts_for(actions().iter().map(|a| a.id)).len(),
            1
        );
    }

    #[test]
    fn windows_keys_and_modifier_bits() {
        for vk in (0x30..=0x39).chain(0x41..=0x5a) {
            assert_eq!(
                chord(vk, 0).key,
                char::from_u32(vk).expect("ASCII").to_string()
            );
        }
        for vk in 0x70..=0x87 {
            assert_eq!(chord(vk, 0).key, format!("F{}", vk - 0x6f));
        }
        for (vk, name) in [
            (219, "OpenBracket"),
            (221, "CloseBracket"),
            (32, "Space"),
            (9, "Tab"),
            (46, "Delete"),
            (187, "Equals"),
        ] {
            assert_eq!(chord(vk, 0).key, name);
        }
        for mods in 0..8 {
            let c = chord(65, mods);
            assert_eq!(
                (c.ctrl, c.shift, c.alt),
                (mods & 2 != 0, mods & 1 != 0, mods & 4 != 0)
            );
        }
        assert_eq!(chord(65, 8), chord(65, 0));
        for vk in [0, 0x10, 0xff, u32::MAX] {
            assert!(Chord::from_vk(vk, 0).is_none());
        }
        assert!(Chord::new(egui::Key::A, egui::Modifiers::COMMAND).ctrl);
        assert!(Chord::new(egui::Key::A, egui::Modifiers::CTRL).ctrl);
    }

    #[test]
    fn labels_are_readable() {
        for (vk, mods, label) in [
            (90, 3, "Ctrl+Shift+Z"),
            (219, 4, "Alt+["),
            (221, 0, "]"),
            (32, 0, "Space"),
            (9, 0, "Tab"),
            (46, 0, "Del"),
            (220, 4, "Alt+\\"),
            (187, 2, "Ctrl+="),
            (189, 0, "-"),
        ] {
            assert_eq!(chord(vk, mods).label(), label);
        }
        let invalid = Chord {
            key: "FutureKey".into(),
            ctrl: false,
            shift: false,
            alt: false,
        };
        assert_eq!(invalid.label(), "FutureKey");
        assert!(invalid.egui_key().is_none());
        assert_eq!(Keymap::defaults().lookup(&invalid), None);
    }

    #[test]
    fn path_shares_ui_config_folder() {
        assert_eq!(
            Keymap::path(),
            crate::ui::config::UiConfig::path().with_file_name("keys.json")
        );
    }

    /// FA-08: one unreadable key reset the whole table, and the next change
    /// in the shortcut window then saved that over the user's file.
    #[test]
    fn a_damaged_key_costs_only_itself_and_the_file_is_copied() {
        let dir = TempDir::new();
        let path = dir.0.join("keys.json");
        let bytes = br#"{"bindings":{
            "Edit_Undo":[{"key":"F9","ctrl":true,"shift":false,"alt":false},{"key":3}],
            "Edit_Redo":"none",
            "Tool_pencil":[{"key":"F10","ctrl":false,"shift":true,"alt":false}]}}"#;
        std::fs::write(&path, bytes).unwrap();
        let map = Keymap::load(&path);
        assert_eq!(map.get("Edit_Undo"), &[chord(0x78, 2)]);
        assert_eq!(map.get("Tool_pencil"), &[chord(0x79, 1)]);
        assert_eq!(
            map.get("Edit_Redo"),
            Keymap::defaults().get("Edit_Redo"),
            "an entry of the wrong type falls back to the default"
        );
        map.save(&path).unwrap();
        let copy = dir.0.join("keys.json.broken");
        assert_eq!(std::fs::read(&copy).unwrap(), bytes);
        assert_eq!(Keymap::load(&path), map);

        std::fs::write(&path, b"{\"bindings\":").unwrap();
        let map = Keymap::load(&path);
        assert_eq!(map, Keymap::defaults());
        map.save(&path).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"{\"bindings\":");
    }
}
