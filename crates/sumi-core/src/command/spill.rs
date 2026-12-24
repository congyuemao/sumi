//! Moving undo history out of memory to the local disk (a setting SAI 2 also
//! has).
//!
//! Undo records can hold a lot of pixels (the tiles a stroke replaced, a
//! deleted layer, the whole canvas before a resize). With a [`SpillStore`]
//! and a memory budget ([`super::Editor::set_spill`]), the editor encodes
//! the oldest records into bytes, hands them to the store (a file on disk in
//! the app) and keeps only a small stub; undoing to such a step reads it
//! back. What undo and redo do does not change, only where the data waits.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};

use super::Revert;
use crate::error::{Error, Result};
use crate::layer::{FileExtra, Foreign, Layer, LayerId, LayerMask, LayerProps, RawBlock};
use crate::parallelism::Background;
use crate::selection::{Mask, Tiles};
use crate::tile::{Px16, TILE, Tile, TileKey};

/// Where spilled undo records are kept.
pub trait SpillStore: Send {
    /// Keep `bytes`; returns a handle for [`Self::get`].
    fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64>;
    /// How to make a record smaller before [`Self::put_packed`], if the store
    /// does. It is called without holding the store, because it can take long
    /// and undoing a step that is already stored needs the store.
    #[allow(clippy::type_complexity)] // spelled out where it is implemented
    fn packer(&self) -> Option<fn(Vec<u8>) -> std::io::Result<Vec<u8>>> {
        None
    }
    /// Like [`Self::put`], for bytes made by [`Self::packer`].
    fn put_packed(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
        self.put(bytes)
    }
    /// The bytes stored under `id`, as they were before packing.
    fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>>;
    /// The record under `id` is no longer needed (its step left the
    /// history, or was read back into memory): its space may be reused.
    fn discard(&mut self, _id: u64) {}
}

/// A [`SpillStore`] in memory (tests; it saves nothing).
#[derive(Default)]
pub struct MemorySpill {
    blobs: Vec<Vec<u8>>,
}

impl SpillStore for MemorySpill {
    fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
        self.blobs.push(bytes);
        Ok(self.blobs.len() as u64 - 1)
    }

    fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>> {
        self.blobs
            .get(id as usize)
            .cloned()
            .ok_or_else(|| std::io::Error::other("no such spilled record"))
    }
}

type Store = Arc<Mutex<Box<dyn SpillStore>>>;

enum Location {
    Resident(Arc<Revert>),
    Stored {
        id: u64,
        /// [`checksum`] of the bytes given to the store.
        check: u64,
    },
    Taken,
}

/// Detects a record that does not come back as it was written (a failing
/// disk, another program writing into the file). Nothing else would: neither
/// deflate nor the record layout has a check of its own, so a changed byte
/// would be undone into the picture as wrong pixels. FNV-1a over whole words,
/// with a final mix; it only has to notice accidents, and it must not slow
/// down records of hundreds of megabytes.
fn checksum(bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let (words, rest) = bytes.as_chunks::<8>();
    let mut h = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(PRIME);
        // Multiplying only moves changes upwards; bring the top back down.
        h ^= h >> 32;
    }
    for &b in rest {
        h = (h ^ u64::from(b)).wrapping_mul(PRIME);
    }
    h ^ (h >> 29)
}

/// Where one record is. When the last handle goes, a stored record is
/// discarded (on the writer thread, which owns the store's I/O).
struct Slot {
    location: Mutex<Location>,
    jobs: mpsc::Sender<Job>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let location = self.location.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Location::Stored { id, .. } = *location {
            let _ = self.jobs.send(Job::Discard(id));
        }
    }
}

/// Sumi retains the original until the complete encoded record has a store
/// handle. The location lock never covers encoding, disk I/O or decoding.
#[derive(Clone)]
pub(super) struct Record {
    slot: Arc<Slot>,
    store: Store,
    /// The writer, which may be holding the store when it is needed here.
    writer: Background,
}

impl Record {
    fn location(&self) -> std::sync::MutexGuard<'_, Location> {
        self.slot.location.lock().unwrap()
    }

    pub(super) fn is_resident(&self) -> bool {
        matches!(*self.location(), Location::Resident(_))
    }

    pub(super) fn take_resident(&self) -> Option<Revert> {
        let mut location = self.location();
        if !matches!(*location, Location::Resident(_)) {
            return None;
        }
        let Location::Resident(value) = std::mem::replace(&mut *location, Location::Taken) else {
            unreachable!()
        };
        drop(location);
        Some(Arc::unwrap_or_clone(value))
    }

    pub(super) fn load(&self) -> Result<Revert> {
        if let Some(value) = self.take_resident() {
            return Ok(value);
        }
        let Location::Stored { id, check } = *self.location() else {
            return Err(Error::Invalid("undo record already consumed".into()));
        };
        // The writer runs below normal priority. If it holds the store while
        // another program keeps every core busy, it would not get on with it,
        // and undo would stand still with it.
        let hurry = self.writer.hurry();
        let bytes = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map_err(|e| Error::Invalid(format!("reading spilled history: {e}")))?;
        drop(hurry);
        if checksum(&bytes) != check {
            return Err(cut());
        }
        decode_spill(&bytes)
    }
}

enum Job {
    /// A record to write, and its weight.
    Write(Weak<Slot>, usize),
    Discard(u64),
    Flush(mpsc::Sender<()>),
    Stop,
}

pub(super) struct Queue {
    send: mpsc::Sender<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// To raise the thread's low priority while somebody waits for it.
    background: Background,
    store: Store,
    pub error: Arc<OnceLock<String>>,
    pending: Arc<AtomicUsize>,
    /// The weight of the records waiting to be written: still in memory,
    /// though the budget no longer counts them.
    pending_bytes: Arc<AtomicUsize>,
    /// Set when the queue is dropped: records not written yet stay in memory
    /// with their steps, or go with them. Writing them would only delay
    /// closing the document, for a file that is deleted next.
    closing: Arc<AtomicBool>,
}

impl Queue {
    pub(super) fn new(store: Box<dyn SpillStore>) -> std::io::Result<Self> {
        let store = Arc::new(Mutex::new(store));
        let error = Arc::new(OnceLock::new());
        let pending = Arc::new(AtomicUsize::new(0));
        let pending_bytes = Arc::new(AtomicUsize::new(0));
        let closing = Arc::new(AtomicBool::new(false));
        let (send, receive) = mpsc::channel();
        let skip = closing.clone();
        let writer = store.clone();
        let failed = error.clone();
        let count = pending.clone();
        let bytes = pending_bytes.clone();
        let background = Background::default();
        let itself = background.clone();
        let thread = std::thread::Builder::new()
            .name("undo spill".into())
            .spawn(move || {
                itself.enter();
                while let Ok(job) = receive.recv() {
                    match job {
                        Job::Write(slot, weight) => {
                            if failed.get().is_none()
                                && !skip.load(Ordering::Acquire)
                                && let Some(slot) = slot.upgrade()
                            {
                                let result =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        write_record(&slot.location, &writer)
                                    }))
                                    .unwrap_or_else(|_| Err("undo writer panicked".into()));
                                if let Err(e) = result {
                                    let _ = failed.set(e);
                                }
                            }
                            bytes.fetch_sub(weight, Ordering::Release);
                            count.fetch_sub(1, Ordering::Release);
                        }
                        Job::Discard(id) => {
                            // A panic here must not end this thread: the
                            // writes queued behind would stay "pending" for
                            // ever, and with them `Editor::spill_busy`.
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    writer.lock().unwrap_or_else(|e| e.into_inner()).discard(id);
                                }));
                            if result.is_err() {
                                let _ = failed.set("undo writer panicked".into());
                            }
                        }
                        Job::Flush(reply) => {
                            let _ = reply.send(());
                        }
                        Job::Stop => break,
                    }
                }
            })?;
        Ok(Self {
            send,
            thread: Some(thread),
            background,
            store,
            error,
            pending,
            pending_bytes,
            closing,
        })
    }

    pub(super) fn enqueue(&self, revert: Revert, weight: usize) -> Record {
        let slot = Arc::new(Slot {
            location: Mutex::new(Location::Resident(Arc::new(revert))),
            jobs: self.send.clone(),
        });
        self.pending.fetch_add(1, Ordering::Release);
        self.pending_bytes.fetch_add(weight, Ordering::Release);
        if self
            .send
            .send(Job::Write(Arc::downgrade(&slot), weight))
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::Release);
            self.pending_bytes.fetch_sub(weight, Ordering::Release);
            let _ = self.error.set("undo writer stopped".into());
        }
        Record {
            slot,
            store: self.store.clone(),
            writer: self.background.clone(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.load(Ordering::Acquire) != 0
    }

    /// The weight of the records still waiting to be written.
    pub(super) fn pending_bytes(&self) -> usize {
        self.pending_bytes.load(Ordering::Acquire)
    }

    pub(super) fn wait(&self) {
        if self.busy() {
            let _hurry = self.background.hurry();
            let (send, receive) = mpsc::channel();
            if self.send.send(Job::Flush(send)).is_ok() {
                let _ = receive.recv();
            }
        }
    }
}

fn write_record(location: &Mutex<Location>, store: &Store) -> std::result::Result<(), String> {
    let value = match &*location.lock().unwrap() {
        Location::Resident(value) => value.clone(),
        _ => return Ok(()),
    };
    let bytes = encode_spill(&value).map_err(|e| e.to_string())?;
    drop(value); // The store only needs bytes; undo can now move the original.
    if matches!(*location.lock().unwrap(), Location::Taken) {
        return Ok(());
    }
    let check = checksum(&bytes);
    let packer = store.lock().unwrap().packer();
    let id = match packer {
        Some(pack) => {
            let packed = pack(bytes).map_err(|e| e.to_string())?;
            store.lock().unwrap().put_packed(packed)
        }
        None => store.lock().unwrap().put(bytes),
    }
    .map_err(|e| e.to_string())?;
    let mut location = location.lock().unwrap();
    if matches!(*location, Location::Resident(_)) {
        *location = Location::Stored { id, check };
        return Ok(());
    }
    drop(location);
    // The step was undone while its bytes were being written. Nobody knows
    // `id`, so this is the only place that can give the space back.
    store.lock().unwrap_or_else(|e| e.into_inner()).discard(id);
    Ok(())
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        let _ = self.send.send(Job::Stop);
        if let Some(thread) = self.thread.take() {
            let _hurry = self.background.hurry();
            let _ = thread.join();
        }
    }
}

const TILE_BYTES: usize = TILE * TILE * 8;
const MASK_BYTES: usize = TILE * TILE * 4;

/// Roughly how many bytes of memory an undo record holds.
pub(super) fn weight(r: &Revert) -> usize {
    match r {
        Revert::Tiles { tiles, .. } => tiles.iter().filter(|t| t.1.is_some()).count() * TILE_BYTES,
        Revert::MaskTiles { tiles, .. } => {
            tiles.iter().filter(|t| t.1.is_some()).count() * MASK_BYTES
        }
        Revert::Mask { mask, .. } => mask.as_ref().map_or(0, mask_weight),
        Revert::InsertLayer { layer, .. } => layer_weight(layer),
        Revert::Selection { mask } => mask.tiles.len() * MASK_BYTES,
        Revert::Text { text, .. } => text_weight(text),
        Revert::PerspectiveRuler { ruler, .. } => pers_weight(ruler),
        Revert::SymmetryRuler { ruler, .. } => symm_weight(ruler),
        Revert::Grid { grid, .. } => grid_weight(grid),
        Revert::Linework { linework, .. } => linework_weight(linework),
        Revert::Group(parts) => parts.iter().map(weight).sum(),
        Revert::Canvas {
            layers,
            masks,
            selection,
            ..
        } => {
            layers
                .iter()
                .map(|(_, t)| t.len() * TILE_BYTES)
                .sum::<usize>()
                + masks
                    .iter()
                    .map(|(_, m)| m.tiles.len() * MASK_BYTES)
                    .sum::<usize>()
                + selection.tiles.len() * MASK_BYTES
        }
        Revert::Print { .. } => 6,
        Revert::Spilled { .. } | Revert::CanvasBackground(_) | Revert::EffectColor(_) => 0,
        Revert::Props { props, .. } => props_weight(props),
        Revert::MaskEnabled { .. } | Revert::RemoveLayer { .. } | Revert::Move { .. } => 0,
    }
}

/// Layer properties are a few dozen bytes plus the name, which has no length
/// limit. A record of ordinary size stays at zero, so that it never goes to
/// the store on its own: writing it would cost more than keeping it.
fn props_weight(props: &LayerProps) -> usize {
    const ORDINARY: usize = 4096;
    if props.name.len() > ORDINARY {
        props.name.len()
    } else {
        0
    }
}

fn blocks_weight(blocks: &[RawBlock]) -> usize {
    blocks.iter().map(|b| b.data.len()).sum()
}

fn mask_weight(m: &LayerMask) -> usize {
    m.hide.tiles.len() * MASK_BYTES + blocks_weight(&m.blocks)
}

/// Everything of a layer that can be large. A record of weight zero is never
/// moved to the store, so a part missing here stays in memory for good.
fn layer_weight(l: &Layer) -> usize {
    props_weight(&l.props)
        + linework_weight(&l.linework)
        + l.foreign.as_ref().map_or(0, |f| blocks_weight(&f.blocks))
        + blocks_weight(&l.file_extra.nested)
        + blocks_weight(&l.file_extra.blocks)
        + text_weight(&l.text)
        + grid_weight(&l.grid)
        + pers_weight(&l.pers)
        + symm_weight(&l.symm)
        + l.tiles.len() * TILE_BYTES
        + l.mask.as_ref().map_or(0, mask_weight)
        + l.children().iter().map(layer_weight).sum::<usize>()
}

// ---- encoding ----

// Only the temporary store can use the shared layout. Layer transfers and
// journal commands must continue to encode every tile in full.
const SHARED: u8 = 0xff;
struct W(Vec<u8>, Option<HashMap<usize, u32>>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend(v.to_le_bytes());
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.0.extend(b);
    }
    fn symm(&mut self, r: &Option<Arc<crate::symmruler::SymmetryRuler>>) {
        self.bool(r.is_some());
        if let Some(r) = r {
            self.bytes(&r.to_bytes());
        }
    }
    fn pers(&mut self, r: &Option<Arc<crate::persruler::PerspectiveRuler>>) {
        self.bool(r.is_some());
        if let Some(r) = r {
            self.bytes(&r.to_bytes());
        }
    }
    fn grid(&mut self, g: &Option<Arc<crate::persgrid::PerspectiveGrid>>) -> Result<()> {
        // Marker 1 was JSON; marker 2 preserves every floating-point bit.
        self.u8(if g.is_some() { 2 } else { 0 });
        if let Some(g) = g {
            self.u32(g.points);
            self.i32(g.surface);
            for n in g.divisions {
                self.u32(n);
            }
            for v in [g.depth_distance, g.depth_ratio, g.angle]
                .iter()
                .chain(&g.offset)
                .chain(&g.anchor)
                .chain(&g.red)
                .chain(g.corners.iter().flatten())
            {
                self.u64(v.to_bits());
            }
            self.bool(g.red_finite);
            self.bool(g.fixed);
            self.0.extend(g.detect);
            self.0.extend(g.snap);
            self.bytes(&g.extra);
        }
        Ok(())
    }
    fn text(&mut self, t: &Option<Arc<crate::text::TextLayer>>) {
        // Marker 1 was a SAI text block (lossy for runs and original extra).
        self.u8(if t.is_some() { 2 } else { 0 });
        if let Some(t) = t {
            for v in t.origin.iter().chain(&t.matrix) {
                self.u64(v.to_bits());
            }
            self.bool(t.vertical);
            self.u32(t.runs.len() as u32);
            for r in &t.runs {
                self.bytes(r.text.as_bytes());
                self.bytes(r.font.as_bytes());
                self.u32(r.size.to_bits());
                self.0.extend(r.color.0);
                self.bool(r.bold);
                self.bool(r.italic);
            }
            self.bytes(&t.extra);
        }
    }
    fn linework(&mut self, w: &Option<Arc<crate::linework::Linework>>) {
        match w {
            Some(w) => {
                self.u8(match w.kind {
                    crate::linework::LineworkKind::Ink => 1,
                    crate::linework::LineworkKind::Shape => 2,
                });
                self.bytes(&w.to_file());
            }
            None => self.u8(0),
        }
    }
    fn opt_id(&mut self, id: Option<LayerId>) {
        match id {
            Some(i) => {
                self.u8(1);
                self.u32(i);
            }
            None => self.u8(0),
        }
    }
    fn key(&mut self, k: TileKey) {
        self.i32(k.0);
        self.i32(k.1);
    }
    fn tile(&mut self, t: &Tile) {
        if let Some(seen) = &mut self.1 {
            let next = seen.len() as u32;
            let id = *seen.entry(t.pixels_id()).or_insert(next);
            self.u32(id);
            if id != next {
                return;
            }
        }
        for p in t.raw() {
            for c in p {
                self.0.extend(c.to_le_bytes());
            }
        }
    }
    fn mask_tile(&mut self, m: &[f32]) {
        for v in m {
            self.0.extend(v.to_le_bytes());
        }
    }
    fn tiles(&mut self, t: &Tiles) {
        self.u32(t.len() as u32);
        let mut keys: Vec<&TileKey> = t.keys().collect();
        keys.sort_unstable();
        for k in keys {
            self.key(*k);
            self.tile(&t[k]);
        }
    }
    fn mask(&mut self, m: &Mask) {
        self.u32(m.tiles.len() as u32);
        let mut keys: Vec<&TileKey> = m.tiles.keys().collect();
        keys.sort_unstable();
        for k in keys {
            self.key(*k);
            self.mask_tile(&m.tiles[k]);
        }
    }
    fn layer_mask(&mut self, mask: Option<&LayerMask>) {
        let Some(m) = mask else {
            self.u8(0);
            return;
        };
        self.u8(if m.blocks.is_empty() { 1 } else { 2 });
        self.mask(&m.hide);
        self.bool(m.enabled);
        self.0.extend(m.flags);
        if !m.blocks.is_empty() {
            self.blocks(&m.blocks);
        }
    }
    fn json<T: serde::Serialize>(&mut self, v: &T) -> Result<()> {
        let s = serde_json::to_vec(v).map_err(|e| Error::Invalid(e.to_string()))?;
        self.bytes(&s);
        Ok(())
    }
    fn blocks(&mut self, b: &[RawBlock]) {
        self.u32(b.len() as u32);
        for x in b {
            self.0.extend(x.tag);
            self.bytes(&x.data);
        }
    }
    fn layer(&mut self, l: &Layer, layout: u8) -> Result<()> {
        self.u32(l.id);
        self.json(&l.props)?;
        self.tiles(&l.tiles);
        self.layer_mask(l.mask.as_ref());
        match &l.children {
            Some(c) => {
                self.u8(1);
                self.u32(c.len() as u32);
                for x in c {
                    self.layer(x, layout)?;
                }
            }
            None => self.u8(0),
        }
        match &l.foreign {
            Some(f) => {
                self.u8(1);
                self.json(&f.kind)?;
                self.0.extend(f.tag);
                self.blocks(&f.blocks);
            }
            None => self.u8(0),
        }
        self.linework(&l.linework);
        self.text(&l.text);
        self.grid(&l.grid)?;
        if layout >= 16 {
            self.pers(&l.pers);
        }
        if layout >= 19 {
            self.symm(&l.symm);
        }
        self.blocks(&l.file_extra.nested);
        self.blocks(&l.file_extra.blocks);
        self.0.extend(l.file_extra.bits);
        Ok(())
    }
    fn revert(&mut self, r: &Revert) -> Result<()> {
        match r {
            Revert::Tiles { layer, tiles } => {
                self.u8(0);
                self.u32(*layer);
                self.u32(tiles.len() as u32);
                for (k, t) in tiles {
                    self.key(*k);
                    match t {
                        Some(t) => {
                            self.u8(1);
                            self.tile(t);
                        }
                        None => self.u8(0),
                    }
                }
            }
            Revert::MaskTiles { layer, tiles } => {
                self.u8(1);
                self.u32(*layer);
                self.u32(tiles.len() as u32);
                for (k, t) in tiles {
                    self.key(*k);
                    match t {
                        Some(t) => {
                            self.u8(1);
                            self.mask_tile(t);
                        }
                        None => self.u8(0),
                    }
                }
            }
            Revert::Mask { layer, mask } => {
                self.u8(2);
                self.u32(*layer);
                self.layer_mask(mask.as_ref());
            }
            Revert::MaskEnabled { layer, enabled } => {
                self.u8(3);
                self.u32(*layer);
                self.bool(*enabled);
            }
            Revert::RemoveLayer { layer } => {
                self.u8(4);
                self.u32(*layer);
            }
            Revert::InsertLayer {
                parent,
                index,
                layer,
            } => {
                // Tag 5 used the layer layout without a grid field. Keep its
                // decoder so previously spilled layer trees remain readable.
                let layout = layer.walk().iter().fold(14, |tag, l| {
                    tag.max(if l.symm.is_some() {
                        19
                    } else if l.pers.is_some() {
                        16
                    } else {
                        14
                    })
                });
                self.u8(layout);
                self.opt_id(*parent);
                self.u64(*index as u64);
                self.layer(layer, layout)?;
            }
            Revert::Props { layer, props } => {
                self.u8(6);
                self.u32(*layer);
                self.json(props)?;
            }
            Revert::Move {
                layer,
                parent,
                index,
            } => {
                self.u8(7);
                self.u32(*layer);
                self.opt_id(*parent);
                self.u64(*index as u64);
            }
            Revert::Print { resolution, flags } => {
                self.u8(17);
                self.u32(*resolution);
                self.u8(flags[0]);
                self.u8(flags[1]);
            }
            Revert::EffectColor(color) => {
                self.u8(0x43);
                self.json(color)?;
            }
            Revert::CanvasBackground(background) => {
                self.u8(0x42);
                self.u8(background.mode);
                self.0.extend(background.color.0);
            }
            Revert::Selection { mask } => {
                self.u8(8);
                self.mask(mask);
            }
            Revert::SymmetryRuler { layer, ruler } => {
                self.u8(18);
                self.u32(*layer);
                self.symm(ruler);
            }
            Revert::PerspectiveRuler { layer, ruler } => {
                self.u8(15);
                self.u32(*layer);
                self.pers(ruler);
            }
            Revert::Grid { layer, grid } => {
                self.u8(13);
                self.u32(*layer);
                self.grid(grid)?;
            }
            Revert::Text { layer, text } => {
                self.u8(12);
                self.u32(*layer);
                self.text(text);
            }
            Revert::Linework { layer, linework } => {
                self.u8(11);
                self.u32(*layer);
                self.linework(linework);
            }
            Revert::Group(parts) => {
                self.u8(9);
                self.u32(parts.len() as u32);
                for p in parts {
                    self.revert(p)?;
                }
            }
            Revert::Canvas {
                width,
                height,
                layers,
                masks,
                selection,
            } => {
                self.u8(10);
                self.u32(*width);
                self.u32(*height);
                self.u32(layers.len() as u32);
                for (id, t) in layers {
                    self.u32(*id);
                    self.tiles(t);
                }
                self.u32(masks.len() as u32);
                for (id, m) in masks {
                    self.u32(*id);
                    self.mask(m);
                }
                self.mask(selection);
            }
            Revert::Spilled { .. } => {
                return Err(Error::Invalid(
                    "a spilled record cannot be spilled again".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Encode an undo record.
pub(super) fn encode(r: &Revert) -> Result<Vec<u8>> {
    let mut w = W(Vec::with_capacity(weight(r) + 64), None);
    w.revert(r)?;
    Ok(w.0)
}

/// A single immutable borrow covers both passes. Count physical tiles first
/// so a large fill never even reserves space for all its logical copies.
fn encode_spill(r: &Revert) -> Result<Vec<u8>> {
    fn visit(r: &Revert, f: &mut impl FnMut(&Tile)) {
        match r {
            Revert::Tiles { tiles, .. } => tiles.iter().filter_map(|(_, t)| t.as_ref()).for_each(f),
            Revert::InsertLayer { layer, .. } => {
                for l in layer.walk() {
                    l.tiles.values().for_each(&mut *f);
                }
            }
            Revert::Canvas { layers, .. } => {
                for (_, tiles) in layers {
                    tiles.values().for_each(&mut *f);
                }
            }
            Revert::Group(parts) => parts.iter().for_each(|part| visit(part, f)),
            _ => {}
        }
    }
    let bytes = weight(r);
    let mut seen = HashMap::new();
    let mut count = 0;
    if bytes >= 2 * TILE_BYTES {
        visit(r, &mut |t| {
            count += 1;
            seen.insert(t.pixels_id(), 0);
        });
    }
    let repeats = count - seen.len();
    // Leave room for keys and indexes: crossing the capacity on the last
    // tile would otherwise double the allocation for a large record.
    let capacity = bytes - repeats * TILE_BYTES + count * 16 + 64;
    let mut w = W(Vec::with_capacity(capacity), None);
    if repeats != 0 {
        seen.clear();
        w.1 = Some(seen);
        w.u8(SHARED);
    }
    w.revert(r)?;
    Ok(w.0)
}

// ---- decoding ----

/// Reads records back. The bytes are not trusted: besides the store, they
/// come from [`super::Command::InsertLayerData`], which a client or a damaged
/// journal can fill with anything. So a count never sizes an allocation by
/// itself ([`R::room`]) and nesting is bounded ([`R::nested`]): running out
/// of memory or stack ends the program, with the picture in it.
struct R<'a> {
    b: &'a [u8],
    o: usize,
    shared: Option<Vec<Tile>>,
    /// Groups and folders being read around the current position.
    depth: usize,
}

/// Deeper than any record the editor makes: a folder tree has at most
/// `MAX_DEPTH` levels, and groups nest only a few levels around it.
const MAX_NESTING: usize = 2 * crate::document::MAX_DEPTH + 64;

fn cut() -> Error {
    Error::Invalid("a spilled undo record is damaged".into())
}

impl R<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.o.checked_add(n).ok_or_else(cut)?;
        let s = self.b.get(self.o..end).ok_or_else(cut)?;
        self.o = end;
        Ok(s)
    }
    /// How many items to reserve space for when the record says `n` follow,
    /// each at least `min` bytes long: no more than there are bytes for.
    fn room(&self, n: u32, min: usize) -> usize {
        (n as usize).min((self.b.len() - self.o) / min)
    }
    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_NESTING {
            return Err(cut());
        }
        self.depth += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes(s.try_into().map_err(|_| cut())?))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    fn tag(&mut self) -> Result<[u8; 4]> {
        let s = self.take(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let n = self.u64()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn grid(&mut self) -> Result<Option<Arc<crate::persgrid::PerspectiveGrid>>> {
        let g = match self.u8()? {
            0 => return Ok(None),
            1 => self.json()?,
            2 => crate::persgrid::PerspectiveGrid {
                points: self.u32()?,
                surface: self.i32()?,
                divisions: [self.u32()?, self.u32()?, self.u32()?],
                depth_distance: f64::from_bits(self.u64()?),
                depth_ratio: f64::from_bits(self.u64()?),
                angle: f64::from_bits(self.u64()?),
                offset: self.doubles()?,
                anchor: self.doubles()?,
                red: self.doubles()?,
                corners: [
                    self.doubles()?,
                    self.doubles()?,
                    self.doubles()?,
                    self.doubles()?,
                ],
                red_finite: self.bool()?,
                fixed: self.bool()?,
                detect: [self.u8()?, self.u8()?],
                snap: [self.u8()?, self.u8()?],
                extra: self.bytes()?,
            },
            _ => return Err(cut()),
        };
        Ok(Some(Arc::new(g)))
    }
    fn doubles<const N: usize>(&mut self) -> Result<[f64; N]> {
        let mut values = [0.0; N];
        for v in &mut values {
            *v = f64::from_bits(self.u64()?);
        }
        Ok(values)
    }
    fn text(&mut self) -> Result<Option<Arc<crate::text::TextLayer>>> {
        let t = match self.u8()? {
            0 => return Ok(None),
            1 => crate::text::parse(&self.bytes()?).ok_or_else(cut)?,
            2 => {
                let origin = self.doubles()?;
                let matrix = self.doubles()?;
                let vertical = self.bool()?;
                let n = self.u32()?;
                let mut runs = Vec::new();
                for _ in 0..n {
                    runs.push(crate::text::TextRun {
                        text: String::from_utf8(self.bytes()?).map_err(|_| cut())?,
                        font: String::from_utf8(self.bytes()?).map_err(|_| cut())?,
                        size: f32::from_bits(self.u32()?),
                        color: crate::Color([self.u8()?, self.u8()?, self.u8()?]),
                        bold: self.bool()?,
                        italic: self.bool()?,
                    });
                }
                crate::text::TextLayer {
                    origin,
                    matrix,
                    vertical,
                    runs,
                    extra: self.bytes()?,
                }
            }
            _ => return Err(cut()),
        };
        Ok(Some(Arc::new(t)))
    }
    fn linework(&mut self) -> Result<Option<Arc<crate::linework::Linework>>> {
        use crate::linework::{Linework, LineworkKind};
        let kind = match self.u8()? {
            0 => return Ok(None),
            1 => LineworkKind::Ink,
            2 => LineworkKind::Shape,
            _ => return Err(cut()),
        };
        let data = self.bytes()?;
        Linework::from_file(&data, kind)
            .map(|w| Some(Arc::new(w)))
            .map_err(|e| Error::Invalid(format!("reading spilled history: {e}")))
    }
    fn opt_id(&mut self) -> Result<Option<LayerId>> {
        Ok(if self.bool()? {
            Some(self.u32()?)
        } else {
            None
        })
    }
    /// Users of a key multiply it by the tile size, so one whose pixels have
    /// no `i32` coordinates cannot come from a document.
    fn key(&mut self) -> Result<TileKey> {
        const LAST: i32 = i32::MAX / TILE as i32;
        let key = (self.i32()?, self.i32()?);
        if [key.0, key.1].iter().any(|n| !(-LAST..=LAST).contains(n)) {
            return Err(cut());
        }
        Ok(key)
    }
    fn tile(&mut self) -> Result<Tile> {
        if self.shared.is_some() {
            let index = self.u32()? as usize;
            let seen = self.shared.as_ref().unwrap();
            if index != seen.len() {
                return seen.get(index).cloned().ok_or_else(cut);
            }
        }
        let s = self.take(TILE_BYTES)?;
        let px: Box<[Px16]> = s
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                [
                    u16::from_le_bytes([c[0], c[1]]),
                    u16::from_le_bytes([c[2], c[3]]),
                    u16::from_le_bytes([c[4], c[5]]),
                    u16::from_le_bytes([c[6], c[7]]),
                ]
            })
            .collect();
        let tile = Tile::from_raw(px);
        if let Some(seen) = &mut self.shared {
            seen.push(tile.clone());
        }
        Ok(tile)
    }
    fn mask_tile(&mut self) -> Result<Box<[f32]>> {
        let s = self.take(MASK_BYTES)?;
        Ok(s.as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect())
    }
    fn tiles(&mut self) -> Result<Tiles> {
        let n = self.u32()?;
        let mut t = Tiles::new();
        for _ in 0..n {
            let k = self.key()?;
            t.insert(k, self.tile()?);
        }
        Ok(t)
    }
    fn mask(&mut self) -> Result<Mask> {
        let n = self.u32()?;
        let mut m = Mask::new();
        for _ in 0..n {
            let k = self.key()?;
            m.tiles.insert(k, self.mask_tile()?);
        }
        Ok(m)
    }
    fn layer_mask(&mut self) -> Result<Option<LayerMask>> {
        let marker = self.u8()?;
        match marker {
            0 => return Ok(None),
            1 | 2 => {}
            _ => return Err(cut()),
        }
        let hide = self.mask()?;
        let enabled = self.bool()?;
        let flags = self.tag()?;
        Ok(Some(LayerMask {
            hide: Arc::new(hide),
            enabled,
            flags,
            blocks: if marker == 2 {
                self.blocks()?
            } else {
                Vec::new()
            },
        }))
    }
    fn json<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        let b = self.bytes()?;
        serde_json::from_slice(&b).map_err(|_| cut())
    }
    fn blocks(&mut self) -> Result<Vec<RawBlock>> {
        let n = self.u32()?;
        (0..n)
            .map(|_| {
                Ok(RawBlock {
                    tag: self.tag()?,
                    data: Arc::from(self.bytes()?),
                })
            })
            .collect()
    }
    fn symm(&mut self) -> Result<Option<Arc<crate::symmruler::SymmetryRuler>>> {
        if !self.bool()? {
            return Ok(None);
        }
        crate::symmruler::SymmetryRuler::parse(&self.bytes()?)
            .map(Arc::new)
            .map(Some)
            .ok_or_else(cut)
    }
    fn pers(&mut self) -> Result<Option<Arc<crate::persruler::PerspectiveRuler>>> {
        if !self.bool()? {
            return Ok(None);
        }
        crate::persruler::PerspectiveRuler::parse(&self.bytes()?)
            .map(Arc::new)
            .map(Some)
            .ok_or_else(cut)
    }
    fn layer(&mut self, layout: u8) -> Result<Layer> {
        let id = self.u32()?;
        let props: LayerProps = self.json()?;
        let mut l = Layer::new(id, "");
        l.props = props;
        l.tiles = self.tiles()?;
        l.mask = self.layer_mask()?;
        l.children = if self.bool()? {
            let n = self.u32()?;
            Some(
                (0..n)
                    .map(|_| self.nested(|r| r.layer(layout)))
                    .collect::<Result<_>>()?,
            )
        } else {
            None
        };
        l.foreign = if self.bool()? {
            Some(Foreign {
                kind: self.json()?,
                tag: self.tag()?,
                blocks: self.blocks()?,
            })
        } else {
            None
        };
        l.linework = self.linework()?;
        l.text = self.text()?;
        if layout >= 14 {
            l.grid = self.grid()?;
        }
        if layout >= 16 {
            l.pers = self.pers()?;
        }
        if layout >= 19 {
            l.symm = self.symm()?;
        }
        let nested = self.blocks()?;
        let blocks = self.blocks()?;
        let b = self.take(3)?;
        l.file_extra = FileExtra {
            nested,
            blocks,
            bits: [b[0], b[1], b[2]],
        };
        Ok(l)
    }
    fn revert(&mut self) -> Result<Revert> {
        Ok(match self.u8()? {
            0 => {
                let layer = self.u32()?;
                let n = self.u32()?;
                let mut tiles = Vec::with_capacity(self.room(n, 9));
                for _ in 0..n {
                    let k = self.key()?;
                    let t = if self.bool()? {
                        Some(self.tile()?)
                    } else {
                        None
                    };
                    tiles.push((k, t));
                }
                Revert::Tiles { layer, tiles }
            }
            1 => {
                let layer = self.u32()?;
                let n = self.u32()?;
                let mut tiles = Vec::with_capacity(self.room(n, 9));
                for _ in 0..n {
                    let k = self.key()?;
                    let t = if self.bool()? {
                        Some(self.mask_tile()?)
                    } else {
                        None
                    };
                    tiles.push((k, t));
                }
                Revert::MaskTiles { layer, tiles }
            }
            2 => {
                let layer = self.u32()?;
                let mask = self.layer_mask()?;
                Revert::Mask { layer, mask }
            }
            3 => Revert::MaskEnabled {
                layer: self.u32()?,
                enabled: self.bool()?,
            },
            4 => Revert::RemoveLayer { layer: self.u32()? },
            5 => Revert::InsertLayer {
                parent: self.opt_id()?,
                index: self.u64()? as usize,
                layer: Box::new(self.layer(5)?),
            },
            layout @ (14 | 16 | 19) => Revert::InsertLayer {
                parent: self.opt_id()?,
                index: self.u64()? as usize,
                layer: Box::new(self.layer(layout)?),
            },
            6 => Revert::Props {
                layer: self.u32()?,
                props: self.json()?,
            },
            7 => Revert::Move {
                layer: self.u32()?,
                parent: self.opt_id()?,
                index: self.u64()? as usize,
            },
            0x43 => Revert::EffectColor(self.json()?),
            0x42 => Revert::CanvasBackground(crate::CanvasBackground {
                mode: self.u8()?,
                color: crate::Color([self.u8()?, self.u8()?, self.u8()?]),
            }),
            8 => Revert::Selection {
                mask: Arc::new(self.mask()?),
            },
            9 => {
                let n = self.u32()?;
                Revert::Group(
                    (0..n)
                        .map(|_| self.nested(Self::revert))
                        .collect::<Result<_>>()?,
                )
            }
            10 => {
                let width = self.u32()?;
                let height = self.u32()?;
                let n = self.u32()?;
                let mut layers = Vec::with_capacity(self.room(n, 8));
                for _ in 0..n {
                    let id = self.u32()?;
                    layers.push((id, self.tiles()?));
                }
                let n = self.u32()?;
                let mut masks = Vec::with_capacity(self.room(n, 8));
                for _ in 0..n {
                    let id = self.u32()?;
                    masks.push((id, Arc::new(self.mask()?)));
                }
                Revert::Canvas {
                    width,
                    height,
                    layers,
                    masks,
                    selection: Arc::new(self.mask()?),
                }
            }
            18 => Revert::SymmetryRuler {
                layer: self.u32()?,
                ruler: self.symm()?,
            },
            15 => Revert::PerspectiveRuler {
                layer: self.u32()?,
                ruler: self.pers()?,
            },
            17 => Revert::Print {
                resolution: self.u32()?,
                flags: [self.u8()?, self.u8()?],
            },
            13 => Revert::Grid {
                layer: self.u32()?,
                grid: self.grid()?,
            },
            12 => Revert::Text {
                layer: self.u32()?,
                text: self.text()?,
            },
            11 => Revert::Linework {
                layer: self.u32()?,
                linework: self.linework()?,
            },
            _ => return Err(cut()),
        })
    }
}

/// Rough memory of a guide and its retained subblocks.
fn symm_weight(r: &Option<Arc<crate::symmruler::SymmetryRuler>>) -> usize {
    r.as_ref().map_or(0, |r| {
        std::mem::size_of::<crate::symmruler::SymmetryRuler>() + r.extra.len()
    })
}
fn pers_weight(r: &Option<Arc<crate::persruler::PerspectiveRuler>>) -> usize {
    r.as_ref().map_or(0, |r| {
        std::mem::size_of::<crate::persruler::PerspectiveRuler>() + r.extra.len()
    })
}
fn grid_weight(g: &Option<Arc<crate::persgrid::PerspectiveGrid>>) -> usize {
    g.as_ref().map_or(0, |g| {
        std::mem::size_of::<crate::persgrid::PerspectiveGrid>() + g.extra.len()
    })
}

/// Rough memory of a layer's text and retained file data.
fn text_weight(t: &Option<Arc<crate::text::TextLayer>>) -> usize {
    t.as_ref().map_or(0, |t| {
        t.extra.len()
            + t.runs
                .iter()
                .map(|r| std::mem::size_of::<crate::text::TextRun>() + r.text.len() + r.font.len())
                .sum::<usize>()
    })
}
/// Rough memory of a layer's vector objects.
fn linework_weight(w: &Option<Arc<crate::linework::Linework>>) -> usize {
    w.as_ref().map_or(0, |w| {
        w.shapes
            .iter()
            .flat_map(|s| &s.paths)
            .map(|p| 64 + p.points.len() * 96)
            .sum()
    })
}

/// A layer (with its children) as bytes, in the spilled undo records'
/// layout: what [`super::Command::InsertLayerData`] carries to put a copy
/// of a layer into another document.
pub(crate) fn encode_layer(layer: &Layer) -> Result<Vec<u8>> {
    encode(&Revert::InsertLayer {
        parent: None,
        index: 0,
        layer: Box::new(layer.clone()),
    })
}

/// A layer made by [`encode_layer`].
pub(crate) fn decode_layer(bytes: &[u8]) -> Result<Layer> {
    match decode(bytes)? {
        Revert::InsertLayer { layer, .. } => Ok(*layer),
        _ => Err(Error::Invalid("not a layer's data".into())),
    }
}

/// Decode a record made by [`encode`].
pub(super) fn decode(bytes: &[u8]) -> Result<Revert> {
    decode_record(bytes, None)
}

fn decode_spill(bytes: &[u8]) -> Result<Revert> {
    match bytes.strip_prefix(&[SHARED]) {
        Some(body) => decode_record(body, Some(Vec::new())),
        None => decode(bytes),
    }
}

fn decode_record(bytes: &[u8], shared: Option<Vec<Tile>>) -> Result<Revert> {
    let mut r = R {
        b: bytes,
        o: 0,
        shared,
        depth: 0,
    };
    let v = r.revert()?;
    if r.o != bytes.len() {
        return Err(cut());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_shares_pixels_across_steps_in_a_group_but_transfers_stay_flat() {
        let a = Tile::filled([0.25, 0.0, 0.0, 1.0]);
        let mut b = a.clone();
        b.raw_mut()[0] = [12, 45, 67, 80];
        let step = Revert::Group(vec![
            Revert::Tiles {
                layer: 7,
                tiles: vec![((0, 0), Some(a.clone())), ((1, 0), None), ((2, 0), Some(b))],
            },
            Revert::Tiles {
                layer: 8,
                tiles: vec![((0, 1), Some(a))],
            },
        ]);
        let flat = encode(&step).unwrap();
        let mut bytes = encode_spill(&step).unwrap();
        assert_eq!(bytes[0], SHARED);
        assert!(bytes.len() < 2 * TILE_BYTES + 128);
        assert!(decode(&bytes).is_err());
        assert_eq!(encode(&decode_spill(&flat).unwrap()).unwrap(), flat);
        let decoded = decode_spill(&bytes).unwrap();
        assert_eq!(encode(&decoded).unwrap(), flat);
        let Revert::Group(parts) = decoded else {
            panic!()
        };
        let [
            Revert::Tiles { tiles: first, .. },
            Revert::Tiles { tiles: second, .. },
        ] = parts.as_slice()
        else {
            panic!()
        };
        assert!(
            first[0]
                .1
                .as_ref()
                .unwrap()
                .shares_pixels(second[0].1.as_ref().unwrap())
        );
        // The last tile index must reference an earlier payload.
        assert!(decode_spill(&bytes[..bytes.len() - 1]).is_err());
        *bytes.last_mut().unwrap() = 1;
        assert!(decode_spill(&bytes).is_err());
    }
}
