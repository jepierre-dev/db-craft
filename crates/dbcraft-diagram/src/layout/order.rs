use super::slots::{Segment, Slots};

const SWEEPS: usize = 12;

/// Reorders each layer so that the lines between layers cross as little as possible.
pub(crate) fn reduce_crossings(grid: &mut Slots) {
    let mut position = vec![0.0_f32; grid.slots.len()];
    for layer in &grid.layers {
        number(layer, &mut position);
    }
    let mut best = grid.layers.clone();
    let mut fewest = crossings(grid, &position);
    for sweep in 0..SWEEPS {
        if fewest == 0 {
            break;
        }
        let last = grid.layers.len() - 1;
        if sweep % 2 == 0 {
            for layer in 1..=last {
                sort_layer(grid, layer, layer - 1, &mut position);
            }
        } else {
            for layer in (0..last).rev() {
                sort_layer(grid, layer, layer, &mut position);
            }
        }
        let count = crossings(grid, &position);
        if count < fewest {
            fewest = count;
            best.clone_from(&grid.layers);
        }
    }
    grid.layers = best;
}

fn number(layer: &[usize], position: &mut [f32]) {
    for (i, &slot) in layer.iter().enumerate() {
        position[slot] = i as f32;
    }
}

/// Sorts a layer by the average position of its neighbors across `gap`.
fn sort_layer(grid: &mut Slots, layer: usize, gap: usize, position: &mut [f32]) {
    let mut sum = vec![(0.0_f32, 0.0_f32); grid.slots.len()];
    for segment in &grid.gaps[gap] {
        let (own, other) = if gap == layer {
            (segment.left, right_end(grid, segment, position))
        } else {
            (segment.right, left_end(grid, segment, position))
        };
        sum[own].0 += other;
        sum[own].1 += 1.0;
    }
    let key = |slot: usize| match sum[slot] {
        // Without neighbors on this side it stays where it was.
        (_, 0.0) => position[slot],
        (total, count) => total / count,
    };
    let mut keyed: Vec<(f32, usize)> = grid.layers[layer].iter().map(|&s| (key(s), s)).collect();
    // Stable, so ties keep the previous order.
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
    grid.layers[layer] = keyed.into_iter().map(|(_, slot)| slot).collect();
    number(&grid.layers[layer], position);
}

// The column counts too: two lines from the same table also cross if their columns are swapped.
fn left_end(grid: &Slots, segment: &Segment, position: &[f32]) -> f32 {
    position[segment.left] + 0.9 * segment.left_offset / grid.slots[segment.left].height
}

fn right_end(grid: &Slots, segment: &Segment, position: &[f32]) -> f32 {
    position[segment.right] + 0.9 * segment.right_offset / grid.slots[segment.right].height
}

fn crossings(grid: &Slots, position: &[f32]) -> usize {
    grid.gaps
        .iter()
        .map(|gap| {
            let mut ends: Vec<(f32, f32)> = gap
                .iter()
                .map(|s| (left_end(grid, s, position), right_end(grid, s, position)))
                .collect();
            ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            inversions(&ends.iter().map(|e| e.1).collect::<Vec<_>>())
        })
        .sum()
}

/// Pairs out of order, counted with a Fenwick tree in `O(n log n)`.
fn inversions(values: &[f32]) -> usize {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.dedup();
    let mut tree = vec![0usize; sorted.len() + 1];
    let mut total = 0;
    for (seen, value) in values.iter().enumerate() {
        let rank = sorted.partition_point(|v| v < value) + 1;
        let mut not_greater = 0;
        let mut i = rank;
        while i > 0 {
            not_greater += tree[i];
            i &= i - 1;
        }
        total += seen - not_greater;
        let mut i = rank;
        while i < tree.len() {
            tree[i] += 1;
            i += i - (i & (i - 1));
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_pairs_out_of_order() {
        assert_eq!(inversions(&[1.0, 2.0, 3.0]), 0);
        assert_eq!(inversions(&[3.0, 2.0, 1.0]), 3);
        assert_eq!(inversions(&[2.0, 2.0, 1.0]), 2);
        assert_eq!(inversions(&[]), 0);
    }
}
