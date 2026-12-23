//! Tables that have grown over their neighbours.

use crate::geometry::{Point, Rect};
use crate::layout::TABLE_GAP;
use crate::scene::CELL;
use crate::spatial::GridIndex;

/// How far to look for obstacles at first. It doubles until there is room.
const REACH: f32 = 400.0;

/// Pushes apart the tables that now cover each other and before did not. One that is
/// not `fixed` moves if there is any, as little as possible. Returns the pairs where both were
/// fixed: the one that stays and the one that had to move anyway.
///
/// Each table is its previous place, if it had one, and the current one.
pub fn spread(
    before: &[Option<Rect>],
    now: &mut [Option<Rect>],
    fixed: &[bool],
) -> Vec<(usize, usize)> {
    let mut index = GridIndex::new(CELL);
    for (table, rect) in now.iter().enumerate() {
        if let Some(rect) = rect {
            index.insert(table as u32, *rect);
        }
    }
    let is_fixed = |table: usize| fixed.get(table).copied().unwrap_or_default();
    let mut pushed = Vec::new();
    for table in 0..now.len() {
        // What it covers changes as soon as something moves.
        while let Some((a, b)) = newly_covered(table, before, now, &index) {
            // On a tie the one that has grown stays, and the other one makes room.
            let has_grown = now[a].map(|r| r.height()) > before[a].map(|r| r.height());
            let pair = if has_grown { [b, a] } else { [a, b] };
            let both_fixed = pair.into_iter().all(is_fixed);
            // Of two fixed ones, always the one that has not grown.
            let moves = pair.into_iter().take(if both_fixed { 1 } else { 2 });
            let moves = moves.filter(|&t| both_fixed || !is_fixed(t));
            let nearest = moves
                .filter_map(|t| {
                    let rect = now[t]?;
                    let free = nearest_free(t, rect, now, &index);
                    Some((t, rect, free, distance(rect.min, free.min)))
                })
                .min_by(|x, y| x.3.total_cmp(&y.3));
            let Some((moved, old, free, _)) = nearest else {
                break;
            };
            index.remove(moved as u32, old);
            index.insert(moved as u32, free);
            now[moved] = Some(free);
            if both_fixed {
                pushed.push((if moved == a { b } else { a }, moved));
            }
        }
    }
    pushed
}

fn newly_covered(
    table: usize,
    before: &[Option<Rect>],
    now: &[Option<Rect>],
    index: &GridIndex,
) -> Option<(usize, usize)> {
    let rect = now[table]?;
    index
        .query(rect)
        .into_iter()
        .map(|other| other as usize)
        .filter(|&other| other > table)
        .filter(|&other| now[other].is_some_and(|r| r.overlaps(&rect)))
        // One over the other since before: somebody put it there.
        .find(|&other| match (before[table], before[other]) {
            (Some(a), Some(b)) => !a.overlaps(&b),
            _ => true,
        })
        .map(|other| (table, other))
}

/// The nearest place without anything, leaving the usual gap. The best corner is always at the
/// height or at the side of some obstacle, so there are few to try.
fn nearest_free(table: usize, rect: Rect, now: &[Option<Rect>], index: &GridIndex) -> Rect {
    let (width, height) = (rect.width(), rect.height());
    let mut reach = REACH;
    loop {
        let obstacles: Vec<Rect> = index
            .query(rect.expanded(reach))
            .into_iter()
            .filter(|&i| i as usize != table)
            .filter_map(|i| now[i as usize])
            .collect();
        let mut xs = vec![rect.min.x];
        let mut ys = vec![rect.min.y];
        for other in &obstacles {
            xs.extend([other.min.x - TABLE_GAP - width, other.max.x + TABLE_GAP]);
            ys.extend([other.min.y - TABLE_GAP - height, other.max.y + TABLE_GAP]);
        }
        let mut best: Option<(f32, Rect)> = None;
        for &x in &xs {
            for &y in &ys {
                let far = distance(rect.min, Point::new(x, y));
                // Farther than this there may be obstacles that have not been looked at.
                if far > reach - TABLE_GAP || best.is_some_and(|(d, _)| d <= far) {
                    continue;
                }
                let tried = Rect::new(x, y, width, height);
                let room = tried.expanded(TABLE_GAP - 0.5);
                if !obstacles.iter().any(|other| other.overlaps(&room)) {
                    best = Some((far, tried));
                }
            }
        }
        if let Some((_, free)) = best {
            return free;
        }
        reach *= 2.0;
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}
