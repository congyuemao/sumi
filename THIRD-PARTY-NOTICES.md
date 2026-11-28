# Third-party notices

sumi includes code adapted from the projects below. Each ported file says
in its header which file and commit it came from.

## GrazySAI

- Source: https://github.com/grazyping/GrazySAI (commit `0dece6ff075471c662c1aaf62d67ff750df37fc9`)
- Used in:
  - Interface languages: the layout of `crates/sumi-app/src/i18n/` (source
    text as keys, one translation file per language, English fallback) from
    `paint-app/src/i18n.rs`; the set of languages; translations in
    `crates/sumi-app/src/i18n/lang/*.txt` and default layer and folder names
    in `crates/sumi-core/src/names.rs` taken from `paint-app/lang/*.txt`
  - `crates/sumi-core/src/blend.rs` (blend modes and the SAI reference test values)
  - `crates/sumi-app/src/app/file_viewer/filesystem.rs` (directory listing,
    filtering and sorting from `paint-app/src/file_viewer.rs`)
  - `crates/sumi-app/src/app/file_viewer/thumbnails.rs` (background thumbnail
    loading from `paint-app/src/file_viewer.rs` and `paint-formats/src/preview.rs`)
  - `crates/sumi-format/src/thumbnail.rs` (SAI2 preview reading from
    `paint-formats/src/preview.rs`)
  - `crates/sumi-format/src/lib.rs`, `container.rs`, `pixels.rs`, `read.rs`,
    `write.rs`, `jssf.rs` (`.sai2` reading and writing, from `sai2.rs`,
    `sai2_pixels.rs`, `sai2_doc.rs`, `sai2_write.rs`, `jssf.rs` and the format
    notes in `docs/03-sai2-format.md`, `docs/26-layer-masks.md`)
  - `crates/sumi-format/src/tests.rs`, `crates/sumi-format/tests/sai2.rs`
    (mask encoder from `sai2_write.rs`; tests adapted from `sai2_write.rs`,
    `jssf.rs` and `tests/robustness.rs`); the `encode_mpix` mask encoder and
    the folder / mask layout in `write.rs` and `read.rs` (from
    `sai2_write.rs` `encode_mpix`, `flatten_tree`, `layer_record`, `save` and
    `sai2_doc.rs` `build`, `read_mask`)
  - `crates/sumi-core/src/layer.rs`, `document.rs`, `command/tree.rs`,
    `command/ops.rs` (layer tree, layer masks and compositing: `Layer`
    `children` / `pass_through` / `LayerMask` from `paint-core/src/layer.rs`;
    `render_group`, `layer_source`, `layer_content`, `touches`,
    `move_layer_to`, `new_mask`, `apply_mask`, `mask_stroke_preview`,
    `mask_as_color` / `color_as_mask` and the mask handling of the canvas
    operations from `paint-core/src/document.rs` and `canvas_ops.rs`; the
    mask brush target from `paint-app/src/main.rs`)
  - `crates/sumi-core/src/brush.rs`, `dab.rs`, `mix.rs`, `stroke.rs` (brush
    engine and paint mixing, from `paint-core/src/brush.rs`, `dab.rs`,
    `mix.rs`, `stroke.rs`, the live-stroke logic of `document.rs` and
    `layer.rs`, and the tool presets in `paint-brush/src/lib.rs`)
  - `crates/sumi-core/src/stabilizer.rs` (from `paint-core/src/stabilizer.rs`)
  - `crates/sumi-gpu/src/composite.wgsl` (the per-channel blend functions in
    WGSL, from `paint-app/src/gpu_composite.rs`)
  - `crates/sumi-core/src/resample.rs` (from `paint-core/src/resample.rs`)
  - `crates/sumi-core/src/geometry.rs`, `selection.rs`, `selection/tests.rs`,
    `transform.rs`, `transform/tests.rs`, `gridwarp.rs`, `canvas_ops.rs`
    (from `paint-core/src/vector.rs`, `selection.rs`, `gridwarp.rs`,
    `canvas_ops.rs`, parts of `document.rs`, and `tests/core.rs`)
  - `crates/sumi-app/src/xform.rs` (the transform frame — source rectangle,
    local edges, angle and shift, free-deform quad, grid, handle
    hit-testing and dragging — from `paint-app/src/main.rs` `struct
    Transform`, `Transform::{matrix, world, local, handles, drag_to,
    contains, corners}`, `begin_transform`, `update_transform`)
  - `crates/sumi-app/src/selecting.rs` (selection drag: rectangle snapped to
    whole pixels, click without a drag deselects, from `paint-app/src/main.rs`
    `SelDrag` and its handling)

```
MIT License

Copyright (c) 2026 grazyping

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
