//! Surface pressure-dependent smearing where the agent reads stroke results.

use sumi_core::{BrushParams, Command, StrokePoint, Target};

/// Explain missing color without changing the default pressure settings.
pub(crate) fn low_pressure_note(brush: &BrushParams, points: &[StrokePoint]) -> Option<String> {
    if !brush.tool.mixes() || !brush.blend_by_pressure {
        return None;
    }
    let count = points
        .iter()
        .filter(|p| p.pressure < brush.blur_pressure)
        .count();
    (count > 0).then(|| format!(
        "{count} of {} points have pressure below blur_pressure {}, so the brush only smears there and lays no color; set blend_by_pressure false or raise the pressure",
        points.len(), brush.blur_pressure
    ))
}

/// Mask and selection strokes lay plain coverage, so the mixing warning is inapplicable.
pub(crate) fn command_note(command: &Command) -> Option<String> {
    match command {
        Command::Stroke {
            brush,
            points,
            target: Target::Pixels,
            ..
        } => low_pressure_note(brush, points),
        _ => None,
    }
}

/// Bound reply noise while counting every affected stroke that was executed.
pub(crate) fn limited_notes(notes: impl IntoIterator<Item = (usize, String)>) -> Vec<String> {
    let mut out = Vec::new();
    let mut omitted = 0;
    for (stroke, note) in notes {
        if out.len() < 10 {
            out.push(format!("stroke {stroke}: {note}"));
        } else {
            omitted += 1;
        }
    }
    if omitted > 0 {
        out.push(format!(
            "{omitted} additional strokes have points below blur_pressure and only smear there."
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::ToolKind;

    #[test]
    fn low_pressure_notes_respect_tool_threshold_and_switch() {
        let points = [0.25, 0.5, 1.0, 0.1, 0.8].map(|pressure| StrokePoint {
            x: 0.0,
            y: 0.0,
            pressure,
            tip_angle: None,
        });
        for tool in ToolKind::ALL {
            let mut brush = tool.preset();
            brush.blur_pressure = 0.5;
            brush.blend_by_pressure = true;
            let note = low_pressure_note(&brush, &points);
            if tool.mixes() {
                assert!(
                    note.unwrap()
                        .starts_with("2 of 5 points have pressure below blur_pressure 0.5")
                );
            } else {
                assert!(note.is_none());
            }
            assert!(low_pressure_note(&brush, &points[1..3]).is_none());
            assert!(low_pressure_note(&brush, &[]).is_none());
            brush.blend_by_pressure = false;
            assert!(low_pressure_note(&brush, &points).is_none());
        }
        assert!(low_pressure_note(&ToolKind::Marker.preset(), &points).is_none());
    }

    #[test]
    fn replies_limit_notes_and_count_the_rest() {
        let notes = limited_notes((1..=13).map(|i| (i, "smears".into())));
        assert_eq!(notes.len(), 11);
        assert_eq!(notes[9], "stroke 10: smears");
        assert!(notes[10].starts_with("3 additional strokes"));
    }
}
