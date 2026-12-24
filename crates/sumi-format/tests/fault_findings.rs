//! One test per defect the fault injection found (the FF numbers only tell
//! them apart), as small as possible.
//! The random sweeps are in `fault_readers.rs`.

mod fault;

use fault::docs::{PsdFile, PsdRecord};
use fault::meter;
use sumi_core::{Document, Layer};
use sumi_format::Error;

#[global_allocator]
static METER: meter::Metered = meter::Metered;

/// Appends `count` table entries that all name the same `len` byte block.
fn with_aliases(file: &[u8], tag: &[u8; 4], count: usize, len: usize) -> Vec<u8> {
    let old = u32::from_le_bytes(file[0x20..0x24].try_into().unwrap()) as usize;
    let table_end = 64 + old * 16;
    let shift = (count * 16) as u64;
    let mut out = file[..table_end].to_vec();
    out[0x20..0x24].copy_from_slice(&((old + count) as u32).to_le_bytes());
    for entry in out[64..].as_chunks_mut::<16>().0 {
        let at = u64::from_le_bytes(entry[8..].try_into().unwrap()) + shift;
        entry[8..].copy_from_slice(&at.to_le_bytes());
    }
    for i in 0..count {
        out.extend(tag);
        out.extend((50_000 + i as u32).to_le_bytes());
        out.extend((file.len() as u64 + shift).to_le_bytes());
    }
    out.extend(&file[table_end..]);
    out.resize(out.len() + len, 5);
    out
}

/// FF-01: every table entry got its own copy of the block it points at, so a
/// 1 MiB file with 400 entries for one block took 400 MiB (and 100000
/// entries, which the format allows, 100 GiB).
#[test]
fn aliased_unknown_blocks_cannot_multiply_memory() {
    let _one = meter::exclusive();
    let file = sumi_format::save_bytes(&Document::new(8, 8, None).unwrap()).unwrap();
    let honest = with_aliases(&file, b"what", 1, 1 << 20);
    let kept = sumi_format::load_bytes(&honest).unwrap().doc.file_extra;
    assert_eq!(kept.blocks.len(), 1);
    let bomb = with_aliases(&file, b"what", 400, 1 << 20);
    let (loaded, peak) = meter::peak_of(|| sumi_format::load_bytes(&bomb));
    assert!(peak < 100 << 20, "{} MiB", peak >> 20);
    assert!(matches!(loaded, Err(Error::Malformed(_))));
}

/// FF-02: a Photoshop file was opened with more layers than sumi supports.
/// Such a document could not be saved, and its recovery data not be read.
#[test]
fn psd_layer_count_is_limited_like_every_other_format() {
    let max = sumi_core::document::MAX_LAYERS;
    let open = |count| {
        let file = PsdFile {
            size: (4, 4),
            depth: 8,
            gray: false,
            compression: 0,
            records: (0..count).map(|_| PsdRecord::layer([0; 4])).collect(),
        };
        sumi_format::load_psd_bytes(&file.bytes())
    };
    assert_eq!(open(max).unwrap().doc.walk().len(), max);
    let err = open(max + 1).map(|_| ()).unwrap_err();
    assert!(err.to_string().contains("8190"), "{err}");
}

/// FF-03: folders nested deeper than sumi (and SAI, and Photoshop itself)
/// allow were opened; the document could then not be saved as `.sai2`, and
/// from 65 levels on not be recovered after a crash.
#[test]
fn psd_folder_depth_is_limited_like_every_other_format() {
    let max = sumi_core::document::MAX_DEPTH;
    let open = |folders: usize| {
        let mut records = Vec::new();
        records.extend((0..folders).map(|_| PsdRecord::section(3)));
        records.push(PsdRecord::layer([0, 0, 2, 2]));
        records.extend((0..folders).map(|_| PsdRecord::section(1)));
        let file = PsdFile {
            size: (4, 4),
            depth: 8,
            gray: false,
            compression: 1,
            records,
        };
        sumi_format::load_psd_bytes(&file.bytes())
    };
    let doc = open(max).unwrap().doc;
    sumi_format::save_bytes(&doc).unwrap();
    let err = open(max + 1).map(|_| ()).unwrap_err();
    assert!(err.to_string().contains("10"), "{err}");
}

/// FF-04: errors about a Photoshop file claimed it was "not a valid .sai2
/// file", also for a valid file in a mode sumi does not read.
#[test]
fn psd_errors_do_not_talk_about_sai2() {
    let file = PsdFile {
        size: (4, 4),
        depth: 8,
        gray: false,
        compression: 1,
        records: Vec::new(),
    }
    .bytes();
    let mut cmyk = file.clone();
    cmyk[13] = 4;
    cmyk[25] = 4;
    let mut wrong = file.clone();
    wrong[0] = b'X';
    for bytes in [&cmyk, &wrong, &file[..file.len() - 1], &file[..10]] {
        let err = sumi_format::load_psd_bytes(bytes).unwrap_err().to_string();
        assert!(!err.contains("sai2") && err.contains("PSD"), "{err}");
    }
}

/// FF-05 (audit A-12): a file with the most layers allowed and none of them
/// raster got one more on opening and could not be saved again.
#[test]
fn the_added_raster_layer_counts_towards_the_limit() {
    let max = sumi_core::document::MAX_LAYERS as u32;
    let folders = |count: u32| {
        let mut doc = Document::new(1, 1, None).unwrap();
        doc.layers = (0..count)
            .map(|i| Layer::folder(i + 2, "", Vec::new()))
            .collect();
        sumi_format::load_bytes(&sumi_format::save_bytes(&doc).unwrap())
    };
    let doc = folders(max - 1).unwrap().doc;
    assert_eq!(doc.walk().len() as u32, max);
    sumi_format::save_bytes(&doc).unwrap();
    if let Ok(loaded) = folders(max) {
        sumi_format::save_bytes(&loaded.doc).expect("opened but cannot be saved");
    }
}

/// FF-06: whatever follows the end marker of a layer record was still read
/// as nested blocks, so slack behind a record made the file unreadable.
#[test]
fn bytes_after_the_end_of_a_layer_record_are_ignored() {
    let file = sumi_format::save_bytes(&Document::new(8, 8, None).unwrap()).unwrap();
    let count = u32::from_le_bytes(file[0x20..0x24].try_into().unwrap()) as usize;
    let entry = |i: usize| 64 + i * 16;
    let layr = (0..count)
        .find(|&i| &file[entry(i)..entry(i) + 4] == b"layr")
        .unwrap();
    let at = |i: usize| u64::from_le_bytes(file[entry(i) + 8..entry(i) + 16].try_into().unwrap());
    let next = at(layr + 1);
    let mut slack = file.clone();
    slack.splice(next as usize..next as usize, [0xee; 16]);
    for i in layr + 1..count {
        slack[entry(i) + 8..entry(i) + 16].copy_from_slice(&(at(i) + 16).to_le_bytes());
    }
    let doc = sumi_format::load_bytes(&slack).unwrap().doc;
    assert_eq!(sumi_format::save_bytes(&doc).unwrap(), file);
}

/// FF-20: layer info padded to four bytes was refused as damaged.
#[test]
fn psd_layer_info_may_be_padded_to_four_bytes() {
    let mut padded = [false; 4];
    for width in 1..=4 {
        let file = PsdFile {
            size: (8, 8),
            depth: 16,
            gray: true,
            compression: 0,
            records: vec![PsdRecord {
                channels: vec![0],
                ..PsdRecord::layer([0, 0, 1, width])
            }],
        };
        // the unpadded length: record, sample data, each a known size
        let used = 2 + 16 + 2 + 6 + 12 + 4 + 12 + 2 + width as usize * 2;
        padded[used.next_multiple_of(4) - used] = true;
        let doc = sumi_format::load_psd_bytes(&file.bytes()).unwrap().doc;
        assert_eq!(doc.layers.len(), 1);
    }
    assert!(padded[2], "the test does not make the padding it is about");
}
