use super::*;
use std::io::Cursor;

const SIZE: usize = 128;
const RECORD: usize = 64;
type Record = [u8; RECORD];

fn put(bytes: &mut [u8], at: usize, n: u32) {
    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

// Encrypt fixture words as SAI 2 does, reversing the reader's decryption.
fn encrypt(bytes: &mut [u8], mut state: u32) {
    for word in bytes.as_chunks_mut::<4>().0 {
        let key = vfs::key(state);
        let cipher = u32::from_le_bytes(*word).wrapping_add(key);
        *word = cipher.to_le_bytes();
        state = key.wrapping_add(cipher);
    }
}

struct Image {
    pages: Vec<([u8; SIZE], u32)>,
}

impl Image {
    fn new() -> Self {
        Self {
            pages: vec![([0; SIZE], 0); 2],
        }
    }

    fn record(&mut self, name: &str, dir: bool, data: &[u8]) -> Record {
        let mut first = 0;
        let mut last = 0;
        // Reverse physical order forces the reader to follow the table.
        for chunk in data.chunks(SIZE).rev() {
            if self.pages.len().is_multiple_of(SIZE / 8) {
                self.pages.push(([0; SIZE], 0));
            }
            let id = self.pages.len() as u32;
            let mut page = [0; SIZE];
            page[..chunk.len()].copy_from_slice(chunk);
            self.pages.push((page, first));
            first = id;
            if last == 0 {
                last = id;
            }
        }
        let mut r = [0; RECORD];
        put(&mut r, 0, 0x8000_0000);
        r[4..4 + name.len()].copy_from_slice(name.as_bytes());
        r[0x26] = if dir { 0x10 } else { 0x80 };
        put(&mut r, 0x28, first);
        put(&mut r, 0x2c, data.len() as u32);
        put(&mut r, 0x38, last);
        r
    }

    fn dir(&mut self, name: &str, children: &[Record]) -> Record {
        self.record(name, true, children.as_flattened())
    }

    fn finish(mut self, children: &[Record]) -> Vec<u8> {
        let root = self.dir("", children);
        let count = self.pages.len();
        let allocated = count.next_multiple_of(SIZE / 8);
        let header = &mut self.pages[1].0;
        header[8..16].copy_from_slice(b"VFS-0002");
        put(
            header,
            0x10,
            (count + usize::from(count.is_multiple_of(SIZE / 8))) as u32,
        );
        put(header, 0x14, allocated as u32);
        header[64..].copy_from_slice(&root);
        for base in (0..count).step_by(SIZE / 8) {
            let mut table = [0; SIZE];
            put(&mut table, 4, SIZE as u32);
            for slot in 1..SIZE / 8 {
                let id = base + slot;
                let (sum, next) = if let Some((page, next)) = self.pages.get_mut(id) {
                    let sum = vfs::checksum(page);
                    encrypt(page, (id as u32).wrapping_add(sum));
                    (sum, *next)
                } else {
                    (1, (id + 1 + usize::from(slot + 1 == SIZE / 8)) as u32)
                };
                put(&mut table, slot * 8, sum);
                put(&mut table, slot * 8 + 4, next);
            }
            let sum = vfs::checksum(&table[4..]);
            put(&mut table, 0, sum);
            encrypt(&mut table, base as u32);
            self.pages[base].0 = table;
        }
        self.pages.into_iter().flat_map(|p| p.0).collect()
    }
}

const PENCIL: &[u8] =
    b"tidstr=S:pencil\r\nidx=I:37\r\nname=W:A858C594147B\r\nvkc=I:0\r\n.\r\ncursize=I:410\r\n.\r\n";
const KEYS: &[u8] = b"77B=File_New\r\n";

fn wizard_image() -> Vec<u8> {
    let mut img = Image::new();
    let pencil = img.record("000000ab", false, PENCIL);
    let normal = img.dir("nrmtools", &[pencil]);
    let keys = img.record("keycfg", false, KEYS);
    img.finish(&[normal, keys])
}

#[test]
fn wizard_fixture_matches_encoder_and_imports_grid_slot_and_global_key() {
    let bytes = wizard_image();
    assert_eq!(
        bytes,
        include_bytes!("../../tests/fixtures/preview-settings2.ssd").as_slice()
    );
    let settings = parse(Cursor::new(bytes)).unwrap();
    let (slot, tool) = &settings.folder.groups[0].tools[0];
    assert_eq!(
        (*slot, tool.tid.as_str(), tool.size_x10),
        (37, "pencil", Some(410))
    );
    assert_eq!(tool.name, "墨铅笔"); // the exact UTF-16LE name in the member
    assert_eq!(settings.shortcuts[&0x77b], "File_New");
    assert!(settings.folder.warnings.is_empty());
}

#[test]
fn reads_three_groups_and_chains_across_allocation_tables() {
    let mut img = Image::new();
    let p = img.record("0001", false, PENCIL);
    let q = img.record("0002", false, PENCIL);
    let bad = img.record("ffff", false, b"idx=I:1000\ntidstr=S:pencil\n.\n");
    let normal = img.dir("nrmtools", &[p, q, bad]);
    let ink = img.record(
        "abc",
        false,
        b"idx=I:4\ntidstr=A:696e6b70656e\nname=U:Ink\n.\ncursize=I:110\n.\n",
    );
    let ink = img.dir("inktools", &[ink]);
    let shp = img.record("9", false, b"tidstr=S:shapecol\nidx=I:29\n.\n.\n");
    let shp = img.dir("shptools", &[shp]);
    let text: String = (0..512).map(|i| format!("{i:03X}=Edit_Undo\n")).collect();
    let keys = img.record("keycfg", false, text.as_bytes());
    let unrelated = img.record("untouched", false, b"\xff");
    let s = parse(Cursor::new(
        img.finish(&[normal, ink, shp, keys, unrelated]),
    ))
    .unwrap();
    assert_eq!(s.folder.groups.len(), 3);
    assert_eq!(s.folder.groups[0].tools.len(), 1);
    assert_eq!(s.folder.groups[1].tools[0].1.tid, "inkpen");
    assert_eq!(s.folder.groups[2].tools[0].0, 29);
    assert_eq!(s.folder.warnings.len(), 2);
    assert_eq!(s.shortcuts.len(), 512);
    assert_eq!(s.shortcuts[&511], "Edit_Undo");
}

#[test]
fn broken_member_and_keycfg_do_not_hide_good_siblings() {
    let mut img = Image::new();
    let good = img.record("0", false, PENCIL);
    let broken = img.record("1", false, &[b'x'; 200]);
    let first = vfs::word(&broken, 0x28);
    img.pages[first as usize].1 = first;
    let group = img.dir("nrmtools", &[broken, good]);
    let keys = img.record("keycfg", false, b"77B=File_New\nbroken\n");
    let s = parse(Cursor::new(img.finish(&[keys, group]))).unwrap();
    assert_eq!(s.folder.groups[0].tools.len(), 1);
    assert!(s.shortcuts.is_empty());
    assert_eq!(s.folder.warnings.len(), 2);
}

#[test]
fn oversized_or_reserved_members_are_skipped_before_importing_shortcuts() {
    let mut img = Image::new();
    let mut large = img.record("0", false, b"x");
    put(&mut large, 0x2c, u32::MAX);
    let mut reserved = img.record("1", false, b"x");
    put(&mut reserved, 0x28, 1);
    let group = img.dir("nrmtools", &[large, reserved]);
    let keys = img.record("keycfg", false, b"77B=File_New\n\0");
    let s = parse(Cursor::new(img.finish(&[group, keys]))).unwrap();
    assert!(s.folder.groups.is_empty());
    assert_eq!(s.folder.warnings.len(), 2);
    assert_eq!(s.shortcuts[&0x77b], "File_New");
}

#[test]
fn mounts_an_empty_root_at_each_supported_page_size() {
    for size in [128, 256, 512, 1024, 2048, 4096] {
        let mut header = vec![0; size];
        header[8..16].copy_from_slice(b"VFS-0002");
        put(&mut header, 0x14, (size / 8) as u32);
        header[0x66] = 0x10;
        let sum = vfs::checksum(&header);
        encrypt(&mut header, 1u32.wrapping_add(sum));
        let mut table = vec![0; size];
        put(&mut table, 4, size as u32);
        put(&mut table, 8, sum);
        let check = vfs::checksum(&table[4..]);
        put(&mut table, 0, check);
        encrypt(&mut table, 0);
        table.extend(header);
        let settings = parse(Cursor::new(table)).unwrap();
        assert!(settings.folder.groups.is_empty() && settings.shortcuts.is_empty());
    }
}

#[test]
fn rejects_corrupt_tables_headers_and_truncation() {
    let bytes = wizard_image();
    for offset in [9, SIZE + 10] {
        let mut damaged = bytes.clone();
        damaged[offset] ^= 1;
        assert!(parse(Cursor::new(damaged)).is_err());
    }
    assert!(parse(Cursor::new(&bytes[..bytes.len() - 1])).is_err());
}

#[test]
fn preview_type_ids_sections_and_property_types() {
    for (old, modern) in [
        ("binpen", "dotpen"),
        ("maskpen", "selpen"),
        ("maskers", "selers"),
    ] {
        let text = format!(
            "tidstr=S:{old}\nidx=I:1\nidx=I:999\nname=U:色\n.\nidx=I:23\ntidstr=S:pencil\ncursize=F:{}\n.\n",
            51.5_f32.to_bits()
        );
        let (slot, tool) = parse_tool(text.as_bytes()).unwrap();
        assert_eq!(slot, 999);
        assert_eq!(tool.tid, modern);
        assert_eq!(tool.name, "色");
        assert_eq!(tool.size_x10, Some(51));
    }
    assert!(parse_tool(b"tidstr=S:pencil\nname=W:AB\n.\n").is_err());
}

#[test]
fn handles_duplicate_and_out_of_range_key_slots() {
    let keys = parse_shortcuts(b"24E=File_New\n24e=File_Open\n800=Edit_Undo\n").unwrap();
    assert_eq!(
        keys.into_iter().collect::<Vec<_>>(),
        [(0x24e, "File_Open".into())]
    );
}

/// Damaged tool and shortcut text, and damaged directory records, inside
/// pages whose checksums are right.
#[test]
fn damaged_members_in_an_intact_container() {
    use crate::fault;
    fault::sweep("ssd members", 1500, |rng, what| {
        let any = fault::Layout {
            fields: (0..80).collect(),
            big_endian: false,
        };
        let (tool_faults, tool) = fault::damage(rng, PENCIL, &any);
        let (key_faults, keys) = fault::damage(rng, KEYS, &any);
        *what = format!("tool: {tool_faults}; keys: {key_faults}");
        let mut img = Image::new();
        let mut records = vec![
            img.record("a", false, &tool),
            img.record("b", false, PENCIL),
        ];
        if rng.below(3) == 0 {
            // number fields only: a name may not outgrow its 32 bytes
            let at = 0x26 + rng.below(16);
            records[0][at] = rng.next() as u8;
        }
        let normal = img.dir("nrmtools", &records);
        let keys = img.record("keycfg", false, &keys);
        let _ = parse(Cursor::new(img.finish(&[normal, keys])));
    });
}
