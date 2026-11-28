//! Small drawing helpers for brush settings.

use crate::ui::icons::{Icon, Icons};
use crate::ui::paint::{self, px};
use eframe::egui::{self, Color32, Id, Rect, Sense, Ui};

/// The five edge-hardness shapes (black, 9 px tall, 13 wide at the base).
pub(super) fn hardness_icon(p: &egui::Painter, rect: Rect, i: usize) {
    let base = rect.max.y - 3.0;
    let cx = rect.center().x.floor();
    for row in 0..9 {
        let y = base - row as f32;
        let f = row as f32 / 8.0;
        let half: f32 = match i {
            0 => 6.0 * (1.0 - f).powf(2.2),
            1 => 6.0 * (1.0 - f * f).sqrt(),
            2 => 6.0 - 3.0 * f,
            3 => 5.0,
            _ => 6.0,
        };
        let h = half.round();
        if h >= 0.0 {
            px(p, cx - h, y, 2.0 * h + 1.0, 1.0, Color32::BLACK);
        }
    }
}

/// The 笔压 toggle: a small sunken box with a pencil, pressed when on.
pub(super) fn pressure_toggle(ui: &mut Ui, icons: &Icons, rect: Rect, on: bool, id: Id) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    let style = if on { paint::SELECTED } else { paint::SUNKEN };
    paint::sai_box(ui.painter(), rect, &style);
    icons.draw_in(ui.painter(), Icon::Pressure, rect, Color32::WHITE);
    resp.clicked()
}
