//! Independent line width and density pressures on nodes and intermediate marks.

use super::{Path, PressurePoint, abs_nodes, curve, model};
use crate::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PressureChannel {
    #[default]
    Width,
    Density,
}

impl PressureChannel {
    pub fn value(self, width: f32, density: f32) -> f32 {
        match self {
            Self::Width => width,
            Self::Density => density,
        }
    }

    pub fn maximum(self) -> f32 {
        self.value(5.0, 1.0)
    }
}

/// A pressure edit on a native node. A drag may affect several selected marks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressureChange {
    pub path: u32,
    pub node: u32,
    pub edit: PressureEdit,
}

/// IDs are local to the owning node. An omitted point in Set targets the node.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PressureEdit {
    Set {
        #[serde(default)]
        point: Option<u32>,
        channel: PressureChannel,
        value: f32,
    },
    /// Insert into the node's outgoing segment at this fraction of its arc length.
    Insert {
        at: f64,
    },
    Move {
        point: u32,
        at: f64,
    },
    Delete {
        point: u32,
    },
}

impl Path {
    /// Canvas positions of the intermediate pressure knots, sharing one arc
    /// table per marked segment for both drawing and picking.
    pub fn pressure_handles(&self) -> Vec<(usize, &PressurePoint, super::Pt)> {
        let mut out = Vec::new();
        for (i, segment) in curve::segments(&abs_nodes(self), self.closed)
            .iter()
            .enumerate()
        {
            let marks = &self.points[i].pressure;
            if !marks.is_empty() {
                let table = curve::ArcTable::new(segment);
                for mark in marks {
                    let t = table.parameter(mark.pos * table.length());
                    out.push((i, mark, curve::cubic_at(segment, t)));
                }
            }
        }
        out
    }

    /// Initialize both pressure channels from the curve at the new knot.
    pub(super) fn interpolated_pressure(&self, index: usize, at: f64) -> Result<(f32, f32)> {
        let nodes = abs_nodes(self);
        let lengths: Vec<_> = curve::segments(&nodes, self.closed)
            .iter()
            .map(curve::segment_length)
            .collect();
        let length = lengths
            .get(index)
            .copied()
            .filter(|l| *l > 0.0)
            .ok_or_else(|| Error::Invalid("no outgoing segment at this node".into()))?;
        let distance = lengths[..index].iter().sum::<f64>() + at * length;
        let evaluate = |channel: PressureChannel| {
            let values: Vec<_> = self
                .points
                .iter()
                .map(|n| f64::from(channel.value(n.weight, n.second)))
                .collect();
            let marks: Vec<_> = self
                .points
                .iter()
                .map(|n| {
                    n.pressure
                        .iter()
                        .map(|q| (q.pos, f64::from(channel.value(q.weight, q.second))))
                        .collect()
                })
                .collect();
            curve::pressure_at(
                &curve::knots_with_lengths(&nodes, &values, &marks, &lengths),
                distance,
            ) as f32
        };
        Ok((
            evaluate(PressureChannel::Width),
            evaluate(PressureChannel::Density),
        ))
    }

    pub(crate) fn edit_pressure(&mut self, node: u32, edit: PressureEdit) -> Result<()> {
        let index = self
            .points
            .iter()
            .position(|n| n.id == node)
            .ok_or_else(|| Error::Invalid(format!("no node {node} in path {}", self.id)))?;
        let find = |marks: &[PressurePoint], id| {
            marks
                .iter()
                .position(|q| q.id == id)
                .ok_or_else(|| Error::Invalid(format!("no pressure point {id} on node {node}")))
        };
        let marks = &self.points[index].pressure;
        match edit {
            PressureEdit::Set {
                point,
                channel,
                value,
            } => {
                if !(0.0..=channel.maximum()).contains(&value) {
                    return Err(Error::Invalid(format!(
                        "{channel:?} pressure out of range: {value}"
                    )));
                }
                let n = &mut self.points[index];
                let (width, density) = if let Some(id) = point {
                    let i = find(&n.pressure, id)?;
                    let q = &mut n.pressure[i];
                    (&mut q.weight, &mut q.second)
                } else {
                    (&mut n.weight, &mut n.second)
                };
                match channel {
                    PressureChannel::Width => *width = value,
                    PressureChannel::Density => *density = value,
                }
            }
            PressureEdit::Insert { at } => {
                if !(0.0 < at && at < 1.0) || marks.iter().any(|q| q.pos == at) {
                    return Err(Error::Invalid(
                        "a pressure point needs a free interior arc fraction".into(),
                    ));
                }
                let (weight, second) = self.interpolated_pressure(index, at)?;
                let n = &mut self.points[index];
                let id = model::first_free_pressure_id(n);
                if id > 0xffff0000 {
                    return Err(Error::Invalid("pressure point ID exhausted".into()));
                }
                let slot = n.pressure.partition_point(|q| q.pos < at);
                n.pressure.insert(
                    slot,
                    PressurePoint {
                        id,
                        pos: at,
                        weight,
                        second,
                        rest: [0; 4],
                    },
                );
            }
            PressureEdit::Move { point, at } => {
                let i = find(marks, point)?;
                // Keep the mark on its segment, at least 1% of the segment length from
                // either end and from its neighbors. Dense imported marks can leave no gap.
                let lo = if i == 0 {
                    0.01
                } else {
                    marks[i - 1].pos + 0.01
                };
                let hi = marks.get(i + 1).map_or(0.99, |q| q.pos - 0.01);
                if !at.is_finite() || !lo.is_finite() || !hi.is_finite() || lo > hi {
                    return Err(Error::Invalid(
                        "no valid position for this pressure point".into(),
                    ));
                }
                self.points[index].pressure[i].pos = at.clamp(lo, hi);
            }
            PressureEdit::Delete { point } => {
                let i = find(marks, point)?;
                self.points[index].pressure.remove(i);
            }
        }
        Ok(())
    }
}
