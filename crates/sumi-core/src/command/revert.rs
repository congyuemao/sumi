//! Undo records, snapshots, and restoring document state.

use super::{Editor, tree};
use crate::error::{Error, Result};
use crate::layer::{Layer, LayerId, LayerMask, LayerProps};
use crate::selection::{Mask, Tiles};
use crate::tile::{Tile, TileKey};
use std::sync::Arc;

/// Mask tiles to put back (None = tile did not exist).
pub(super) type MaskTiles = Vec<(TileKey, Option<Box<[f32]>>)>;

#[derive(Clone)]
pub(super) enum Revert {
    CanvasBackground(crate::CanvasBackground),
    EffectColor(crate::EffectColor),
    /// Put these tiles back (None = tile did not exist).
    Tiles {
        layer: LayerId,
        tiles: Vec<(TileKey, Option<Tile>)>,
    },
    /// Put these tiles of the layer's mask back.
    MaskTiles {
        layer: LayerId,
        tiles: MaskTiles,
    },
    /// Put this mask back (`None` = the layer had no mask).
    Mask {
        layer: LayerId,
        mask: Option<LayerMask>,
    },
    MaskEnabled {
        layer: LayerId,
        enabled: bool,
    },
    RemoveLayer {
        layer: LayerId,
    },
    InsertLayer {
        parent: Option<LayerId>,
        index: usize,
        layer: Box<Layer>,
    },
    Props {
        layer: LayerId,
        props: LayerProps,
    },
    Move {
        layer: LayerId,
        parent: Option<LayerId>,
        index: usize,
    },
    Print {
        resolution: u32,
        flags: [u8; 2],
    },
    /// Put this selection back.
    Selection {
        mask: Arc<Mask>,
    },
    /// Put back a layer's vector objects (`None` = not a pen layer).
    Text {
        layer: LayerId,
        text: Option<Arc<crate::text::TextLayer>>,
    },
    SymmetryRuler {
        layer: LayerId,
        ruler: Option<Arc<crate::symmruler::SymmetryRuler>>,
    },
    PerspectiveRuler {
        layer: LayerId,
        ruler: Option<Arc<crate::persruler::PerspectiveRuler>>,
    },
    Grid {
        layer: LayerId,
        grid: Option<Arc<crate::persgrid::PerspectiveGrid>>,
    },
    Linework {
        layer: LayerId,
        linework: Option<Arc<crate::linework::Linework>>,
    },
    /// Several reverts that make one undo step (e.g. a move: tiles and the
    /// selection that moved with them). Applied last to first.
    Group(Vec<Revert>),
    /// Put back the canvas size, every raster layer's tiles and every
    /// layer's mask (by layer id) and the selection.
    Canvas {
        width: u32,
        height: u32,
        layers: Vec<(LayerId, Tiles)>,
        masks: Vec<(LayerId, Arc<Mask>)>,
        selection: Arc<Mask>,
    },
    /// The record was moved out of memory ([`super::SpillStore`]); it is read back
    /// before it is applied.
    Spilled {
        record: super::spill::Record,
    },
}

impl Revert {
    /// Compare just the raster snapshots of a stroke, including pen groups.
    pub(super) fn changed_layer_pixels(&self, doc: &crate::Document) -> bool {
        match self {
            Self::Tiles { layer, tiles } => doc.layer(*layer).is_ok_and(|l| {
                tiles.iter().any(|(key, before)| {
                    doc.tile_pixels_changed(*key, before.as_ref(), l.tiles.get(key))
                })
            }),
            Self::Group(parts) => parts.iter().any(|part| part.changed_layer_pixels(doc)),
            _ => false,
        }
    }
}

impl Editor {
    pub(super) fn revert(&mut self, revert: Revert) -> Result<Revert> {
        let doc = &mut self.doc;
        Ok(match revert {
            Revert::EffectColor(color) => {
                Revert::EffectColor(std::mem::replace(&mut doc.effect_color, color))
            }
            Revert::CanvasBackground(background) => {
                Revert::CanvasBackground(doc.set_canvas_background(background))
            }
            Revert::Tiles { layer, tiles } => {
                let l = doc.layer_mut(layer)?;
                let mut inverse = Vec::with_capacity(tiles.len());
                for (key, tile) in tiles {
                    let current = match tile {
                        Some(t) => l.tiles.insert(key, t),
                        None => l.tiles.remove(&key),
                    };
                    inverse.push((key, current));
                }
                Revert::Tiles {
                    layer,
                    tiles: inverse,
                }
            }
            Revert::MaskTiles { layer, tiles } => {
                let m = doc
                    .layer_mut(layer)?
                    .mask
                    .as_mut()
                    .ok_or_else(|| Error::Invalid(format!("layer {layer} has no mask")))?;
                Revert::MaskTiles {
                    layer,
                    tiles: swap_mask_tiles(m.hide_mut(), tiles),
                }
            }
            Revert::Mask { layer, mask } => {
                let l = doc.layer_mut(layer)?;
                Revert::Mask {
                    layer,
                    mask: std::mem::replace(&mut l.mask, mask),
                }
            }
            Revert::MaskEnabled { layer, enabled } => {
                let m = doc
                    .layer_mut(layer)?
                    .mask
                    .as_mut()
                    .ok_or_else(|| Error::Invalid(format!("layer {layer} has no mask")))?;
                Revert::MaskEnabled {
                    layer,
                    enabled: std::mem::replace(&mut m.enabled, enabled),
                }
            }
            Revert::RemoveLayer { layer } => tree::remove(doc, layer)?,
            Revert::InsertLayer {
                parent,
                index,
                layer,
            } => tree::insert(doc, parent, index, *layer)?,
            Revert::Props { layer, props } => {
                let l = doc.layer_mut(layer)?;
                let old = std::mem::replace(&mut l.props, props);
                Revert::Props { layer, props: old }
            }
            Revert::Move {
                layer,
                parent,
                index,
            } => tree::relocate(doc, layer, parent, index)?,
            Revert::Print { resolution, flags } => Revert::Print {
                resolution: std::mem::replace(&mut doc.resolution, resolution),
                flags: std::mem::replace(&mut doc.file_extra.flags, flags),
            },
            Revert::Selection { mask } => Revert::Selection {
                mask: std::mem::replace(&mut doc.selection, mask),
            },
            Revert::Text { layer, text } => Revert::Text {
                layer,
                text: std::mem::replace(&mut doc.layer_mut(layer)?.text, text),
            },
            Revert::SymmetryRuler { layer, ruler } => Revert::SymmetryRuler {
                layer,
                ruler: std::mem::replace(&mut doc.layer_mut(layer)?.symm, ruler),
            },
            Revert::PerspectiveRuler { layer, ruler } => Revert::PerspectiveRuler {
                layer,
                ruler: std::mem::replace(&mut doc.layer_mut(layer)?.pers, ruler),
            },
            Revert::Grid { layer, grid } => Revert::Grid {
                layer,
                grid: std::mem::replace(&mut doc.layer_mut(layer)?.grid, grid),
            },
            Revert::Linework { layer, linework } => Revert::Linework {
                layer,
                linework: std::mem::replace(&mut doc.layer_mut(layer)?.linework, linework),
            },
            Revert::Spilled { .. } => {
                // undo/redo read spilled records back before applying them
                return Err(Error::Invalid(
                    "a spilled undo record was not loaded".into(),
                ));
            }
            Revert::Group(parts) => {
                // Parts are applied last to first. Their inverses are collected
                // in that order, so applying the inverse group (again last to
                // first) redoes the steps in their original order.
                let mut inverse = Vec::with_capacity(parts.len());
                for part in parts.into_iter().rev() {
                    inverse.push(self.revert(part)?);
                }
                Revert::Group(inverse)
            }
            Revert::Canvas {
                width,
                height,
                layers,
                masks,
                selection,
            } => {
                // check every layer first, so a failure changes nothing
                for (id, _) in &layers {
                    doc.layer(*id)?;
                }
                for (id, _) in &masks {
                    if doc.layer(*id)?.mask.is_none() {
                        return Err(Error::Invalid(format!("layer {id} has no mask")));
                    }
                }
                let mut old = Vec::with_capacity(layers.len());
                for (id, tiles) in layers {
                    let l = doc.layer_mut(id)?;
                    old.push((id, std::mem::replace(&mut l.tiles, tiles)));
                }
                let mut old_masks = Vec::with_capacity(masks.len());
                for (id, hide) in masks {
                    if let Some(m) = doc.layer_mut(id)?.mask.as_mut() {
                        old_masks.push((id, std::mem::replace(&mut m.hide, hide)));
                    }
                }
                let revert = Revert::Canvas {
                    width: doc.width,
                    height: doc.height,
                    layers: old,
                    masks: old_masks,
                    selection: std::mem::replace(&mut doc.selection, selection),
                };
                doc.width = width;
                doc.height = height;
                revert
            }
        })
    }
}

pub(super) fn snapshot(
    layer: &Layer,
    keys: impl Iterator<Item = TileKey>,
) -> Vec<(TileKey, Option<Tile>)> {
    keys.map(|k| (k, layer.tiles.get(&k).cloned())).collect()
}

/// Put `tiles` into `mask` (None removes the tile); returns what was there.
fn swap_mask_tiles(mask: &mut Mask, tiles: MaskTiles) -> MaskTiles {
    tiles
        .into_iter()
        .map(|(key, tile)| {
            let current = match tile {
                Some(t) => mask.tiles.insert(key, t),
                None => mask.tiles.remove(&key),
            };
            (key, current)
        })
        .collect()
}
