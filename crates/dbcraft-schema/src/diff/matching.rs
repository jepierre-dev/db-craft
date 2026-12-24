use std::collections::{HashMap, HashSet};

use dbcraft_core::domain::schema::ObjectId;

/// Two unrelated databases would otherwise compare every table with all the others.
const MAX_SIMILARITY_CHECKS: usize = 250_000;

/// How far equal ids can be trusted when they are made of names.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ids {
    /// Either side may have been read again after the other one was made.
    MayRepeat,
    /// The second model was made by editing the first one, or both were just read: the same id
    /// is the same object, even if its name now belongs to something else.
    Exact,
}

/// What identifies an object when looking for it in the other model.
pub(crate) struct Candidate<'a> {
    pub(crate) id: &'a ObjectId,
    /// Comparable name. `None` for anonymous objects.
    pub(crate) name: Option<String>,
    /// Everything else about it. Two objects with the same shape may be the same one renamed.
    pub(crate) shape: String,
}

pub(crate) struct Match {
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// Only the shape says that they are the same object.
    pub(crate) inferred: bool,
}

pub(crate) struct Matches {
    pub(crate) pairs: Vec<Match>,
    pub(crate) removed: Vec<usize>,
    pub(crate) added: Vec<usize>,
}

/// Finds which objects are the same on both sides: by identity, then by name, and finally by
/// shape. The last step only applies when the ids cannot rule it out, and it prefers a rename to
/// a loss: at worst the user sees a rename marked as deduced instead of a drop.
pub(crate) fn match_objects(from: &[Candidate], to: &[Candidate], ids: Ids) -> Matches {
    let mut matcher = Matcher::new(from, to, ids);
    matcher.by_everything_but_similarity();
    matcher.finish()
}

/// Like `match_objects`, for shapes that are lists separated by `\0`. It also recognizes a table
/// that was renamed and had some of its columns changed.
pub(crate) fn match_tables(from: &[Candidate], to: &[Candidate], ids: Ids) -> Matches {
    let mut matcher = Matcher::new(from, to, ids);
    matcher.by_everything_but_similarity();
    matcher.by_similarity();
    matcher.finish()
}

struct Matcher<'a, 'b> {
    ids: Ids,
    from: &'b [Candidate<'a>],
    to: &'b [Candidate<'a>],
    pairs: Vec<Match>,
    used_from: Vec<bool>,
    used_to: Vec<bool>,
}

impl<'a, 'b> Matcher<'a, 'b> {
    fn new(from: &'b [Candidate<'a>], to: &'b [Candidate<'a>], ids: Ids) -> Self {
        Self {
            ids,
            from,
            to,
            pairs: Vec::new(),
            used_from: vec![false; from.len()],
            used_to: vec![false; to.len()],
        }
    }

    fn by_everything_but_similarity(&mut self) {
        self.by_id();
        self.by_name();
        self.by_shape_and_position();
        self.by_unique_shape();
    }

    fn finish(mut self) -> Matches {
        self.pairs.sort_by_key(|pair| pair.to);
        Matches {
            removed: unused(&self.used_from),
            added: unused(&self.used_to),
            pairs: self.pairs,
        }
    }

    /// Pairs what is left, most alike first, if at least two thirds of it is the same.
    fn by_similarity(&mut self) {
        let (removed, added) = (unused(&self.used_from), unused(&self.used_to));
        if removed.len() * added.len() > MAX_SIMILARITY_CHECKS {
            return;
        }
        let parts = |c: &'b Candidate<'a>| c.shape.split('\0').collect::<HashSet<&str>>();
        let added: Vec<_> = added.iter().map(|&j| (j, parts(&self.to[j]))).collect();
        let mut alike = Vec::new();
        for i in removed {
            let old = parts(&self.from[i]);
            for (j, new) in &added {
                let common = old.intersection(new).count();
                let total = old.len().max(new.len());
                let is_possible = !self.from[i].id.proves_distinct_from(self.to[*j].id);
                if is_possible && common * 3 >= total * 2 {
                    alike.push((common * 1000 / total, i, *j));
                }
            }
        }
        alike.sort_by_key(|&(score, i, j)| (std::cmp::Reverse(score), i, j));
        for (_, i, j) in alike {
            self.pair(i, j, true);
        }
    }

    fn pair(&mut self, from: usize, to: usize, inferred: bool) {
        if !self.used_from[from] && !self.used_to[to] {
            self.used_from[from] = true;
            self.used_to[to] = true;
            self.pairs.push(Match { from, to, inferred });
        }
    }

    fn by_id(&mut self) {
        let from_ids: HashMap<_, _> = self
            .from
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id, i))
            .collect();
        let to_ids: HashSet<_> = self.to.iter().map(|c| c.id).collect();
        let reread_from = reread_names(self.from, |id| to_ids.contains(id));
        let reread_to = reread_names(self.to, |id| from_ids.contains_key(id));
        for (j, to) in self.to.iter().enumerate() {
            let Some(&i) = from_ids.get(to.id) else {
                continue;
            };
            let from = &self.from[i];
            // Ids made of names repeat when a name is reused. If `users` was renamed to `people`
            // and a new `users` appeared, reading again gives `users` the id `people` has.
            let is_reused = from.name != to.name
                && (self.ids == Ids::MayRepeat || from.name.is_none() || to.name.is_none())
                && to.id.is_name_based()
                && (from.name.as_ref().is_some_and(|n| reread_to.contains(n))
                    || to.name.as_ref().is_some_and(|n| reread_from.contains(n))
                    || (from.name.is_none() || to.name.is_none()));
            // Anonymous constraints are numbered, so the same number may be another constraint.
            let is_other = to.name.is_none() && to.id.is_name_based() && from.shape != to.shape;
            if !is_reused && !is_other {
                self.pair(i, j, false);
            }
        }
    }

    fn by_name(&mut self) {
        let mut names = HashMap::new();
        for (i, from) in self.from.iter().enumerate() {
            if let Some(name) = from.name.as_ref().filter(|_| !self.used_from[i]) {
                names.insert(name, i);
            }
        }
        for (j, to) in self.to.iter().enumerate() {
            if let Some(&i) = to.name.as_ref().and_then(|name| names.get(name)) {
                self.pair(i, j, false);
            }
        }
    }

    fn by_shape_and_position(&mut self) {
        for i in 0..self.from.len().min(self.to.len()) {
            if self.may_be_same(i, i) {
                self.pair(i, i, true);
            }
        }
    }

    fn by_unique_shape(&mut self) {
        let mut shapes: HashMap<&str, (Vec<usize>, Vec<usize>)> = HashMap::new();
        for (i, from) in self.from.iter().enumerate() {
            if !self.used_from[i] {
                shapes.entry(&from.shape).or_default().0.push(i);
            }
        }
        for (j, to) in self.to.iter().enumerate() {
            if !self.used_to[j] {
                shapes.entry(&to.shape).or_default().1.push(j);
            }
        }
        for (from, to) in shapes.into_values() {
            if let ([i], [j]) = (from.as_slice(), to.as_slice()) {
                if self.may_be_same(*i, *j) {
                    self.pair(*i, *j, true);
                }
            }
        }
    }

    fn may_be_same(&self, i: usize, j: usize) -> bool {
        let (from, to) = (&self.from[i], &self.to[j]);
        !self.used_from[i]
            && !self.used_to[j]
            && from.shape == to.shape
            && !from.id.proves_distinct_from(to.id)
    }
}

fn unused(used: &[bool]) -> Vec<usize> {
    let free = used.iter().enumerate().filter(|(_, used)| !**used);
    free.map(|(i, _)| i).collect()
}

/// Names of the objects read from a database after the other model was made.
fn reread_names(side: &[Candidate], other_has: impl Fn(&ObjectId) -> bool) -> HashSet<String> {
    let reread = side
        .iter()
        .filter(|c| c.id.is_name_based() && !other_has(c.id));
    reread.filter_map(|c| c.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(from: &[(&ObjectId, &str)], to: &[(&ObjectId, &str)]) -> Vec<(String, String)> {
        let side = |items: &[(&ObjectId, &str)]| -> Vec<(ObjectId, String)> {
            let owned = items.iter().map(|(id, n)| ((*id).clone(), n.to_string()));
            owned.collect()
        };
        let (from, to) = (side(from), side(to));
        let candidates = |items: &'static [(ObjectId, String)]| -> Vec<Candidate<'static>> {
            let all = items.iter().map(|(id, name)| Candidate {
                id,
                name: Some(name.clone()),
                shape: String::new(),
            });
            all.collect()
        };
        let from: &'static [_] = Box::leak(from.into_boxed_slice());
        let to: &'static [_] = Box::leak(to.into_boxed_slice());
        let matches = match_objects(&candidates(from), &candidates(to), Ids::MayRepeat);
        let pairs = matches.pairs.iter();
        pairs
            .map(|m| (from[m.from].1.clone(), to[m.to].1.clone()))
            .collect()
    }

    fn pair(from: &str, to: &str) -> (String, String) {
        (from.to_string(), to.to_string())
    }

    #[test]
    fn a_name_reused_in_the_model_is_not_confused_with_the_original() {
        let users = ObjectId::from_name("users");
        let new = ObjectId::generate();
        let edited = [(&users, "people"), (&new, "users")];
        assert_eq!(
            run(&[(&users, "users")], &edited),
            [pair("users", "people")]
        );
        // Reading the database once that design has been applied.
        let people = ObjectId::from_name("people");
        assert_eq!(
            run(&edited, &[(&people, "people"), (&users, "users")]),
            [pair("people", "people"), pair("users", "users")]
        );
    }

    #[test]
    fn two_objects_can_swap_their_names() {
        let (a, b) = (ObjectId::from_name("a"), ObjectId::from_name("b"));
        assert_eq!(
            run(&[(&a, "a"), (&b, "b")], &[(&a, "b"), (&b, "a")]),
            [pair("a", "b"), pair("b", "a")]
        );
    }
}
