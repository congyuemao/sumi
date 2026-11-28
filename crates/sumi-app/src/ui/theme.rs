//! SAI 2's colours and sizes, measured from screenshots of SAI 2
//! (2024-08-14, Chinese build) at 100 % and 150 % interface scale.
//!
//! The whole interface is laid out in physical pixels (egui's
//! `pixels_per_point` is pinned to 1). SAI does not scale everything
//! uniformly: text and control heights grow with the interface scale, but
//! 1-px lines, check boxes, shadows and icon bitmaps keep their size, and
//! splitter positions are stored in physical pixels. [`Metrics`] carries the
//! sizes for one scale.

use eframe::egui::Color32;

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Window frame and title bar.
pub const FRAME: Color32 = rgb(0x303030);
pub const FRAME_INACTIVE: Color32 = rgb(0xd0d0d0);
pub const TITLE_TEXT: Color32 = Color32::WHITE;
pub const CAPTION_BTN: Color32 = rgb(0x808080);
pub const CAPTION_BTN_INACTIVE: Color32 = rgb(0xc0c0c0);
pub const CAPTION_CLOSE: Color32 = rgb(0xc00040);

/// Panel background (menus, bars, panels).
pub const PANEL: Color32 = rgb(0xf8f8f8);
/// The grey around the canvas.
pub const CANVAS_OUTSIDE: Color32 = rgb(0xb0b0b0);
/// The canvas area with no document open (sumi always has one).
#[allow(dead_code)]
pub const CANVAS_EMPTY: Color32 = rgb(0xc0c0c0);
pub const SEPARATOR: Color32 = rgb(0xd0d0d0);
pub const TEXT: Color32 = Color32::BLACK;
pub const TEXT_DISABLED: Color32 = rgb(0xc0c0c0);

/// The menu-bar title of the open menu.
pub const BAR_HL_FILL: Color32 = rgb(0xd4ecff);
pub const BAR_HL_EDGE: Color32 = rgb(0x66b5ff);
pub const BAR_HL_INNER: Color32 = rgb(0xbfe4ff);

/// Menu pop-ups.
pub const MENU_EDGE: Color32 = rgb(0x606060);
pub const MENU_SEP: Color32 = rgb(0xc0c0c0);
pub const MENU_HL_FILL: Color32 = rgb(0xd4d4ff);
pub const MENU_HL_EDGE: Color32 = rgb(0x8080ff);
pub const MENU_HL_INNER: Color32 = rgb(0xc2c2ff);
pub const CHECK_EDGE: Color32 = rgb(0xbababa);
/// The drop shadow right of / below pop-ups, from the edge outwards.
pub const SHADOW_ALPHA: [u8; 5] = [112, 84, 43, 14, 3];

/// Selected items (view tab, list cells, toggle buttons).
pub const SEL_FILL: Color32 = rgb(0xdbdbff);
pub const SEL_EDGE: Color32 = rgb(0x8080ff);
pub const SEL_INNER: Color32 = rgb(0xcfcfff);

/// Sunken boxes (combo boxes, value bars, progress boxes).
pub const BOX_EDGE: Color32 = rgb(0xb1b1b1);
pub const BOX_FILL: Color32 = Color32::WHITE;

/// Dark buttons (quick bar, scroll bars that can scroll).
pub const DARK_EDGE: Color32 = rgb(0x707070);
pub const DARK_FILL: Color32 = rgb(0x969696);
pub const DARK_GLYPH: Color32 = rgb(0xfbfbfb);
/// The same buttons when disabled (scroll bars with nothing to scroll).
pub const OFF_EDGE: Color32 = rgb(0xc0c0c0);
pub const OFF_FILL: Color32 = rgb(0xd4d4d4);
pub const OFF_GLYPH: Color32 = rgb(0xdedede);
/// Flat light buttons.
pub const FLAT_EDGE: Color32 = rgb(0xe4e4e4);

pub const SCROLL_TRACK: Color32 = rgb(0xe8e8e8);
pub const SCROLL_TRACK_OFF: Color32 = rgb(0xf0f0f0);

/// Keyboard-focus frame of panels and the canvas.
pub const FOCUS: Color32 = rgb(0xde955f);
pub const FOCUS_IN1: Color32 = rgb(0xf8e4d9);
pub const FOCUS_IN2: Color32 = rgb(0xfaede5);

/// Status bar progress fills.
pub const MEMORY_BAR: Color32 = rgb(0x40e0a0);
pub const DISK_BAR: Color32 = rgb(0x40c0ff);
pub const GRIP_DOT: Color32 = rgb(0xa0a0a0);

/// The notice bubble.
pub const NOTICE_TEXT: Color32 = rgb(0xe00040);
pub const NOTICE_ICON: Color32 = rgb(0xeb0038);

/// Interface scale (窗口 → 用户界面缩放).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UiScale {
    #[default]
    Auto,
    P100,
    P125,
    P150,
    P200,
}

impl UiScale {
    /// The scale factor; `Auto` follows the monitor's DPI.
    pub fn factor(self, native_ppp: f32) -> f32 {
        match self {
            UiScale::Auto => [1.0, 1.25, 1.5, 2.0]
                .into_iter()
                .min_by(|a, b| (a - native_ppp).abs().total_cmp(&(b - native_ppp).abs()))
                .unwrap_or(1.0),
            UiScale::P100 => 1.0,
            UiScale::P125 => 1.25,
            UiScale::P150 => 1.5,
            UiScale::P200 => 2.0,
        }
    }
}

/// Sizes in physical pixels for one interface scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub scale: f32,
    /// Window border (left, right, bottom) and title bar.
    pub border: f32,
    pub title_h: f32,
    pub caption_btn: f32,
    pub caption_gap: f32,
    pub font: f32,
    pub font_small: f32,
    /// Menu bar height (without the 1-px line below it).
    pub menubar_h: f32,
    /// Extra width of a menu-bar title box around its text.
    pub menubar_pad: f32,
    pub menu_item_h: f32,
    pub menu_hl_h: f32,
    pub menu_sep_h: f32,
    /// Quick bar: height, control height, button widths.
    pub quick_h: f32,
    pub ctrl_h: f32,
    pub btn_w: f32,
    pub btn_sq: f32,
    pub status_h: f32,
    pub tabbar_h: f32,
    pub tab_w: f32,
    pub tab_h: f32,
    pub scroll_w: f32,
    /// Splitter grip length (its thickness is 3 at 100 %).
    pub grip_len: f32,
    /// Margin around panel columns and on each side of a splitter line.
    pub pad: f32,
    /// Panel controls: combo box and value-bar heights, check boxes.
    pub combo_h: f32,
    pub bar_h: f32,
    pub check: f32,
    /// Square buttons in panels (navigator, lock buttons).
    pub panel_btn: f32,
    /// Layer list: slot height (rows are 1 px apart), thumbnail, the eye
    /// and paint cells.
    pub layer_slot: f32,
    pub thumb: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub grip_thick: f32,
}

impl Metrics {
    /// Measured at 100 % and 150 %; 125 % and 200 % are interpolated /
    /// extrapolated from those two.
    pub fn new(scale: f32) -> Metrics {
        let t = (scale - 1.0) / 0.5;
        let v = |at100: f32, at150: f32| (at100 + (at150 - at100) * t).round();
        Metrics {
            scale,
            border: v(4.0, 6.0),
            title_h: v(24.0, 36.0),
            caption_btn: v(16.0, 24.0),
            caption_gap: v(3.0, 4.0),
            font: v(12.0, 18.0),
            font_small: v(10.0, 15.0),
            menubar_h: v(24.0, 34.0),
            menubar_pad: v(26.0, 39.0),
            menu_item_h: v(25.0, 35.0),
            menu_hl_h: v(21.0, 29.0),
            menu_sep_h: v(7.0, 10.0),
            quick_h: v(25.0, 36.0),
            ctrl_h: v(19.0, 30.0),
            btn_w: v(21.0, 35.0),
            btn_sq: v(19.0, 30.0),
            status_h: v(25.0, 36.0),
            tabbar_h: v(26.0, 38.0),
            tab_w: v(180.0, 270.0),
            tab_h: v(24.0, 36.0),
            scroll_w: v(15.0, 23.0),
            grip_len: v(16.0, 24.0),
            pad: v(3.0, 5.0),
            combo_h: v(19.0, 29.0),
            bar_h: v(17.0, 27.0),
            check: v(15.0, 23.0),
            panel_btn: v(19.0, 29.0),
            layer_slot: v(42.0, 62.0),
            thumb: v(32.0, 48.0),
            cell_w: v(19.0, 28.0),
            cell_h: v(16.0, 24.0),
            grip_thick: v(3.0, 4.0),
        }
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Metrics::new(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_scales_round_trip() {
        let m = Metrics::new(1.0);
        assert_eq!((m.title_h, m.menu_item_h, m.scroll_w), (24.0, 25.0, 15.0));
        let m = Metrics::new(1.5);
        assert_eq!((m.title_h, m.menu_item_h, m.scroll_w), (36.0, 35.0, 23.0));
        let m = Metrics::new(2.0);
        assert_eq!(m.title_h, 48.0);
    }

    #[test]
    fn auto_scale_picks_the_nearest_step() {
        assert_eq!(UiScale::Auto.factor(1.0), 1.0);
        assert_eq!(UiScale::Auto.factor(1.5), 1.5);
        assert_eq!(UiScale::Auto.factor(1.75), 1.5);
        assert_eq!(UiScale::Auto.factor(2.5), 2.0);
        assert_eq!(UiScale::P125.factor(2.0), 1.25);
    }
}
