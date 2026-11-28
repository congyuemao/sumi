//! Named palette storage adapted from GrazySAI, crates/paint-app/src/main.rs
//! (0dece6f, MIT, Copyright (c) 2026 grazyping). See THIRD-PARTY-NOTICES.md.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{SwatchSize, UiConfig};
use crate::i18n::tr;

pub const MAX_SWATCH_SETS: usize = 100;
const MAX_SLOTS: usize = 8000;
const FILE_LIMIT: u64 = 0x3fff0;

impl SwatchSize {
    /// SAI 2 uses these initial grid dimensions and grows the swatch set two rows at a time.
    pub fn grid(self) -> (usize, usize) {
        match self {
            Self::Large => (12, 6),
            Self::Medium => (14, 7),
            Self::Small => (16, 8),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwatchSet {
    pub name: String,
    #[serde(default)]
    pub group: usize,
    pub size: SwatchSize,
    /// Trailing empty cells are implicit.
    pub cells: Vec<Option<[u8; 3]>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<usize, String>,
}

impl SwatchSet {
    pub fn new(name: String, size: SwatchSize) -> Self {
        Self {
            name,
            group: 0,
            size,
            cells: Vec::new(),
            names: BTreeMap::new(),
        }
    }

    pub(super) fn within_limits(&self) -> bool {
        self.cells.len() <= MAX_SLOTS
            && self.names.iter().all(|(index, name)| {
                self.cells.get(*index).is_some_and(Option::is_some)
                    && name.encode_utf16().count() <= 50
            })
    }

    pub fn slot_count(&self) -> usize {
        let (cols, rows) = self.size.grid();
        let group = cols * 2;
        let used = self
            .cells
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1);
        (used.div_ceil(group) * group + group).clamp(cols * rows, MAX_SLOTS)
    }

    pub fn store(&mut self, index: usize, color: [u8; 3]) {
        if index < MAX_SLOTS {
            if self.cells.len() <= index {
                self.cells.resize(index + 1, None);
            }
            self.cells[index] = Some(color);
        }
    }

    pub fn clear(&mut self, index: usize) {
        if let Some(slot) = self.cells.get_mut(index) {
            *slot = None;
            self.names.remove(&index);
        }
    }

    /// Shift swatches toward the first free slot to make room at the destination, as in SAI 2.
    pub fn move_cell(&mut self, from: usize, to: usize) {
        let Some(color) = self.cells.get(from).copied().flatten() else {
            return;
        };
        if from == to || to >= self.slot_count() {
            return;
        }
        let free = (to..self.slot_count())
            .find(|&i| i == from || self.cells.get(i).copied().flatten().is_none());
        let Some(free) = free else { return };
        let name = self.names.remove(&from);
        self.clear(from);
        if free >= self.cells.len() {
            self.cells.resize(free + 1, None);
        }
        self.cells.copy_within(to..free, to + 1);
        for i in (to..free).rev() {
            if let Some(name) = self.names.remove(&i) {
                self.names.insert(i + 1, name);
            }
        }
        self.cells[to] = Some(color);
        if let Some(name) = name {
            self.names.insert(to, name);
        }
    }

    pub fn rename_cell(&mut self, index: usize, name: &str) {
        if !self.cells.get(index).is_some_and(Option::is_some) {
            return;
        }
        let mut units = 0;
        let name: String = name
            .chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= 50
            })
            .collect();
        if name.is_empty() {
            self.names.remove(&index);
        } else {
            self.names.insert(index, name);
        }
    }

    pub fn import(path: &Path) -> Result<Self, String> {
        let mut data = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(FILE_LIMIT).read_to_end(&mut data))
            .map_err(|e| e.to_string())?;
        if data.len() as u64 >= FILE_LIMIT {
            return Err(tr("色板文件过大").into());
        }
        let name = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Self::from_saiswat(&data, name).ok_or_else(|| tr("无法读取此版本或格式的色板").into())
    }

    /// SAI 2 swatch files use the hyphenated header signatures
    /// `SAI-SWATCH-TYPE0` and `SAI-SWATCH-REV00`.
    fn from_saiswat(data: &[u8], name: String) -> Option<Self> {
        let header = data.get(..32)?;
        if !matches!(&header[..16], b"SAI-SWATCH-TYPE0" | b"SAI-SWATCH-REV00") {
            return None;
        }
        let size = match u16::from_le_bytes([header[24], header[25]]) {
            0 => SwatchSize::Large,
            1 => SwatchSize::Medium,
            2 => SwatchSize::Small,
            _ => return None,
        };
        let count = usize::from(u16::from_le_bytes([header[28], header[29]]));
        let pair_of_rows = size.grid().0 * 2;
        let slots_with_spare_rows = count.div_ceil(pair_of_rows) * pair_of_rows + pair_of_rows;
        if slots_with_spare_rows >= MAX_SLOTS || !data.len().is_multiple_of(2) {
            return None;
        }
        let mut set = Self::new(name, size);
        let mut words = data[32..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes);
        loop {
            match words.next()? {
                0 => break,
                1 => {}
                _ => return None,
            }
            let index = usize::from(words.next()?);
            if index >= count {
                return None;
            }
            // Take the high byte of each B, G and R word. SAI 2 swaps red and
            // blue in the packed colour for Win32 COLORREF.
            let b = (words.next()? >> 8) as u8;
            let g = (words.next()? >> 8) as u8;
            let r = (words.next()? >> 8) as u8;
            words.next()?;
            set.store(index, [r, g, b]);
        }
        loop {
            let length = usize::from(words.next()?);
            if length == 0 {
                return Some(set);
            }
            let index = usize::from(words.next()?);
            if index >= count || length > words.len() {
                return None;
            }
            let units: Vec<_> = words.by_ref().take(length).collect();
            set.rename_cell(index, &String::from_utf16_lossy(&units));
        }
    }
}

impl UiConfig {
    pub fn ensure_swatch_sets(&mut self) {
        if self.swatch_sets.is_empty() {
            self.swatch_sets
                .push(SwatchSet::new("色板1".into(), self.swatch_size)); // i18n: keep
        }
        if !self.swatches.is_empty() {
            self.swatch_sets[0].cells = std::mem::take(&mut self.swatches);
        }
        self.active_swatch_set = self.active_swatch_set.min(self.swatch_sets.len() - 1);
        self.swatch_sets[self.active_swatch_set].size = self.swatch_size;
    }

    pub fn select_swatch_set(&mut self, index: usize) {
        if let Some(set) = self.swatch_sets.get(index) {
            self.active_swatch_set = index;
            self.swatch_size = set.size;
        }
    }

    pub fn set_swatch_size(&mut self, size: SwatchSize) {
        self.swatch_size = size;
        self.ensure_swatch_sets();
    }

    pub fn insert_swatch_set(&mut self, set: SwatchSet) -> bool {
        self.ensure_swatch_sets();
        if self.swatch_sets.len() >= MAX_SWATCH_SETS {
            return false;
        }
        self.swatch_sets.push(set);
        self.select_swatch_set(self.swatch_sets.len() - 1);
        true
    }

    pub fn add_swatch_set(&mut self, name: String) -> bool {
        self.insert_swatch_set(SwatchSet::new(name, self.swatch_size))
    }

    pub fn remove_swatch_set(&mut self, index: usize) -> bool {
        if self.swatch_sets.len() <= 1 || index >= self.swatch_sets.len() {
            return false;
        }
        self.swatch_sets.remove(index);
        let active = self.active_swatch_set - usize::from(index < self.active_swatch_set);
        self.select_swatch_set(active.min(self.swatch_sets.len() - 1));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_sparse_cells_and_utf16_names() {
        let mut data = b"SAI-SWATCH-TYPE0".to_vec();
        data.resize(32, 0);
        data[16] = 14;
        data[20] = 12;
        data[24] = 2;
        data[28] = 6;
        for word in [
            1u16, 5, 0x7878, 0x5656, 0x3434, 0, 0, 3, 5, 0x9752, 0xd83c, 0xdf08, 0,
        ] {
            data.extend(word.to_le_bytes());
        }
        let set = SwatchSet::from_saiswat(&data, "测试".into()).unwrap(); // i18n: keep
        assert_eq!(set.size, SwatchSize::Small);
        assert_eq!(set.cells[5], Some([0x34, 0x56, 0x78]));
        assert!(set.cells[..5].iter().all(Option::is_none));
        assert_eq!(set.names[&5], "青🌈"); // i18n: keep
        data[..16].copy_from_slice(b"SAI-SWATCH-REV00");
        assert_eq!(SwatchSet::from_saiswat(&data, set.name.clone()), Some(set));
        data[3] = b'_';
        assert!(SwatchSet::from_saiswat(&data, String::new()).is_none());
        data[3] = b'-';
        data.pop();
        assert!(SwatchSet::from_saiswat(&data, String::new()).is_none());
    }

    #[test]
    fn old_config_and_named_slot_moves() {
        let mut cfg: UiConfig =
            serde_json::from_str(r#"{"swatch_size":"Large","swatches":[[2,3,4],null,[5,6,7]]}"#)
                .unwrap();
        cfg.ensure_swatch_sets();
        let set = &mut cfg.swatch_sets[0];
        assert_eq!(set.slot_count(), 72);
        set.rename_cell(0, "天空"); // i18n: keep
        set.move_cell(0, 2);
        assert_eq!(
            &set.cells[..],
            &[None, None, Some([2, 3, 4]), Some([5, 6, 7])]
        );
        assert_eq!(set.names[&2], "天空"); // i18n: keep
        set.store(71, [0; 3]);
        assert_eq!(set.slot_count(), 96);
        assert!(cfg.add_swatch_set("第二组".into())); // i18n: keep
        cfg.set_swatch_size(SwatchSize::Small);
        cfg.select_swatch_set(0);
        assert_eq!(cfg.swatch_size, SwatchSize::Large);
        assert!(cfg.remove_swatch_set(0));
        assert_eq!(cfg.swatch_size, SwatchSize::Small);
        assert!(!cfg.remove_swatch_set(0));
    }
}
