use super::components::Group;
use super::slots::Slots;
use super::TABLE_GAP;

/// Layer of each table of the group. Both ends of a link always get different layers.
pub(crate) fn assign(group: &Group) -> Vec<usize> {
    let n = group.tables.len();
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for link in &group.links {
        let (from, to) = (group.local(link.parent), group.local(link.child));
        out[from].push(to);
    }
    for targets in &mut out {
        targets.sort_unstable();
        targets.dedup();
    }

    let (order, forward) = break_cycles(&out);
    let mut rank = vec![0usize; n];
    for &node in &order {
        for &next in &forward[node] {
            rank[next] = rank[next].max(rank[node] + 1);
        }
    }

    // Tables that reference nothing start at the far left: bring them next to who uses them.
    let mut has_parent = vec![false; n];
    for targets in &forward {
        for &t in targets {
            has_parent[t] = true;
        }
    }
    for node in 0..n {
        if !has_parent[node] {
            if let Some(nearest) = forward[node].iter().map(|&t| rank[t]).min() {
                rank[node] = nearest - 1;
            }
        }
    }
    compact(&mut rank);
    rank
}

/// Lines the tables up so that few arrows go backwards, and turns those around: tables that
/// reference nothing go first, the ones nobody references last, and in a cycle the most
/// referenced one opens the way (Eades, Lin and Smyth's greedy heuristic). Returns the line and
/// the resulting arrows, which have no cycles.
fn break_cycles(out: &[Vec<usize>]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let n = out.len();
    let mut back = vec![Vec::new(); n];
    for (from, targets) in out.iter().enumerate() {
        for &to in targets {
            back[to].push(from);
        }
    }
    let mut leaving: Vec<usize> = out.iter().map(Vec::len).collect();
    let mut arriving: Vec<usize> = back.iter().map(Vec::len).collect();
    let mut placed = vec![false; n];
    let (mut first, mut last) = (Vec::with_capacity(n), Vec::new());
    let mut free: Vec<usize> = (0..n)
        .rev()
        .filter(|&i| leaving[i] == 0 || arriving[i] == 0)
        .collect();
    loop {
        let next = free.pop().or_else(|| {
            let left = (0..n).rev().filter(|&i| !placed[i]);
            left.max_by_key(|&i| leaving[i] as isize - arriving[i] as isize)
        });
        let Some(node) = next else { break };
        if placed[node] {
            continue;
        }
        placed[node] = true;
        if leaving[node] == 0 && arriving[node] > 0 {
            last.push(node);
        } else {
            first.push(node);
        }
        for &to in &out[node] {
            arriving[to] -= 1;
            if arriving[to] == 0 && !placed[to] {
                free.push(to);
            }
        }
        for &from in &back[node] {
            leaving[from] -= 1;
            if leaving[from] == 0 && !placed[from] {
                free.push(from);
            }
        }
    }
    first.extend(last.into_iter().rev());

    let mut position = vec![0; n];
    for (i, &node) in first.iter().enumerate() {
        position[node] = i;
    }
    let mut forward = vec![Vec::new(); n];
    for (from, targets) in out.iter().enumerate() {
        for &to in targets {
            let backwards = position[from] > position[to];
            let (a, b) = if backwards { (to, from) } else { (from, to) };
            forward[a].push(b);
        }
    }
    (first, forward)
}

/// Removes the layers left without tables.
fn compact(rank: &mut [usize]) {
    let mut used = rank.to_vec();
    used.sort_unstable();
    used.dedup();
    for r in rank {
        *r = used.binary_search(r).expect("every rank is in the list");
    }
}

/// Splits the layers that are too tall into consecutive ones, following their current order.
pub(crate) fn fold_tall(grid: &Slots, group: &Group, sizes: &[(f32, f32)]) -> Vec<usize> {
    let mut area = 0.0;
    let mut tallest = 0.0_f32;
    for &table in &group.tables {
        let (w, h) = sizes[table];
        area += (w + 120.0) * (h + TABLE_GAP);
        tallest = tallest.max(h);
    }
    let limit = (area * 0.8).sqrt().max(tallest + TABLE_GAP).max(900.0);

    let mut folded = vec![0; group.tables.len()];
    let mut next = 0;
    for layer in &grid.layers {
        let mut filled = 0.0;
        for &slot in layer {
            let Some(table) = grid.slots[slot].table else {
                continue;
            };
            let height = sizes[table].1 + TABLE_GAP;
            if filled > 0.0 && filled + height > limit {
                next += 1;
                filled = 0.0;
            }
            filled += height;
            folded[group.local(table)] = next;
        }
        next += 1;
    }
    folded
}
