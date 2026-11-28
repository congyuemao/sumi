# sumi User Guide

[简体中文](usage.zh-CN.md)

## Running sumi

Unzip the package and double-click `sumi.exe`. No installation is needed. It requires 64-bit Windows 10 or 11.

By default sumi renders with Direct3D 12. If the window does not open, set the environment variable `WGPU_BACKEND=gl` before launching to use OpenGL instead.

On first launch, if sumi finds PaintTool SAI settings, it asks whether to import SAI's tools and assets (they are only read; SAI's files are not modified). If none are found, sumi uses its bundled assets. You can import again later under Others → Options.

The interface language follows the system by default. You can change it under Others → Options → Preferences.

## Files

- Open and save `.sai2` (layers, masks, folders, linework, shapes, text, and rulers are all saved).
- Open SAI Ver.1 `.sai` files (read-only; save as `.sai2` after opening).
- Import and export PSD/PSB (8 bits per channel; linework, shape, and text layers are exported as pixels).
- Export PNG, JPEG, BMP, and TGA; open PNG, JPEG, BMP, and TGA.
- Open and save use the built-in file viewer by default (you can switch back to the system dialogs in the File menu or in Options). In the viewer, hold Ctrl or Shift to select several files and open them together.

## Keyboard Shortcuts

The default keys follow the habits of SAI 2 users. You can rebind, clear, or reset them under **Others → Shortcut Keys**. If you press a key that another action already uses, the conflict is shown first; press the same key again or click "Replace" to apply the change. `N` Pencil, `B` Air Brush, `V` Brush, `C` Water Color, `E` Eraser, `A` Selection Pen, `S` Selection Eraser.

| Action | Shortcut |
|---|---|
| Zoom / Pan | mouse wheel, `PageUp` / `PageDown` / middle button or Space+drag, arrow keys |
| Rotate view / Mirror view | `Shift+PageUp` / `Shift+PageDown`, `Alt+Space`+drag / `H` |
| Reset position / angle | `Home` / `Shift+Home` (`Alt+Space`+right-click also resets the angle) |
| Fit to window / 100% | `Ctrl+0` / `Ctrl+Alt+0` |
| Brush size / Density | `[` / `]`, `1`–`9` = 10–90%, `0` = 100% |
| Pick color | `Alt`+click or right-click with a brush tool (there is also an eyedropper tool, which can sample the merged image or the current layer) |
| Swap foreground and background colors / Transparency | `X` / `-` |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` (or `Ctrl+Shift+Z`) |
| New / Open / Save / Save As | `Ctrl+N` / `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` (asks first if there are unsaved changes) |
| Cut / Copy / Paste / New from clipboard | `Ctrl+X` / `Ctrl+C` / `Ctrl+V` / `Ctrl+B` (you can also drag a PNG into the window to add it as a new layer) |
| Fill / Clear | `Alt+Delete` / `Delete` |
| Merge down / Transfer down | `Ctrl+E` / `F` |
| Layer up / down / to top / to bottom | `Ctrl+[` / `Ctrl+]` / `Ctrl+Shift+[` / `Ctrl+Shift+]` |
| Select layer above / below | `Alt+[` / `Alt+]` |
| Hide panels / Full screen | `Tab` / `F11` or `Shift+Tab` |
| Next / previous view / close current view | `Ctrl+Tab` / `Ctrl+Shift+Tab` / `Ctrl+W` |
| Show ruler / Hue/Saturation | `Ctrl+R` / `Ctrl+U` |

Selection and transform:

| Action | Shortcut |
|---|---|
| Marquee / Lasso / Wand | `M` / `L` / `W` (the Move tool is in the tool panel; during normal painting, `Ctrl`+drag moves temporarily) |
| New selection / Add / Subtract / Intersect | drag / `Shift` / `Alt` / `Shift+Alt` |
| Lasso point by point | click to add points; double-click, press `Enter`, or click the start point to close; `Esc` to abandon |
| Select all / Deselect / Invert selection | `Ctrl+A` / `Ctrl+D` / `Ctrl+Shift+I` |
| Show / hide selection edges | `Ctrl+H` |
| Transform (press again = apply) | `Ctrl+T`; `Shift`+drag a corner to keep proportions, drag outside the box to rotate, `Ctrl`+drag a corner to deform freely; `Enter` or double-click to apply, `Esc` or `Ctrl+Z` to cancel |
| Move 1 px (`Shift` 10 px) | `Ctrl`+arrow keys |
| Clear (with a selection, only the selected part is cleared) | `Delete` |
| Layer up / down (passing an open folder moves into it; at the top / bottom of a folder moves out of it) | `Ctrl+[` / `Ctrl+]` |
| Select from layer opacity | `Ctrl`+click the layer (`Shift` / `Alt` combine as above) |
| Select several layers (for "Group Layers") | `Shift`+click the layers |

Layer panel: click the eye to toggle visibility; `Alt`+click the eye to show only that layer or restore. The right-click menu also offers visibility commands and marking an ancestor folder, and the related commands can be bound in Shortcut Keys. Click ▾ to collapse a folder. Drag a layer above or below another layer, or into a folder.
Click the mask square at the right of a layer to paint on the mask instead (the square gets an orange frame and the status bar shows "Editing: Layer Mask"); click the layer name to go back to painting on the layer.

## Crash Recovery and Edit History

History is on by default: every change is written immediately to a journal on disk (`%LOCALAPPDATA%\sumi\history\`), and a full snapshot is saved periodically in the background.

- After a crash or a forced shutdown, the next launch shows a recovery window that restores the canvas to the last change. Check "Recover All Undo History (Slower Replay from the Start)" to bring back the undo history as well.
- File → Recover Work… opens this window at any time. Canvases you closed with "Don't Save" can also be recovered here.
- When you reopen a `.sai2` that sumi saved, its undo history at the time of saving is restored automatically, as long as no other program has modified the file.
- Records with a file are kept for 30 days by default, and records that were never saved for 7 days; they are cleaned up automatically at startup. You can change this under Others → Options → History and Recovery, and you can mark a record as protected.
- Undo history uses up to 1 GiB of memory by default. Beyond that, the oldest steps are compressed and moved to disk, and are read back automatically when you undo to them.

## Pen Tablet

By default sumi reads pressure and the pen eraser through Windows Ink. If your lines have no width variation, first turn on "Use Windows Ink" in your tablet driver settings, then restart sumi. You can also switch to WinTab under Others → Options → Pen Tablet.

## Drawing with AI

See the [MCP guide](mcp.md).

## What sumi Writes to Your Computer

| Location | Contents |
| --- | --- |
| `%APPDATA%\sumi\` | Settings files such as interface layout, tool settings, and shortcut keys; delete it to return to defaults |
| `%APPDATA%\sumi\assets\` | Assets made from layers |
| `%LOCALAPPDATA%\sumi\history\` | Edit records, used for crash recovery and recovering history; cleaned up automatically |
| `%LOCALAPPDATA%\sumi\logs\` | Crash logs; only the latest 20 are kept |

sumi does not connect to the internet and does not collect any information.

## When Something Goes Wrong

After a crash, the status bar tells you the location of the crash log the next time you start sumi. When you report a problem, attach this file and the steps that led to it. The user name, computer name, and user directory in the log have already been replaced; you can open it and check before attaching it.

## Known Limitations

- Brush results are not guaranteed to be pixel-identical to other painting programs.
- Linework and shape layers can be moved, scaled, rotated, and flipped, but these operations ignore the selection, and free deform and grid warp are not available. Text layers must be rasterized before free transform.
- When you change the content or font of text, mixed styles are merged into one.
- PSD/PSB is 8 bits per channel; sumi's own blending modes can only be approximated when stored in PSD. Keep the `.sai2` original for important work.
- Only the `.sai` file layout that PaintTool SAI 2 can read is supported.
- View subwindows in restored mode (the menu bar's Restore button) render on the CPU only.
- Input method pre-edit text is drawn directly above the text and has not been tried with all Chinese input methods.
- Multiple legacy WinTab tablets connected at the same time are not supported.
