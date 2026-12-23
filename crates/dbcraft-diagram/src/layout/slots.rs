use std::collections::BTreeMap;

use super::components::Group;

/// Vertical space reserved for a line that crosses a layer.
const LANE_HEIGHT: f32 = 14.0;

/// Something that takes up space in a layer: a table, or the lane of a line passing through.
#[derive(Clone, Debug)]
pub(crate) struct Slot {
    pub table: Option<usize>,
    pub height: f32,
}

/// Piece of a line between two consecutive layers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment {
    pub left: usize,
    pub left_offset: f32,
    pub right: usize,
    pub right_offset: f32,
    /// Lines to the same column share it, and are drawn as a single trunk.
    pub trunk: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Slots {
    pub slots: Vec<Slot>,
    /// Slots of each layer, from top to bottom.
    pub layers: Vec<Vec<usize>>,
    /// `gaps[i]` joins layers `i` and `i + 1`.
    pub gaps: Vec<Vec<Segment>>,
    /// For each link of the group, its slots from the leftmost table to the rightmost one.
    pub chains: Vec<Vec<usize>>,
    /// For each link, the trunk it belongs to.
    pub trunks: Vec<usize>,
}

impl Slots {
    pub fn build(group: &Group, sizes: &[(f32, f32)], rank: &[usize]) -> Self {
        let layer_count = rank.iter().max().map_or(0, |r| r + 1);
        let mut this = Slots {
            slots: group
                .tables
                .iter()
                .map(|&table| Slot {
                    table: Some(table),
                    height: sizes[table].1,
                })
                .collect(),
            layers: vec![Vec::new(); layer_count],
            gaps: vec![Vec::new(); layer_count.saturating_sub(1)],
            ..Slots::default()
        };
        for (slot, &layer) in rank.iter().enumerate() {
            this.layers[layer].push(slot);
        }

        // Keyed by referenced column: all its lines are the same trunk and share their lanes.
        let mut trunks: BTreeMap<(usize, i32), usize> = BTreeMap::new();
        let mut lanes: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for link in &group.links {
            let (parent, child) = (group.local(link.parent), group.local(link.child));
            let count = trunks.len();
            let trunk = *trunks
                .entry((parent, link.parent_offset as i32))
                .or_insert(count);
            let parent_first = rank[parent] < rank[child];
            let (first, first_offset, last, last_offset) = if parent_first {
                (parent, link.parent_offset, child, link.child_offset)
            } else {
                (child, link.child_offset, parent, link.parent_offset)
            };

            let mut chain = vec![first];
            for layer in rank[first] + 1..rank[last] {
                let slots = &mut this.slots;
                let layers = &mut this.layers;
                let lane = *lanes.entry((trunk, layer)).or_insert_with(|| {
                    slots.push(Slot {
                        table: None,
                        height: LANE_HEIGHT,
                    });
                    layers[layer].push(slots.len() - 1);
                    slots.len() - 1
                });
                chain.push(lane);
            }
            chain.push(last);

            for (step, pair) in chain.windows(2).enumerate() {
                let offset = |slot: usize, own: f32| match this.slots[slot].table {
                    Some(_) => own,
                    None => LANE_HEIGHT * 0.5,
                };
                let segment = Segment {
                    left: pair[0],
                    left_offset: offset(pair[0], first_offset),
                    right: pair[1],
                    right_offset: offset(pair[1], last_offset),
                    trunk,
                };
                let gap = &mut this.gaps[rank[first] + step];
                if !gap.contains(&segment) {
                    gap.push(segment);
                }
            }
            this.chains.push(chain);
            this.trunks.push(trunk);
        }
        // Lines start in the middle of the layer. At the end, where they were added, the tables
        // of a folded layer would hang below the previous ones like a staircase.
        for layer in &mut this.layers {
            let tables = layer.partition_point(|&slot| slot < rank.len());
            layer[tables / 2..].rotate_left(tables - tables / 2);
        }
        this
    }
}
