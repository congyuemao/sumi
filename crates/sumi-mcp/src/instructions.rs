//! Instructions sent to connected painting agents.

pub(super) const RECOVERY: &str = "Standalone sessions journal document edits to disk automatically. document_info.recoverable counts interrupted sessions. Call recover_session without arguments to inspect them, then pass session_id to resume one with its undo history. Named checkpoint tool saves live in this process and disappear when it exits.";

/// Sent to agents when they connect: what the server does, then how to
/// draw a picture with it (agents otherwise tend to compute a whole picture
/// as one blind batch of coordinates, which wrecks proportion and perspective).
pub(super) const INSTRUCTIONS: &str = "\
sumi is a painting program. The server holds one canvas (1024x1024 white at start). \
Coordinates are canvas pixels from the top-left. Typical flow: document_info -> \
add_layer -> draw_stroke / apply_commands -> look at the result (pass preview \"auto\" to the \
drawing call to get the picture in the same reply, or call get_canvas). \
Every change can be undone with undo; a whole apply_commands call is one undo step (undo takes \
`steps` to go back further). select / modify_selection / get_selection manage \
the selection: while something is selected, painting only changes selected pixels and \
move_pixels / transform_layer / warp_layer / grid_warp_layer / flip_rotate_layer move only the \
selected part of a raster layer. move_pixels moves whole editable pen and shape layers; transform_layer can also take a list of vector nodes. change_canvas trims to selection, flips, rotates, resizes, extends or crops individual edges, resamples or edits print dpi and units. \
Layers form a tree: add_folder, move_layer (with parent), group_layers, ungroup and \
merge_folder organize it; layer_mask adds masks you paint on with target \"mask\". \
open_file / save_file read and write PaintTool SAI 2 (.sai2) files; export_png, export_jpeg, export_bmp and export_tga write flattened images.

HOW TO DRAW A PICTURE. You cannot see while you draw: every stroke is coordinates you choose \
in advance. Pictures computed in one go (a script, or one huge batch of guessed points) come out \
with broken proportions and contradictory perspective. Draw the way a painter does, in short \
look-and-correct loops:
1. Plan in words first: subject, pose, camera angle (eye level, which way each head turns), \
composition. Decide where the horizon and vanishing points are.
2. Construct on a sketch layer before any detail. Heads: a circle (cranium) with a vertical \
center line and a horizontal eye line curved to show the turn, plus the jaw. Bodies: simple \
boxes and cylinders for chest, pelvis and limbs, with joints marked. Scenes: horizon line and \
perspective lines to the vanishing points. Things on the same floor share one horizon.
3. Look (get_canvas with grid) and check the construction: proportions (heads per body \
height), symmetry, angles, whether every part turns the same way. Fix it now - it is cheap here \
and impossible to hide later.
4. Put features on the construction lines: both eyes on the eye line, nose and mouth on the \
center line; on a turned head the far eye and far cheek get narrower, the nose points the same \
way as the center line. Hands and arms attach at the shoulder and wrist joints you marked.
5. Draw in small steps, big to small: silhouette, then forms, then clean line art on a new layer \
over the sketch (lower the sketch opacity, hide it at the end; a pen layer from add_pen_layer keeps lines as editable curves - pen_path with tapered pressure, fix a line with edit_pen_paths instead of redrawing), then flat colors, then shading, \
then details. One apply_commands call = one part.
6. After every part, get_canvas with region around that part (and grid when placement matters). \
Say what is wrong compared with the plan, fix the biggest error first (undo or redraw), and only \
then move on. Look at the whole canvas again every few parts so local fixes don't break the whole.
7. A reference image is for reading structure - pose, angles, proportions, light direction. \
Do not trace it or convert its pixels into strokes unless the user asks for a copy.";
