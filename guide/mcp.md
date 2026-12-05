# Let AI Paint in sumi (MCP)

[简体中文](mcp.zh-CN.md)

`sumi-mcp.exe` is an MCP server that runs over standard input and output. Once an MCP-capable AI client (Claude Desktop, Claude Code, Codex, and others) connects to it, the AI can create canvases, paint strokes, manage layers, read and write files, and see the result of what it paints.

It has two modes:

- **Standalone mode** (no arguments): the server holds its own canvas (1024×1024, white, at startup). No window needs to be open.
- **Attach mode** (`--attach`): connects to a running sumi window and paints on the window's current document, so you can watch each stroke.

## Configuration

Replace the path below with the actual location of `sumi-mcp.exe`. For attach mode, add `"args": ["--attach"]`.

Claude Desktop's `claude_desktop_config.json`, or `.mcp.json` in a Claude Code project:

```json
{
  "mcpServers": {
    "sumi": {
      "command": "C:\\path\\to\\sumi-mcp.exe",
      "args": ["--attach"]
    }
  }
}
```

Codex's `~/.codex/config.toml`:

```toml
[mcp_servers.sumi]
command = 'C:\path\to\sumi-mcp.exe'
args = ["--attach"]
```

Instead of `--attach`, you can set the environment variable `SUMI_MCP_ATTACH` to `true` or `1` (the bundle's option does this). With any other value, or when it is not set, the server starts in standalone mode.

## Attach Mode

In the window, check **Others → Allow AI Connections (MCP)**. This option is off by default; while it is off, nothing listens for connections, and any connected clients are disconnected. When no window is listening, `--attach` exits with an error and does not fall back to a standalone canvas.

- The connection uses a Windows named pipe that only the current user on this machine can access; it uses no network port. Any program running under the same account can connect, and the tools have that account's file read and write permissions, so this is not a sandbox.
- Only one window per user can have connections enabled at a time. One window accepts at most 4 clients at once; a fifth client exits with an error.
- Calls from several clients are queued and run one at a time. Each client's undo, redo, and checkpoint restore stop in front of your steps and the steps of other clients that are still connected; after a client disconnects, the steps it left behind can be undone by others.
- While the AI is painting, the window is locked for editing, but you can still zoom and pan. Click "Stop" in the status bar or press Esc to keep the steps already completed; new calls are accepted again only after you click "Continue". Each batch of AI operations is a single step in the undo history, and `Ctrl+Alt+Z` / `Ctrl+Alt+Y` undo / redo a whole batch.
- `new_document`, `open_file`, and checkpoint restore open a new tab and leave the original document alone.
- Attach mode adds three window tools (`window_state`, `set_window_colors`, `set_window_swatches`). The scratch pad and the reference image are shared with the window; see the table below.

## Crash Recovery in Standalone Mode

In standalone mode every step is written to a journal on disk (`%LOCALAPPDATA%\sumi\history\mcp\`). After the process crashes or is forcibly terminated, when `document_info.recoverable` is greater than zero, call `recover_session` to list these canvases, then pass a `session_id` to continue painting; the undo history is restored along with the canvas.

## Tools

| Tool | What it does |
| --- | --- |
| `new_document` | Creates a blank canvas and returns the ID of its first layer; replaces the current canvas and cannot be undone. `.sai2` keeps layer numbers; when invalid or duplicate numbers are repaired, they are listed in `warnings` |
| `document_info` | Reads the canvas size, paper color, layer tree, selection bounds, and undo/redo state |
| `add_layer` | Creates a normal pixel layer at the given position |
| `add_folder` | Creates a normal or pass-through folder |
| `add_symmetry_ruler` | Creates and activates a symmetry ruler layer; you can set the center, angle (0 is the vertical axis), number of divisions, and axis symmetry |
| `set_symmetry_ruler` | Changes the parameters and pixel alignment of a given symmetry ruler |
| `add_perspective_ruler` | Creates and activates a 1-, 2-, or 3-point perspective ruler layer; you can set control points, axis detection, and vanishing point locks |
| `set_perspective_ruler` | Changes a perspective ruler's control points, pose, axis detection, or vanishing point locks |
| `add_perspective_grid` | Creates a 2- or 3-point perspective grid; you can set the base corners, number of divisions, and snap mode |
| `set_perspective_grid` | Changes a perspective grid's base corners, number of divisions, snap mode, or overall offset |
| `delete_layer` | Deletes a layer, or a folder and its contents |
| `set_layer` | Changes properties such as name, opacity, visibility, blending, clipping, locks, and selection source |
| `duplicate_layer` | Copies a layer or a whole folder to just above the original |
| `merge_layers` | Merges down, transfers down, merges visible layers, or flattens the image |
| `bucket_fill` | Fills an enclosed area by color or by transparency; supports gap closing, expansion, and a sample source |
| `place_image` | Places a file or a base64 PNG on a new layer at the given position |
| `pick_color` | Reads the displayed canvas color, or the color of a pixel on a given layer |
| `move_layer` | Changes layer order, or moves a layer into or out of a folder; use `to: "top"/"bottom"`, `above`, or `below` to specify the position |
| `group_layers` | Puts sibling layers, in their existing order, into a new folder |
| `ungroup` | Dissolves a folder and keeps the layers in it |
| `merge_folder` | Composites the visible content of a folder into one pixel layer |
| `layer_mask` | Adds, deletes, applies, inverts, enables, or disables a layer mask |
| `get_layer_mask` | Reads the mask as a grayscale PNG (white shows, black hides) along with its enabled state |
| `draw_stroke` | Draws one stroke with the given brush and a list of pressure points. By default it uses the active symmetry ruler; passing `symmetry` explicitly sets independent symmetry for this stroke |
| `fill_layer` | Fills a layer or the current selection with a color; can also fill a mask |
| `adjust_hue_saturation` | Adjusts the hue, saturation, and lightness of a pixel layer |
| `adjust_brightness_contrast` | Adjusts the brightness, contrast, and color intensity of a pixel layer |
| `gaussian_blur` | Applies a Gaussian blur to a pixel layer |
| `luminance_to_opacity` | Converts luminance to opacity, so a white background becomes transparent and dark lines stay |
| `list_assets` | Lists local assets, group members, and search folders. `shape` means blotmap shapes and `brush_shape` means picture brush tips |
| `create_asset_from_layer` | Makes an asset from a given layer or its selection; returns the name and BMP path |
| `set_layer_effect` | Sets a watercolor edge or color binarization effect, or removes the layer effect |
| `add_text` | Creates an editable text layer at the given position |
| `set_text` | Changes the text, font, size, color, bold/italic, vertical writing, or position |
| `list_fonts` | Lists the system fonts available to text layers |
| `get_text` | Reads a text layer's position, text runs, font properties, matrix, and bounds |
| `add_pen_layer` | Creates a linework layer for editable lines |
| `add_shape_layer` | Creates a shape layer for filled vector shapes |
| `add_figure` | Adds a rectangle, ellipse, or triangle to a shape layer |
| `pen_stroke` | Fits a list of pressure-sensitive stroke points into a pen path; supports the Normal, Ver.1, and Bezier modes |
| `pen_path` | Creates a pen curve or polyline from nodes; you can set pressure, sharp corners, and Bezier handles |
| `get_pen_paths` | Reads the paths, nodes, and bounds of a linework or shape layer in stacking order |
| `edit_pen_paths` | Deletes, erases with sampling across layers, moves, changes the style of, or replaces nodes; `action=pressure` edits independent pressure, and `action=geometry` duplicates, joins, or deforms paths and edits direction handles |
| `rasterize_layer` | Converts a linework, shape, or text layer into a normal pixel layer |
| `set_paper` | Sets or removes a layer's paper texture; can be applied to pen lines |
| `outline` | Adds an inside, centered, or outside stroke along the edge of the layer's opaque area |
| `gradient` | Draws a linear gradient on a pixel layer; it can fade to transparency, reverse, or use an S curve |
| `clear_layer` | Clears a layer or the selected part; on a mask it restores visibility |
| `select` | Creates a rectangle, polygon, wand, layer opacity, or whole-canvas selection |
| `modify_selection` | Deselects, inverts, expands, shrinks, or feathers the current selection |
| `get_selection` | Reads the selection bounds, optionally with a grayscale selection PNG |
| `move_pixels` | Moves a layer by whole pixels; on a pixel layer with a selection, only the selected part moves |
| `transform_layer` | Scales, rotates, translates, or transforms a layer by a matrix |
| `warp_layer` | Maps a pixel region to four corners for free deform or perspective deform |
| `grid_warp_layer` | Bends a pixel image by moving grid nodes |
| `flip_rotate_layer` | Flips a layer horizontally or vertically, or rotates it 90° |
| `change_canvas` | Flips, rotates, resizes, resamples, or crops by selection (`trim`); `set_print` changes DPI and display units while keeping pixels and selection. `resize` / `resample` accept `unit` (`pixels`, `inch`, `cm`, `mm`) and `dpi` |
| `apply_commands` | Runs a batch of `Command`s; by default the whole batch is one undo step (`undo: "each"` makes each command its own step), stops on the first error, can either keep the completed part or roll back the whole batch (`on_error: "rollback"`), and reports elapsed time |
| `undo` | Undoes the last change; `steps` undoes several steps at once |
| `redo` | Redoes the change just undone; `steps` redoes several steps at once |
| `scratch_paint` | Tries brushes and mixes colors on the scratch pad (a separate small canvas that is not part of the document or undo history); returns an image of the whole pad |
| `scratch_pick` | Picks a color from the scratch pad; in attach mode it shares the current page of the window's scratch pad with `scratch_paint`, using original image pixels as coordinates; both return `pad: [width, height]` |
| `window_state` | Attach mode only. Reads the foreground color, background color, current tool, and each tool's group, cell, ID, and full brush parameters; lists the current swatches, the reference image, and the scratch pad size |
| `set_window_colors` | Attach mode only. Sets the window colors with `foreground` and `background`, in the format `#rrggbb` |
| `set_window_swatches` | Attach mode only. Updates the current swatches with `cells: [{index, color}]`; `color: null` clears a cell; an out-of-range index rejects the whole batch |
| `preview_brush` | Tries 1–3 brushes side by side on a separate card. `background` sets the paper color (default white), and `brushes[].color` sets each brush's color. `bands` accepts 2–8 colors arranged left to right, laid down as color bands on the same layer under the four rows of strokes, so watercolor can pick up color from them. All colors are `"#rrggbb"`. If bands are omitted, only the third row gets blue and gold bands |
| `list_brush_presets` | Lists the built-in brush presets (flat color, impasto, soft blend, stipple, fine line, thin glaze) and your own saved presets, all with full parameters |
| `save_brush_preset` | Saves a tuned brush under a name (stored in a file, so it persists); omit brush to delete it |
| `preview_paper` | Shows one paper texture side by side at several strengths at 1:1, to help choose the strength for `set_paper` |
| `checkpoint` | In-process checkpoints that can be named, listed, restored, and deleted. When the canvas has changes, one is saved automatically every 5 minutes (auto-1, auto-2, and so on; 12 are kept). It uses the undo history when it can, and otherwise replaces the document with a copy. These checkpoints disappear when the process exits. |
| `recover_session` | Disk crash recovery for the standalone server. With no arguments, lists canvases that ended abnormally, with time, size, layers, journal step count, and a preview. Passing a `session_id` from the list replaces the current canvas and lets you keep painting, undo, or redo in the original session. The replacement cannot be undone. |
| `set_reference` | Sets a PNG / JPEG reference image for comparison and color picking. In attach mode, `path` also opens the reference image window, and `window` can use the image from an existing window |
| `compare_view` | Compares the painting with the reference image over the same canvas area at the same zoom: side by side, semi-transparent overlay, or the reference only |
| `get_canvas` | Returns the canvas as a PNG; it can be scaled, cropped to a region, or overlaid with a coordinate grid (for example `grid: 100` means one line every 100 canvas pixels, with x labeled on the top edge and y on the left edge, and the actual spacing is returned); `layers` shows only the given layers (without changing layer visibility) |
| `open_file` | Opens `.sai2` / `.psd` / `.psb`, replacing the current canvas; cannot be undone |
| `save_file` | Saves `.sai2` or exports `.psd` / `.psb` according to the extension. Only `.sai2` accepts `verify: true`, which reads the file back after writing and compares it; off by default |
| `export_png` | Exports the flattened canvas as a PNG at its original resolution |
| `export_bmp` | Exports a BMP, keeping the print resolution. A transparent canvas defaults to 32 bits and others to 24 bits; use `alpha` to set the bit depth |
| `export_tga` | Exports an uncompressed TGA; bit depth follows the `alpha` parameter, as with BMP |
| `export_jpeg` | Exports the flattened canvas as a JPEG with quality 1–100 (default 90) and chroma subsampling 4:4:4 (default) or 4:2:0 |

`save_file`'s `verification` checks, by layer ID, the count, names, hierarchy order, properties, and pixels within the canvas, including hidden layers and masks. `layers[].pixels` is each layer's raw pixels, with the children of a folder listed separately. `composite` is the composited image including the background and effects. Both give the maximum channel difference, the number of differing pixels, and the bounds `[x0,y0,x1,y1]` (right and bottom edges exclusive) for `native_15` (premultiplied RGBA, 0–32768) and `display_8` (straight RGBA as in a PNG, 0–255). `mismatched_layers` lists the ID of every layer where any difference was detected, including layers that differ by only 1 level. `within_1_native_level` means the metadata matches and the native channel difference of every layer, mask, and composite is ≤ 1. Native rounding in a single layer can accumulate when layers are composited. Display values are usually the same; when un-premultiplying or crossing a rounding boundary, go by the measured values. The current document and undo history are preserved during verification. If the write succeeds but the read-back fails, the reply keeps the saved path, and the reason is in `verification.error`.

Coordinates have their origin at the top-left corner of the canvas, in pixels. `draw_stroke`, `apply_commands`, `set_layer`, `fill_layer`, `bucket_fill`, `gradient`, `pen_stroke`, `pen_path`, `undo`, and `redo` accept `preview` (`"auto"` for the changed area plus its surroundings, `"full"` for the whole image, or `[x0, y0, x1, y1]`), which attaches the resulting image to the same reply so you do not need to call `get_canvas` again. `dry_run: true` on `apply_commands` only tries and keeps nothing: it returns the result (optionally with a preview image), then restores the document exactly as it was. Each batch has a number `batch`, and the reply of every tool that changes something includes `changed_area` (the changed bounds). Parameter units: proportion parameters inside a brush are 0–1 (divide the percentage shown in the interface by 100), while the strength of `set_paper` and scale values elsewhere are percentages; when a value is out of range, the error message says which unit is expected. `draw_stroke`, `fill_layer`, and `clear_layer` can use `target: "mask"` to work on the mask; `draw_stroke` can also use `target: "selection"` to draw or erase the selection. Pixel painting and filters respect the selection and the relevant layer locks; the Selection Pen ignores layer locks. Blur and smudge cannot be used on a mask, and scatter painted on a mask or selection degrades to round dots.

The layer list in `document_info` is expanded depth-first, with siblings ordered from bottom to top, and includes `id`, `parent`, `index`, `depth`, the layer type, and other information. Omitting `brush` or passing `{}` uses a 1 px black pencil. When `tool` is specified, any omitted brush parameters are taken from that tool's preset. For brushes of the basic group, the size, density, hardness, and pressure switches match the window's factory settings. Scatter brushes can use `scatter.shape` to specify the scatter pattern (`list_assets` lists the available patterns). Besides the bundled assets, the asset folders specified in the window settings are also read, and the `SUMI_SAI_ASSETS` environment variable can specify one more.
