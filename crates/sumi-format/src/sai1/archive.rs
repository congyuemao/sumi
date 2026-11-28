//! SAI Ver.1 virtual filesystem.

#[path = "keys.rs"]
mod keys;

use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use super::bad;
use crate::Result;

const RECORD: usize = 64;
const MAX_FILE: usize = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 16_384;

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

// A table checksum skips the first word. A data block checksum covers every
// word, including padding beyond the file's length.
fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0_u32, |sum, &w| sum.rotate_left(1) ^ u32::from_le_bytes(w))
        | 1
}

fn keystream(state: u32) -> u32 {
    let sum = state
        .to_le_bytes()
        .iter()
        .fold(0_u32, |sum, &b| sum.wrapping_add(keys::KEY[usize::from(b)]));
    sum ^ state
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    V0,
    V1,
    V2,
}

impl Version {
    fn signature(self) -> &'static [u8; 8] {
        match self {
            Self::V0 => b"VFS-0000",
            Self::V1 => b"VFS-0001",
            Self::V2 => b"VFS-0002",
        }
    }

    // V0 and V1 leave intermediate tables in plaintext.
    fn encrypted_table(self, block: u32) -> bool {
        match self {
            Self::V0 => block.is_multiple_of(4096),
            Self::V1 => block.is_multiple_of(512),
            Self::V2 => true,
        }
    }

    fn decrypt(self, bytes: &mut [u8], block: u32, table: bool, sum: u32) {
        if table && !self.encrypted_table(block) {
            return;
        }
        let mut state = if table || self == Self::V2 {
            block.wrapping_add(sum)
        } else {
            sum
        };
        for w in bytes.as_chunks_mut::<4>().0 {
            let cipher = u32::from_le_bytes(*w);
            let key = keystream(state);
            let plain = if table && self != Self::V2 {
                (key ^ cipher).rotate_left(16)
            } else {
                cipher.wrapping_sub(key)
            };
            state = if self == Self::V2 {
                cipher.wrapping_add(key)
            } else {
                cipher
            };
            w.copy_from_slice(&plain.to_le_bytes());
        }
    }
}

enum Source<'a> {
    Bytes(&'a [u8]),
    File(File),
}

impl Source<'_> {
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<()> {
        match self {
            Self::File(file) => {
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(out)?;
            }
            Self::Bytes(bytes) => {
                let data = usize::try_from(offset)
                    .ok()
                    .and_then(|n| bytes.get(n..))
                    .and_then(|tail| tail.get(..out.len()))
                    .ok_or_else(|| bad("truncated VFS block"))?;
                out.copy_from_slice(data);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Entry {
    first: u32,
    size: usize,
    directory: bool,
    read: bool,
}

impl Entry {
    fn parse(record: &[u8]) -> Self {
        Self {
            first: word(record, 0x28),
            size: word(record, 0x2c) as usize,
            directory: record[0x26] & 0x10 != 0,
            read: false,
        }
    }
}

pub(super) struct Archive<'a> {
    source: Source<'a>,
    version: Version,
    block_size: usize,
    blocks: u32,
    // Only the table covering the current block is kept in memory.
    table: Vec<u8>,
    table_id: u32,
    entries: BTreeMap<String, Entry>,
}

impl Archive<'_> {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Self::mount(Source::File(file), len)
    }
}

impl<'a> Archive<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Result<Self> {
        Self::mount(Source::Bytes(bytes), bytes.len() as u64)
    }

    fn mount(mut source: Source<'a>, len: u64) -> Result<Self> {
        if len < 256 {
            return Err(bad("truncated VFS header"));
        }
        let mut encrypted = [0; 16];
        source.read_at(0, &mut encrypted)?;
        // SAI 2 reads canvas version 0x10 only from these three VFS versions.
        // In the probe, table[1] gives the block size and table[2] seeds
        // decryption of block 1.
        for version in [Version::V2, Version::V1, Version::V0] {
            let mut probe = encrypted;
            version.decrypt(&mut probe, 0, true, 0);
            let size = word(&probe, 4);
            if !size.is_power_of_two() || !(128..=4096).contains(&size) || len < 2 * u64::from(size)
            {
                continue;
            }
            let mut header = [0; 128];
            source.read_at(u64::from(size), &mut header)?;
            version.decrypt(&mut header, 1, false, word(&probe, 8));
            if &header[8..16] != version.signature() {
                continue;
            }
            if !len.is_multiple_of(u64::from(size)) {
                return Err(bad("truncated last VFS block"));
            }
            let physical = u32::try_from(len / u64::from(size)).unwrap_or(u32::MAX);
            // The allocation count can cover an entire partially-used group.
            let blocks = physical.min(word(&header, 0x14));
            let size = size as usize;
            let mut archive = Self {
                source,
                version,
                block_size: size,
                blocks,
                table: vec![0; size],
                table_id: u32::MAX,
                entries: BTreeMap::new(),
            };
            let mut block = vec![0; size];
            archive.read_block(1, &mut block)?;
            let root = Entry::parse(&block[0x40..0x80]);
            if !root.directory {
                return Err(bad("VFS header without a root directory"));
            }
            archive.expand("", root)?;
            return Ok(archive);
        }
        Err(bad("unknown SAI Ver.1 VFS version, or a damaged header"))
    }

    fn read_block(&mut self, block: u32, out: &mut [u8]) -> Result<u32> {
        let per_table = self.block_size as u32 / 8;
        let slot = block % per_table;
        if block >= self.blocks || slot == 0 {
            return Err(bad(format!(
                "VFS data block number {block} out of range or pointing at a table block"
            )));
        }
        let base = block - slot;
        let size = self.block_size as u64;
        if self.table_id != base {
            self.table_id = u32::MAX;
            self.source
                .read_at(u64::from(base) * size, &mut self.table)?;
            self.version.decrypt(&mut self.table, base, true, 0);
            let sum = word(&self.table, 0);
            if sum != checksum(&self.table[4..]) || word(&self.table, 4) != self.block_size as u32 {
                return Err(bad(format!("VFS table block {base} checksum mismatch")));
            }
            self.table_id = base;
        }
        let slot = slot as usize * 8;
        let sum = word(&self.table, slot);
        self.source.read_at(u64::from(block) * size, out)?;
        self.version.decrypt(out, block, false, sum);
        if checksum(out) != sum {
            return Err(bad(format!("VFS data block {block} checksum mismatch")));
        }
        Ok(word(&self.table, slot + 4))
    }

    fn contents(&mut self, entry: Entry) -> Result<Vec<u8>> {
        let limit = if entry.directory {
            MAX_ENTRIES * RECORD
        } else {
            MAX_FILE
        };
        if entry.size > limit
            || entry.size.div_ceil(self.block_size) as u64 > u64::from(self.blocks)
        {
            return Err(bad(format!(
                "VFS file length {} exceeds the read limit or the available blocks",
                entry.size
            )));
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut id = entry.first;
        let mut block = vec![0; self.block_size];
        while out.len() < entry.size {
            if id < 2 || !seen.insert(id) {
                return Err(bad(
                    "VFS block chain ends early, points at the header or loops",
                ));
            }
            id = self.read_block(id, &mut block)?;
            out.extend_from_slice(&block[..self.block_size.min(entry.size - out.len())]);
        }
        if id != 0 {
            return Err(bad(
                "VFS block chain longer than the directory record states",
            ));
        }
        Ok(out)
    }

    fn expand(&mut self, parent: &str, entry: Entry) -> Result<()> {
        if !entry.directory || !entry.size.is_multiple_of(RECORD) {
            return Err(bad("invalid VFS directory record length or attributes"));
        }
        let data = self.contents(entry)?;
        for record in data.as_chunks::<RECORD>().0 {
            if word(record, 0) == 0 {
                continue;
            }
            let field = &record[4..36];
            let name = &field[..field.iter().position(|&b| b == 0).unwrap_or(field.len())];
            if name.is_empty() {
                return Err(bad("empty VFS directory entry name"));
            }
            let child = Entry::parse(record);
            let mut path = format!("{parent}/");
            for &b in name {
                if b.is_ascii_graphic() && b != b'%' && b != b'/' {
                    path.push(char::from(b));
                } else {
                    // Retain unknown names reversibly for import warnings.
                    use std::fmt::Write;
                    write!(path, "%{b:02X}").unwrap();
                }
            }
            if self.entries.contains_key(&path) || self.entries.contains_key(&format!("{path}/")) {
                return Err(bad("VFS directory has entries with the same name"));
            }
            if child.directory {
                path.push('/');
            }
            if self.entries.len() >= MAX_ENTRIES {
                return Err(bad("VFS directory has more entries than the read limit"));
            }
            self.entries.insert(path, child);
        }
        Ok(())
    }

    pub(super) fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        // Directory names in the document reader are fixed ASCII and IDs.
        for (end, _) in path.match_indices('/').skip(1) {
            let dir = &path[..=end];
            let Some(entry) = self.entries.get(dir).copied() else {
                if self.entries.contains_key(&path[..end]) {
                    return Err(bad(format!("{dir} in the VFS path is not a directory")));
                }
                return Ok(None);
            };
            if !entry.read {
                self.expand(&path[..end], entry)?;
                self.entries.get_mut(dir).unwrap().read = true;
            }
        }
        let Some(entry) = self.entries.get(path).copied() else {
            if self.entries.contains_key(&format!("{path}/")) {
                return Err(bad(format!("VFS path {path} is a directory")));
            }
            return Ok(None);
        };
        if entry.directory {
            return Err(bad(format!("VFS path {path} is a directory")));
        }
        let data = self.contents(entry)?;
        self.entries.get_mut(path).unwrap().read = true;
        Ok(Some(data))
    }

    pub(super) fn unread_paths(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|(_, e)| !e.read)
            .map(|(p, _)| p.as_str())
    }
}

#[cfg(test)]
pub(super) fn encode_fixture(files: &[(&str, &[u8])]) -> Vec<u8> {
    fixture::encode(Version::V1, 4096, files)
}

#[cfg(test)]
mod fixture {
    use super::*;

    enum Node<'a> {
        Dir(BTreeMap<&'a str, Node<'a>>),
        File(&'a [u8]),
    }

    pub(super) fn put(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn encrypt(version: Version, data: &mut [u8], id: u32, table: bool, sum: u32) {
        if table && !version.encrypted_table(id) {
            return;
        }
        let mut previous = if table || version == Version::V2 {
            id.wrapping_add(sum)
        } else {
            sum
        };
        for buf in data.as_chunks_mut::<4>().0 {
            let plain = word(buf, 0);
            let key = keystream(previous);
            let cipher = if table && version != Version::V2 {
                plain.rotate_left(16) ^ key
            } else {
                plain.wrapping_add(key)
            };
            previous = if version == Version::V2 {
                cipher.wrapping_add(key)
            } else {
                cipher
            };
            put(buf, 0, cipher);
        }
    }

    struct Builder {
        size: usize,
        blocks: Vec<(Vec<u8>, u32)>,
    }

    impl Builder {
        // Create the FAT links separately from directory records, so tests
        // can use arbitrary file lengths and nested/chained directories.
        fn append(&mut self, data: &[u8]) -> (u32, u32) {
            let mut first = 0;
            let mut last = 0;
            for chunk in data.chunks(self.size) {
                if self.blocks.len().is_multiple_of(self.size / 8) {
                    self.blocks.push((vec![0; self.size], 0));
                }
                let id = self.blocks.len() as u32;
                if first == 0 {
                    first = id;
                } else {
                    self.blocks[last as usize].1 = id;
                }
                let mut padded = vec![0; self.size];
                padded[..chunk.len()].copy_from_slice(chunk);
                self.blocks.push((padded, 0));
                last = id;
            }
            (first, last)
        }

        fn record(&mut self, name: &str, node: Node<'_>) -> [u8; RECORD] {
            let mut record = [0; RECORD];
            put(&mut record, 0, 0x8000_0000);
            record[4..4 + name.len()].copy_from_slice(name.as_bytes());
            let content;
            let data = match node {
                Node::File(bytes) => {
                    record[0x26] = 0x80;
                    bytes
                }
                Node::Dir(entries) => {
                    record[0x26] = 0x10;
                    content = entries
                        .into_iter()
                        .flat_map(|(name, node)| self.record(name, node))
                        .collect::<Vec<_>>();
                    &content
                }
            };
            let (first, last) = self.append(data);
            put(&mut record, 0x28, first);
            put(&mut record, 0x2c, data.len() as u32);
            put(&mut record, 0x38, last);
            record
        }
    }

    pub(super) fn encode(version: Version, size: usize, files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut root = BTreeMap::new();
        for &(path, data) in files {
            let mut children = &mut root;
            let mut names = path.strip_prefix('/').unwrap().split('/').peekable();
            while let Some(name) = names.next() {
                assert!(!name.is_empty() && name.len() <= 32);
                if names.peek().is_none() {
                    assert!(children.insert(name, Node::File(data)).is_none());
                    break;
                }
                let Node::Dir(dir) = children
                    .entry(name)
                    .or_insert_with(|| Node::Dir(BTreeMap::new()))
                else {
                    panic!("file used as directory")
                };
                children = dir;
            }
        }
        let mut builder = Builder {
            size,
            blocks: vec![(vec![0; size], 0); 2],
        };
        let root = builder.record("", Node::Dir(root));
        let per_table = size / 8;
        let physical = builder.blocks.len();
        let header = &mut builder.blocks[1].0;
        header[8..16].copy_from_slice(version.signature());
        let first_free = physical + usize::from(physical.is_multiple_of(per_table));
        put(header, 0x10, first_free as u32);
        put(header, 0x14, physical.next_multiple_of(per_table) as u32);
        header[0x40..0x80].copy_from_slice(&root);
        for base in (0..physical).step_by(per_table) {
            let mut table = vec![0; size];
            put(&mut table, 4, size as u32);
            for i in 1..per_table {
                let id = base + i;
                let (sum, next) = if let Some((data, next)) = builder.blocks.get_mut(id) {
                    let sum = checksum(data);
                    encrypt(version, data, id as u32, false, sum);
                    (sum, *next)
                } else {
                    (1, (id + 1 + usize::from(i == per_table - 1)) as u32)
                };
                put(&mut table, i * 8, sum);
                put(&mut table, i * 8 + 4, next);
            }
            let sum = checksum(&table[4..]);
            put(&mut table, 0, sum);
            encrypt(version, &mut table, base as u32, true, 0);
            builder.blocks[base].0 = table;
        }
        builder
            .blocks
            .into_iter()
            .flat_map(|(data, _)| data)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_table_and_feedback_vectors() {
        // Fixed ciphertext computed separately from the PE table, not by
        // the fixture writer. Include both transforms and distinct seeds.
        let vectors: [(Version, bool, [u32; 4]); 4] = [
            (
                Version::V1,
                true,
                [0xabb99f20, 0x3b45de47, 0xaa80aa4f, 0xb9354f45],
            ),
            (
                Version::V1,
                false,
                [0xfd7dc37d, 0x8b71521a, 0x7a36c8e2, 0x6046b738],
            ),
            (
                Version::V2,
                true,
                [0xac19bf40, 0x3f3b551c, 0x4f5c7a33, 0x873daacd],
            ),
            (
                Version::V2,
                false,
                [0x342f44d1, 0x83b3d1a5, 0x14c36294, 0xbc9b72a3],
            ),
        ];
        for (version, table, cipher) in vectors {
            let mut bytes: Vec<u8> = cipher.into_iter().flat_map(u32::to_le_bytes).collect();
            version.decrypt(
                &mut bytes,
                if table { 512 } else { 513 },
                table,
                if table { 0 } else { 0x3a5d8291 },
            );
            for (i, expected) in [0x10203040, 4096, 0x3a5d8291, 0].into_iter().enumerate() {
                assert_eq!(word(&bytes, i * 4), expected);
            }
        }
        assert_eq!(
            checksum(&[0x78, 0x56, 0x34, 0x92, 0xf0, 0xde, 0xbc, 0x9a]),
            0xbed47201
        );
    }

    #[test]
    fn follows_nested_directories_and_chains_across_tables_in_all_versions() {
        // Small sectors reach block 512, where V0 and V1 differ.
        let payload: Vec<u8> = (0..90_123).map(|i| (i % 251) as u8).collect();
        for version in [Version::V0, Version::V1, Version::V2] {
            let bytes = fixture::encode(
                version,
                128,
                &[
                    ("/canvas", b"abcd"),
                    ("/layers/00000021", &payload),
                    ("/layers/extra", b""),
                    ("/unused dir/f", b"x"),
                ],
            );
            let mut archive = Archive::new(&bytes).unwrap();
            assert_eq!(archive.read("/layers/unknown").unwrap(), None);
            assert_eq!(
                archive.read("/layers/00000021").unwrap().as_deref(),
                Some(payload.as_slice())
            );
            assert_eq!(archive.read("/layers/extra").unwrap(), Some(Vec::new()));
            assert_eq!(
                archive.unread_paths().collect::<Vec<_>>(),
                ["/canvas", "/unused%20dir/"]
            );
        }
    }

    #[test]
    fn rejects_corrupt_tables_and_payloads() {
        let original = encode_fixture(&[("/canvas", b"hello")]);
        let mut bytes = original.clone();
        bytes[400] ^= 0x20;
        assert!(
            Archive::new(&bytes)
                .err()
                .unwrap()
                .to_string()
                .contains("table block")
        );
        let mut bytes = original.clone();
        bytes[2 * 4096 + 7] ^= 0x20;
        let mut archive = Archive::new(&bytes).unwrap();
        assert!(
            archive
                .read("/canvas")
                .unwrap_err()
                .to_string()
                .contains("checksum")
        );
        assert!(Archive::new(&original[..original.len() - 1]).is_err());
        assert!(Archive::new(&original[..original.len() - 4096]).is_err());
        assert!(Archive::new(&[0; 16]).is_err());
    }

    #[test]
    fn verifies_intermediate_table_at_nonzero_offset() {
        let payload = [0x29; 16384];
        for version in [Version::V0, Version::V1, Version::V2] {
            let mut bytes = fixture::encode(version, 128, &[("/canvas", &payload)]);
            // A 128-byte sector holds sixteen FAT slots. Table #16 is
            // plaintext in V0 and V1 and encrypted with seed 16 in V2.
            let table = &mut bytes[16 * 128..17 * 128];
            if version != Version::V2 {
                assert_eq!(word(table, 4), 128);
            }
            table[64] ^= 8;
            let mut archive = Archive::new(&bytes).unwrap();
            assert!(
                archive
                    .read("/canvas")
                    .unwrap_err()
                    .to_string()
                    .contains("table block 16")
            );
        }
    }

    #[test]
    fn rejects_cycles_reserved_blocks_and_oversized_declarations() {
        let bytes = encode_fixture(&[("/canvas", &[0; 8193])]);
        let mut archive = Archive::new(&bytes).unwrap();
        // Mutate the verified, cached FAT in isolation to exercise structural
        // checks after the table's own corruption check has passed.
        let first = archive.entries["/canvas"].first;
        for next in [first, 0, 1, 512, u32::MAX] {
            fixture::put(&mut archive.table, first as usize * 8 + 4, next);
            assert!(archive.read("/canvas").is_err(), "next {next}");
        }
        archive.entries.get_mut("/canvas").unwrap().size = u32::MAX as usize;
        assert!(
            archive
                .read("/canvas")
                .unwrap_err()
                .to_string()
                .contains("length")
        );
    }
}
