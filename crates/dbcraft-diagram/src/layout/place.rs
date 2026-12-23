use std::collections::BTreeMap;

use super::components::Group;
use super::slots::Slots;
use super::TABLE_GAP;
use crate::geometry::Point;
use crate::route;

const PASSES: usize = 24;
/// Free space between the tables and the first vertical line. Self-references fit in it.
const GAP_MARGIN: f32 = 34.0;
const TRUNK_SPACING: f32 = 11.0;
/// Pull of every slot towards the middle, compared with that of one line. Keeps groups compact.
const GRAVITY: f32 = 0.12;
/// Space between two lines that cross the same layer side by side.
const LANE_GAP: f32 = 4.0;

/// A group in its own coordinates, starting at the origin.
pub(crate) struct Placed {
    pub tables: Vec<(usize, Point)>,
    pub routes: Vec<(usize, Vec<Point>)>,
    pub width: f32,
    pub height: f32,
}

pub(crate) fn place(grid: &Slots, group: &Group, sizes: &[(f32, f32)]) -> Placed {
    let y = vertical(grid);
    let trunk_lanes: Vec<Trunks> = (0..grid.gaps.len())
        .map(|gap| Trunks::assign(grid, gap, &y))
        .collect();

    // Layers from left to right, each as wide as its widest table.
    let mut layer_x = Vec::with_capacity(grid.layers.len());
    let mut x = 0.0;
    for (i, layer) in grid.layers.iter().enumerate() {
        let width = layer
            .iter()
            .filter_map(|&s| grid.slots[s].table)
            .map(|t| sizes[t].0)
            .fold(0.0, f32::max);
        layer_x.push((x, x + width));
        let lanes = trunk_lanes.get(i).map_or(0, |t| t.count);
        x += width + GAP_MARGIN * 2.0 + lanes.saturating_sub(1) as f32 * TRUNK_SPACING;
    }

    let mut height = 0.0_f32;
    let mut tables = Vec::with_capacity(group.tables.len());
    let mut left_edge = vec![0.0; grid.slots.len()];
    let mut right_edge = vec![0.0; grid.slots.len()];
    for (layer, &(start, end)) in grid.layers.iter().zip(&layer_x) {
        for &slot in layer {
            height = height.max(y[slot] + grid.slots[slot].height);
            (left_edge[slot], right_edge[slot]) = (start, end);
            if let Some(table) = grid.slots[slot].table {
                right_edge[slot] = start + sizes[table].0;
                tables.push((table, Point::new(start, y[slot])));
            }
        }
    }

    let first_gap: BTreeMap<usize, usize> = grid
        .layers
        .iter()
        .enumerate()
        .flat_map(|(i, layer)| layer.iter().map(move |&s| (s, i)))
        .collect();
    let routes = group
        .links
        .iter()
        .zip(&grid.chains)
        .zip(&grid.trunks)
        .map(|((link, chain), &trunk)| {
            let parent_first = grid.slots[chain[0]].table == Some(link.parent);
            let (first, last) = if parent_first {
                (link.parent_offset, link.child_offset)
            } else {
                (link.child_offset, link.parent_offset)
            };
            let middle = |slot: usize, end: f32| match grid.slots[slot].table {
                Some(_) => y[slot] + end,
                None => y[slot] + grid.slots[slot].height * 0.5,
            };
            let gaps = first_gap[&chain[0]]..;
            let mut points = Vec::with_capacity(chain.len() * 4);
            for (gap, pair) in gaps.zip(chain.windows(2)) {
                let (from_y, to_y) = (middle(pair[0], first), middle(pair[1], last));
                let trunk_x = layer_x[gap].1
                    + GAP_MARGIN
                    + trunk_lanes[gap].lane[&trunk] as f32 * TRUNK_SPACING;
                points.extend([
                    Point::new(right_edge[pair[0]], from_y),
                    Point::new(trunk_x, from_y),
                    Point::new(trunk_x, to_y),
                    Point::new(left_edge[pair[1]], to_y),
                ]);
            }
            // Routes go from the foreign key to the referenced column.
            if parent_first {
                points.reverse();
            }
            (link.relation, route::simplify(points))
        })
        .collect();

    Placed {
        tables,
        routes,
        width: layer_x.last().map_or(0.0, |l| l.1),
        height,
    }
}

/// Top of each slot: as aligned with its neighbors as the order and the spacing allow.
fn vertical(grid: &Slots) -> Vec<f32> {
    let mut y = vec![0.0_f32; grid.slots.len()];
    for layer in &grid.layers {
        let mut top = 0.0;
        for (i, &slot) in layer.iter().enumerate() {
            y[slot] = top;
            let next = layer.get(i + 1).copied();
            top += grid.slots[slot].height + next.map_or(0.0, |n| spacing(grid, slot, n));
        }
        // Centered on zero, which is where the gravity pulls.
        for &slot in layer {
            y[slot] -= top * 0.5;
        }
    }
    for pass in 0..PASSES {
        let layers = grid.layers.len();
        for i in 0..layers {
            let layer = if pass % 2 == 0 { i } else { layers - 1 - i };
            align_layer(grid, layer, &mut y);
        }
    }
    let top = y.iter().copied().fold(f32::INFINITY, f32::min);
    for value in &mut y {
        *value = (*value - top).round();
    }
    y
}

fn spacing(grid: &Slots, above: usize, below: usize) -> f32 {
    match (grid.slots[above].table, grid.slots[below].table) {
        (None, None) => LANE_GAP,
        (Some(_), Some(_)) => TABLE_GAP,
        _ => TABLE_GAP * 0.5,
    }
}

/// Moves a layer to the positions closest to the desired ones that keep order and spacing.
/// Without the spacing that is an isotonic regression, solved by merging the blocks that collide.
fn align_layer(grid: &Slots, layer: usize, y: &mut [f32]) {
    let order = &grid.layers[layer];
    let mut desired: BTreeMap<usize, (f32, f32)> = BTreeMap::new();
    if layer > 0 {
        for s in &grid.gaps[layer - 1] {
            let entry = desired.entry(s.right).or_default();
            entry.0 += y[s.left] + s.left_offset - s.right_offset;
            entry.1 += 1.0;
        }
    }
    if let Some(gap) = grid.gaps.get(layer) {
        for s in gap {
            let entry = desired.entry(s.left).or_default();
            entry.0 += y[s.right] + s.right_offset - s.left_offset;
            entry.1 += 1.0;
        }
    }

    struct Block {
        sum: f32,
        weight: f32,
        len: usize,
    }
    let mut stacked = Vec::with_capacity(order.len());
    let mut blocks: Vec<Block> = Vec::new();
    let mut top = 0.0;
    for (i, &slot) in order.iter().enumerate() {
        if i > 0 {
            let above = order[i - 1];
            top += grid.slots[above].height + spacing(grid, above, slot);
        }
        stacked.push(top);
        let (sum, weight) = desired.get(&slot).copied().unwrap_or_default();
        let centered = -grid.slots[slot].height * 0.5;
        let (sum, weight) = (sum + centered * GRAVITY, weight + GRAVITY);
        blocks.push(Block {
            sum: sum - top * weight,
            weight,
            len: 1,
        });
        while let [.., a, b] = blocks.as_slice() {
            if a.sum / a.weight <= b.sum / b.weight {
                break;
            }
            let b = blocks.pop().expect("there are at least two");
            let a = blocks.last_mut().expect("there are at least two");
            a.sum += b.sum;
            a.weight += b.weight;
            a.len += b.len;
        }
    }
    let mut i = 0;
    for block in blocks {
        let shift = block.sum / block.weight;
        for _ in 0..block.len {
            y[order[i]] = shift + stacked[i];
            i += 1;
        }
    }
}

/// Vertical lines of a gap, spread so that two trunks never run one over the other.
struct Trunks {
    lane: BTreeMap<usize, usize>,
    count: usize,
}

impl Trunks {
    fn assign(grid: &Slots, gap: usize, y: &[f32]) -> Self {
        let mut spans: BTreeMap<usize, (f32, f32)> = BTreeMap::new();
        for s in &grid.gaps[gap] {
            let (a, b) = (y[s.left] + s.left_offset, y[s.right] + s.right_offset);
            let span = spans
                .entry(s.trunk)
                .or_insert((f32::INFINITY, f32::NEG_INFINITY));
            span.0 = span.0.min(a).min(b);
            span.1 = span.1.max(a).max(b);
        }
        let mut sorted: Vec<(usize, (f32, f32))> = spans.into_iter().collect();
        sorted.sort_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then(a.0.cmp(&b.0)));

        let mut lane_end: Vec<f32> = Vec::new();
        let mut lane = BTreeMap::new();
        for (trunk, (start, end)) in sorted {
            let free = lane_end.iter().position(|&e| e + TRUNK_SPACING < start);
            let chosen = free.unwrap_or_else(|| {
                lane_end.push(0.0);
                lane_end.len() - 1
            });
            lane_end[chosen] = end;
            lane.insert(trunk, chosen);
        }
        Self {
            lane,
            count: lane_end.len(),
        }
    }
}
