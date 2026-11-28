//! Canvas size for visible detail rows. All reads happen on the directory worker.
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(super) fn read(path: &Path) -> Option<(u32, u32)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mut input = BufReader::new(File::open(path).ok()?);
    header(&mut input, &ext).filter(|&(w, h)| w != 0 && h != 0)
}

fn header(input: &mut (impl Read + Seek), ext: &str) -> Option<(u32, u32)> {
    if matches!(ext, "jpg" | "jpeg") {
        return jpeg(input);
    }
    let mut buf = [0u8; 28];
    let count = match ext {
        "sai2" => 28,
        "png" => 24,
        "psd" | "psb" => 22,
        "bmp" => 26,
        "tga" => 18,
        _ => return None,
    };
    input.read_exact(&mut buf[..count]).ok()?;
    let four = |i: usize| <[u8; 4]>::try_from(&buf[i..i + 4]).unwrap();
    let le16 = |i: usize| u32::from(u16::from_le_bytes([buf[i], buf[i + 1]]));
    match ext {
        "sai2" if &buf[..16] == b"SAI-CANVAS-TYPE0" => {
            Some((u32::from_le_bytes(four(20)), u32::from_le_bytes(four(24))))
        }
        "png" if &buf[..8] == b"\x89PNG\r\n\x1a\n" && &buf[12..16] == b"IHDR" => {
            Some((u32::from_be_bytes(four(16)), u32::from_be_bytes(four(20))))
        }
        "psd" | "psb" if &buf[..4] == b"8BPS" => {
            Some((u32::from_be_bytes(four(18)), u32::from_be_bytes(four(14))))
        }
        "bmp" if &buf[..2] == b"BM" => match u32::from_le_bytes(four(14)) {
            12 => Some((le16(18), le16(20))),
            40.. => Some((
                i32::from_le_bytes(four(18)).try_into().ok()?,
                i32::from_le_bytes(four(22)).unsigned_abs(),
            )),
            _ => None,
        },
        "tga" if matches!(buf[2], 1..=3 | 9..=11) => Some((le16(12), le16(14))),
        _ => None,
    }
}

fn jpeg(input: &mut (impl Read + Seek)) -> Option<(u32, u32)> {
    let mut word = [0; 2];
    input.read_exact(&mut word).ok()?;
    if word != [0xff, 0xd8] {
        return None;
    }
    // Metadata can precede SOF. Stop before entropy data and bound marker work.
    for _ in 0..1024 {
        input.read_exact(&mut word).ok()?;
        if word[0] != 0xff {
            return None;
        }
        if word[1] == 0xff {
            input.seek(SeekFrom::Current(-1)).ok()?;
            continue;
        }
        let marker = word[1];
        if matches!(marker, 0xda | 0xd9) {
            return None;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd8) {
            continue;
        }
        input.read_exact(&mut word).ok()?;
        let length = u16::from_be_bytes(word).checked_sub(2)?;
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if length < 5 {
                return None;
            }
            let mut sof = [0; 5];
            input.read_exact(&mut sof).ok()?;
            return Some((
                u32::from(u16::from_be_bytes([sof[3], sof[4]])),
                u32::from(u16::from_be_bytes([sof[1], sof[2]])),
            ));
        }
        input.seek(SeekFrom::Current(i64::from(length))).ok()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn detail_dimensions_skip_jpeg_metadata_and_read_canvas_header() {
        let data = [
            0xff, 0xd8, 0xff, 0xe1, 0, 4, 11, 12, 0xff, 0xc2, 0, 7, 8, 0, 23, 0, 47,
        ];
        assert_eq!(header(&mut Cursor::new(data), "jpg"), Some((47, 23)));
        assert_eq!(header(&mut Cursor::new(&data[..12]), "jpeg"), None);
        let mut sai = [0; 28];
        sai[..16].copy_from_slice(b"SAI-CANVAS-TYPE0");
        sai[20..24].copy_from_slice(&900u32.to_le_bytes());
        sai[24..].copy_from_slice(&600u32.to_le_bytes());
        assert_eq!(header(&mut Cursor::new(sai), "sai2"), Some((900, 600)));
    }
}
