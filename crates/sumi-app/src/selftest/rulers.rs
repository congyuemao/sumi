use super::*;

/// The ruler (Ctrl+R; strokes land on its line), the line symmetry ruler,
/// and 描边 through its dialog. Everything is undone at the end.
pub(super) struct GridTestSaved {
    grid: sumi_core::persgrid::PerspectiveGrid,
    brush: sumi_core::BrushParams,
    stabilizer: sumi_core::stabilizer::Level,
    color: Color,
    original_doc: usize,
    original_state: u64,
}

pub(super) static GRID_TEST: Mutex<Option<GridTestSaved>> = Mutex::new(None);

pub(super) fn test_grid(app: &App) -> Option<&sumi_core::persgrid::PerspectiveGrid> {
    app.doc
        .editor
        .document()
        .walk()
        .into_iter()
        .find_map(|l| l.grid.as_deref())
}

/// Inspect actual raster coverage, including antialiased edge pixels.
pub(super) fn grid_stroke_check(app: &App, constrained: bool, knots: bool) {
    use sumi_core::persgrid::project;
    let Some(g) = test_grid(app) else {
        check("grid stroke fixture exists", false, &app.status);
        return;
    };
    let (a, b) = ([200.0, 210.0], [280.0, 230.0]);
    let line = g.lock_line(a, b).unwrap();
    let raster = &app.doc.editor.document().layers[0];
    let mut count = 0;
    let mut worst = 0.0_f64;
    let mut raw_worst = 0.0_f64;
    let start = g.snap_knot(a).unwrap();
    let end = g.snap_knot(project(line, b)).unwrap();
    let mut outside_knots = 0;
    for y in 0..400 {
        for x in 0..400 {
            if raster.pixel(x, y)[3] <= 0.0 {
                continue;
            }
            count += 1;
            let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
            let q = project(line, p);
            worst = worst.max((q[0] - p[0]).hypot(q[1] - p[1]));
            let raw = project((a, b), p);
            raw_worst = raw_worst.max((raw[0] - p[0]).hypot(raw[1] - p[1]));
            if p[0] < start[0].min(end[0]) - 1.5 || p[0] > start[0].max(end[0]) + 1.5 {
                outside_knots += 1;
            }
        }
    }
    check(
        if constrained {
            "grid stroke pixels stay within 1.5px of locked axis"
        } else {
            "disabled grid leaves stroke on raw diagonal"
        },
        count > 40
            && if constrained {
                worst <= 1.5
            } else {
                worst > 5.0 && raw_worst <= 1.5
            },
        format!("pixels={count} axis_distance={worst:.3} raw_distance={raw_worst:.3}"),
    );
    if knots {
        check(
            "knot stroke stays between snapped endpoints",
            outside_knots == 0,
            format!("start={start:?} end={end:?} outside={outside_knots}"),
        );
    }
}

// Plan the actual pointer events from the new grid in this particular view.
pub(super) fn grid_box_steps(app: &App) -> Vec<Step> {
    use sumi_core::persgrid::{Axis, PerspectiveGrid};
    let mut s = Vec::new();
    let Some(g) = app
        .doc
        .editor
        .document()
        .layer(app.doc.active_layer)
        .ok()
        .and_then(|l| l.grid.as_deref())
        .filter(|g| g.points == 3)
    else {
        check("three-point gesture fixture", false, &app.status);
        return s;
    };
    let screen_point = |p: [f64; 2]| pos2(p[0] as f32, p[1] as f32);
    let uv = |u, v| g.to_canvas(g.map([u, v]).unwrap());
    let ctrl = Modifiers::COMMAND;
    let alt = Modifiers::ALT;
    fn gesture(
        s: &mut Vec<Step>,
        name: &'static str,
        a: Pos2,
        b: Pos2,
        m: Modifiers,
        expected: PerspectiveGrid,
    ) {
        s.push(Step::Do(|app| {
            stash("box-before", app.doc.editor.state_id() as f32)
        }));
        drag(s, a, b, m, 5);
        s.push(Step::GridGeometry(name, Box::new(expected)));
        keys(s, Key::Z, Modifiers::COMMAND);
        s.push(Step::Do(|app| {
            check(
                "one undo restores the pre-drag history state",
                app.doc.editor.state_id() as f32 == stashed("box-before"),
                app.doc.editor.state_id(),
            )
        }));
    }
    let start = g.to_canvas(g.red);
    let red = uv(1.42, -0.30);
    let box_grid = g.moved_red(start, red).unwrap();
    gesture(
        &mut s,
        "Ctrl red handle moves the vanishing point",
        screen_point(start),
        screen_point(red),
        ctrl,
        box_grid.clone(),
    );
    keys(&mut s, Key::Y, ctrl);
    s.push(Step::Do(|app| {
        let Some(g) = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .ok()
            .and_then(|l| l.grid.as_deref())
        else {
            check("four red edges converge", false, &app.status);
            return;
        };
        let far = g.opposite();
        let ok = far.is_some_and(|q| {
            let toward = g.to_canvas(g.red);
            g.corners.iter().zip(q).all(|(&p, b)| {
                let p = g.to_canvas(p);
                let b = g.to_canvas(b);
                let foot = sumi_core::persgrid::project((p, b), toward);
                (foot[0] - toward[0]).hypot(foot[1] - toward[1]) < 0.01
            }) && g
                .center()
                .is_some_and(|c| (g.red[0] - c[0]).hypot(g.red[1] - c[1]) > 10.)
        });
        check(
            "off-center far face and four converging red edges",
            ok,
            &app.status,
        );
    }));
    // Shape the front plane with real input for the screenshot. Clear the
    // transient undo notice so both the anchor and the red VP are visible.
    s.push(Step::Do(|app| app.zoom_to(0.9)));
    drag(
        &mut s,
        screen_point(uv(0., 0.)),
        screen_point(uv(0.06, 0.25)),
        ctrl,
        5,
    );
    drag(
        &mut s,
        screen_point(uv(1., 1.)),
        screen_point(uv(1.0, 0.82)),
        ctrl,
        5,
    );
    s.push(Step::Do(|app| app.status.clear()));
    s.push(Step::Wait);
    s.push(Step::Screenshot("persgrid-3d.png"));
    keys(&mut s, Key::Z, ctrl);
    keys(&mut s, Key::Z, ctrl);
    s.push(Step::GridGeometry(
        "undo both front-plane screenshot edits",
        Box::new(box_grid.clone()),
    ));
    s.push(Step::Do(|app| app.zoom_to(0.75)));
    let p = box_grid.to_canvas(box_grid.opposite().unwrap()[3]);
    let mut deeper = box_grid.clone();
    deeper.depth_ratio = 0.35;
    let target = deeper.to_canvas(deeper.opposite().unwrap()[3]);
    gesture(
        &mut s,
        "Ctrl far corner sets depth",
        screen_point(p),
        screen_point(target),
        ctrl,
        deeper,
    );
    let corner = uv(0., 1.);
    let pivot = screen_point(start).lerp(screen_point(red), 0.25);
    let a = screen_point(corner);
    let b = pivot + egui::emath::Rot2::from_angle(0.83) * (a - pivot);
    let rotated = box_grid
        .rotated(corner, [b.x.into(), b.y.into()], true)
        .unwrap();
    assert_eq!(rotated.angle, std::f64::consts::FRAC_PI_4);
    gesture(
        &mut s,
        "Alt Shift corner rotates 45 degrees",
        a,
        b,
        alt | Modifiers::SHIFT,
        rotated,
    );
    gesture(
        &mut s,
        "Alt base edge shifts one cell without changing spacing",
        screen_point(uv(0.5, 1.)),
        screen_point(uv(0.75, 1.)),
        alt,
        box_grid.shifted(Axis::Green, 1).unwrap(),
    );
    gesture(
        &mut s,
        "Ctrl Alt edge extends the blue range by one cell",
        screen_point(uv(0.5, 1.)),
        screen_point(uv(0.5, 1.25)),
        ctrl | alt,
        box_grid.resized_cells(2, false, [0, 1]).unwrap(),
    );
    gesture(
        &mut s,
        "Ctrl Alt corner extends both ranges",
        screen_point(uv(0., 1.)),
        screen_point(uv(-0.25, 1.25)),
        ctrl | alt,
        box_grid.resized_cells(3, true, [-1, 1]).unwrap(),
    );
    let base = screen_point(corner);
    let end = screen_point(p);
    // For this square the finite red VP is two connector lengths from base.
    // E(1/2) and E(3/4) differ by one projective red cell.
    gesture(
        &mut s,
        "Alt red edge shifts both planes one red cell",
        base.lerp(end, 2. / 3.),
        base.lerp(end, 6. / 7.),
        alt,
        box_grid.shifted(Axis::Red, 1).unwrap(),
    );
    let anchor = box_grid.to_canvas(box_grid.anchor);
    let new_anchor = uv(0.46, 0.62);
    gesture(
        &mut s,
        "Ctrl anchor translates the reference",
        screen_point(anchor),
        screen_point(new_anchor),
        ctrl,
        box_grid.moved_anchor(anchor, new_anchor, false).unwrap(),
    );
    let target = uv(1.16, 0.19);
    gesture(
        &mut s,
        "Alt red handle rotates about the anchor",
        screen_point(red),
        screen_point(target),
        alt,
        box_grid.rotated_red(red, target).unwrap(),
    );
    let edge = uv(0.5, 1.);
    let end = uv(0.56, 0.9);
    gesture(
        &mut s,
        "Ctrl base edge moves both endpoints",
        screen_point(edge),
        screen_point(end),
        ctrl,
        box_grid.edited_edge(2, edge, end, false, false).unwrap(),
    );
    s.push(Step::UiClick("sumi-grid-fixed"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "panel fixes grid vanishing points",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .ok()
                .and_then(|l| l.grid.as_ref())
                .is_some_and(|g| g.fixed),
            &app.status,
        )
    }));
    gesture(
        &mut s,
        "fixed Ctrl edge preserves vanishing points",
        screen_point(edge),
        screen_point(end),
        ctrl,
        box_grid.edited_edge(2, edge, end, true, false).unwrap(),
    );
    gesture(
        &mut s,
        "fixed Ctrl corner rebuilds adjacent corners",
        screen_point(corner),
        screen_point(end),
        ctrl,
        box_grid.edited_corner(3, corner, end, true, false).unwrap(),
    );
    s.push(Step::UiClick("sumi-grid-fixed"));
    s.push(Step::Wait);
    for expected in [box_grid.with_surface(1).unwrap(), box_grid] {
        s.push(Step::UiClick("sumi-grid-surface"));
        s.push(Step::Wait);
        s.push(Step::UiChoice("sumi-grid-surface", 1, 6));
        s.push(Step::Wait);
        s.push(Step::GridGeometry(
            "opposite surface selection and return",
            Box::new(expected),
        ));
    }
    s.push(Step::Context(|app, ctx| {
        for axis in [Axis::Green, Axis::Blue, Axis::Red] {
            let initial = app.doc.editor.state_id();
            app.run_act(crate::app::Act::GridShift(axis, true), ctx);
            let shifted = app.doc.editor.state_id();
            app.run_act(crate::app::Act::GridShift(axis, false), ctx);
            let returned = app.doc.editor.state_id();
            check(
                "far and near menu commands each make one edit",
                initial != shifted && shifted != returned,
                format!("{axis:?}"),
            );
            if returned != shifted {
                app.undo();
            }
            if shifted != initial {
                app.undo();
            }
            check(
                "undo both menu commands",
                app.doc.editor.state_id() == initial,
                format!("{axis:?}"),
            );
        }
    }));
    s
}

/// Real menu navigation, mouse drags, option clicks and pressure-bearing Ink.
pub(super) fn perspective_grids(s: &mut Vec<Step>) {
    use sumi_core::persgrid::PerspectiveGrid;
    fn menu(s: &mut Vec<Step>, key: Key, direction: Key, count: usize) {
        s.push(Step::OpenMenu(key));
        s.push(Step::Hold(Modifiers::NONE));
        for _ in 0..count {
            keys(s, direction, Modifiers::NONE);
        }
        keys(s, Key::Enter, Modifiers::NONE);
    }
    s.push(Step::Do(|app| {
        let saved = GridTestSaved {
            grid: PerspectiveGrid::new(2, 400, 400),
            brush: app.brush().clone(),
            stabilizer: app.stabilizer,
            color: app.color,
            original_doc: app.active,
            original_state: app.doc.editor.state_id(),
        };
        *GRID_TEST.lock().unwrap() = Some(saved);
        app.new_document(400, 400, true);
        app.set_brush_tool(ToolKind::Pencil);
        *app.brush_mut() = ToolKind::Pencil.preset();
        app.brush_mut().size = 1.0;
        app.brush_mut().size_by_pressure = false;
        app.color = Color::BLACK;
        app.stabilizer = sumi_core::stabilizer::Level::Plain(0);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| app.zoom_to(1.0)));
    // Layer menu: the three perspective rulers precede the two grids.
    menu(s, Key::L, Key::ArrowDown, 6);
    s.push(Step::Do(|app| {
        let selected = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "menu creates and selects a two-point grid above the raster",
            selected.grid.as_ref().is_some_and(|g| g.points == 2)
                && app.doc.editor.document().layers.len() == 2
                && app.doc.editor.document().layers[1].id == app.doc.active_layer,
            &app.status,
        );
        // SAI's new grid: a square 400 screen pixels wide around the view
        // center, the only active (visible) grid.
        let g = selected.grid.as_deref().unwrap();
        let c = app
            .view
            .to_canvas(app.canvas_area, app.canvas_area.center());
        let center = [f64::from(c.x).floor() + 0.5, f64::from(c.y).floor() + 0.5];
        check(
            "new grid is SAI's square around the view center",
            *g == PerspectiveGrid::square(2, center, 200.0) && selected.props.visible,
            format!("{:?}", g.corners),
        );
        // The checks below were written for a footprint in perspective.
        let layer = app.doc.active_layer;
        let grid = GRID_TEST.lock().unwrap().as_ref().unwrap().grid.clone();
        app.apply(Command::SetGrid { layer, grid });
        stash("grid-id", app.doc.active_layer as f32);
    }));
    drag(
        s,
        pos2(200.0, 165.0),
        pos2(210.0, 150.0),
        Modifiers::COMMAND,
        5,
    );
    s.push(Step::Do(|app| {
        check(
            "Ctrl corner drag updates the requested corner",
            test_grid(app).is_some_and(|g| {
                (g.corners[0][0] - 210.0).abs() < 0.01 && (g.corners[0][1] - 150.0).abs() < 0.01
            }),
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "one undo restores all corner drag samples",
            test_grid(app) == Some(&GRID_TEST.lock().unwrap().as_ref().unwrap().grid),
            &app.status,
        );
    }));
    drag(
        s,
        pos2(200.0, 210.0),
        pos2(220.0, 230.0),
        Modifiers::COMMAND,
        5,
    );
    s.push(Step::Do(|app| {
        check(
            "Ctrl interior drag translates the whole grid",
            test_grid(app).is_some_and(|g| {
                (g.offset[0] - 20.0).abs() < 0.01
                    && (g.offset[1] - 20.0).abs() < 0.01
                    && g.corners == GRID_TEST.lock().unwrap().as_ref().unwrap().grid.corners
            }),
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    drag(
        s,
        pos2(200.0, 210.0),
        pos2(235.0, 225.0),
        Modifiers::COMMAND | Modifiers::SHIFT,
        4,
    );
    s.push(Step::Do(|app| {
        check(
            "Shift translation keeps the larger canvas component",
            test_grid(app)
                .is_some_and(|g| (g.offset[0] - 35.0).abs() < 0.01 && g.offset[1].abs() < 0.01),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Hold(Modifiers::COMMAND));
    s.push(Step::Mouse(vec![MouseEvent::DownMod(
        pos2(200.0, 165.0),
        Modifiers::COMMAND,
    )]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(210.0, 150.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(200.0, 280.0))]));
    s.push(Step::Do(|app| {
        check(
            "invalid corner position keeps last valid geometry",
            test_grid(app).is_some_and(|g| {
                (g.corners[0][0] - 210.0).abs() < 0.01 && (g.corners[0][1] - 150.0).abs() < 0.01
            }),
            &app.status,
        )
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(200.0, 280.0))]));
    s.push(Step::Hold(Modifiers::NONE));
    s.push(Step::Do(|app| {
        check(
            "Esc restores grid and ends the drag",
            !app.busy()
                && test_grid(app) == Some(&GRID_TEST.lock().unwrap().as_ref().unwrap().grid),
            &app.status,
        )
    }));
    s.push(Step::UiDrag("sumi-grid-green", 0.1, Some(true)));
    s.push(Step::UiDrag("sumi-grid-green", 0.3, None));
    s.push(Step::UiDrag("sumi-grid-green", 0.5, None));
    s.push(Step::UiDrag("sumi-grid-green", 0.5, Some(false)));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "grid options green divisions change through the value bar",
            test_grid(app).is_some_and(|g| (49..=51).contains(&g.divisions[0])),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "grid option change has one undo step",
            test_grid(app).is_some_and(|g| g.divisions == [4; 3]),
            &app.status,
        )
    }));
    s.push(Step::Do(|app| app.status.clear()));
    s.push(Step::Wait);
    s.push(Step::Screenshot("persgrid.png"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.apply(
            serde_json::from_value(serde_json::json!({
                "op":"set_layer", "layer":app.doc.active_layer, "locks":{"all":true}
            }))
            .unwrap(),
        );
    }));
    drag(
        s,
        pos2(200.0, 165.0),
        pos2(210.0, 150.0),
        Modifiers::COMMAND,
        3,
    );
    s.push(Step::UiClick("sumi-grid-green"));
    s.push(Step::Do(|app| {
        check(
            "all-lock rejects grid drag and option changes",
            !app.busy()
                && test_grid(app) == Some(&GRID_TEST.lock().unwrap().as_ref().unwrap().grid),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::UiClick("sumi-grid-detect-green"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "green detection checkbox changes only its mask bit",
            test_grid(app).is_some_and(|g| g.detect == [6, 0]),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    // Repeat a corner gesture with zoom, rotation and mirroring in effect.
    s.push(Step::Do(|app| {
        app.zoom_to(1.25);
        let area = app.canvas_area;
        app.view.rotate_at(area, area.center(), 0.3);
        app.view.toggle_mirror(area);
    }));
    drag(
        s,
        pos2(200.0, 165.0),
        pos2(210.0, 150.0),
        Modifiers::COMMAND,
        3,
    );
    s.push(Step::Do(|app| {
        check(
            "grid corner editing respects transformed view",
            test_grid(app).is_some_and(|g| {
                (g.corners[0][0] - 210.0).abs() < 0.01 && (g.corners[0][1] - 150.0).abs() < 0.01
            }),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        app.view.angle = 0.0;
        app.view.mirror = false;
        app.zoom_to(1.0);
        app.view.center_on(app.canvas_area, pos2(200.0, 200.0));
        app.set_active(app.doc.editor.document().layers[0].id, false);
    }));
    // The temporary symmetry switch follows the three grid snap modes.
    // "None" means no lattice quantization; enabled detection still locks an axis.
    menu(s, Key::R, Key::ArrowUp, 4);
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::NewPerspectiveRuler(1), ctx);
        check(
            "perspective ruler and grid are both active",
            app.acting_grid().is_some()
                && app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .is_ok_and(|l| l.props.visible && l.pers.is_some()),
            &app.status,
        );
        app.set_active(app.doc.editor.document().layers[0].id, false);
    }));
    s.push(Step::Do(|app| {
        app.doc.ruler.visible = true;
        app.doc.ruler.placed = true;
        app.doc.ruler.pivot = [0.0, 40.0];
        app.doc.ruler.angle = 0.0;
    }));
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| {
        let l = &app.doc.editor.document().layers[0];
        check(
            "ordinary ruler takes priority over the active grid and perspective ruler",
            (201..278).any(|x| l.pixel(x, 40)[3] > 0. || l.pixel(x, 39)[3] > 0.),
            &app.status,
        );
        app.doc.ruler.visible = false;
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    // Both guide layers are active. Inspect the committed pencil stroke.
    pen_line(s, pos2(200., 210.), pos2(280., 230.), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, true, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::NewSymmetryRuler, ctx);
        app.set_active(app.doc.editor.document().layers[0].id, false);
    }));
    pen_line(s, pos2(200., 210.), pos2(280., 230.), 0.7, 16);
    s.push(Step::Do(|app| {
        let l = &app.doc.editor.document().layers[0];
        // Original diagonal and its reflection about the vertical x=200 axis.
        let hit = |x| (226..230).any(|y| l.pixel(x, y)[3] > 0.);
        check(
            "symmetry suppresses both perspective guides",
            hit(270) && (128..=131).any(hit),
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Z, Modifiers::COMMAND); // Remove the symmetry ruler.
    keys(s, Key::Z, Modifiers::COMMAND); // Remove the perspective ruler.
    pen_line(s, pos2(200.0, 210.0), pos2(205.0, 211.0), 0.7, 2);
    s.push(Step::Do(|app| {
        let l = &app.doc.editor.document().layers[0];
        check(
            "grid holds the origin below ten screen pixels",
            l.pixel(200, 210)[3] > 0.0 && l.pixel(204, 211)[3] == 0.0,
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, true, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Pen(vec![PenEvent::Down(pos2(200.0, 210.0), 0.4)]));
    s.push(Step::Pen(vec![PenEvent::Move(pos2(220.0, 215.0), 0.8)]));
    s.push(Step::Pen(vec![PenEvent::Move(pos2(240.0, 190.0), 0.6)]));
    s.push(Step::Pen(vec![PenEvent::Move(pos2(280.0, 230.0), 0.7)]));
    s.push(Step::Pen(vec![PenEvent::Up(pos2(280.0, 230.0))]));
    s.push(Step::Do(|app| grid_stroke_check(app, true, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    menu(s, Key::R, Key::ArrowUp, 3);
    s.push(Step::Do(|app| {
        check(
            "ruler menu changes acting grid to lines",
            test_grid(app).is_some_and(|g| g.snap[0] == 1),
            &app.status,
        )
    }));
    pen_line(s, pos2(190.0, 207.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, true, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    menu(s, Key::R, Key::ArrowUp, 2);
    s.push(Step::Do(|app| {
        check(
            "ruler menu changes acting grid to knots",
            test_grid(app).is_some_and(|g| g.snap[0] == 2),
            &app.status,
        )
    }));
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, true, true)));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| app.doc.ruler.visible = false));
    // The ignore checkbox follows Show Ruler and the five classic modes.
    menu(s, Key::R, Key::ArrowDown, 6);
    s.push(Step::Do(|app| {
        check(
            "ruler menu temporarily disables grid constraints",
            app.doc.ruler.ignore,
            &app.status,
        )
    }));
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, false, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    menu(s, Key::R, Key::ArrowDown, 6);
    s.push(Step::Do(|app| {
        app.toggle_layer_visibility(stashed("grid-id") as LayerId)
    }));
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| {
        check(
            "hidden grid is not the acting grid",
            app.acting_grid().is_none(),
            &app.status,
        );
        grid_stroke_check(app, false, false);
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        let id = stashed("grid-id") as LayerId;
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::GroupLayers {
            layers: vec![id],
            name: None,
        }) else {
            return;
        };
        app.toggle_layer_visibility(layer);
        check(
            "hidden parent suppresses grid overlay and constraints",
            app.acting_grid().is_none(),
            "shared effective visibility traversal",
        );
    }));
    pen_line(s, pos2(200.0, 210.0), pos2(280.0, 230.0), 0.7, 16);
    s.push(Step::Do(|app| grid_stroke_check(app, false, false)));
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        app.set_active(stashed("grid-id") as LayerId, false)
    }));
    menu(s, Key::L, Key::ArrowDown, 7);
    s.push(Step::Do(|app| {
        check(
            "menu creates and selects a three-point grid",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .is_ok_and(|l| l.grid.as_ref().is_some_and(|g| g.points == 3)),
            &app.status,
        );
        check(
            "topmost visible grid wins regardless of selection",
            app.acting_grid()
                .is_some_and(|(id, g)| id == app.doc.active_layer && g.points == 3),
            &app.status,
        );
    }));
    s.push(Step::Do(|app| app.zoom_to(0.75)));
    s.push(Step::Wait);
    s.push(Step::GridBox);
    s.push(Step::UiClick("sumi-grid-red"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let original: Vec<_> = doc
            .walk()
            .into_iter()
            .filter_map(|l| l.grid.clone())
            .collect();
        let path = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("persgrid.sai2");
        let saved = sumi_format::save(doc, &path);
        let back = sumi_format::load(&path);
        check(
            "sai2 save and reopen preserves complete grid data",
            saved.is_ok()
                && back.is_ok_and(|loaded| {
                    let grids: Vec<_> = loaded
                        .doc
                        .walk()
                        .into_iter()
                        .filter_map(|l| l.grid.clone())
                        .collect();
                    grids == original && loaded.doc.render_rgba8() == doc.render_rgba8()
                }),
            format!("{} grids", original.len()),
        );
        while app.doc.editor.can_undo() {
            app.undo();
        }
        check(
            "grid selftest undoes back to its empty document",
            app.doc.editor.document().layers.len() == 1
                && test_grid(app).is_none()
                && app.doc.editor.document().layers[0].tiles.is_empty(),
            &app.status,
        );
    }));
    symmetry_layer_steps(s);
    perspective_ruler_steps(s);
    s.push(Step::Do(|app| {
        while app.doc.editor.can_undo() {
            app.undo();
        }
        let saved = GRID_TEST.lock().unwrap().take().unwrap();
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(saved.original_doc);
        *app.brush_mut() = saved.brush;
        app.stabilizer = saved.stabilizer;
        app.color = saved.color;
        check(
            "grid selftest restores original document and history",
            app.doc.editor.state_id() == saved.original_state,
            &app.status,
        );
    }));
    s.push(Step::Wait);
}

pub(super) fn symmetry_layer_steps(s: &mut Vec<Step>) {
    use crate::app::Act;
    fn active(app: &App) -> Option<&Layer> {
        app.doc.editor.document().active_symmetry_ruler()
    }
    s.push(Step::Context(|app, ctx| {
        app.zoom_to(1.0 / ctx.pixels_per_point());
        app.view.center_on(app.canvas_area, pos2(200., 200.));
        app.doc.ruler.visible = false;
        app.ignore_symmetry = false;
        app.run_act(Act::NewSymmetryRuler, ctx);
        stash("first-symm", app.doc.active_layer as f32);
        check(
            "new ruler selects and activates one vertical axis",
            active(app).is_some_and(|l| {
                l.id == app.doc.active_layer
                    && l.symm
                        .as_ref()
                        .is_some_and(|r| r.angle == 0. && r.divisions == 1 && r.mirror)
            }),
            &app.status,
        );
        app.set_active(app.doc.editor.document().layers[0].id, false);
    }));
    drag(s, pos2(200., 174.), pos2(222., 180.), Modifiers::COMMAND, 4);
    s.push(Step::Do(|app| {
        let moved = active(app).and_then(|l| l.symm.as_ref()).is_some_and(|r| {
            (r.center[0] - 222.).abs() <= 1.5 && (r.center[1] - 206.).abs() <= 1.5
        });
        check(
            "Ctrl drag translates the symmetry axis",
            moved,
            format!(
                "center={:?} ignore={} {}",
                active(app).and_then(|l| l.symm.as_ref()).map(|r| r.center),
                app.ignore_symmetry,
                app.status
            ),
        );
        if moved {
            app.undo();
        }
    }));
    drag(s, pos2(200., 140.), pos2(260., 200.), Modifiers::ALT, 5);
    s.push(Step::Do(|app| {
        let rotated = active(app)
            .and_then(|l| l.symm.as_ref())
            .is_some_and(|r| (r.angle - std::f64::consts::FRAC_PI_2).abs() < 0.06);
        check(
            "Alt drag rotates the symmetry axis about its center",
            rotated,
            &app.status,
        );
        if rotated {
            app.undo();
        }
    }));
    pen_line(s, pos2(236., 170.), pos2(260., 170.), 1., 12);
    s.push(Step::Do(|app| {
        let l = &app.doc.editor.document().layers[0];
        let ink = |x| (168..=172).any(|y| l.pixel(x, y)[3] > 0.);
        check(
            "active line ruler paints both sides",
            ink(245) && ink(155),
            &app.status,
        );
        app.open_layer_props(stashed("first-symm") as LayerId);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("lp-symm-count"));
    keys(s, Key::A, Modifiers::COMMAND);
    s.push(Step::Events(vec![Event::Text("4".into())]));
    s.push(Step::UiClick("lp-symm-mirror"));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "layer properties set four rotations without reflection",
            active(app)
                .and_then(|l| l.symm.as_ref())
                .is_some_and(|r| r.divisions == 4 && !r.mirror),
            &app.status,
        );
        app.set_active(app.doc.editor.document().layers[0].id, false);
    }));
    pen_line(s, pos2(251., 219.), pos2(270., 219.), 1., 12);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let raster = &doc.layers[0];
        let Some(l) = active(app) else {
            check("four-division ruler still active", false, &app.status);
            return;
        };
        let r = l.symm.as_ref().unwrap();
        let [cx, cy] = r.center;
        let [dx, dy] = [260. - cx, 219. - cy];
        let hits = [(dx, dy), (-dy, dx), (-dx, -dy), (dy, -dx)].map(|(x, y)| {
            let (x, y) = ((x + cx).round() as i32, (y + cy).round() as i32);
            (-1..=1).any(|i| (-1..=1).any(|j| raster.pixel(x + i, y + j)[3] > 0.))
        });
        check(
            "four rotated pencil marks reach the raster",
            hits == [true; 4],
            format!("{hits:?}"),
        );
        app.set_active(stashed("first-symm") as LayerId, false);
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("symmruler.png"));
    s.push(Step::Do(|app| {
        app.keymap.set("Pers_Reset", vec![crate::keymap::Chord::new(Key::F9, Modifiers::NONE)]);
        app.apply(serde_json::from_value(serde_json::json!({"op":"set_layer","layer":app.doc.active_layer,"locks":{"position":true}})).unwrap());
        stash("symmetry-locked-state", app.doc.editor.state_id() as f32);
    }));
    keys(s, Key::F9, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "review15 position lock blocks symmetry reset",
            active(app).is_some_and(|l| l.props.locks.position)
                && app.doc.editor.state_id() as f32 == stashed("symmetry-locked-state"),
            "",
        );
        app.undo();
    }));
    keys(s, Key::F9, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let reset = active(app)
            .and_then(|l| l.symm.as_ref())
            .is_some_and(|r| r.divisions == 1 && r.mirror && r.angle == 0.);
        check(
            "review15 Pers_Reset shortcut resets selected symmetry ruler",
            reset,
            "",
        );
        if reset {
            app.undo();
        }
        app.keymap.reset("Pers_Reset");
    }));
    s.push(Step::Context(|app, ctx| {
        let first = stashed("first-symm") as LayerId;
        app.run_act(Act::NewSymmetryRuler, ctx);
        let second = app.doc.active_layer;
        check(
            "new symmetry ruler takes over",
            first != second
                && active(app).map(|l| l.id) == Some(second)
                && !app
                    .doc
                    .editor
                    .document()
                    .layer(first)
                    .unwrap()
                    .props
                    .visible,
            &app.status,
        );
        app.toggle_layer_visibility(first);
        check(
            "row activates the first guide and deactivates the second",
            active(app).map(|l| l.id) == Some(first)
                && !app
                    .doc
                    .editor
                    .document()
                    .layer(second)
                    .unwrap()
                    .props
                    .visible,
            &app.status,
        );
        app.toggle_layer_visibility(first);
        check(
            "clicking the active row turns symmetry off",
            active(app).is_none(),
            &app.status,
        );
        app.undo();
        check(
            "undo restores active symmetry",
            active(app).map(|l| l.id) == Some(first),
            &app.status,
        );
        app.redo();
        check(
            "redo restores disabled symmetry",
            active(app).is_none(),
            &app.status,
        );
        app.undo();
        app.run_act(Act::IgnoreSymmetry, ctx);
        check(
            "temporary disable preserves the active layer",
            app.stroke_symmetry().is_none() && active(app).map(|l| l.id) == Some(first),
            &app.status,
        );
        app.run_act(Act::IgnoreSymmetry, ctx);
        check(
            "temporary disable releases the same ruler",
            app.stroke_symmetry().is_some() && active(app).map(|l| l.id) == Some(first),
            &app.status,
        );
        let doc = app.doc.editor.document();
        let path = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("symmruler.sai2");
        let loaded = sumi_format::save(doc, &path).and_then(|_| sumi_format::load(&path));
        check(
            "native save and reopen preserve both symmetry rulers and the active ID",
            loaded.is_ok_and(|back| {
                back.doc
                    .active_symmetry_ruler()
                    .is_some_and(|l| l.id == first)
                    && [first, second].into_iter().all(|id| {
                        back.doc
                            .layer(id)
                            .is_ok_and(|l| l.symm == doc.layer(id).unwrap().symm)
                    })
            }),
            &app.status,
        );
        app.run_act(Act::NewPenLayer, ctx);
        app.select_pen_tool(
            crate::app::pen::PenTool::Pen,
            crate::app::pen::PenMode::Basic,
        );
    }));
    pen_line(s, pos2(230., 155.), pos2(280., 155.), 1., 12);
    s.push(Step::Do(|app| {
        app.select_pen_tool(
            crate::app::pen::PenTool::Edit,
            crate::app::pen::PenMode::Basic,
        );
    }));
    click(s, pos2(252., 155.), Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let layer = app.doc.active_layer;
        let action = app
            .menus()
            .into_iter()
            .flat_map(|m| m.entries)
            .find_map(|e| match e {
                crate::ui::menu::Entry::Item {
                    action: Act::MaterializeSymmetry,
                    enabled: true,
                    ..
                } => Some(Act::MaterializeSymmetry),
                _ => None,
            });
        check(
            "selecting the pen line enables materialization in the Layer menu",
            action.is_some(),
            &app.status,
        );
        if let Some(action) = action {
            app.run_act(action, ctx);
        }
        let count = |app: &App| {
            app.doc
                .editor
                .document()
                .layer(layer)
                .ok()
                .and_then(|l| l.linework.as_ref())
                .map_or(0, |w| w.path_count())
        };
        check(
            "materializing the selected four-way pen line produces four paths",
            count(app) == 4,
            format!("{} paths", count(app)),
        );
        app.undo();
        check(
            "undo restores the single editable symmetric pen line",
            count(app) == 1,
            &app.status,
        );
        app.select_pen_tool(
            crate::app::pen::PenTool::Pen,
            crate::app::pen::PenMode::Basic,
        );
    }));
    pen_line(s, pos2(230., 125.), pos2(280., 125.), 1., 12);
    s.push(Step::Do(|app| {
        app.select_pen_tool(
            crate::app::pen::PenTool::Edit,
            crate::app::pen::PenMode::Basic,
        )
    }));
    click(s, pos2(252., 155.), Modifiers::NONE);
    click(s, pos2(252., 125.), Modifiers::SHIFT);
    click(s, pos2(252., 125.), Modifiers::SHIFT);
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::MaterializeSymmetry, ctx);
        let toggled = app.pen_layer().is_some_and(|w| w.path_count() == 5);
        check(
            "review08 second Shift click removes only that path",
            toggled,
            "",
        );
        if toggled {
            app.undo();
        }
    }));
    click(s, pos2(252., 155.), Modifiers::NONE);
    click(s, pos2(252., 125.), Modifiers::SHIFT);
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::MaterializeSymmetry, ctx);
        let both = app.pen_layer().is_some_and(|w| w.path_count() == 8);
        check(
            "review08 Shift click materializes both symmetric paths",
            both,
            "",
        );
        if both {
            app.undo();
        }
    }));
    drag(s, pos2(218., 114.), pos2(290., 165.), Modifiers::NONE, 3);
    s.push(Step::Context(|app, ctx| {
        let enabled = app.menus().into_iter().flat_map(|m| m.entries).any(|e| {
            matches!(
                e,
                crate::ui::menu::Entry::Item {
                    action: Act::MaterializeSymmetry,
                    enabled: true,
                    ..
                }
            )
        });
        app.run_act(Act::MaterializeSymmetry, ctx);
        check(
            "review09 whole-path marquee enables and materializes both paths",
            enabled && app.pen_layer().is_some_and(|w| w.path_count() == 8),
            "",
        );
        while app.doc.editor.can_undo() {
            app.undo();
        }
        app.set_active(app.doc.editor.document().layers[0].id, false);
        app.set_brush_tool(ToolKind::Pencil);
    }));
}

pub(super) fn perspective_ruler_steps(s: &mut Vec<Step>) {
    use sumi_core::{
        persgrid::{Axis, project},
        persruler::PerspectiveRuler,
    };
    fn ruler(app: &App) -> Option<&PerspectiveRuler> {
        app.doc
            .editor
            .document()
            .walk()
            .into_iter()
            .find_map(|l| l.pers.as_deref())
    }
    s.push(Step::Context(|app, ctx| {
        app.zoom_to(1. / ctx.pixels_per_point());
        app.view.center_on(app.canvas_area, pos2(200., 200.));
        app.doc.ruler.visible = false;
        app.doc.ruler.ignore = false;
        app.ignore_symmetry = false;
    }));
    // Use otherwise unbound chords in the isolated self-test keymap.
    s.push(Step::Do(|app| {
        let mods = Modifiers::COMMAND | Modifiers::ALT;
        for (id, key) in [("Layer_NewVp1", Key::F11), ("Layer_NewVp3", Key::F12)] {
            let chord = crate::keymap::Chord::new(key, mods);
            check(
                "ruler test chord is free",
                app.keymap.lookup(&chord).is_none(),
                id,
            );
            app.keymap.set(id, vec![chord]);
        }
        let modes = app
            .menus()
            .into_iter()
            .find(|m| m.title == "尺子(&R)")
            .unwrap()
            .entries
            .into_iter()
            .filter_map(|e| match e {
                crate::ui::menu::Entry::Item {
                    action: crate::app::Act::RulerKind(k),
                    ..
                } => Some(k),
                _ => None,
            })
            .collect::<Vec<_>>();
        use sumi_core::ruler::Kind::*;
        check(
            "Ruler menu offers the five classic modes",
            modes == [Straight, Ellipse, Parallel, Concentric, Radial],
            format!("{modes:?}"),
        );
    }));
    keys(s, Key::F11, Modifiers::COMMAND | Modifiers::ALT);
    s.push(Step::Do(|app| {
        check(
            "one-point shortcut creates the active ruler layer",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .is_ok_and(|l| l.props.visible && l.pers.as_ref().is_some_and(|r| r.points == 1)),
            &app.status,
        );
    }));
    keys(s, Key::F12, Modifiers::COMMAND | Modifiers::ALT);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        check(
            "three-point shortcut transfers the active ruler",
            doc.layer(app.doc.active_layer)
                .is_ok_and(|l| l.props.visible && l.pers.as_ref().is_some_and(|r| r.points == 3))
                && doc
                    .walk()
                    .iter()
                    .any(|l| !l.props.visible && l.pers.as_ref().is_some_and(|r| r.points == 1)),
            &app.status,
        );
        app.keymap.reset("Layer_NewVp1");
        app.keymap.reset("Layer_NewVp3");
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Context(|app, ctx| {
        // Invoke the enabled item from the live Layer menu, independent of
        // hover position left by the preceding grid-options test.
        let action = app
            .menus()
            .into_iter()
            .filter(|m| m.title == "图层(&L)")
            .flat_map(|m| m.entries)
            .find_map(|entry| match entry {
                crate::ui::menu::Entry::Item {
                    label,
                    action,
                    enabled: true,
                    ..
                } if label == "新建二点透视尺" => Some(action),
                _ => None,
            });
        check(
            "two-point ruler item enabled in Layer menu",
            action.is_some(),
            &app.status,
        );
        if let Some(action) = action {
            app.run_act(action, ctx);
        }
    }));
    s.push(Step::Do(|app| {
        check(
            "layer menu creates an active two-point perspective ruler",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .is_ok_and(|l| l.props.visible && l.pers.as_ref().is_some_and(|r| r.points == 2)),
            &app.status,
        );
        if let Some(r) = ruler(app) {
            stash("pers-vp", r.vanishing(Axis::Green)[0] as f32);
            stash("pers-x", r.offset[0] as f32);
            stash("pers-y", r.offset[1] as f32);
        }
    }));
    drag(
        s,
        pos2(0.5, 300.5),
        pos2(18.5, 289.5),
        Modifiers::COMMAND,
        5,
    );
    s.push(Step::Do(|app| {
        check(
            "Ctrl handle drag changes green vanishing point",
            ruler(app).is_some_and(|r| {
                (r.vanishing(Axis::Green)[0] - f64::from(stashed("pers-vp"))).abs() > 1.
            }),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "one undo restores the whole ruler handle drag",
            ruler(app).is_some_and(|r| {
                (r.vanishing(Axis::Green)[0] - f64::from(stashed("pers-vp"))).abs() < 1e-4
            }),
            &app.status,
        )
    }));
    drag(
        s,
        pos2(260., 200.5),
        pos2(275., 208.5),
        Modifiers::COMMAND | Modifiers::SHIFT,
        4,
    );
    s.push(Step::Do(|app| {
        check(
            "Ctrl Shift moves ruler horizontally",
            ruler(app).is_some_and(|r| {
                r.offset
                    == [
                        f64::from(stashed("pers-x") + 15.),
                        f64::from(stashed("pers-y")),
                    ]
            }),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    drag(
        s,
        pos2(260.5, 200.5),
        pos2(241.5, 236.5),
        Modifiers::ALT | Modifiers::SHIFT,
        4,
    );
    s.push(Step::Do(|app| {
        check(
            "Alt Shift rotates ruler in 45 degree steps",
            ruler(app).is_some_and(|r| (r.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-7),
            &app.status,
        )
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Hold(Modifiers::COMMAND));
    s.push(Step::Mouse(vec![MouseEvent::DownMod(
        pos2(240., 200.5),
        Modifiers::COMMAND,
    )]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(255., 230.5))]));
    s.push(Step::Do(|app| {
        check(
            "ruler moved before Escape",
            ruler(app).is_some_and(|r| r.offset[0] != f64::from(stashed("pers-x"))),
            &app.status,
        )
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(255., 230.5))]));
    s.push(Step::Hold(Modifiers::NONE));
    s.push(Step::Do(|app| {
        check(
            "Escape restores the ruler and releases capture",
            !app.busy()
                && ruler(app).is_some_and(|r| {
                    r.offset == [f64::from(stashed("pers-x")), f64::from(stashed("pers-y"))]
                }),
            &app.status,
        )
    }));
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::FlipLayer(true), ctx);
        check(
            "layer flip menu reflects the ruler vanishing point",
            ruler(app).is_some_and(|r| r.vanishing(Axis::Green)[0] > r.offset[0]),
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::RotateLayer(true), ctx);
        check(
            "layer quarter-turn menu rotates the ruler vanishing point",
            ruler(app).is_some_and(|r| {
                let [x, y, _] = r.vanishing(Axis::Green);
                (x - r.offset[0]).abs() < 1e-5 && (y - r.offset[1]).abs() > 1.
            }),
            &app.status,
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Screenshot("persruler.png"));
    s.push(Step::Do(|app| {
        app.set_active(app.doc.editor.document().layers[0].id, false)
    }));
    pen_line(s, pos2(190., 240.), pos2(285., 268.), 0.7, 16);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let Some(r) = ruler(app) else {
            check("ruler stroke fixture exists", false, &app.status);
            return;
        };
        let raw = ([190., 240.], [285., 268.]);
        let line = r.lock_line(raw.0, raw.1).unwrap();
        let mut worst = 0f64;
        let mut from_raw = 0f64;
        let mut count = 0;
        for y in 0..400 {
            for x in 0..400 {
                if doc.layers[0].pixel(x, y)[3] > 0. {
                    count += 1;
                    let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                    let dist = |line| {
                        let q = project(line, p);
                        (q[0] - p[0]).hypot(q[1] - p[1])
                    };
                    worst = worst.max(dist(line));
                    from_raw = from_raw.max(dist(raw));
                }
            }
        }
        check(
            "pencil follows the perspective ruler within 1.5 px",
            count > 40 && worst <= 1.5 && from_raw > 4.,
            format!("pixels={count}, axis={worst:.3}, raw={from_raw:.3}"),
        );
        let path = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("persruler.sai2");
        let back = sumi_format::save(doc, &path).and_then(|_| sumi_format::load(&path));
        check(
            "saved ruler and active id survive reopen",
            back.is_ok_and(|loaded| {
                loaded
                    .doc
                    .walk()
                    .iter()
                    .any(|l| l.props.visible && l.pers.as_deref() == Some(r))
            }),
            &app.status,
        );
    }));
}

pub(super) fn guides_and_outline(s: &mut Vec<Step>) {
    use crate::app::filters::FilterKind;
    /// Alpha of the "guides" layer.
    fn ga(app: &App, x: i32, y: i32) -> f32 {
        layer_named(app.doc.editor.document(), "guides").map_or(-1.0, |l| l.pixel(x, y)[3])
    }
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("guides".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.color = Color::BLACK;
        app.set_brush_tool(ToolKind::Pencil);
    }));
    keys(s, Key::R, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "Ctrl+R shows the straight ruler",
            app.doc.ruler.visible && app.doc.ruler.placed,
            format!(
                "pivot {:?} angle {}",
                app.doc.ruler.pivot, app.doc.ruler.angle
            ),
        );
    }));
    // a slanted stroke well above the ruler line
    pen_line(s, pos2(300.0, 300.0), pos2(500.0, 330.0), 1.0, 8);
    s.push(Step::Do(|app| {
        let y = app.doc.ruler.pivot[1].round() as i32;
        let on = ga(app, 400, y);
        let off = ga(app, 400, 315);
        check(
            "a stroke lands on the ruler line",
            on > 0.5 && off == 0.0,
            format!("line y {y}: alpha {on}, at the pen {off}"),
        );
        stash("ruler_y", y as f32);
    }));
    s.push(Step::Context(|app, ctx| {
        let drawing = app.doc.active_layer;
        app.run_act(crate::app::Act::NewSymmetryRuler, ctx);
        app.set_active(drawing, false);
    }));
    s.extend((0..2).map(|_| Step::Wait));
    s.push(Step::Screenshot("guides.png"));
    s.extend((0..2).map(|_| Step::Wait));
    s.push(Step::Do(|app| app.toggle_ruler()));
    pen_line(s, pos2(200.0, 200.0), pos2(300.0, 250.0), 1.0, 8);
    s.push(Step::Do(|app| {
        let cx = app
            .doc
            .editor
            .document()
            .active_symmetry_ruler()
            .and_then(|l| l.symm.as_ref())
            .map_or(0.0, |r| r.center[0]);
        let reflected = (2.0 * cx - 250.5).floor() as i32;
        let (a, b) = (ga(app, 250, 225), ga(app, reflected, 225));
        check(
            "the line symmetry mirrors the stroke",
            a > 0.5 && (a - b).abs() < 0.02 && !app.doc.ruler.visible,
            format!("{a} vs mirror {b}"),
        );

        app.open_filter(FilterKind::Outline);
        if let Some(f) = app.filter.as_mut() {
            f.vals[0] = 4.0;
            f.outline_position = crate::app::filters::OutlinePosition::Outside;
        }
    }));
    s.extend((0..3).map(|_| Step::Wait));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        // the ruler stroke is 10 px wide: 5 px above its middle there was
        // nothing, the outside band covers 5..9 px
        let y = stashed("ruler_y") as i32 - 7;
        let a = ga(app, 400, y);
        check(
            "描边 draws an outside band",
            app.filter.is_none() && app.doc.editor.undo_label() == Some("outline") && a > 0.5,
            format!("{:?} alpha {a} at y {y}", app.doc.editor.undo_label()),
        );
        for _ in 0..5 {
            app.undo();
        }
        check(
            "the ruler/symmetry/outline steps undo cleanly",
            layer_named(app.doc.editor.document(), "guides").is_none(),
            "",
        );
    }));
    s.push(Step::Wait);
}
