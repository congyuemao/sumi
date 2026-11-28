//! SAI object ids are hash keys, independent of layer order.
use std::collections::HashSet;
use sumi_core::document::MAX_LAYER_ID;

/// Keep the first occurrence of each legal, unreserved layer ID. Allocate
/// replacements only after reserving even the layers that occur later.
pub(super) fn layer_ids(raw: &[u32], reserved: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut seen: HashSet<_> = reserved.collect();
    let mut occupied = seen.clone();
    occupied.extend(raw.iter().copied());
    let mut next = 2;
    raw.iter()
        .map(|&id| {
            if (2..=MAX_LAYER_ID).contains(&id) && seen.insert(id) {
                id
            } else {
                free_id(&mut occupied, &mut next)
            }
        })
        .collect()
}

pub(super) fn free_id(occupied: &mut HashSet<u32>, next: &mut u32) -> u32 {
    loop {
        if *next > MAX_LAYER_ID {
            *next = 2;
        }
        let id = *next;
        *next += 1;
        if occupied.insert(id) {
            return id;
        }
    }
}
