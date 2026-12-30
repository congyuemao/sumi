use super::*;

/// SAI assets without the user's files: a striped brush texture and one
/// SAI tool file are written into the self-test folder, then listed,
/// painted with and imported.
pub(super) fn sai_assets(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let Some(dir) = std::env::var_os("SUMI_SELFTEST").map(std::path::PathBuf::from) else {
            check("SAI assets", false, "no self-test folder");
            return;
        };
        let root = dir.join("sai").join("settings");
        let tex = root.join("brushtex");
        let nrm = root.join("custool").join("nrm");
        std::fs::create_dir_all(&tex).ok();
        std::fs::create_dir_all(&nrm).ok();
        // black and white stripes, 8 px wide
        let gray: Vec<u8> = (0..256 * 256)
            .map(|i| if (i % 256) / 8 % 2 == 0 { 0 } else { 255 })
            .collect();
        let t = sumi_core::texture::Texture {
            width: 256,
            height: 256,
            gray,
        };
        std::fs::write(tex.join("条纹.bmp"), t.to_bmp()).ok();
        std::fs::write(
            nrm.join("1.saitdat"),
            "tidstr=S:pencil
name=U:条纹笔
cursize=I:300
curdens=I:100
wavno=I:4
texcat=I:2
texnam=U:条纹
texval=I:100
texscl=I:100
--EOF--
",
        )
        .ok();
        std::fs::write(
            nrm.join("_1.saitgrp"),
            "name=U:测试组
.
0=1
1=2
2=3
3=4
--EOF--
",
        )
        .ok();
        std::fs::write(
            nrm.join("_0.saitset"),
            "curgid=I:1
.
0=1
--EOF--
",
        )
        .ok();
        for (id, text) in [
            (2, "tidstr=S:selpen\nname=U:Selection\ncursize=I:170\ncurdens=I:75"),
            (3, "tidstr=S:bucket\nname=U:Bucket\nextmode=I:1\ncthres=I:42\nsrctype=I:1\nsandbag=I:3"),
            (4, "tidstr=S:gradation\nname=U:Gradient\nform=I:1\ncolm=I:1\nreversef=I:1\nscurvef=I:1"),
        ] {
            std::fs::write(nrm.join(format!("{id}.saitdat")), text).unwrap();
        }
        app.ui_cfg.sai_assets = vec![root.clone()];
        app.apply_asset_roots();
        {
            use sumi_core::texture::{self, Kind};
            let paper = root.join("papertex");
            std::fs::create_dir_all(&paper).unwrap();
            std::fs::write(paper.join("测试纸.bmp"), t.to_bmp()).unwrap();
            app.open_asset_manager();
            check("asset manager opens with the paper list", app.asset_manager.is_some()
                && sorted(&app.assets.paper) == with_builtin("papertex", &["测试纸"]) && app.assets.paper == texture::names(Kind::Paper),
                format!("SAI's paper plus sumi's built-in ones: {:?}", app.assets.paper));
            let source = dir.join("新增纸.bmp");
            std::fs::write(&source, t.to_bmp()).unwrap();
            let generation = texture::generation();
            let added = app.add_managed_asset(Kind::Paper, &source);
            check("asset manager adds an 8-bit BMP", added.as_ref().is_ok_and(|p| p == &paper.join("新增纸.bmp"))
                && app.assets.paper.contains(&"新增纸".into()) && texture::generation() > generation, format!("{added:?}"));
            check("asset manager refuses duplicate assets", app.add_managed_asset(Kind::Paper, &source).is_err(), "no overwrite");
            let mut invalid = t.to_bmp();
            invalid[28..30].copy_from_slice(&24u16.to_le_bytes());
            let bad = dir.join("invalid.bmp");
            std::fs::write(&bad, invalid).unwrap();
            check("asset manager refuses non-8-bit BMP", app.add_managed_asset(Kind::Paper, &bad).is_err()
                && !paper.join("invalid.bmp").exists(), "no invalid import");
            let loaded = texture::texture(Kind::Paper, "新增纸").is_some();
            let removed = app.delete_managed_asset(Kind::Paper, "新增纸");
            check("asset manager moves deleted assets into deleted", removed.as_ref().is_ok_and(|p| p.starts_with(root.join("deleted")) && p.is_file())
                && !paper.join("新增纸.bmp").exists() && !app.assets.paper.contains(&"新增纸".into()), format!("{removed:?}"));
            check("asset manager invalidates deleted texture cache", loaded && texture::texture(Kind::Paper, "新增纸").is_none(), "cached texture removed");
        }
        check(
            "SAI brush textures are listed from the asset folder",
            sorted(&app.assets.brushtex) == with_builtin("brushtex", &["条纹"]),
            format!("{:?}", app.assets.brushtex),
        );
        check(
            "sumi's built-in assets load next to SAI's",
            ["图画纸", "画布", "水彩1", "水彩2"].iter().all(|n| {
                sumi_core::texture::texture(sumi_core::texture::Kind::Paper, n).is_some()
            }) && !crate::app::assets::asset_label("水彩1").is_empty(),
            format!("{:?}", app.assets.paper),
        );
        let sets = app.extra_sets.len();
        let tools = app.custom_tools.len();
        let msg = app.import_tools_from(&dir.join("sai"));
        let imported = app.custom_tools.get(tools).cloned();
        check(
            "a SAI tool group imports as a new tool set",
            app.extra_sets.len() == sets + 1
                && app.custom_tools.len() == tools + 4
                && imported.as_ref().is_some_and(|c| {
                    c.name == "条纹笔"
                        && c.params
                            .texture
                            .as_ref()
                            .is_some_and(|t| t.name.as_deref() == Some("条纹"))
                }),
            format!(
                "{msg}; sets {sets}->{} tools {tools}->{} last {:?}",
                app.extra_sets.len(),
                app.custom_tools.len(),
                imported.as_ref().map(|c| (&c.name, &c.params.texture))
            ),
        );
        let again = app.import_tools_from(&dir.join("sai"));
        check(
            "importing the same SAI tools again adds nothing",
            app.extra_sets.len() == sets + 1 && app.custom_tools.len() == tools + 4,
            format!(
                "{again}; sets {} tools {}",
                app.extra_sets.len(),
                app.custom_tools.len()
            ),
        );
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("texture".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.select_custom(tools + 1);
        check(
            "imported selection pen selects its settings",
            app.tool.selection_pen() == Some(false) && app.brush().size == 17.0 && app.brush().density == 0.75,
            format!("{:?}", app.tool.selection_pen()),
        );
        app.select_custom(tools + 2);
        check(
            "imported bucket selects its settings",
            app.tool.canvas() == Some(CanvasTool::Bucket)
                && app.bucket.tolerance == 42 && app.bucket.marked && app.bucket.gap == 3,
            format!("{:?}", app.bucket),
        );
        app.select_custom(tools + 3);
        check(
            "imported gradient selects its settings",
            app.tool.canvas() == Some(CanvasTool::Gradient) && app.gradient.circular
                && app.gradient.to_transparent && app.gradient.reverse && app.gradient.s_curve,
            format!("{:?}", app.gradient),
        );
        app.select_custom(tools);
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("asset-manager.png"));
    s.push(Step::Do(|app| {
        app.asset_manager = None;
    }));
    pen_line(s, pos2(200.0, 500.0), pos2(500.0, 500.0), 1.0, 10);
    s.push(Step::Do(|app| {
        let a = |x| {
            layer_named(app.doc.editor.document(), "texture").map_or(-1.0, |l| l.pixel(x, 500)[3])
        };
        // stripes: x 256..263 black (paint removed), 264..271 white (kept)
        let (dark, light) = (a(259), a(267));
        check(
            "a brush texture takes paint away where it is dark",
            light > 0.9 && dark < 0.1,
            format!("on black {dark}, on white {light}"),
        );
        app.undo(); // stroke
        app.undo(); // layer
        // forget the self-test's tools and assets again
        // (the product's own path: it also moves the shown tab off that set)
        let sets = app.extra_sets.len();
        app.delete_tool_set(3 + sets);
        check(
            "deleting the imported tool set removes its tools",
            app.extra_sets.len() + 1 == sets && app.custom_tools.iter().all(|c| c.set < 3 + sets),
            format!("{} sets", app.extra_sets.len()),
        );
        app.forget_custom_tool();
        app.ui_cfg.sai_assets.clear();
        sumi_core::texture::set_roots(Vec::new());
        app.apply_asset_roots();
        check(
            "the asset steps leave no layer behind",
            layer_named(app.doc.editor.document(), "texture").is_none(),
            "",
        );
    }));
    s.push(Step::Wait);
}

/// Create both textures through the menu and name dialog, then apply them
/// to another layer using the paper and brush controls.
pub(super) fn layer_created_assets(s: &mut Vec<Step>) {
    use crate::app::{Act, Pending};
    use crate::ui::menu::Entry;

    const PAPER: &str = "自绘纸张";
    const BRUSH: &str = "自绘纹理";
    const GROUP: &str = "绘画测试组";

    struct Saved {
        doc: usize,
        pencil: sumi_core::BrushParams,
        tool: ToolKind,
        color: Color,
        stabilizer: sumi_core::stabilizer::Level,
        effects_open: bool,
        show_color: bool,
        transparent_paint: bool,
    }
    static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

    fn root() -> PathBuf {
        PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("sai/settings")
    }
    fn open(app: &mut App, ctx: &egui::Context, kind: AssetKind) {
        let action = app
            .menus()
            .into_iter()
            .filter(|menu| menu.title.starts_with("其他"))
            .flat_map(|menu| menu.entries)
            .find_map(|entry| match entry {
                Entry::Sub {
                    label,
                    enabled: true,
                    entries,
                } if label.contains("从当前图层制作素材") => {
                    entries.into_iter().find_map(|item| match item {
                        Entry::Item {
                            enabled: true,
                            action,
                            ..
                        } if action == Act::CreateAsset(kind) => Some(action),
                        _ => None,
                    })
                }
                _ => None,
            });
        check(
            "Other menu enables creation from the painted layer",
            action.is_some(),
            format!("{kind:?}"),
        );
        if let Some(action) = action {
            app.run_act(action, ctx);
        }
        check(
            "asset naming dialog opens",
            app.asset_creation.is_some(),
            format!("{kind:?}"),
        );
    }
    fn name_and_confirm(s: &mut Vec<Step>, name: &'static str) {
        s.push(Step::Wait);
        s.push(Step::UiClick("asset-creation-name"));
        keys(s, Key::A, Modifiers::COMMAND);
        s.push(Step::Events(vec![Event::Text(name.into())]));
        keys(s, Key::Enter, Modifiers::NONE);
    }
    fn written(app: &App, kind: AssetKind, name: &str) {
        let path = root().join(kind.folders()[0]).join(format!("{name}.bmp"));
        let bytes = std::fs::read(&path).unwrap_or_default();
        let decoded = texture::Texture::from_bmp(&bytes);
        check(
            "created texture is an 8-bit BMP with light and dark texels",
            bytes.get(28..30) == Some(&[8, 0])
                && decoded.is_some_and(|t| {
                    t.gray.iter().any(|&v| v < 32) && t.gray.iter().any(|&v| v > 223)
                }),
            path.display(),
        );
        check(
            "created texture is immediately in the application catalog",
            app.asset_creation.is_none()
                && app
                    .assets
                    .groups(kind)
                    .iter()
                    .any(|group| group.items.iter().any(|item| item == name)),
            name,
        );
    }
    fn pick(s: &mut Vec<Step>, kind: AssetKind, name: &'static str) {
        s.push(Step::AssetPick(kind, None));
        s.push(Step::Wait);
        s.push(Step::AssetPick(kind, Some(name)));
        s.push(Step::Wait);
    }
    fn target_stroke(s: &mut Vec<Step>) {
        pen_line(s, pos2(12.0, 128.0), pos2(244.0, 128.0), 1.0, 24);
    }

    s.push(Step::Do(|app| {
        *SAVED.lock().unwrap() = Some(Saved {
            doc: app.active,
            pencil: app.brush_for_mut(ToolKind::Pencil).clone(),
            tool: app.tool.brush(),
            color: app.color,
            stabilizer: app.stabilizer,
            effects_open: app.doc.layer_ui.effects_open,
            show_color: app.ui_cfg.show_color,
            transparent_paint: app.transparent_paint,
        });
        app.ui_cfg.sai_assets = vec![root()];
        app.apply_asset_roots();
        app.new_document(256, 256, true);
        app.set_brush_tool(ToolKind::Pencil);
        *app.brush_mut() = ToolKind::Pencil.preset();
        app.brush_mut().size = 20.0;
        app.color = Color::WHITE;
        app.stabilizer = sumi_core::stabilizer::Level::Plain(0);
        app.transparent_paint = false;
        app.doc.layer_ui.effects_open = true;
        app.ui_cfg.show_color = false;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    for x in [52.0, 164.0] {
        pen_line(s, pos2(x, 28.0), pos2(x, 228.0), 1.0, 20);
    }
    s.push(Step::Context(|app, ctx| open(app, ctx, AssetKind::Scatter)));
    s.push(Step::Wait);
    s.push(Step::UiClick("asset-scatter-argb"));
    name_and_confirm(s, "ARGB测试");
    s.push(Step::Do(|app| {
        check(
            "scatter ARGB closes without writing or registering a stamp",
            app.asset_creation.is_none()
                && !root().join("scatter/ARGB测试.bmp").exists()
                && texture::path(AssetKind::Scatter, "ARGB测试").is_none(),
            &app.status,
        );
    }));
    s.push(Step::Context(|app, ctx| open(app, ctx, AssetKind::Paper)));
    name_and_confirm(s, PAPER);
    s.push(Step::Context(|app, ctx| {
        written(app, AssetKind::Paper, PAPER);
        open(app, ctx, AssetKind::BrushTexture);
    }));
    name_and_confirm(s, BRUSH);
    s.push(Step::Do(|app| {
        let kind = AssetKind::BrushTexture;
        written(app, kind, BRUSH);
        let moved = texture::create_group(kind, GROUP)
            .and_then(|()| texture::move_to_group(kind, BRUSH, GROUP));
        check(
            "create and populate a native asset group",
            moved.is_ok(),
            format!("{moved:?}"),
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let kind = AssetKind::BrushTexture;
        let groups = app.assets.groups(kind);
        let picker = app.assets.picker(&["【无纹理】", "【图层纸张】"], &[(kind, "")]);
        let group_header = picker.index(kind, BRUSH)
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| picker.items.get(index));
        check(
            "brush picker refreshes the group and preserves the BMP path",
            groups.iter().any(|g| g.name == GROUP && g.items == [BRUSH])
                && matches!(group_header, Some(crate::ui::widgets::DropItem::Disabled(name)) if name == GROUP)
                && texture::path(kind, BRUSH)
                    == Some(root().join("brushtex").join(format!("{BRUSH}.bmp"))),
            format!("{groups:?}"),
        );
        let target = app.apply(Command::AddLayer {
            name: Some("asset target".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        });
        if let Some(Outcome::LayerAdded { layer }) = target {
            app.set_active(layer, false);
        }
        app.color = Color([116, 140, 164]);
    }));
    s.push(Step::Wait);
    target_stroke(s);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        let alpha = (24..232)
            .map(|x| layer.pixel(x, 128)[3])
            .fold(1.0, f32::min);
        stash("asset-plain-alpha", alpha);
        check(
            "plain reference stroke covers the destination layer",
            layer.props.name == "asset target" && alpha > 0.9,
            alpha,
        );
    }));
    pick(s, AssetKind::Paper, PAPER);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        let selected = layer.props.paper.as_ref().is_some_and(|p| p.name == PAPER);
        let line = [24, 128, 232, 129];
        let painted = app.doc.editor.document().render_region_rgba8(line);
        if selected {
            app.undo(); // remove paper while keeping the same painted pixels
        }
        let plain = app.doc.editor.document().render_region_rgba8(line);
        let changed = painted
            .as_chunks::<4>()
            .0
            .iter()
            .zip(plain.as_chunks::<4>().0)
            .filter(|(a, b)| a[..3].iter().zip(&b[..3]).any(|(x, y)| x.abs_diff(*y) > 3))
            .count();
        check(
            "selecting the created paper changes composited pixels",
            selected && changed > 8,
            format!("{changed} pixels"),
        );
        app.undo(); // erase the reference stroke for the identical brush input below
    }));
    pick(s, AssetKind::BrushTexture, BRUSH);
    s.push(Step::Do(|app| {
        let picked = app.brush_mut().texture.as_mut();
        check(
            "brush picker selects the asset under its group header",
            picked
                .as_ref()
                .is_some_and(|tx| tx.name.as_deref() == Some(BRUSH)),
            BRUSH,
        );
        if let Some(tx) = picked {
            tx.strength = 1.0;
        }
    }));
    target_stroke(s);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        let (min, max) = (24..232)
            .map(|x| layer.pixel(x, 128)[3])
            .fold((1.0f32, 0.0f32), |(min, max), a| (min.min(a), max.max(a)));
        check(
            "same stroke with the created brush texture changes deposited paint",
            layer.props.name == "asset target"
                && min + 0.25 < stashed("asset-plain-alpha")
                && max > 0.8,
            format!("alpha {min}..{max}"),
        );
        app.run_pending(Pending::CloseDoc);
        let saved = SAVED.lock().unwrap().take().unwrap();
        app.switch_doc(saved.doc);
        *app.brush_for_mut(ToolKind::Pencil) = saved.pencil;
        app.set_brush_tool(saved.tool);
        app.color = saved.color;
        app.stabilizer = saved.stabilizer;
        app.doc.layer_ui.effects_open = saved.effects_open;
        app.ui_cfg.show_color = saved.show_color;
        app.transparent_paint = saved.transparent_paint;
        app.ui_cfg.sai_assets.clear();
        texture::set_roots(Vec::new());
        app.apply_asset_roots();
    }));
    s.push(Step::Wait);
}

/// The binary pen from the 二值 tool set (no antialiasing) and the scatter
/// tool (falls back to round dabs without SAI's pictures). Undone after.
pub(super) fn brush_kinds(s: &mut Vec<Step>) {
    fn ka(app: &App, x: i32, y: i32) -> f32 {
        layer_named(app.doc.editor.document(), "kinds").map_or(-1.0, |l| l.pixel(x, y)[3])
    }
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("kinds".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.set_brush_tool(ToolKind::Binary);
        app.brush_mut().size = 7.0;
    }));
    pen_line(s, pos2(200.0, 300.0), pos2(600.0, 360.0), 1.0, 12);
    s.push(Step::Do(|app| {
        let mut soft = 0;
        let mut full = 0;
        for y in 280..380 {
            for x in 190..610 {
                let a = ka(app, x, y);
                if a > 0.99 {
                    full += 1;
                } else if a > 0.0 {
                    soft += 1;
                }
            }
        }
        check(
            "the binary pen paints without antialiasing",
            full > 500 && soft == 0,
            format!("{full} full pixels, {soft} partial"),
        );
        app.set_brush_tool(ToolKind::Scatter);
    }));
    pen_line(s, pos2(200.0, 600.0), pos2(700.0, 600.0), 1.0, 12);
    s.push(Step::Do(|app| {
        let painted = (150..750)
            .filter(|&x| (540..660).any(|y| ka(app, x, y) > 0.1))
            .count();
        check(
            "the scatter tool paints along the stroke",
            painted > 100 && app.doc.editor.undo_label() == Some("stroke"),
            format!("{painted} columns touched"),
        );
        app.undo();
        app.undo();
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
        check(
            "the brush-kind steps undo cleanly",
            layer_named(app.doc.editor.document(), "kinds").is_none(),
            "",
        );
    }));
    s.push(Step::Wait);
}

/// `names` from the test's SAI folder plus sumi's built-in assets of `folder`,
/// sorted the way the asset lists are.
fn with_builtin(folder: &str, names: &[&str]) -> Vec<String> {
    let mut all: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    for f in sumi_core::texture::builtin::files() {
        if f.folder == folder && f.name.ends_with(".bmp") {
            let name = f.name.trim_end_matches(".bmp").to_owned();
            if !all.contains(&name) {
                all.push(name);
            }
        }
    }
    all.sort();
    all
}

fn sorted(names: &[String]) -> Vec<String> {
    let mut v = names.to_vec();
    v.sort();
    v
}

/// 其他 → 关于 sumi: the version, the three license pages, OK closes it.
pub(super) fn about(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::About, ctx)
    }));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::Do(|app| {
        use crate::app::about::{Page, crate_count, page_lines};
        let open = app.about.as_ref().map(|d| d.page);
        check(
            "about window opens on sumi's license",
            open == Some(Page::License) && page_lines(Page::License)[0] == "MIT License",
            format!("{open:?}"),
        );
        check(
            "about window lists every compiled-in crate's license",
            crate_count() > 100 && page_lines(Page::Crates).len() > 1000,
            format!("{} crates", crate_count()),
        );
        if let Some(d) = app.about.as_mut() {
            d.page = Page::Crates;
        }
    }));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::Screenshot("about.png"));
    s.push(Step::DialogButton("sumi-about", 0));
    s.push(Step::Do(|app| {
        check("about window closes with OK", app.about.is_none(), "closed");
    }));
}

/// A panic anywhere leaves a crash log in the self-test's `logs` folder
/// with the profile folder replaced, and the next start is told about it.
pub(super) fn crash_log(s: &mut Vec<Step>) {
    s.push(Step::Do(|_| {
        use sumi_core::crashlog;
        let dir = crashlog::log_dir();
        let profile = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let joined = std::thread::Builder::new()
            .name("selftest-crash".into())
            .spawn(move || panic!(r"selftest crash log {profile}\Pictures\a.sai2"))
            .unwrap()
            .join();
        let log = crashlog::take_unreported(&dir);
        let text = log
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let profile = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        check(
            "a panic writes a crash log without the user's folder",
            joined.is_err()
                && dir.starts_with(std::env::var_os("SUMI_SELFTEST").unwrap())
                && text.contains(r"selftest crash log %USERPROFILE%\Pictures\a.sai2")
                && text.contains("thread: selftest-crash")
                && (profile.len() < 3 || !text.contains(&profile)),
            format!("{log:?}"),
        );
    }));
}

/// Renaming the open document's file in the file viewer keeps its
/// crash-recovery history linked to the new name.
pub(super) fn rename_keeps_history(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let dir = std::path::PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap())
            .join("rename-history");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("before.sai2");
        let new = dir.join("after.sai2");
        let saved = app.save_to(old.clone());
        std::fs::rename(&old, &new).unwrap();
        let mut after_save = None;
        app.viewer_path_changed(&old, Some(&new), &mut after_save);
        let sessions = sumi_format::history::list(&app.history_root);
        let live = sessions
            .iter()
            .find(|s| s.alive && s.file.as_deref() == Some(new.as_path()));
        check(
            "renaming the open file keeps its recovery history linked",
            saved && app.doc.file.as_deref() == Some(new.as_path()) && live.is_some(),
            format!(
                "saved {saved} file {:?} live {:?}",
                app.doc.file,
                live.map(|s| &s.dir)
            ),
        );
    }));
}
