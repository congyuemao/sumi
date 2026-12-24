//! Background previews adapted from GrazySAI (`paint-app/src/file_viewer.rs`
//! and `paint-formats/src/preview.rs`, commit 0dece6f, MIT License,
//! Copyright (c) 2026 grazyping). The viewer retains an in-memory LRU.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, mpsc};
use std::time::SystemTime;

use eframe::egui;

const SIDE: u32 = 112;
const QUEUE_SIZE: usize = 16;
const CACHE_SIZE: usize = 256;
const INPUT_LIMIT: u64 = 64 << 20;

type Pixels = (u32, u32, Vec<u8>);

fn decode(path: &Path) -> Option<egui::ColorImage> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let pixels = match ext.as_str() {
        "sai2" => sumi_format::read_sai2_thumbnail(path).ok()?,
        "sai" => sumi_format::read_sai1_thumbnail(path).ok()?,
        "psd" | "psb" => sumi_format::psd::decode_composite(&read_limited(path)?).ok()?,
        "png" | "jpg" | "jpeg" | "bmp" | "tga" => {
            let data = read_limited(path)?;
            if let Some(format) = sumi_format::BitmapFormat::from_path(path) {
                // The existing bitmap decoder only accepts complete, uncompressed
                // 24/32-bit rows, so its allocation is bounded by the input.
                format.decode(&data).ok()?
            } else {
                sumi_core::io::decode_image_with_limit(&data, 128 << 20).ok()?
            }
        }
        _ => return None,
    };
    Some(shrink(pixels))
}

/// The whole file, when it is at most `INPUT_LIMIT` bytes.
fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > INPUT_LIMIT {
        return None;
    }
    let mut data = Vec::new();
    file.take(INPUT_LIMIT + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= INPUT_LIMIT).then_some(data)
}

// SAI 2 fits the long side without enlarging the image and averages
// pixels by their fractional coverage on a 1/256-pixel grid.
// Keep straight-image alpha by accumulating the color in premultiplied space.
fn shrink((w, h, rgba): Pixels) -> egui::ColorImage {
    let side = w.max(h);
    if side <= SIDE {
        return egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    }
    let scale = |v: u32| (u64::from(v) * u64::from(SIDE) / u64::from(side)).max(1) as usize;
    let (tw, th) = (scale(w), scale(h));
    let edge = |i: usize, source: u32, target: usize| {
        (i as u64 * u64::from(source) * 256 / target as u64) as usize
    };
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        let (top, bottom) = (edge(y, h, th), edge(y + 1, h, th));
        for x in 0..tw {
            let (left, right) = (edge(x, w, tw), edge(x + 1, w, tw));
            let mut sums = [0u64; 4];
            let mut area = 0u64;
            for row in top / 256..bottom.div_ceil(256) {
                let dy = bottom.min((row + 1) * 256) - top.max(row * 256);
                for col in left / 256..right.div_ceil(256) {
                    let dx = right.min((col + 1) * 256) - left.max(col * 256);
                    let weight = ((dx * dy) >> 8) as u64;
                    let index = (row * w as usize + col) * 4;
                    let px = &rgba[index..index + 4];
                    let a = u64::from(px[3]) * weight;
                    for (sum, &channel) in sums[..3].iter_mut().zip(px) {
                        *sum += u64::from(channel) * a;
                    }
                    sums[3] += a;
                    area += weight;
                }
            }
            for &channel in &sums[..3] {
                out.push(channel.checked_div(sums[3]).unwrap_or(0) as u8);
            }
            out.push((sums[3] / area) as u8);
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([tw, th], &out)
}

struct Job {
    path: PathBuf,
    // Only the cache entry owns the strong reference. Refresh, eviction
    // and closing the viewer invalidate both queued and in-flight work.
    ticket: Weak<()>,
}

struct Worker {
    tx: mpsc::SyncSender<Job>,
    rx: mpsc::Receiver<(Job, Option<egui::ColorImage>)>,
}

impl Worker {
    fn new(ctx: &egui::Context) -> Self {
        let (tx, requests) = mpsc::sync_channel::<Job>(QUEUE_SIZE);
        let (results, rx) = mpsc::sync_channel(QUEUE_SIZE);
        let ctx = ctx.clone();
        // Without a thread `requests` is dropped, `try_send` fails and every
        // file shows the placeholder.
        let _ = std::thread::Builder::new()
            .name("thumbnails".into())
            .spawn(move || {
                sumi_core::parallelism::enter_background();
                for job in requests {
                    if job.ticket.strong_count() != 0 {
                        let image = std::panic::catch_unwind(|| decode(&job.path))
                            .ok()
                            .flatten();
                        if results.send((job, image)).is_err() {
                            break;
                        }
                    }
                    // A skipped stale job also frees queue space for visible items.
                    ctx.request_repaint();
                }
            });
        Self { tx, rx }
    }
}

struct Cached {
    modified: Option<SystemTime>,
    size: u64,
    last_used: u64,
    _ticket: Arc<()>,
    texture: Option<egui::TextureHandle>,
}

#[derive(Default)]
pub(super) struct Thumbnails {
    entries: HashMap<PathBuf, Cached>,
    worker: Option<Worker>,
    clock: u64,
}

impl Thumbnails {
    /// Request a preview of a visible file. Pending and failed previews both
    /// use the viewer's placeholder. Failure is cached until the file changes.
    pub(super) fn texture(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        modified: Option<SystemTime>,
        size: u64,
    ) -> Option<egui::TextureHandle> {
        let worker = self.worker.get_or_insert_with(|| Worker::new(ctx));
        for (job, image) in worker.rx.try_iter() {
            if job.ticket.strong_count() != 0
                && let Some(entry) = self.entries.get_mut(&job.path)
            {
                entry.texture = image.map(|img| {
                    ctx.load_texture(
                        job.path.to_string_lossy(),
                        img,
                        egui::TextureOptions::LINEAR,
                    )
                });
            }
        }
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(path)
            && entry.modified == modified
            && entry.size == size
        {
            entry.last_used = self.clock;
            return entry.texture.clone();
        }
        self.entries.remove(path);
        let ticket = Arc::new(());
        worker
            .tx
            .try_send(Job {
                path: path.to_owned(),
                ticket: Arc::downgrade(&ticket),
            })
            .ok()?;
        if self.entries.len() == CACHE_SIZE
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(p, _)| p.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(
            path.to_owned(),
            Cached {
                modified,
                size,
                last_used: self.clock,
                _ticket: ticket,
                texture: None,
            },
        );
        None
    }

    pub(super) fn refresh(&mut self, path: &Path) {
        self.entries.remove(path);
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_shrink_preserves_edges_and_alpha() {
        let row: Vec<_> = [[255, 0, 0, 0], [0, 255, 0, 255]]
            .repeat(SIDE as usize)
            .into_iter()
            .flatten()
            .collect();
        let image = shrink((SIDE * 2, 1, row));
        assert_eq!(image.size, [SIDE as usize, 1]);
        assert!(
            image
                .pixels
                .iter()
                .all(|&px| px == egui::Color32::from_rgba_unmultiplied(0, 255, 0, 127))
        );
    }

    #[test]
    fn thumbnail_uses_partial_pixel_coverage() {
        // Each target cell at this size covers one and a half source pixels.
        let rgba: Vec<_> = [[255, 0, 0, 255], [0, 0, 0, 255]]
            .repeat(168)
            .into_iter()
            .flatten()
            .collect();
        let image = shrink((168, 2, rgba));
        assert_eq!(image.size, [112, 1]);
        assert_eq!(image.pixels[0], egui::Color32::from_rgb(170, 0, 0));
    }

    #[test]
    fn refresh_invalidates_pending_results_even_when_metadata_is_unchanged() {
        // Keep the worker's receiving ends under test control.
        let (jobs_tx, jobs_rx) = mpsc::sync_channel(QUEUE_SIZE);
        let (done_tx, done_rx) = mpsc::sync_channel(QUEUE_SIZE);
        let mut thumbs = Thumbnails {
            worker: Some(Worker {
                tx: jobs_tx,
                rx: done_rx,
            }),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let path = Path::new("same.png");
        assert!(thumbs.texture(&ctx, path, None, 8).is_none());
        let original = jobs_rx.recv().unwrap();
        assert!(thumbs.texture(&ctx, path, None, 8).is_none());
        assert!(jobs_rx.try_recv().is_err());
        thumbs.refresh(path);
        assert!(thumbs.texture(&ctx, path, None, 8).is_none());
        let refreshed = jobs_rx.recv().unwrap();
        assert_eq!(original.ticket.strong_count(), 0);
        let image = || egui::ColorImage::from_rgba_unmultiplied([1, 1], &[255; 4]);
        done_tx.send((original, Some(image()))).unwrap();
        assert!(thumbs.texture(&ctx, path, None, 8).is_none());
        done_tx.send((refreshed, Some(image()))).unwrap();
        assert!(thumbs.texture(&ctx, path, None, 8).is_some());
        assert!(thumbs.texture(&ctx, path, None, 9).is_none());
        let resized = jobs_rx.recv().unwrap();
        thumbs.clear();
        assert_eq!(resized.ticket.strong_count(), 0);
    }

    #[test]
    fn queue_saturation_retries_and_lru_eviction_bounds_failed_entries() {
        let (tx, requests) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::sync_channel(1);
        let mut thumbs = Thumbnails {
            worker: Some(Worker { tx, rx }),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let first = Path::new("0");
        thumbs.texture(&ctx, first, None, 0);
        thumbs.texture(&ctx, Path::new("1"), None, 0);
        assert!(!thumbs.entries.contains_key(Path::new("1")));
        results.send((requests.recv().unwrap(), None)).unwrap();
        for n in 1..=CACHE_SIZE {
            let path = PathBuf::from(n.to_string());
            thumbs.texture(&ctx, &path, None, 0);
            results.send((requests.recv().unwrap(), None)).unwrap();
        }
        assert_eq!(thumbs.entries.len(), CACHE_SIZE);
        assert!(!thumbs.entries.contains_key(first));
        assert!(thumbs.texture(&ctx, Path::new("1"), None, 0).is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn thumbnail_includes_the_last_source_row() {
        let width = 2 * SIDE as usize;
        let mut rgba = vec![0; width * 3 * 4];
        rgba[width * 2 * 4..]
            .as_chunks_mut::<4>()
            .0
            .fill([255, 0, 0, 255]);

        let thumbnail = shrink((width as u32, 3, rgba));
        assert_eq!(thumbnail.size, [SIDE as usize, 1]);
        assert_eq!(thumbnail.pixels[0].a(), 85);
    }

    /// The graphics card cannot make an empty texture, so a damaged picture
    /// must not come out as one.
    #[test]
    fn empty_and_damaged_pictures_give_no_image() {
        let dir = std::env::temp_dir().join(format!("sumi-thumb-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bmp = b"BM".to_vec();
        bmp.resize(54, 0);
        (bmp[10], bmp[14], bmp[26], bmp[28]) = (54, 40, 1, 24);
        let mut tga = vec![0u8; 18];
        (tga[2], tga[16]) = (2, 24);
        for (w, h) in [(0u8, 0u8), (0, 5), (5, 0)] {
            (bmp[18], bmp[22], tga[12], tga[14]) = (w, h, w, h);
            for (name, bytes) in [("a.bmp", &bmp), ("a.tga", &tga)] {
                std::fs::write(dir.join(name), bytes).unwrap();
                assert!(decode(&dir.join(name)).is_none(), "{name} {w}x{h}");
            }
        }
        for name in [
            "a.png", "a.jpg", "a.psd", "a.psb", "a.sai", "a.sai2", "a.bmp", "a.tga",
        ] {
            for bytes in [
                &b""[..],
                b"\x89PNG\r\n\x1a\n",
                b"\xff\xd8\xff\xe0",
                b"8BPS\0\x01",
            ] {
                std::fs::write(dir.join(name), bytes).unwrap();
                assert!(decode(&dir.join(name)).is_none(), "{name}");
            }
            assert!(decode(&dir.join("gone").join(name)).is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
