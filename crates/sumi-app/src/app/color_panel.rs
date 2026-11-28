//! The colour panel as in SAI 2: six toggle buttons (wheel, RGB sliders,
//! HSV/HSL sliders, mid-colour bars, swatches, scratchpad), then the parts
//! that are switched on, separated by 1-px lines.
//!
//! 100 % geometry from SAI: toggles 23×19, 25 apart, 3 px in and down; the
//! wheel 166 px across with a 17-px hue band and a 90-px square (86 inside).
//! The other parts were only captured at 150 %; their sizes are that ÷ 1.5.
//! Swatch actions and set selection adapt GrazySAI, crates/paint-app/src/{sai_ui,main}.rs,
//! commit 0dece6f (MIT, Copyright (c) 2026 grazyping). See THIRD-PARTY-NOTICES.md.

mod dialog;
mod layout;
mod picker;
mod scratchpad;
mod swatches;

use eframe::egui::{Rect, TextureHandle};
use sumi_core::Color;

use super::App;
use crate::ui::color as col;
use crate::ui::config::HsvMode;
use crate::ui::paint;

/// SAI 2 reads at most twelve history colours.
pub const HISTORY: usize = 12;

#[derive(Clone, Copy)]
struct SwatchDrag {
    set: usize,
    cell: usize,
}

#[derive(Default)]
pub struct ColorPanel {
    pub(super) grid_height: f32,
    pub(super) rename_swatch: Option<(usize, usize, String)>,
    /// Keep the selected coordinates even when they map to the same RGB colour.
    components: (f32, f32, f32),
    seen: Option<(HsvMode, Color)>,
    ring: Option<(usize, TextureHandle)>,
    sv: Option<((usize, i32, HsvMode), TextureHandle)>,
    toggles: Option<TextureHandle>,
    /// What a drag started on (so it keeps editing the same thing).
    drag: Option<Drag>,
    pub(super) dialog: Option<ColorDialog>,
}

#[derive(Clone, Copy)]
enum ColorTarget {
    Foreground,
    Background,
    Canvas,
}

/// As in SAI 2, the dialog edits a copy and applies the colour only on OK.
pub(super) struct ColorDialog {
    target: ColorTarget,
    original: Color,
    rgb: Color,
    components: [f32; 3],
    hex: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Ring,
    Square,
}

impl App {
    fn set_rgb(&mut self, c: [f32; 3]) {
        self.color = Color(col::to_u8(c));
        self.transparent_paint = false;
    }

    fn color_components(&mut self) -> (f32, f32, f32) {
        let mode = self.ui_cfg.hsv_mode;
        let key = (mode, self.color);
        if self.color_ui.seen != Some(key) {
            let (hue, saturation, value) = mode.components(self.color.to_f32());
            let hue = if saturation > 0.0 {
                hue
            } else {
                self.color_ui.components.0
            };
            self.color_ui.components = (hue, saturation, value);
            self.color_ui.seen = Some(key);
        }
        self.color_ui.components
    }

    fn set_color_components(&mut self, hue: f32, saturation: f32, value: f32) {
        let mode = self.ui_cfg.hsv_mode;
        self.set_rgb(mode.rgb(hue, saturation, value));
        self.color_ui.components = (hue, saturation, value);
        self.color_ui.seen = Some((mode, self.color));
    }
}

trait RoundPx {
    fn round_px(self) -> Rect;
}

impl RoundPx for Rect {
    fn round_px(self) -> Rect {
        paint::snap(self)
    }
}
