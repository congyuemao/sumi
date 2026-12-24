//! PSD merged-image planes. The file is planar, but the compositor
//! produces all channels together. Defer compressed rows, never a canvas.

use super::*;
use psd::{PutRow, Row};
use std::fs::{File, OpenOptions};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

/// Each plane has an in-memory prefix. Zero-length packets stand for
/// entirely blank rows: write_rle already knows how to reuse their bytes.
#[derive(Default)]
struct Later {
    prefix: Vec<Box<[u8]>>,
    lengths: Vec<u32>,
    // Drop the handle before its name, including on errors and panics.
    spill: Option<(BufWriter<File>, crate::TempFile)>,
}

fn scratch() -> io::Result<(BufWriter<File>, crate::TempFile)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    loop {
        let path = std::env::temp_dir().join(format!(
            ".sumi-psd-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match options.open(&path) {
            Ok(file) => return Ok((BufWriter::new(file), crate::TempFile(path))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

impl Later {
    fn push(&mut self, packet: Vec<u8>, left: &mut usize) -> io::Result<()> {
        if self.spill.is_none() && packet.len() <= *left {
            *left -= packet.len();
            self.prefix.push(packet.into_boxed_slice());
            return Ok(());
        }
        // After the first spill keep appending even if a shorter row fits,
        // so draining the prefix followed by the file preserves row order.
        if self.spill.is_none() {
            self.spill = Some(scratch()?);
        }
        self.spill.as_mut().unwrap().0.write_all(&packet)?;
        self.lengths.push(packet.len() as u32);
        Ok(())
    }

    fn drain(&mut self, put: &mut PutRow<'_>) -> psd::Res<()> {
        let mut emit = |data: &[u8]| {
            put(if data.is_empty() {
                Row::Blank
            } else {
                Row::Packed(data)
            })
        };
        for data in self.prefix.drain(..) {
            emit(&data)?;
        }
        if let Some((writer, _)) = &mut self.spill {
            writer.flush()?;
            writer.get_mut().rewind()?;
            let mut reader = BufReader::new(writer.get_mut());
            let mut data = Vec::new();
            for n in self.lengths.drain(..) {
                data.resize(n as usize, 0);
                reader.read_exact(&mut data)?;
                emit(&data)?;
            }
        }
        self.spill = None;
        Ok(())
    }
}

pub(super) struct Merged {
    left: usize,
    later: [Later; 3],
    #[cfg(test)]
    pub(super) rendered: usize,
}

impl Merged {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            left: limit,
            later: Default::default(),
            #[cfg(test)]
            rendered: 0,
        }
    }

    pub(super) fn plane(
        &mut self,
        doc: &Document,
        id: usize,
        put: &mut PutRow<'_>,
    ) -> psd::Res<()> {
        if id != 0 {
            return self.later[id - 1].drain(put);
        }
        let mut bands = BTreeMap::<i32, Vec<TileKey>>::new();
        for key in sumi_core::io::content_keys_in_region(doc, [0, 0, doc.width, doc.height]) {
            bands.entry(key.1).or_default().push(key);
        }
        let channels = if doc.background.is_some() { 3 } else { 4 };
        let paper = doc.paper_rgba8();
        let w = doc.width as usize;
        for y in (0..doc.height as usize).step_by(TILE) {
            let height = TILE.min(doc.height as usize - y);
            let Some(keys) = bands.get(&((y / TILE) as i32)) else {
                for _ in 0..height {
                    put(Row::Blank)?;
                    for plane in &mut self.later[..channels - 1] {
                        plane.push(Vec::new(), &mut self.left)?;
                    }
                }
                continue;
            };
            // At most one tile row of cropped RGBA, independent of height.
            // Splitting a tile vertically would composite it more than once.
            let tiles = doc.render_tiles_rgba8(keys, None);
            #[cfg(test)]
            {
                self.rendered += tiles.len();
            }
            // Bound the additional packed working set even on very wide PSB
            // files. The channel order and PackBits row boundaries are fixed.
            let batch = (2 * 1024 * 1024 / w).max(1);
            for top in (0..height).step_by(batch) {
                let rows = crate::par_map(batch.min(height - top), |i| {
                    let y = top + i;
                    let mut row = vec![0; w];
                    let mut packed = Vec::with_capacity(channels);
                    for (c, &value) in paper[..channels].iter().enumerate() {
                        row.fill(value);
                        for (&key, tile) in keys.iter().zip(&tiles) {
                            let x = key.0 as usize * TILE;
                            let stride = TILE.min(w - x);
                            let src = &tile[y * stride * 4..][..stride * 4];
                            for (dst, px) in
                                row[x..x + stride].iter_mut().zip(src.as_chunks::<4>().0)
                            {
                                *dst = px[c];
                            }
                        }
                        packed.push(psd::packbits(&row));
                    }
                    packed
                });
                for packets in rows {
                    put(Row::Packed(&packets[0]))?;
                    for (plane, data) in self.later.iter_mut().zip(packets.into_iter().skip(1)) {
                        plane.push(data, &mut self.left)?;
                    }
                }
            }
        }
        Ok(())
    }
}
