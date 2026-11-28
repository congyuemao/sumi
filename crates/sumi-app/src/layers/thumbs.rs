//! Layer thumbnail images and their cache.

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use sumi_core::{Document, Layer, LayerId};

/// Layer thumbnails, remade only when a layer's pixels changed.
#[derive(Default)]
pub struct Thumbs {
    pixels: HashMap<LayerId, (u64, TextureHandle)>,
    masks: HashMap<LayerId, (u64, TextureHandle)>,
}

/// An identity of a layer's pixels: tile positions and buffer identities
/// (copy-on-write tiles get a new buffer when they change).
fn pixels_signature(layer: &Layer, doc: &Document) -> u64 {
    let mut sig: u64 = (u64::from(doc.width) << 32) ^ u64::from(doc.height);
    for (k, tile) in &layer.tiles {
        let mut h = (k.0 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (k.1 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ (tile.pixels_id() as u64);
        h ^= h >> 29;
        h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        sig ^= h;
    }
    sig ^ layer.tiles.len() as u64
}

/// Sample the layer (over white) or its mask (white = shown) into an
/// `n`×`n` image, the canvas fitted and centred.
fn thumb_image(layer: &Layer, doc: &Document, n: usize, mask: bool) -> ColorImage {
    let (w, h) = (doc.width as f32, doc.height as f32);
    let scale = w.max(h) / n as f32;
    let (ox, oy) = ((n as f32 * scale - w) / 2.0, (n as f32 * scale - h) / 2.0);
    let mut img = ColorImage::filled([n, n], Color32::WHITE);
    for ty in 0..n {
        for tx in 0..n {
            let mut acc = [0.0f32; 3];
            let mut inside = 0;
            for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let cx = (tx as f32 + sx) * scale - ox;
                let cy = (ty as f32 + sy) * scale - oy;
                if cx < 0.0 || cy < 0.0 || cx >= w || cy >= h {
                    continue;
                }
                inside += 1;
                let (x, y) = (cx as i32, cy as i32);
                if mask {
                    let v = 1.0 - layer.mask.as_ref().map_or(0.0, |m| m.value(x, y));
                    acc = [acc[0] + v, acc[1] + v, acc[2] + v];
                } else {
                    let p = layer.pixel(x, y);
                    let under = 1.0 - p[3];
                    acc = [
                        acc[0] + p[0] + under,
                        acc[1] + p[1] + under,
                        acc[2] + p[2] + under,
                    ];
                }
            }
            if inside > 0 {
                let f = |v: f32| ((v / inside as f32).clamp(0.0, 1.0) * 255.0).round() as u8;
                img[(tx, ty)] = Color32::from_rgb(f(acc[0]), f(acc[1]), f(acc[2]));
            }
        }
    }
    img
}

impl Thumbs {
    pub(super) fn get(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        id: LayerId,
        n: usize,
        mask: bool,
        state: u64,
    ) -> Option<egui::TextureId> {
        let layer = doc.layer(id).ok()?;
        let sig = if mask {
            state ^ n as u64
        } else {
            pixels_signature(layer, doc) ^ n as u64
        };
        let map = if mask {
            &mut self.masks
        } else {
            &mut self.pixels
        };
        match map.get(&id) {
            Some((s, tex)) if *s == sig => Some(tex.id()),
            _ => {
                let img = thumb_image(layer, doc, n, mask);
                let tex = ctx.load_texture(
                    format!("sumi-thumb-{id}-{mask}"),
                    img,
                    TextureOptions::NEAREST,
                );
                let tid = tex.id();
                map.insert(id, (sig, tex));
                Some(tid)
            }
        }
    }

    /// Forget layers that no longer exist.
    pub(super) fn retain(&mut self, ids: &HashSet<LayerId>) {
        self.pixels.retain(|k, _| ids.contains(k));
        self.masks.retain(|k, _| ids.contains(k));
    }
}
