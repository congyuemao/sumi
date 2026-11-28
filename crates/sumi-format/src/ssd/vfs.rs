//! SAI 2 explicitly selects format 4 when importing preview settings.
//! Read only the allocation tables and chains of the requested members.
use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

// Format 4 uses the same 256-word data table for .ssd and .sai.
include!("../sai1/keys.rs");

pub(super) fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

pub(super) fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

pub(super) fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |s, w| s.rotate_left(1) ^ u32::from_le_bytes(*w))
        | 1
}

pub(super) fn key(state: u32) -> u32 {
    state
        ^ state
            .to_le_bytes()
            .iter()
            .fold(0u32, |s, &b| s.wrapping_add(KEY[b as usize]))
}

fn decode(bytes: &mut [u8], mut state: u32) {
    for w in bytes.as_chunks_mut::<4>().0 {
        let cipher = u32::from_le_bytes(*w);
        let delta = key(state);
        state = cipher.wrapping_add(delta);
        *w = cipher.wrapping_sub(delta).to_le_bytes();
    }
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub directory: bool,
    first: u32,
    pub size: usize,
}

impl Entry {
    fn parse(record: &[u8]) -> Self {
        Self {
            directory: record[0x26] & 0x10 != 0,
            first: word(record, 0x28),
            size: word(record, 0x2c) as usize,
        }
    }
}

pub(super) struct Vfs<R> {
    file: R,
    size: usize,
    count: u32,
    table: Vec<u8>,
    table_id: Option<u32>,
}

impl<R: Read + Seek> Vfs<R> {
    pub fn mount(mut file: R) -> io::Result<(Self, Entry)> {
        let length = file.seek(SeekFrom::End(0))?;
        file.rewind()?;
        let mut probe = [0; 16];
        file.read_exact(&mut probe)?;
        decode(&mut probe, 0);
        let size = word(&probe, 4);
        if !(128..=4096).contains(&size)
            || !size.is_power_of_two()
            || !length.is_multiple_of(u64::from(size))
        {
            return Err(invalid("invalid SSD page size or truncated file"));
        }
        let mut vfs = Self {
            file,
            size: size as usize,
            count: (length / u64::from(size)).min(u64::from(u32::MAX)) as u32,
            table: vec![0; size as usize],
            table_id: None,
        };
        let mut header = vec![0; vfs.size];
        vfs.page(1, &mut header)?;
        if &header[8..16] != b"VFS-0002" {
            return Err(invalid("unknown signature of a preview-build SSD"));
        }
        vfs.count = vfs.count.min(word(&header, 0x14));
        let root = Entry::parse(&header[0x40..0x80]);
        if vfs.count < 2 || !root.directory {
            return Err(invalid("invalid SSD root directory"));
        }
        Ok((vfs, root))
    }

    fn page(&mut self, id: u32, out: &mut [u8]) -> io::Result<u32> {
        let slot = id % (self.size as u32 / 8);
        if id >= self.count || slot == 0 {
            return Err(invalid(
                "SSD page number out of range or pointing at the allocation table",
            ));
        }
        let base = id - slot;
        if self.table_id != Some(base) {
            self.table_id = None;
            self.file
                .seek(SeekFrom::Start(u64::from(base) * self.size as u64))?;
            self.file.read_exact(&mut self.table)?;
            decode(&mut self.table, base);
            let expected = word(&self.table, 0);
            // SAI 2 accepts zero to indicate that the table has no checksum.
            if (expected != 0 && expected != checksum(&self.table[4..]))
                || word(&self.table, 4) != self.size as u32
            {
                return Err(invalid("SSD allocation table checksum mismatch"));
            }
            self.table_id = Some(base);
        }
        let offset = slot as usize * 8;
        let sum = word(&self.table, offset);
        self.file
            .seek(SeekFrom::Start(u64::from(id) * self.size as u64))?;
        self.file.read_exact(out)?;
        decode(out, id.wrapping_add(sum));
        if checksum(out) != sum {
            return Err(invalid("SSD data page checksum mismatch"));
        }
        Ok(word(&self.table, offset + 4))
    }

    pub fn contents(&mut self, entry: Entry, limit: usize) -> io::Result<Vec<u8>> {
        if entry.size > limit || entry.size.div_ceil(self.size) > self.count as usize {
            return Err(invalid("SSD member length over the limit"));
        }
        let mut data = Vec::with_capacity(entry.size);
        let mut page = vec![0; self.size];
        let mut seen = HashSet::new();
        let mut id = entry.first;
        while data.len() < entry.size {
            if id < 2 || !seen.insert(id) {
                return Err(invalid("SSD member page chain ends early or loops"));
            }
            id = self.page(id, &mut page)?;
            data.extend_from_slice(&page[..self.size.min(entry.size - data.len())]);
        }
        if id != 0 {
            return Err(invalid(
                "SSD page chain longer than the member's stated length",
            ));
        }
        Ok(data)
    }

    /// Read 64-byte directory records in disk order so the first tool in each slot wins.
    pub fn directory(&mut self, entry: Entry) -> io::Result<Vec<(String, Entry)>> {
        if !entry.directory || !entry.size.is_multiple_of(64) {
            return Err(invalid("invalid SSD directory attributes or record length"));
        }
        let mut entries = Vec::new();
        for record in self.contents(entry, 16_384 * 64)?.as_chunks::<64>().0 {
            if word(record, 0) != 0 {
                let field = &record[4..36];
                let end = field.iter().position(|&c| c == 0).unwrap_or(field.len());
                // Display name only. Never resolve a virtual name on the host.
                let name = String::from_utf8_lossy(&field[..end]).into_owned();
                entries.push((name, Entry::parse(record)));
            }
        }
        Ok(entries)
    }
}
