//! Sumi's optional read-back diagnostic. Measure the decoded document through
//! the same tile and PNG color conversions used by the editor.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::Serialize;
use serde_json::{Value, json};
use sumi_core::document::unpremultiply_u8;
use sumi_core::tile::{ONE, Px, TILE, expand, quantize};
use sumi_core::{Document, Layer, LayerId};

#[derive(Default, Serialize)]
struct Difference {
    max_channel_delta: u16,
    changed_pixels: u64,
    // Half-open canvas coordinates, null when all channels agree.
    bounds: Option<[u32; 4]>,
}

impl Difference {
    fn record(&mut self, x: u32, y: u32, delta: u16) {
        self.record_rect([x, y, x + 1, y + 1], delta);
    }

    fn record_rect(&mut self, rect: [u32; 4], delta: u16) {
        if delta == 0 {
            return;
        }
        self.max_channel_delta = self.max_channel_delta.max(delta);
        self.changed_pixels += u64::from(rect[2] - rect[0]) * u64::from(rect[3] - rect[1]);
        let b = self.bounds.get_or_insert(rect);
        *b = [
            b[0].min(rect[0]),
            b[1].min(rect[1]),
            b[2].max(rect[2]),
            b[3].max(rect[3]),
        ];
    }
}

#[derive(Default, Serialize)]
struct Pixels {
    native_15: Difference,
    display_8: Difference,
}

impl Pixels {
    fn record(&mut self, x: u32, y: u32, a: Px, b: Px) {
        self.record_rect([x, y, x + 1, y + 1], a, b);
    }

    fn record_rect(&mut self, rect: [u32; 4], a: Px, b: Px) {
        if a == b {
            return;
        }
        let a15 = quantize(a);
        let b15 = quantize(b);
        let a8 = unpremultiply_u8(a);
        let b8 = unpremultiply_u8(b);
        let native = (0..4).map(|c| a15[c].abs_diff(b15[c])).max().unwrap();
        let display = (0..4).map(|c| a8[c].abs_diff(b8[c])).max().unwrap();
        self.native_15.record_rect(rect, native);
        self.display_8.record_rect(rect, display.into());
    }

    fn changed(&self) -> bool {
        self.native_15.changed_pixels != 0 || self.display_8.changed_pixels != 0
    }
}

fn composite(a: &Document, b: &Document) -> Pixels {
    let mut diff = Pixels::default();
    let mut left = vec![[0.; 4]; TILE * TILE];
    let mut right = left.clone();
    let region = [0, 0, a.width, a.height];
    let keys: BTreeSet<_> = sumi_core::io::content_keys_in_region(a, region)
        .into_iter()
        .chain(sumi_core::io::content_keys_in_region(b, region))
        .map(|(x, y)| (y, x))
        .collect();
    // When the paper changed, every pixel in the gaps has the same delta.
    // Count each empty span once, including partial tiles at the far edges.
    if a.background != b.background {
        let t = TILE as u32;
        let paper = |doc: &Document| doc.paper_rgba8().map(|c| f32::from(c) / 255.0);
        let (paper_a, paper_b) = (paper(a), paper(b));
        for ty in 0..a.tile_grid().1 {
            let top = ty as u32 * t;
            let bottom = (top + t).min(a.height);
            let mut start = 0;
            for &(_, tx) in keys.range((ty, 0)..=(ty, i32::MAX)) {
                let end = tx as u32 * t;
                if start < end {
                    diff.record_rect([start, top, end, bottom], paper_a, paper_b);
                }
                start = end + t;
            }
            if start < a.width {
                diff.record_rect([start, top, a.width, bottom], paper_a, paper_b);
            }
        }
    }
    for (ty, tx) in keys {
        let key = (tx, ty);
        a.composite_tile(key, None, &mut left);
        b.composite_tile(key, None, &mut right);
        let (w, h) = a.tile_extent(key);
        for y in 0..h {
            for x in 0..w {
                let i = y * TILE + x;
                diff.record(
                    (tx as usize * TILE + x) as u32,
                    (ty as usize * TILE + y) as u32,
                    left[i],
                    right[i],
                );
            }
        }
    }
    diff
}

/// Compare canvas pixels even on hidden layers and disabled masks. Folders
/// own no raster pixels; their children are listed individually.
fn layer_pixels(doc: &Document, a: &Layer, b: &Layer) -> (Pixels, Difference) {
    let mut pixels = Pixels::default();
    let mut mask = Difference::default();
    let (cols, rows) = doc.tile_grid();
    let keys: HashSet<_> = [a, b]
        .into_iter()
        .flat_map(|l| {
            l.tiles
                .keys()
                .chain(l.mask.iter().flat_map(|m| m.hide.tiles.keys()))
        })
        .copied()
        .filter(|&(x, y)| (0..cols).contains(&x) && (0..rows).contains(&y))
        .collect();
    for key @ (tx, ty) in keys {
        let left = a.tiles.get(&key);
        let right = b.tiles.get(&key);
        let left_mask = a.mask.as_ref().and_then(|m| m.hide.tile(key));
        let right_mask = b.mask.as_ref().and_then(|m| m.hide.tile(key));
        let (w, h) = doc.tile_extent(key);
        for y in 0..h {
            for x in 0..w {
                let i = y * TILE + x;
                let cx = (tx as usize * TILE + x) as u32;
                let cy = (ty as usize * TILE + y) as u32;
                let p = left.map_or([0; 4], |t| t.raw()[i]);
                let q = right.map_or([0; 4], |t| t.raw()[i]);
                if p != q {
                    pixels.record(cx, cy, expand(p), expand(q));
                }
                let coverage =
                    |m: Option<&[f32]>| (m.map_or(0., |v| v[i]) * f32::from(ONE)).round() as u16;
                mask.record(cx, cy, coverage(left_mask).abs_diff(coverage(right_mask)));
            }
        }
    }
    (pixels, mask)
}

fn property_changes(a: &Layer, b: &Layer) -> Vec<String> {
    let mut fields = Vec::new();
    if a.props != b.props {
        let left = json!(a.props);
        let right = json!(b.props);
        for (key, v) in left.as_object().unwrap() {
            if key != "name" && v != &right[key] {
                fields.push(key.clone());
            }
        }
    }
    fn mask_properties(l: &Layer) -> Option<(bool, [u8; 4], &[sumi_core::RawBlock])> {
        l.mask
            .as_ref()
            .map(|m| (m.enabled, m.flags, m.blocks.as_slice()))
    }
    // Fresh editable objects lack the decoder's original-byte cache. Compare
    // text styles and placement directly and guides in their file representation.
    let text_matches = match (&a.text, &b.text) {
        (Some(t), Some(u)) => {
            t.runs == u.runs
                && t.origin == u.origin
                && t.matrix == u.matrix
                && t.vertical == u.vertical
                && t.hinted() == u.hinted()
        }
        (t, u) => t.is_none() && u.is_none(),
    };
    for (name, changed) in [
        ("kind", a.kind() != b.kind()),
        ("mask", mask_properties(a) != mask_properties(b)),
        ("text", !text_matches),
        ("linework", a.linework != b.linework),
        (
            "grid",
            a.grid.as_ref().map(|v| v.to_bytes()) != b.grid.as_ref().map(|v| v.to_bytes()),
        ),
        (
            "perspective_ruler",
            a.pers.as_ref().map(|v| v.to_bytes()) != b.pers.as_ref().map(|v| v.to_bytes()),
        ),
        (
            "symmetry_ruler",
            a.symm.as_ref().map(|v| v.to_bytes()) != b.symm.as_ref().map(|v| v.to_bytes()),
        ),
        ("foreign", a.foreign != b.foreign),
        ("file_extra", a.file_extra != b.file_extra),
    ] {
        if changed {
            fields.push(name.into());
        }
    }
    fields
}

struct Entry<'a> {
    layer: &'a Layer,
    parent: Option<LayerId>,
    index: usize,
}

fn entries(doc: &Document) -> Vec<Entry<'_>> {
    fn visit<'a>(out: &mut Vec<Entry<'a>>, layers: &'a [Layer], parent: Option<LayerId>) {
        for (index, layer) in layers.iter().enumerate() {
            out.push(Entry {
                layer,
                parent,
                index,
            });
            visit(out, layer.children(), Some(layer.id));
        }
    }
    let mut out = Vec::new();
    visit(&mut out, &doc.layers, None);
    out
}

/// Layers with paint outside the canvas. `.sai2` files hold canvas pixels
/// only, so it is lost when the file is opened again, although undo or a move
/// back would still bring it into view here.
fn outside_canvas(doc: &Document) -> Vec<LayerId> {
    let (cols, rows) = doc.tile_grid();
    doc.walk()
        .into_iter()
        .filter(|l| {
            l.tiles.iter().any(|(&key @ (x, y), tile)| {
                let on = (0..cols).contains(&x) && (0..rows).contains(&y);
                let (w, h) = if on { doc.tile_extent(key) } else { (0, 0) };
                (w, h) != (TILE, TILE)
                    && tile
                        .raw()
                        .iter()
                        .enumerate()
                        .any(|(i, p)| p[3] > 0 && (i % TILE >= w || i / TILE >= h))
            })
        })
        .map(|l| l.id)
        .collect()
}

pub(super) fn compare(before: &Document, saved: &Document) -> Value {
    let original = entries(before);
    let reopened = entries(saved);
    let mut by_id: HashMap<_, _> = reopened.iter().map(|e| (e.layer.id, e)).collect();
    let mut layers = Vec::new();
    let mut mismatched = Vec::new();
    let mut names_match = true;
    let mut properties_match = true;
    let mut order_match = true;
    let mut ids_match = true;
    let mut native_within_one = true;
    let same_size = (before.width, before.height) == (saved.width, saved.height);
    for entry in &original {
        let a = entry.layer;
        let mut row = json!({"id": a.id, "name": a.props.name});
        if let Some(other) = by_id.remove(&a.id) {
            let b = other.layer;
            let fields = property_changes(a, b);
            let name_equal = a.props.name == b.props.name;
            let position_equal = (entry.parent, entry.index) == (other.parent, other.index);
            names_match &= name_equal;
            order_match &= position_equal;
            properties_match &= fields.is_empty();
            let mut changed = !name_equal || !position_equal || !fields.is_empty();
            row["saved_name"] = json!(b.props.name);
            row["position_match"] = json!(position_equal);
            row["changed_properties"] = json!(fields);
            if same_size {
                let (pixels, mask) = layer_pixels(before, a, b);
                changed |= pixels.changed() || mask.changed_pixels != 0;
                native_within_one &=
                    pixels.native_15.max_channel_delta <= 1 && mask.max_channel_delta <= 1;
                row["pixels"] = json!(pixels);
                if a.mask.is_some() || b.mask.is_some() {
                    row["mask_15"] = json!(mask);
                }
            }
            if changed {
                mismatched.push(a.id);
            }
        } else {
            ids_match = false;
            mismatched.push(a.id);
            row["status"] = json!("missing_from_file");
        }
        layers.push(row);
    }
    for e in &reopened {
        if by_id.contains_key(&e.layer.id) {
            ids_match = false;
            mismatched.push(e.layer.id);
            layers.push(
                json!({"id": e.layer.id, "name": e.layer.props.name, "status": "only_in_file"}),
            );
        }
    }
    let flat = same_size.then(|| composite(before, saved));
    let canvas_match = same_size
        && before.canvas_background() == saved.canvas_background()
        && before.resolution == saved.resolution
        && before.effect_color == saved.effect_color;
    let outside = outside_canvas(before);
    let metadata_match =
        canvas_match && ids_match && names_match && properties_match && order_match;
    json!({
        "identical": outside.is_empty() && metadata_match && mismatched.is_empty() && flat.as_ref().is_some_and(|v| !v.changed()),
        "within_1_native_level": metadata_match && native_within_one && flat.as_ref().is_some_and(|v| v.native_15.max_channel_delta <= 1),
        // every pixel comparison here looks at the canvas area only
        "compared": "pixels inside the canvas",
        "outside_canvas": {
            "layers": outside,
            "note": "paint of these layers outside the canvas is not kept in .sai2 files",
        },
        "canvas_match": canvas_match, "size_match": same_size,
        "layer_count": {"memory": original.len(), "file": reopened.len()},
        "count_match": original.len() == reopened.len(), "ids_match": ids_match,
        "names_match": ids_match && names_match, "properties_match": ids_match && properties_match,
        "order_match": ids_match && order_match,
        "layers": layers, "mismatched_layers": mismatched, "composite": flat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_detects_changed_text_hint() {
        use std::sync::Arc;
        use sumi_core::text::{TextLayer, TextRun};

        let mut before = Document::new(32, 32, None).unwrap();
        let run = TextRun {
            text: " ".into(),
            font: "Arial".into(),
            size: 12.0,
            color: sumi_core::Color::BLACK,
            bold: false,
            italic: false,
        };
        before.layers[0].text = Some(Arc::new(TextLayer::new([0.0; 2], run)));
        let mut saved = before.clone();
        Arc::make_mut(saved.layers[0].text.as_mut().unwrap()).set_hinted(true);
        let report = compare(&before, &saved);
        assert_eq!(
            report["identical"], false,
            "verification ignored the changed hint flag"
        );
        assert_eq!(report["layers"][0]["changed_properties"], json!(["text"]));
    }

    #[test]
    fn sparse_square_compares_both_documents_and_counts_paper_in_u64() {
        let mut a = Document::new(100_000, 100_000, None).unwrap();
        a.layers[0].set_pixel(0, 0, [1.0, 0.0, 0.0, 1.0]);
        let mut b = a.clone();
        assert_eq!(compare(&a, &b)["identical"], true);
        b.layers[0].tiles.clear();
        b.layers[0].set_pixel(99_999, 99_999, [0.0, 0.0, 1.0, 1.0]);
        let report = compare(&a, &b);
        for diff in [&report["layers"][0]["pixels"], &report["composite"]] {
            assert_eq!(diff["native_15"]["changed_pixels"], 2);
            assert_eq!(diff["display_8"]["bounds"], json!([0, 0, 100_000, 100_000]));
        }
        b = a.clone();
        b.background = Some(sumi_core::Color::WHITE);
        let stats = composite(&a, &b);
        assert_eq!(stats.native_15.changed_pixels, 9_999_999_999);
        assert_eq!(stats.display_8.changed_pixels, 9_999_999_999);
        assert_eq!(stats.native_15.bounds, Some([0, 0, 100_000, 100_000]));
    }

    #[test]
    fn sparse_verification_includes_hidden_pixels_and_mask_only_tiles() {
        let mut before = Document::new(100_000, 100_000, None).unwrap();
        let layer = &mut before.layers[0];
        layer.props.visible = false;
        layer.mask = Some(sumi_core::layer::LayerMask {
            enabled: false,
            ..Default::default()
        });
        let mut saved = before.clone();
        let layer = &mut saved.layers[0];
        layer.set_pixel(0, 0, [1., 0., 0., 1.]);
        layer
            .mask
            .as_mut()
            .unwrap()
            .hide_mut()
            .set(99_999, 99_999, 1.);
        let report = compare(&before, &saved);
        assert_eq!(report["composite"]["native_15"]["changed_pixels"], 0);
        let row = &report["layers"][0];
        assert_eq!(row["pixels"]["native_15"]["bounds"], json!([0, 0, 1, 1]));
        assert_eq!(
            row["mask_15"]["bounds"],
            json!([99_999, 99_999, 100_000, 100_000])
        );
    }

    #[test]
    fn review_verify_detects_changed_symmetry_geometry() {
        use std::sync::Arc;
        use sumi_core::symmruler::SymmetryRuler;

        let mut doc = Document::new(8, 8, None).unwrap();
        let mut row = Layer::new(doc.alloc_id(), "R");
        row.attach_symmetry_ruler(Arc::new(SymmetryRuler::new([4., 4.])));
        doc.layers.push(row);
        let mut other = doc.clone();
        Arc::make_mut(other.layers[1].symm.as_mut().unwrap()).divisions = 4;
        let report = compare(&doc, &other);
        assert_eq!(
            report["identical"], false,
            "1 and 4 symmetry divisions compared equal"
        );
    }

    #[test]
    fn one_native_step_can_cross_a_display_rounding_boundary() {
        let mut before = Document::new(1, 1, None).unwrap();
        before.layers[0].set_pixel(0, 0, expand([321, 0, 0, ONE]));
        let saved = sumi_format::load_bytes(&sumi_format::save_bytes(&before).unwrap()).unwrap();
        let report = compare(&before, &saved.doc);
        assert_eq!(report["within_1_native_level"], true);
        for stats in [&report["layers"][0]["pixels"], &report["composite"]] {
            assert_eq!(stats["native_15"]["max_channel_delta"], 1);
            assert_eq!(stats["display_8"]["max_channel_delta"], 1);
            assert_eq!(stats["display_8"]["changed_pixels"], 1);
        }
    }

    #[test]
    fn reports_missing_extra_renamed_and_reordered_layers_by_id() {
        let mut before = Document::new(1, 1, None).unwrap();
        let first = before.layers[0].id;
        let second = before.alloc_id();
        before.layers.push(Layer::new(second, "two"));
        let mut saved = before.clone();
        saved.layers.remove(0);
        saved.layers[0].props.name = "renamed".into();
        saved.layers[0].props.opacity = 0.75;
        let third = saved.alloc_id();
        saved.layers.push(Layer::new(third, "three"));
        let report = compare(&before, &saved);
        assert_eq!(report["count_match"], true);
        assert_eq!(report["ids_match"], false);
        assert_eq!(report["mismatched_layers"], json!([first, second, third]));
        assert_eq!(report["layers"][0]["status"], "missing_from_file");
        assert_eq!(report["layers"][1]["saved_name"], "renamed");
        assert_eq!(
            report["layers"][1]["changed_properties"],
            json!(["opacity"])
        );
        assert_eq!(report["layers"][1]["position_match"], false);
        assert_eq!(report["layers"][2]["status"], "only_in_file");
    }
}
