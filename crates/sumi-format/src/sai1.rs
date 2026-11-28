//! Read-only import of layered SAI Ver.1 projects (canvas version 0x10).

mod archive;
mod layers;
mod pixels;

use std::path::Path;

use crate::{Error, Loaded, Result};
use archive::Archive;

fn bad(message: impl Into<String>) -> Error {
    Error::MalformedSai1(message.into())
}

/// Import a SAI Ver.1 project, validating its encrypted virtual filesystem.
pub fn load_sai1(path: &Path) -> Result<Loaded> {
    import(Archive::open(path)?)
}

/// A Ver.1 `/thumbnail` stores `u32` width and height, then `BM32` and
/// top-down BGRA rows. Read the preview as SAI 2's file viewer does and
/// return the pixels as straight RGBA8.
pub fn read_sai1_thumbnail(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let data = Archive::open(path)?
        .read("/thumbnail")?
        .ok_or_else(|| bad("no /thumbnail"))?;
    thumbnail(&data)
}

fn thumbnail(data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let word = |i: usize| {
        data.get(i..i + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| bad("truncated thumbnail"))
    };
    let (w, h) = (word(0)?, word(4)?);
    if data.get(8..12) != Some(b"BM32".as_slice()) {
        return Err(bad("thumbnail is not BM32"));
    }
    // SAI writes at most 193 px on the long side
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return Err(bad(format!("thumbnail size {w}x{h}")));
    }
    let len = w as usize * h as usize * 4;
    let pixels = data
        .get(12..12 + len)
        .ok_or_else(|| bad("truncated thumbnail"))?;
    let mut rgba = pixels.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Ok((w, h, rgba))
}

/// Import a SAI Ver.1 project already in memory.
pub fn load_sai1_bytes(bytes: &[u8]) -> Result<Loaded> {
    import(Archive::new(bytes)?)
}

fn import(mut archive: Archive<'_>) -> Result<Loaded> {
    let mut loaded = layers::load(&mut archive)?;
    for path in archive.unread_paths().filter(|p| *p != "/thumbnail") {
        loaded.warnings.push(sumi_core::Notice::Sai1FileSkipped {
            path: path.to_string(),
        });
    }
    Ok(loaded)
}

#[cfg(test)]
#[test]
fn thumbnails_are_bgra_rows_after_a_header() {
    let mut data = Vec::new();
    data.extend(2u32.to_le_bytes());
    data.extend(1u32.to_le_bytes());
    data.extend(b"BM32");
    data.extend([1, 2, 3, 255, 4, 5, 6, 255]);
    assert_eq!(
        thumbnail(&data).unwrap(),
        (2, 1, vec![3, 2, 1, 255, 6, 5, 4, 255])
    );
    assert!(thumbnail(&data[..data.len() - 1]).is_err());
    let mut wrong = data.clone();
    wrong[8] = b'X';
    assert!(thumbnail(&wrong).is_err());
    let mut huge = data;
    huge[..4].copy_from_slice(&5000u32.to_le_bytes());
    assert!(thumbnail(&huge).is_err());
}

/// Ver.1 uses MultiByteToWideChar(CP_ACP) for the NUL-terminated name.
/// The caller has already bounded the field and removed its terminator.
fn legacy_name(bytes: &[u8]) -> (String, bool) {
    if bytes.is_ascii() {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MultiByteToWideChar(
                codepage: u32,
                flags: u32,
                src: *const u8,
                src_len: i32,
                dst: *mut u16,
                dst_len: i32,
            ) -> i32;
        }

        let mut wide = [0u16; 256];
        if bytes.len() <= wide.len() {
            // SAFETY: both slices are live for the call and the lengths are in
            // input bytes and output UTF-16 code units, as the API requires.
            let n = unsafe {
                MultiByteToWideChar(
                    0,
                    0,
                    bytes.as_ptr(),
                    bytes.len() as i32,
                    wide.as_mut_ptr(),
                    wide.len() as i32,
                )
            };
            if n > 0 {
                let name = String::from_utf16_lossy(&wide[..n as usize]);
                let lossy = name.contains(char::REPLACEMENT_CHARACTER);
                return (name, lossy);
            }
        }
    }
    (String::from_utf8_lossy(bytes).into_owned(), true)
}

#[cfg(test)]
mod tests;
