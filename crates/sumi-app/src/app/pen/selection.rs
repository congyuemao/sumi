use sumi_core::linework;
use sumi_core::linework::geometry::NodeRef;
use sumi_core::{Command, LayerId};

use super::{App, SelectedNode};

// At the subdivision limit, visit the chord's endpoints and the pixel
// intervals between successive horizontal/vertical grid crossings.
fn chord_hits_mask(a: [f64; 2], b: [f64; 2], mask: &sumi_core::selection::Mask) -> bool {
    let hit = |p: [f64; 2]| mask.get(p[0].floor() as i32, p[1].floor() as i32) != 0.;
    if hit(a) || hit(b) {
        return true;
    }
    let delta = [b[0] - a[0], b[1] - a[1]];
    let point = |t: f64| std::array::from_fn(|i| a[i] + t * delta[i]);
    let step = delta.map(|d| 1. / d.abs());
    let mut next: [f64; 2] = std::array::from_fn(|i| {
        if delta[i] > 0. {
            (a[i].floor() + 1. - a[i]) / delta[i]
        } else if delta[i] < 0. {
            (a[i].ceil() - 1. - a[i]) / delta[i]
        } else {
            f64::INFINITY
        }
    });
    let mut start = 0.;
    loop {
        let end = next[0].min(next[1]).min(1.);
        if hit(point((start + end) * 0.5)) || hit(point(end)) {
            return true;
        }
        if end >= 1. {
            return false;
        }
        for i in 0..2 {
            if next[i] == end {
                next[i] += step[i];
            }
        }
        start = end;
    }
}

// A subpixel control hull may still cross multiple pixel boundaries.
fn selected_segment(
    s: &[[f64; 2]; 4],
    depth: u8,
    mask: &sumi_core::selection::Mask,
    bounds: (i32, i32, i32, i32),
) -> bool {
    let lo: [f64; 2] =
        std::array::from_fn(|i| s.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min));
    let hi: [f64; 2] =
        std::array::from_fn(|i| s.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max));
    if hi[0] < f64::from(bounds.0)
        || hi[1] < f64::from(bounds.1)
        || lo[0] >= f64::from(bounds.2)
        || lo[1] >= f64::from(bounds.3)
    {
        return false;
    }
    if lo.map(f64::floor) == hi.map(f64::floor) {
        return mask.get(lo[0].floor() as i32, lo[1].floor() as i32) != 0.;
    }
    if depth == 0 {
        return chord_hits_mask(s[0], s[3], mask);
    }
    let (a, b) = linework::curve::halves(s, 0.5);
    selected_segment(&a, depth - 1, mask, bounds) || selected_segment(&b, depth - 1, mask, bounds)
}

impl App {
    pub(crate) fn has_pen_selection(&self) -> bool {
        let g = &self.pen.gestures;
        (g.group_layer == Some(self.doc.active_layer) && !g.group.is_empty())
            || g.selected.is_some_and(|v| v.0 == self.doc.active_layer)
            || g.figure_selection
                .iter()
                .any(|v| v.0 == self.doc.active_layer)
            || g.pressure_selection
                .iter()
                .any(|v| v.layer == self.doc.active_layer)
    }
    pub(in crate::app) fn clear_pen_selection(&mut self) {
        let g = &mut self.pen.gestures;
        g.selected = None;
        g.group.clear();
        g.group_layer = None;
        g.figure_selection.clear();
        g.pressure_selection.clear();
    }
    pub(in crate::app) fn select_pen_by_mask(&mut self, strokes: bool) {
        let Some(work) = self.pen_layer() else {
            return;
        };
        let mask = self.doc.editor.document().selection();
        let Some(bounds) = mask.bounds() else {
            return;
        };
        let layer = self.doc.active_layer;
        let g = &mut self.pen.gestures;
        if g.group_layer != Some(layer) {
            g.group.clear();
            g.group_layer = Some(layer);
        }
        for shape in &work.shapes {
            if strokes {
                // A hit on any path selects every path in the figure, as in SAI 2.
                if shape.paths.iter().any(|p| {
                    let nodes = linework::abs_nodes(p);
                    linework::curve::segments(&nodes, p.closed)
                        .iter()
                        .any(|s| selected_segment(s, 16, mask, bounds))
                }) {
                    g.figure_selection
                        .extend(shape.paths.iter().map(|p| (layer, p.id)));
                    for p in &shape.paths {
                        g.group.extend(p.points.iter().map(|n| SelectedNode {
                            path: p.id,
                            id: n.id,
                        }));
                    }
                }
            } else {
                for p in &shape.paths {
                    for (node, n) in linework::abs_nodes(p).into_iter().enumerate() {
                        if mask.get(n.point[0].floor() as i32, n.point[1].floor() as i32) > 0. {
                            g.group.push(SelectedNode {
                                path: p.id,
                                id: p.points[node].id,
                            });
                        }
                    }
                }
            }
        }
        g.group.sort_unstable();
        g.group.dedup();
        g.figure_selection.sort_unstable();
        g.figure_selection.dedup();
    }

    /// A rectangle selects unmodified native nodes or both ends of selected spans.
    pub fn selected_pen_nodes(&self) -> Vec<NodeRef> {
        if self.pen.gestures.group_layer != Some(self.doc.active_layer) {
            return Vec::new();
        }
        let Some(w) = self.pen_layer() else {
            return Vec::new();
        };
        let mut nodes = Vec::new();
        for group in self.pen.gestures.group.chunk_by(|a, b| a.path == b.path) {
            let path = group[0].path;
            let Some((s, p)) = w.find_path(path) else {
                continue;
            };
            for (node, point) in w.shapes[s].paths[p].points.iter().enumerate() {
                if group.binary_search_by_key(&point.id, |n| n.id).is_ok() {
                    nodes.push(NodeRef { path, node });
                }
            }
        }
        nodes
    }

    pub(super) fn toggle_figure(&mut self, layer: LayerId, path: u32) {
        let selected = &mut self.pen.gestures.figure_selection;
        if selected.contains(&(layer, path)) {
            selected.retain(|item| *item != (layer, path));
        } else {
            selected.push((layer, path));
        }
        self.pen.gestures.selected = None;
    }

    pub(in crate::app) fn selected_symmetric_paths(&self) -> Vec<u32> {
        let doc = self.doc.editor.document();
        let Ok(layer) = doc.layer(self.doc.active_layer) else {
            return Vec::new();
        };
        let Some(work) = layer.linework.as_ref() else {
            return Vec::new();
        };
        let mut at = Some(layer.id);
        while let Some(id) = at {
            if doc.layer(id).is_ok_and(|l| l.props.locks.all) {
                return Vec::new();
            }
            at = doc.location(id).ok().and_then(|loc| loc.parent);
        }
        self.pen
            .gestures
            .figure_selection
            .iter()
            .filter_map(|&(id, p)| (id == layer.id && work.can_materialize_path(p)).then_some(p))
            .collect()
    }

    pub(in crate::app) fn materialize_symmetry(&mut self) {
        let paths = self.selected_symmetric_paths();
        if !self.busy() && !paths.is_empty() {
            self.apply(Command::MaterializeSymmetry {
                layer: self.doc.active_layer,
                paths,
            });
        }
    }
}

#[cfg(test)]
mod mask_selection_tests {
    use super::selected_segment;
    use sumi_core::selection::Mask;

    #[test]
    fn review_selected_segment_hits_covered_endpoint() {
        let segment = [[10.25, 10.5], [10.5, 10.5], [10.875, 10.5], [11.125, 10.5]];
        let mut mask = Mask::default();
        mask.set(11, 10, 1.0);
        assert!(
            selected_segment(&segment, 16, &mask, mask.bounds().unwrap()),
            "the final portion of the segment lies inside the selected pixel"
        );
    }

    #[test]
    fn short_segment_hits_intermediate_pixel_in_both_directions() {
        let mut line = [[10.75, 10.5], [10.9, 10.65], [11.35, 11.1], [11.5, 11.25]];
        for _ in 0..2 {
            for (x, y, expected) in [(11, 10, true), (10, 11, false)] {
                let mut mask = Mask::default();
                mask.set(x, y, 1.);
                for depth in [0, 16] {
                    assert_eq!(
                        selected_segment(&line, depth, &mask, mask.bounds().unwrap()),
                        expected
                    );
                }
            }
            line.reverse();
        }
    }

    #[test]
    fn curved_stroke_uses_coverage_along_the_curve() {
        let arc = [[0.5, 0.5], [0.5, 16.5], [16.5, 16.5], [16.5, 0.5]];
        for (y, expected) in [(12, true), (0, false), (24, false)] {
            let mut mask = Mask::default();
            mask.set(8, y, 1. / 255.);
            assert_eq!(
                selected_segment(&arc, 16, &mask, mask.bounds().unwrap()),
                expected
            );
        }
    }
}
