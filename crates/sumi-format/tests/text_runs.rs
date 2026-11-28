use sumi_core::{Color, Command, Document, Editor, Outcome, text::TextRun};

#[test]
fn edited_text_runs_survive_sai2_roundtrip() {
    let mut editor = Editor::new(Document::new(300, 100, None).unwrap());
    let Outcome::LayerAdded { layer } = editor
        .apply(Command::AddTextLayer {
            name: Some("styled text".into()),
            above: None,
            parent: None,
            x: 20.0,
            y: 20.0,
            text: "AAA".into(),
            font: "Microsoft YaHei".into(),
            size: 24.0,
            color: Color::BLACK,
            bold: false,
            italic: false,
            vertical: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let mut runs: Vec<_> = [
        ("AAA", "Microsoft YaHei", 24.0, Color::BLACK, false, false),
        ("BBB", "Arial", 36.25, Color([255, 0, 0]), true, false),
        ("CCC", "SimSun", 24.0, Color([0, 0, 255]), false, true),
    ]
    .into_iter()
    .map(|(text, font, size, color, bold, italic)| TextRun {
        text: text.into(),
        font: font.into(),
        size,
        color,
        bold,
        italic,
    })
    .collect();
    for edited in [false, true] {
        if edited {
            runs[1].text = "B🙂中B".into();
        }
        editor
            .apply(Command::SetText {
                layer,
                runs: Some(runs.clone()),
                text: None,
                font: None,
                size: None,
                color: None,
                bold: None,
                italic: None,
                vertical: Some(false),
                hinted: None,
                x: None,
                y: None,
            })
            .unwrap();
    }
    let loaded = sumi_format::load_bytes(&sumi_format::save_bytes(editor.document()).unwrap())
        .unwrap()
        .doc;
    let text = loaded
        .walk()
        .into_iter()
        .find_map(|l| l.text.as_ref())
        .unwrap();
    assert_eq!(text.runs, runs);
    assert_eq!(loaded.render_rgba8(), editor.document().render_rgba8());
}
