//! Overflow report: in Chinese (the baseline), English
//! and the long test language (`i18n::set_pseudo`), show the main window and each dialog and
//! list the texts that had to be shrunk or cut, ran past their clip, or
//! overlap another text. Written to `overflow-<lang>.txt` next to a
//! screenshot per screen (`ovf-<lang>-<screen>.png`); counts are printed as
//! notes. Each language runs at 100 % and 150 % interface scale (every
//! scale with `SUMI_SELFTEST_SCALES=all`); for the real languages, text
//! past its clip, on other text or a control, or outside its window fails
//! the run (shrinking and "…" are the intended fallbacks).

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::app::filters::FilterKind;
use crate::app::{Act, ToolQuestion};
use crate::i18n::{self, Lang};
use crate::ui::paint::{self, Fitted};
use crate::ui::theme::UiScale;

type Opener = fn(&mut App, &egui::Context);

/// The screens, each opened from a clean main window.
const SCREENS: &[(&str, Opener)] = &[
    ("main", |_, _| {}),
    // the side panels in their longer states
    ("main-effects", |app, _| {
        app.doc.layer_ui.effects_open = true
    }),
    ("main-brush", |app, _| pick(app, &["画笔", "笔"])),
    ("main-watercolor", |app, _| pick(app, &["水彩笔", "水彩"])),
    ("main-blur", |app, _| pick(app, &["模糊"])),
    ("main-binary", |app, _| pick(app, &["二值笔"])),
    ("main-eraser", |app, _| pick(app, &["橡皮擦"])),
    ("settings-tablet", |app, _| settings(app, 0)),
    ("settings-keyboard", |app, _| settings(app, 1)),
    ("settings-history", |app, _| settings(app, 2)),
    ("settings-environment", |app, _| settings(app, 3)),
    ("settings-preferences", |app, _| settings(app, 4)),
    ("new-canvas", |app, ctx| app.run_act(Act::New, ctx)),
    ("image-size", |app, ctx| app.run_act(Act::ImageSize, ctx)),
    ("canvas-size", |app, ctx| app.run_act(Act::CanvasSize, ctx)),
    ("shortcut-keys", |app, ctx| {
        app.run_act(Act::KeysDialog, ctx)
    }),
    ("asset-manager", |app, ctx| {
        app.run_act(Act::AssetManager, ctx)
    }),
    ("about", |app, ctx| app.run_act(Act::About, ctx)),
    ("layer-property", |app, ctx| {
        app.run_act(Act::LayerProps, ctx)
    }),
    ("dilate", |app, ctx| {
        app.run_act(Act::GrowDialog(false), ctx)
    }),
    ("feather", |app, ctx| app.run_act(Act::FeatherDialog, ctx)),
    ("hue-saturation", |app, _| {
        app.open_filter(FilterKind::HueSaturation)
    }),
    ("brightness-contrast", |app, _| {
        app.open_filter(FilterKind::BrightnessContrast)
    }),
    ("gaussian-blur", |app, _| {
        app.open_filter(FilterKind::GaussianBlur)
    }),
    ("outline", |app, _| app.open_filter(FilterKind::Outline)),
    ("canvas-color", |app, ctx| {
        app.run_act(Act::EditCanvasColor, ctx)
    }),
    ("contract", |app, ctx| {
        app.run_act(Act::GrowDialog(true), ctx)
    }),
    ("canvas-preset", |app, ctx| {
        app.run_act(Act::New, ctx);
        app.edit_first_canvas_preset();
    }),
    ("jpeg-export", |app, _| {
        app.jpeg_export = Some((90, sumi_format::Subsampling::Yuv444))
    }),
    ("bitmap-export", |app, _| {
        app.bitmap_export = Some((sumi_format::BitmapFormat::Bmp, true))
    }),
    ("file-viewer-open", |app, ctx| {
        app.run_act(Act::OpenInViewer, ctx)
    }),
    ("file-viewer-save", |app, ctx| {
        app.run_act(Act::SaveInViewer, ctx)
    }),
    ("create-asset", |app, ctx| {
        app.run_act(
            Act::CreateAsset(sumi_core::texture::Kind::BrushTexture),
            ctx,
        )
    }),
    ("tool-properties", |app, _| app.open_tool_properties("铅笔")),
    ("record-tool", |app, _| {
        app.tool_question = Some(ToolQuestion::Record(app.tool_slot()))
    }),
    ("delete-tool-group", |app, _| {
        app.extra_sets.push("Aquarell".into());
        app.tool_question = Some(ToolQuestion::DeleteSet(3 + app.extra_sets.len()))
    }),
    ("foreground-color", |app, _| app.edit_foreground()),
    ("tab-rename", |app, _| {
        app.tool_ui.tab_rename = Some((0, "Basis".into()))
    }),
    ("inherit-wizard", |app, _| app.open_inherit_wizard()),
    ("unsaved", |app, _| {
        app.unsaved = Some(crate::app::Pending::CloseDoc)
    }),
    ("reopen", |app, _| {
        app.unsaved = Some(crate::app::Pending::Reopen(
            app.active,
            PathBuf::from(r"C:\Users\Example\Pictures\drawing.sai2"),
        ))
    }),
    ("recover", |app, ctx| app.run_act(Act::Recover, ctx)),
];

/// Selects the first raster tool with one of these names (the basic set
/// first) and opens its shape and texture sections.
fn pick(app: &mut App, names: &[&str]) {
    let found = |app: &App, basic: bool| {
        app.custom_tools.iter().position(|c| {
            c.pen.is_none() && (!basic || c.set == 0) && names.contains(&c.name.as_str())
        })
    };
    let i = found(app, true).or_else(|| found(app, false));
    check(
        "overflow screen finds its tool",
        i.is_some(),
        names.join("/"),
    );
    if let Some(i) = i {
        app.select_custom(i);
    }
    app.tool_ui.set_grain_open(true);
}

/// Whatever the screen left open, before the next one.
fn close_all(app: &mut App) {
    if app.doc.layer_ui.effects_open
        || SCREENS[SCREEN.load(Ordering::Relaxed)]
            .0
            .starts_with("main-")
    {
        app.doc.layer_ui.effects_open = false;
        app.tool_ui.set_grain_open(false);
        pick(app, &["铅笔"]);
        app.tool_ui.set_grain_open(false);
    }
    app.settings = None;
    app.new_doc = None;
    app.unsaved = None;
    app.jpeg_export = None;
    app.bitmap_export = None;
    if let Some(ToolQuestion::DeleteSet(set)) = app.tool_question.take() {
        app.delete_tool_set(set);
    }
    app.tool_ui.tab_rename = None;
    app.tool_ui.props = None;
    app.recover = None;
    app.asset_creation = None;
    SCREEN.fetch_add(1, Ordering::Relaxed);
}

fn settings(app: &mut App, page: usize) {
    app.open_settings();
    if let Some(d) = app.settings.as_mut() {
        d.page = page;
    }
}

/// The screen and language the steps are on (Step functions can't capture).
static SCREEN: AtomicUsize = AtomicUsize::new(0);
/// Which of MODES: Chinese first (the baseline: SAI's sizes fit it), then
/// the long test language and every other language.
static MODE: AtomicUsize = AtomicUsize::new(0);
const MODES: [&str; 14] = [
    "zh", "pseudo", "en", "zh-tw", "ja", "ko", "ru", "uk", "de", "fr", "es", "pt", "id", "vi",
];
static REPORT: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Findings that fail the run (real languages only): text past its clip,
/// on top of other text or a control, or outside its window.
static FAILS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Which (scale, language) run is next, and the interface scale to restore.
static RUN: AtomicUsize = AtomicUsize::new(0);
static SAVED_SCALE: Mutex<Option<UiScale>> = Mutex::new(None);

/// The interface scales to check: 100 % and 150 % (the common laptop
/// setting); `SUMI_SELFTEST_SCALES=all` for every scale, or a list such as
/// `100,125`.
fn scales() -> &'static [(UiScale, u32)] {
    static CHOSEN: std::sync::OnceLock<Vec<(UiScale, u32)>> = std::sync::OnceLock::new();
    CHOSEN.get_or_init(|| {
        const ALL: [(UiScale, u32); 4] = [
            (UiScale::P100, 100),
            (UiScale::P125, 125),
            (UiScale::P150, 150),
            (UiScale::P200, 200),
        ];
        let wanted = std::env::var("SUMI_SELFTEST_SCALES").unwrap_or_default();
        let picked: Vec<(UiScale, u32)> = if wanted == "all" {
            ALL.to_vec()
        } else {
            ALL.into_iter()
                .filter(|(_, pct)| wanted.split(',').any(|w| w.trim() == pct.to_string()))
                .collect()
        };
        if picked.is_empty() {
            vec![ALL[0], ALL[2]]
        } else {
            picked
        }
    })
}

/// Every (scale, language) run; `SUMI_SELFTEST_LANGS=ru,de` limits the
/// languages (for working on a layout).
fn runs() -> Vec<(usize, usize)> {
    let only = std::env::var("SUMI_SELFTEST_LANGS").ok();
    let wanted = |mode: &usize| {
        only.as_deref()
            .is_none_or(|o| o.split(',').any(|l| l.trim() == MODES[*mode]))
    };
    (0..scales().len())
        .flat_map(|sc| (0..MODES.len()).filter(wanted).map(move |mode| (sc, mode)))
        .collect()
}

fn percent() -> u32 {
    let run = RUN.load(Ordering::Relaxed).saturating_sub(1);
    runs().get(run).map_or(100, |&(sc, _)| scales()[sc].1)
}

fn lang_name() -> &'static str {
    MODES[MODE.load(Ordering::Relaxed)]
}

/// File names keep their old form at 100 %; other scales add the percent.
fn tag(lang: &str, pct: u32) -> String {
    if pct == 100 {
        lang.to_owned()
    } else {
        format!("{lang}-{pct}")
    }
}

pub(super) fn overflow(s: &mut Vec<Step>) {
    RUN.store(0, Ordering::Relaxed);
    s.push(Step::Do(|app| {
        if let Ok(mut saved) = SAVED_SCALE.lock() {
            *saved = Some(app.ui_cfg.scale);
        }
    }));
    for (sc, mode) in runs() {
        let tag = tag(MODES[mode], scales()[sc].1);
        s.push(Step::Do(start_next));
        // a new scale re-lays everything out
        s.extend((0..5).map(|_| Step::Wait));
        for (name, open) in SCREENS {
            s.push(Step::Context(*open));
            s.extend((0..6).map(|_| Step::Wait));
            s.push(Step::FrameCheck(analyse));
            // every screen at 100 %, the main window's states at the others
            // (`SUMI_SELFTEST_SHOTS=all`: every screen at every scale)
            let all_shots = std::env::var_os("SUMI_SELFTEST_SHOTS").is_some_and(|v| v == "all");
            if all_shots || scales()[sc].1 == 100 || name.starts_with("main") {
                let shot: &'static str = Box::leak(format!("ovf-{tag}-{name}.png").into());
                s.push(Step::Screenshot(shot));
            }
            s.push(Step::Wait);
            keys(s, Key::Escape, Modifiers::NONE);
            s.push(Step::Do(close_all));
            s.extend((0..2).map(|_| Step::Wait));
        }
        s.push(Step::Do(|_| finish()));
    }
    s.push(Step::Do(|app| {
        i18n::set_pseudo(false);
        i18n::set_lang(Lang::Zh);
        paint::record_texts(false);
        if let Some(scale) = SAVED_SCALE.lock().ok().and_then(|mut s| s.take()) {
            app.ui_cfg.scale = scale;
        }
    }));
    s.extend((0..5).map(|_| Step::Wait));
}

fn start_next(app: &mut App) {
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let Some(&(sc, mode)) = runs().get(run) else {
        return;
    };
    app.ui_cfg.scale = scales()[sc].0;
    start(mode);
}

fn start(mode: usize) {
    MODE.store(mode, Ordering::Relaxed);
    let code = MODES[mode];
    let lang = match code {
        "pseudo" => Lang::En,
        code => Lang::ALL
            .into_iter()
            .find(|l| l.code() == code)
            .unwrap_or(Lang::En),
    };
    i18n::set_lang(lang);
    i18n::set_pseudo(code == "pseudo");
    SCREEN.store(0, Ordering::Relaxed);
    paint::record_texts(true);
    if let Ok(mut r) = REPORT.lock() {
        r.clear();
    }
    if let Ok(mut f) = FAILS.lock() {
        f.clear();
    }
}

/// A text as egui painted it this frame (every text, not only the ones
/// sumi's helpers drew): its ink rect, clip and layer.
struct Shown {
    text: String,
    rect: egui::Rect,
    clip: egui::Rect,
    layer: egui::LayerId,
}

fn shown_texts(ctx: &egui::Context) -> Vec<Shown> {
    fn walk(shape: &egui::Shape, clip: egui::Rect, layer: egui::LayerId, out: &mut Vec<Shown>) {
        match shape {
            egui::Shape::Text(t) => {
                let text = t.galley.text();
                if !text.trim().is_empty() {
                    out.push(Shown {
                        text: text.to_owned(),
                        rect: t.visual_bounding_rect(),
                        clip,
                        layer,
                    });
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, layer, out)),
            _ => {}
        }
    }
    let layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    let mut out = Vec::new();
    ctx.graphics(|g| {
        for layer in layers {
            if let Some(list) = g.get(layer) {
                for c in list.all_entries() {
                    walk(&c.shape, c.clip_rect, layer, &mut out);
                }
            }
        }
    });
    out
}

fn analyse(app: &App, ctx: &egui::Context) {
    let screen = SCREENS[SCREEN.load(Ordering::Relaxed)].0;
    let all = paint::last_drawn();
    let boxes: Vec<&paint::Drawn> = all
        .iter()
        .filter(|d| d.is_box() && d.rect.is_positive())
        .collect();
    let fitted: Vec<paint::Drawn> = all
        .iter()
        .filter(|d| !d.is_box() && !d.text.trim().is_empty() && d.rect.is_positive())
        .cloned()
        .collect();
    let shown: Vec<Shown> = shown_texts(ctx)
        .into_iter()
        .filter(|t| t.rect.is_positive() && t.rect.intersects(t.clip))
        .collect();
    let dialogs = paint::last_dialogs();
    // where the dialog is, for cropping the screenshot when reviewing it
    if let (Some(f), Some(dir)) = (dialogs.last(), std::env::var_os("SUMI_SELFTEST")) {
        let r = f.outer;
        let _ = std::fs::write(
            PathBuf::from(dir).join(format!("ovf-{}-{screen}.rect", tag(lang_name(), percent()))),
            format!("{} {} {} {}", r.min.x, r.min.y, r.max.x, r.max.y),
        );
    }
    let mut lines = Vec::new();
    let (mut cut, mut shrunk, mut past, mut overlap, mut into, mut outside) = (0, 0, 0, 0, 0, 0);
    let mut tight = 0;
    // at least one letter's room between text and the window's border
    let letter = paint::text_width(ctx, "n", app.metrics.font);
    let at = |r: egui::Rect| {
        format!(
            "({:.0},{:.0} {:.0}×{:.0})",
            r.min.x,
            r.min.y,
            r.width(),
            r.height()
        )
    };
    for d in &fitted {
        match d.fitted {
            Fitted::Cut => {
                cut += 1;
                lines.push(format!("{screen}\tcut\t{}\t{}", d.text, at(d.rect)));
            }
            Fitted::Shrunk => {
                shrunk += 1;
                lines.push(format!("{screen}\tshrunk\t{}\t{}", d.text, at(d.rect)));
            }
            Fitted::No => {}
        }
    }
    for d in &shown {
        // cut off by its clip on the left or right, with no "…"
        if d.rect.min.x < d.clip.min.x - 1.0 || d.rect.max.x > d.clip.max.x + 1.0 {
            past += 1;
            lines.push(format!("{screen}\tpast clip\t{}\t{}", d.text, at(d.rect)));
        }
        // on a dialog: inside its panel (or its title bar), not on the border
        if let Some(f) = dialogs.iter().find(|f| f.layer == d.layer) {
            let area = if d.rect.center().y < f.content.min.y {
                egui::Rect::from_min_max(
                    egui::pos2(f.content.min.x, f.outer.min.y),
                    egui::pos2(f.content.max.x, f.content.min.y),
                )
            } else {
                f.content
            };
            let visible = d.rect.intersect(d.clip);
            if !area.expand(1.0).contains_rect(visible) {
                outside += 1;
                lines.push(format!(
                    "{screen}\toutside window\t{}\t{} window {}",
                    d.text,
                    at(d.rect),
                    at(area)
                ));
            } else if d.rect.center().y >= f.content.min.y
                && (visible.min.x < f.content.min.x + letter - 0.5
                    || visible.max.x > f.content.max.x - letter + 0.5)
            {
                tight += 1;
                lines.push(format!(
                    "{screen}\ttight to border\t{}\t{} window {}",
                    d.text,
                    at(d.rect),
                    at(area)
                ));
            }
        }
    }
    for (i, a) in shown.iter().enumerate() {
        for b in &shown[i + 1..] {
            // bold text is drawn twice, a pixel apart
            let twin = a.text == b.text && (a.rect.min - b.rect.min).length() <= 2.0;
            if a.layer != b.layer || twin {
                continue;
            }
            let hit = a.rect.intersect(b.rect);
            // only what is visible of both
            let hit = hit.intersect(a.clip).intersect(b.clip);
            if hit.width() > 2.0 && hit.height() > 3.0 {
                overlap += 1;
                lines.push(format!(
                    "{screen}\toverlap\t{} | {}\t{} {}",
                    a.text,
                    b.text,
                    at(a.rect),
                    at(b.rect)
                ));
            }
        }
    }
    // text partly inside a control box: a label running into the control
    // next to it, or a button's label spilling out of the button
    for t in &shown {
        for b in &boxes {
            if t.layer != b.layer {
                continue;
            }
            let hit = t.rect.intersect(b.rect).intersect(t.clip).intersect(b.clip);
            if hit.width() > 2.0
                && hit.height() > 3.0
                && !b.rect.expand(1.0).contains_rect(t.rect.intersect(t.clip))
            {
                into += 1;
                lines.push(format!(
                    "{screen}	into box	{}	{} box {}",
                    t.text,
                    at(t.rect),
                    at(b.rect)
                ));
                break;
            }
        }
    }
    eprintln!(
        "selftest: note overflow {} {screen}: {outside} outside window, {tight} tight to border, {cut} cut, {shrunk} shrunk, {past} past clip, {overlap} overlaps, {into} into boxes ({} texts)",
        tag(lang_name(), percent()),
        shown.len()
    );
    // shrinking and cutting with "…" are the intended fallbacks; anything
    // else is text the reader can't read (the long test language only reports)
    if lang_name() != "pseudo"
        && let Ok(mut f) = FAILS.lock()
    {
        for l in &lines {
            let kind = l.split('\t').nth(1).unwrap_or("");
            if !matches!(kind, "cut" | "shrunk") {
                // the main window is behind every dialog: list it once
                let entry = if l.starts_with("main\t") {
                    l.split_once('\t')
                        .map_or(l.clone(), |(_, rest)| rest.to_owned())
                } else {
                    l.clone()
                };
                if !f.contains(&entry) {
                    f.push(entry);
                }
            }
        }
    }
    if let Ok(mut r) = REPORT.lock() {
        r.extend(lines);
    }
}

fn finish() {
    let tag = tag(lang_name(), percent());
    if lang_name() != "pseudo" {
        let fails = FAILS.lock().map(|f| f.clone()).unwrap_or_default();
        check(
            &format!(
                "every text fits its place in {tag} (interface {}%)",
                percent()
            ),
            fails.is_empty(),
            fails
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(" / "),
        );
    }
    let Some(dir) = std::env::var_os("SUMI_SELFTEST") else {
        return;
    };
    let lines = REPORT.lock().map(|r| r.clone()).unwrap_or_default();
    let path = PathBuf::from(dir).join(format!("overflow-{tag}.txt"));
    let text = format!("screen\tkind\ttext\trect\n{}\n", lines.join("\n"));
    let _ = std::fs::write(&path, text);
    eprintln!(
        "selftest: note overflow {tag}: {} findings in {}",
        lines.len(),
        path.display()
    );
}
