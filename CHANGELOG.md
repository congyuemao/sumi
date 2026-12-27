# Changelog

[简体中文](CHANGELOG.zh-CN.md)

Versions before 1.0.0 were the author's own test builds and were not published.

## 1.2.0 (2026-12-27)

- **Your work is safer**
  - Crash recovery was tested by interrupting it at every point: journals cut or damaged at any place, snapshots that are missing or ahead, and the real program killed again and again. What can be read is recovered up to the last readable step, and the window says when later steps are missing. Before, several kinds of damage gave only an error or an older picture.
  - Recovery no longer fails after more than 200 undos, after undoing to before the recording began, or when a snapshot was taken in the middle of a slider drag.
  - A damaged byte in the undo file on disk is reported instead of being undone into the picture.
  - Reopening a file brings back its undo history only if it is exactly the file that was saved. A file replaced by another program with the same size and date could be shown with the old picture.
  - Cleaning up old recovery data deletes only folders that sumi made, and each one completely or not at all.
  - An unreadable entry in the settings, tools or shortcuts costs only itself. Before, one unknown value could reset everything, and a file that was locked while sumi started was replaced by the defaults. The original is kept as a `.broken` copy, and the status bar says so.
  - When an AI client opens or exports a Photoshop file, Save asks where to save. It used to write a sumi document over that file, and an export counted as saved work.
  - After an AI call ended unexpectedly, closing asks about unsaved work.
  - Files are written to the disk before they replace the previous version, so a power cut right after saving cannot leave an empty file.
  - Reopening a file always shows what was saved. When replaying the recorded session would give something else, for example because the file was saved by another version of sumi, the file is shown without its undo history.
  - Two tabs can no longer use the same file. When a picture is saved over a file that is open in another tab, that tab counts as unsaved and asks for a name; it used to overwrite the new file without a word.
  - After a crash with several pictures open, the recovery window stays until each of them is recovered or put off. It used to close after the first.
  - Closing the tab of a file that was moved to the recycle bin in the file viewer asks about saving.
  - Ctrl+S while typing on the canvas finishes the text and saves. It used to do nothing.

- **Fixes**
  - The window no longer stands still while another program keeps every processor core busy: threads that sumi is waiting for now get a fair share.
  - Dragging a pen line, a node or a pressure mark keeps one copy of the pixels under it for undo, not one for every movement. A few seconds could take gigabytes.
  - Photoshop files whose layer data is padded to four bytes open. Photoshop files with more than 8190 layers or folders deeper than ten levels are refused with a reason. They used to open and then could not be saved.
  - Damaged files give an error that names the layer instead of ending the program, and small files made to use much memory are refused.
  - Moving by zero no longer thins the edge of a soft selection. The mask of an empty layer follows a transform. Two perspective grids can no longer be active after copying a layer. The canvas is refreshed after rasterizing a layer with paper texture.
  - Opening files with a second start works while the first sumi is closing or does not respond. A folder with unusual file names can no longer stop the file viewer. Right-clicking a file outside a multiple selection selects it, so Open opens the file that is shown.
  - A stylus position far outside the canvas cannot hang a stroke.
  - Three layer rules changed, so some existing pictures look different. Paper texture now shows on pen, shape and text layers, and rasterizing such a layer keeps its look; it used to appear only after rasterizing. The mask of a pass-through folder now takes effect; it used to be ignored. Clipping layers above a pass-through folder show as ordinary layers, and a hidden one no longer changes the picture.
  - A pen, shape or text layer copied to a larger canvas shows completely at once, not only up to the edge of the canvas it came from.
  - Pen and shape layers can be transformed on canvases of any size. Lines spanning a very large area used to be refused.
  - PNG files can be exported to network and virtual drives that do not support flushing.

- **Interface languages**
  - Indonesian and Vietnamese are new. Both were translated with AI and have not been reviewed by native speakers yet.
  - In English, the note about a shortcut that moved puts quotes around every name, not all but the first.
  - In Japanese, English and most other languages, labels in the Change Canvas Size dialog no longer touch the frame on the left.

- **Everyday work**
  - Deleting a layer selects the one below it, or else the one above or the folder around it. It used to jump to the topmost layer.
  - While a gradient, a click-by-click lasso, a curve or a polyline is unfinished, Undo drops the gradient or takes back one point. It used to undo the finished step before it.
  - Each drag of the opacity, paper or layer effect sliders is an undo step of its own; two drags in a row used to be undone together. The layer made for a first shape is one step with that shape, and so are removing the selection and pasting.
  - Copy, cut, save and export first apply a free transform or gradient that is waiting on the canvas, so the result is what you see.
  - The bucket, fill, clear, the shape tool and brushes no longer change a hidden layer, or one in a hidden or locked folder, and say why. A layer locked against editing cannot be deleted. Two layers cannot be merged while one of them is hidden; its paint used to appear in the picture.
  - A message shows again when its cause comes again. Painting on a locked layer a second time used to do nothing visible.
  - Pasting into a smaller canvas puts the picture in the middle of the view instead of making an empty layer.
  - The previous and next layer keys follow the order of the layer panel and pass over layers in closed folders.
  - Exporting a PNG suggests the canvas's own name instead of always `sumi.png`. Exports refuse a name with another format's extension, so a flat picture cannot replace your `.sai2` file.
  - Undo right after opening a PNG or JPEG no longer removes the picture. Dropping several files on the window no longer loses some of them.
  - Text layers and ordinary folders can have a paper texture in the window, and pen, shape and text layers can use the two-tone effect.
  - Layer and file names in Vietnamese, Thai, Hebrew and Arabic are shown.
  - A grid warp no longer clears the layer mask outside the grid. Turning a pen or shape layer by 90° turns it around its own lines, whatever is selected.
  - Text too large and too long to be opened again is refused when it is entered. It used to come back blank.
  - After erasing with the eraser end of the pen, a tool picked by hand stays; the next stroke with the tip used to switch back to the old one. On pen layers the eraser end always erases.
  - A tool of your own comes back when you return from a pen layer to a raster layer, and the other way round.
  - The pen layer's tools and the gradient keep their settings when sumi is closed. A custom bucket or gradient no longer changes the settings of the basic one.
  - Deleting a tool or a tool group and resetting a tool ask first.
  - Choosing a SAI asset folder keeps your own materials available. They used to disappear from the lists and from the layers using them. If you chose a folder with an earlier version, choose it once more.
  - Copied tools keep their whole name, factory tools keep their identity when they are moved, and the tool properties show the shortcut you have set.
  - Bristle materials can be added, and pictures a brush cannot use are refused with a reason.
  - Pasting takes what was copied last. After copying a file or text in another program, an older copy from sumi used to be pasted.
  - A file name may contain dots: `Sketch 1.5` is saved as `Sketch 1.5.sai2`.
  - Transforming a layer needs its painting lock open, and a folder with a locked layer in it cannot be merged. Luminance to Opacity is refused while the opacity is locked; it used to paint the layer black.
  - Holding Alt and pressing a letter while picking a color no longer opens a menu and leaves the drag stuck. An unfinished lasso in another tab no longer catches brush strokes.
  - On a touch screen, putting down a second finger to zoom takes back the line the first one began.
  - The angle of the view reads from −180° to 180°, so one step to the left shows −15° and not 345°.
  - Files dropped on the window during an AI call or an open dialog are opened afterwards.

- **AI clients (MCP)**
  - Every request is answered: also one over 16 MiB, one that meets an error inside sumi, and one with a preview area outside the canvas, which is now refused before anything changes.
  - Calls sent together run in the order they were sent. A cancelled call, or one whose client has left, stops between commands. More than eight waiting calls are no longer refused.
  - Strokes, figures and transforms that lead millions of pixels away are refused at once. They used to keep the server busy for hours.
  - `get_canvas` reports the scale across and down, `save_file` says when paint outside the canvas is not in the file, and undoing a batch reports how far it came if a step cannot be read.
  - Saved brush presets are shared safely between several servers.
  - `get_canvas` and `compare_view` limited to some layers keep layers that are hidden in a listed folder hidden, and show a clipping layer listed without its base instead of an empty picture. The `overlay` comparison is no longer dark on a transparent canvas.
  - `edit_pen_paths` without `paths` is an error instead of a success that changed nothing. A Windows line break in text is one line break.
  - A call is refused while the user types text on the canvas. It used to end the text, and the next letters ran as shortcuts.
  - The locks that protect a layer in the window also hold for AI clients: transforming a layer locked against painting, and deleting or merging away one locked against editing, are refused.
  - A grid warp over a huge area is refused. It could end the program.
  - `open_file` on a file that is open in another tab opens a copy without a file of its own.

- **Faster**
  - Selections: the outline of a large solid selection is found about 14 times as fast, a scattered one much faster still. Painting inside a selection takes about half the time, the magic wand with gap closing about a third. Transforms of a selected part start almost at once on large layers.
  - Adding, deleting or moving a layer refreshes only what the layer touches. A new empty layer refreshes nothing.
  - While painting, the navigator and zoomed-out views share the canvas's work instead of compositing the same tiles again, and after a stroke only its tiles are refreshed.
  - The window rests during AI calls and while a polygon selection waits for its next corner.
  - Starting sumi and opening a file wait far less for the search through old recovery data. The saving grows with the number of kept sessions.
  - Saving a .sai2 file with large empty or flat areas is many times as fast; densely painted pictures gain a little. Photoshop files open about three times as fast and export about a quarter faster. Pasting and opening BMP and TGA pictures are faster too.

## 1.1.2 (2026-12-19)

- **Rendering stability**
  - Limit queued window frames on Windows software DirectX 12 adapters to prevent runaway memory use during continuous redraws.
  - Split large previews into smaller submissions on software adapters to avoid timeouts. Each tile still runs its complete layer stack in the original order.

- **Default brushes**
  - Retuned the Basic pencil, airbrush, brush, watercolor and marker, and all five Artistic brushes. Watercolor now deposits pigment through light pressure instead of alternating between paint and blur around half pressure. The marker has a chisel tip, oils use a filbert, and graphite, gouache and chalk have distinct grain and coverage.
  - Added four original textures and two tips. Only saved brushes that still match their factory settings are upgraded. Existing stroke replay, older assets and Ver.1 tools keep their original settings.

- **Faster**
  - Move, transform and gradient previews reuse unchanged tiles. Layers with water fringe still refresh neighboring pixels.
  - Zoomed-out views and the navigator update only affected parts of an ongoing preview. Panning within the same tile grid reuses full-resolution textures.
  - Temporary undo records preserve shared pixel buffers. Recovery snapshots compress each shared buffer once and keep the existing file layout.
  - Blur avoids rewriting uniform regions. Blur and watercolor skip unused edges of intermediate images. On AVX2 CPUs, blur and smudge can blend all four channels together.
  - Fine strokes reuse coverage data for consecutive dabs in the same tile. The opacity solver evaluates both samples in one pass with the same rounding order.
  - Reuse scratch space while blurring, smudging and painting with watercolor. Large flat fills share identical tiles until they are edited.
  - Native saves reuse composited tiles from the thumbnail within a fixed memory budget. Opening a .sai2 file can also share matching solid tiles, including partially filled ones.
  - Native 256 × 256 brush textures and blot maps share a single sample across a stroke. On AVX2 CPUs, the marker blends only the winning color.
  - Lifting the pen no longer paints the whole stroke a second time: the pixels drawn while the pen moved are kept as they are. A long stroke with a large brush used to make the canvas pause for up to about a tenth of a second when the pen lifted, longer with watercolor and blending tools. The result is the same to the bit.
  - Layer masks are no longer copied each time the document is copied, which happens many times a second while an AI call paints, and when recovery or undo takes a copy. Inverting the selection or a mask no longer copies it first.
  - Exporting images wider than 8192 pixels no longer composites part of the picture twice.
  - With GPU display, moving, transforming and gradient drags copy less pixel data each frame.
  - Recovery snapshots are written straight into their file, with less memory and copying.

## 1.1.1 (2026-12-06)

- **Fixes**
  - Crash recovery keeps what it can read. When a line of the recovery records is damaged (for example after a power cut), the steps before it are recovered; such a session used to be missing from the recovery list. Damaged sessions are marked in the list and are not removed by automatic cleanup. Recovering one leaves its records as they are and continues in new ones. Quick recovery starts from the latest checkpoint (one is written every few minutes), so damage before it loses nothing.
  - The recovery records are written to disk before they replace the previous copy, so a power cut cannot leave an empty one. If the starting copy of a session or the note of a save cannot be written, the status bar now says so; it used to fail silently.
  - When an AI call that asked to undo everything on failure (`on_error: "rollback"`) fails partway, the steps you could redo before the call are kept. They used to be lost. Pressing Stop no longer interrupts such a rollback halfway, and the reply keeps the error that caused it.
  - If the worker running an AI call ends unexpectedly, the window leaves the running state and says so, instead of staying busy.
  - Undo history kept on disk no longer grows for the whole session: the space of steps that left the history, or came back into memory, is reused, and the file shrinks when its end is free.
  - When undo history waits to be written faster than the disk can take it, sumi waits for the disk instead of letting memory grow past the budget.
- **Faster**: while an AI call paints, and when it finishes, the canvas redraws only the tiles that changed instead of the whole picture (with CPU display, the default, and with GPU display).

## 1.1.0 (2026-12-05)

- **`SUMI_MCP_ATTACH`**: setting this environment variable to `true` or `1` starts `sumi-mcp.exe` in attach mode, the same as `--attach`.
- **One sumi at a time**: opening a file while sumi is running (a double-click in Explorer, "Open with", or dropping files onto `sumi.exe`) opens it in the running sumi, which comes to the front, instead of starting a second sumi. Starting sumi again with no file brings the running one to the front.
- **Straight line button**: the last button on the quick bar (the one with a "\") switches straight line mode on and off, the same as the "Switch to Straight Line Mode" shortcut. It used to do nothing.
- **Resizable tool panel**: drag the bar under the tool grid to show more or fewer rows of tools (at least one). With Window → Show Brush Size List on Upper Side, the size list has the same bar. Both heights are kept.
- **Version information**: `sumi.exe` and `sumi-mcp.exe` now carry a product name, version and copyright, shown under Properties → Details.
- **Fixes**
  - The tool-set tabs above the tool panel (Basic, Binary, Ver.1, Artistic and imported groups) now switch when clicked. A click used to do nothing; only the right-click menu worked.
  - The vectorize options of the pen tools (Create Pressure CPs, Tolerance on Screen, Anti-Hook) sit one row apart instead of far apart.
  - Long check box and radio labels in other interface languages no longer reach under the control next to them, where a click on the end of the label went to that control (perspective grid options, Anti-Hook, the eraser's crossing sources). Such labels wrap or are cut with "…".
  - The release zip separates folder names with `/`, as the zip format requires. Some unzip tools other than Windows Explorer used to create files with backslashes in their names.

## 1.0.0 (2026-11-29)

- **Interface languages**: Simplified Chinese, Traditional Chinese (Taiwan), English, Japanese, Korean, Russian, Ukrainian, German, French, Spanish and Portuguese (Brazil). The default follows the system; change it in Others → Options → Preferences.
- **Bundled materials**: an original set of paper textures, brush textures, brush shapes and scatter patterns. Every brush feature works on a computer without PaintTool SAI.
- **First run**: when PaintTool SAI's settings are found, you can import its tools and materials; otherwise sumi starts with its bundled materials and asks nothing.
- **About window** (Others → About sumi): version, license, and the full license texts of all third-party components.
- **Crash logs**: a crash writes where it happened to `%LOCALAPPDATA%\sumi\logs`, and the next start tells you where the file is, so it can go into a bug report. User name, computer name and user folder are replaced in the log; sumi never goes online.
- **SAI Ver.1 pen layers**: opening a `.sai` file converts its pen layers into editable pen layers (they used to be skipped).
- **Views**: views in the main window can be "restored" into child windows you can move and resize; clicking the current view's tab hides it; tabs can be dragged to reorder and closed from a right-click menu; dragging a layer onto another view's tab copies it into that document. Floating views are listed in the view bar too.
- **File viewer**: hold Ctrl or Shift to open several files at once; `.sai`, `.psd` and `.psb` files show thumbnails.
- **AI connections**: up to 4 AI clients can connect to one window at the same time; one client's undo never steps past another client's work.
- **Speed**: layer compositing works in row strips, so opening, toggling visibility, undoing, and moving or rotating layers on large canvases is much faster. Brushes are 2–20 times faster, most of all at large sizes (blur, smudge, binary and pixel pens, pencil, airbrush, eraser, watercolor, bristle). Saving is about 3.5 times faster and opening about 1.4 times; pen layers redraw over 10 times faster; magic wand, grow/shrink selection, transform, canvas resampling and 90° rotation are 3–13 times faster. Start-up no longer reads all system fonts. Results are unchanged pixel for pixel.
- **GPU display**: "Auto" now compares what a whole frame costs (uploading CPU tiles to the screen included) instead of the compositing alone, and no longer lets a slow first GPU frame decide; on computers with a fast graphics card it now uses the GPU where that is faster. Switching to the GPU uploads the layers over several frames while the CPU picture stays on screen, instead of pausing on one frame (about 140 ms for a 16-layer painting). CPU tiles are updated in place rather than replaced every frame.
- **Fixes**
  - Files given on the command line open: double-clicking a `.sai2` set to open with sumi, "Open with", or dropping files onto `sumi.exe` used to start with an empty canvas.
  - When two windows "save as" the same new file name at the same time, the second save no longer overwrites the first.
  - After a rename in the file viewer, recovery records still find the renamed file.
  - Tools from the same source are no longer imported twice.
  - Opening several already-open, modified files at once asks about reloading each in turn instead of one prompt replacing the other.
  - On Windows, folder paths that differ only in letter case count as the same folder.
  - Perspective rulers snap in the right direction when a vanishing point is at infinity.
- Some icons were redrawn and some help texts rewritten.

## 0.7.2 (2026-11-23)

Fixes only.

- Saving: several cases where sumi wrote a file it could not open again (too many layers, very long layer names, a very large single layer, "save as" of files with special layers) are now caught before saving, and the original file is kept. Saving no longer fails for file names close to 255 characters.
- PSD: the part of a folder mask outside the canvas is kept; canvas and resolution units are saved and read back.
- Recovery records: cleanup no longer deletes sessions linked to a saved file.
- File viewer: Ctrl+S after renaming or deleting an open picture no longer writes to the old path; holding Enter no longer confirms overwrites repeatedly; fixes for switching folders and jumping from the location bar.
- Shortcut settings: holding a key no longer confirms taking it from another action; "show conflicts only" no longer edits hidden rows.
- Fixes for tools, view tools, text font fallback, scatter brushes with symmetry rulers, dropped tablet packets, and AI connections.

## 0.7.1 (2026-11-23)

- Shortcut settings detect conflicts: a key that is already taken is marked first and only replaced on confirmation; you can show only conflicting entries; one action can have several keys.
- The tool panel's "Rotate view" and "Hand" work; right-click resets the angle or the position. The zoom tool's right-click returns to the original view.
- File → Close closes every view of the document.
- Shrink selection can apply at the canvas border. Scatter brushes without a picture have a hardness setting. Vectorizing can remove line tails.
- The CPU allocation setting applies to all parallel work; background work runs at lower priority.
- Importing settings can read `settings2.ssd`.

## 0.7.0 (2026-11-23)

- View → New View: several views of one document in the main window, each with its own zoom, rotation and flip.
- Built-in file viewer: folder tree, favorites, thumbnails, detail list, sorting and filtering, new folder, rename, delete to the Recycle Bin. The system dialogs remain available.
- Opens SAI Ver.1 `.sai` files (read only; save as `.sai2`).
- PSD/PSB: folder masks, locks, paper background, resolution and more blend modes are saved and read back.
- Canvases up to 100000 pixels per side.
- Brushes: "keep opacity" for mixing brushes, "sharp bleed" for blot tips, stabilizer modes, Ver.1-style tapering; bristle, picture tips and scatter can follow the pen's rotation.
- Tablets: legacy WinTab interface, pen/mouse mode, movement speed.
- Custom tools on shape layers. Text outlines can snap to pixels. Recovery records have three protection levels. Selectable CPU allocation.
- The first start can import PaintTool SAI's tools and materials.
- An AI connected to the window shares the scratch pad, reference images, tool panel, foreground color and swatches with you.

## 0.6.0 (2026-11-23)

- While painting, moving, transforming, drawing gradients, previewing filters or changing opacity, the layers that do not change are composited once and cached.
- Transform (Ctrl+T) is computed in the background, so dragging and releasing never stall the window; dragging is smoother when zoomed out.
- GPU display supports folders, masks, clipping, every blend mode, layer effects and paper; "Auto" compares CPU and GPU while you work.
- 30 fixes, including transforms of widely spread layers that could fill memory, several cases where the canvas did not refresh, and leftover gradients.

## 0.5.1 (2026-11-20)

- Symmetry ruler layers: 1–20 divisions, mirror axis, Ctrl-drag to move the center, Alt-drag to rotate, temporary disable; symmetric copies on pen and shape layers can be turned into separate lines.
- Pen layers: the pressure tool edits width and density separately and single pressure points; copy, join and macro-deform paths; transform pen and shape layers with the transform box; select anchors with a selection.
- Canvas size can extend or crop each side; editable size presets for new canvases; layer effect colors; cursor coordinates.
- Opens BMP and TGA; JPEG saving previews compression and offers chroma subsampling choices.
- Brushes: curve interpolation; the pixel tool can pick colors with their alpha.
- Create materials from the current layer; material groups; recovery records can be protected and inspected.
- MCP: verify after save, symmetry rulers, materials from layers, canvas extension and more.
- 26 fixes.

## 0.5.0 (2026-11-19)

- Full perspective grid editing: red axis and depth, rotation, moving and scaling by cells, switching surfaces, fixed vanishing points.
- Perspective ruler layers (one, two and three point), saved in `.sai2`.
- Complete brush settings: picture tips and scatter, bristles, texture inversion, dry brush, smudge coloring, a test stroke preview; tool preferences (sharpening, density boost, separate pressure response for each property).
- Color panel: hex input, V-HSV, several swatch sets, color names, scratch pad, canvas background color.
- Custom tool shortcuts, per-tool stabilizer, tool links; anti-aliasing for the magic wand and bucket; square and from-center selection boxes.
- Crop the canvas to the selection; image and canvas size in physical units with print DPI.
- Gaussian blur radius up to 1000 with background preview. Export JPEG, BMP and TGA. Vertical punctuation uses vertical glyphs.
- MCP: the standalone server records every step to disk and can recover after a crash, undo history included; new export and perspective ruler tools.

## 0.4.7 (2026-11-19)

- MCP: larger side-by-side comparisons; clearer messages for opening files and test strokes.

## 0.4.6 (2026-11-18)

- Selection → Feather Selection (sumi): a soft selection edge, so later fills, blurs and color changes fade out at the edge.

## 0.4.5 (2026-11-18)

- Canvases with text or perspective grid layers can be flipped, rotated, resized and resampled; single text and grid layers can be flipped and rotated.
- Text: mixed fonts and sizes edit correctly; style changes apply to the selected characters; vertical text; the font's own bold and italic faces.
- Perspective grids start as a square in the middle of the view; only one grid is active at a time.
- Elliptical selection box; Gaussian blur can sample outside the selection; "recall" on a tool that was never recorded restores its factory settings.

## 0.4.4 (2026-11-18)

- Type text directly on the canvas: arrow keys, selection, copy and paste, line breaks; one edit is one undo step.
- Two- and three-point perspective grids that strokes snap to.
- Record and recall tool settings.
- With a selection, Gaussian blur uses only the selected pixels.

## 0.4.3 (2026-11-17)

- Paint in floating views. Large brushes are faster.
- WinTab tablet input and GPU display as options.
- An AI can connect to the running window and paint while you watch; you can stop it at any time and undo a whole batch.
- Unusual files are checked for size and counts before reading, instead of using unbounded memory.

## 0.4.2 (2026-11-16)

- Scratch pad: try strokes, mix and pick colors with the current tool.
- Floating reference image window: zoom, flip, grayscale, stay on top, pick colors.
- Opens and accepts dropped JPEG files.
- MCP: preview images, batch undo, checkpoints, reference comparisons, test stroke cards and brush presets.

## 0.4.1 (2026-11-16)

- The bucket and magic wand can sample pen, shape and text layers. Bristle brushes with mixing no longer leave bead-like marks. Some brushes are faster.

## 0.4.0 (2026-11-16)

- Several canvases at once in tabs; recent files; floating reference views.
- Text tool; shape tools (rectangle, ellipse, triangle) and shape layers.
- Pen layers support Bézier curves and symmetry.
- Ver.1 and art-media tool sets; imported tools include selection pen and eraser, bucket and gradient.
- Solo a layer, mark layer groups; material and tool manager; settings window.

## 0.3.0 (2026-11-16)

- Going back and forth within one stroke builds up color.
- New brush types: binary pen, pixel, binary eraser, scatter, effect pen, bristles. Brush shapes, textures and layer paper textures.
- Pen layers: editable vector lines with pen, correction fluid, line edit, recolor, path edit, pressure, curve and polyline tools.
- Rulers and symmetry; layer effects (paper texture, watercolor edge, color binarization); outline, luminance to opacity, rasterize.
- Shortcut settings; tool set management; PSD/PSB import and export.
- Smoother painting with many layers.

## 0.2.1 (2026-11-15)

- MCP: canvas views can show a region and a grid.

## 0.2.0 (2026-11-15)

First usable version.

- Pencil, airbrush, brush, watercolor, marker, eraser, blur and smudge (pressure, stabilizer, color mixing), color picker, bucket, gradient.
- Layers, folders, clipping, layer masks, locks, 32 blend modes, merging.
- Selection tools; move, transform, free transform, mesh warp.
- Hue/saturation, brightness/contrast, Gaussian blur.
- Flip, rotate and resize the canvas; zoom, rotate and mirror the view.
- Open and save `.sai2`, export PNG; recovery after a crash.
- Built-in MCP server so an AI can paint in sumi.
