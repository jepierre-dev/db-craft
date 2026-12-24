use std::borrow::Cow;
use std::collections::HashSet;

use dbcraft_core::EngineKind;

use crate::functions::{rest_of_call, Builtin};
use crate::index::ColumnName;
use crate::matching::{Pattern, Score};
use crate::names;
use crate::resolve::Resolver;
use crate::{Completions, Proposal, ProposalKind};

/// Something that matches. The text is only written for those that make it to the list.
pub(super) enum Item {
    Ready(Box<Proposal>),
    Relation(u32),
    /// To go on with one of its columns.
    RelationColumns(u32),
    Function(u32),
    Builtin(Builtin),
    ColumnName(ColumnName),
}

struct Candidate {
    score: Score,
    /// How far it is from what is being written. Lower is better.
    distance: u8,
    order: u32,
    item: Item,
}

pub(super) struct Collector<'a> {
    pub(super) resolver: &'a Resolver<'a>,
    pub(super) pattern: Pattern,
    /// The name under the cursor starts with a quote.
    pub(super) is_quoted: bool,
    /// It already has its schema, so the name goes alone.
    pub(super) is_qualified: bool,
    /// There is a parenthesis after the cursor.
    pub(super) has_arguments: bool,
    /// The user writes keywords in lowercase.
    pub(super) is_lowercase: bool,
    found: Vec<Candidate>,
}

impl<'a> Collector<'a> {
    pub(super) fn new(resolver: &'a Resolver<'a>, partial: &str) -> Self {
        Self {
            resolver,
            pattern: Pattern::new(partial),
            is_quoted: false,
            is_qualified: false,
            has_arguments: false,
            is_lowercase: false,
            found: Vec::new(),
        }
    }

    pub(super) fn engine(&self) -> EngineKind {
        self.resolver.index.engine()
    }

    /// Those with the same match go by `distance` and then by `order`.
    pub(super) fn push(
        &mut self,
        name: &str,
        distance: u8,
        order: u32,
        item: impl FnOnce() -> Item,
    ) {
        if let Some(score) = self.pattern.score(name) {
            self.push_scored(score, distance, order, item());
        }
    }

    /// Words of the language are few and well known: only what starts like them matches.
    pub(super) fn push_word(
        &mut self,
        name: &str,
        distance: u8,
        order: u32,
        item: impl FnOnce() -> Item,
    ) {
        let score = self
            .pattern
            .score(name)
            .filter(|score| score.0 < 3 && !self.is_quoted);
        if let Some(score) = score {
            self.push_scored(score, distance, order, item());
        }
    }

    pub(super) fn push_scored(&mut self, score: Score, distance: u8, order: u32, item: Item) {
        self.found.push(Candidate {
            score,
            distance,
            order,
            item,
        });
    }

    pub(super) fn write<'n>(&self, name: &'n str) -> Cow<'n, str> {
        match self.is_quoted {
            true => Cow::Owned(names::quote(name)),
            false => names::write(self.engine(), name),
        }
    }

    /// In the case the user writes them.
    pub(super) fn keyword(&self, word: &str) -> String {
        match self.is_lowercase {
            true => word.to_ascii_lowercase(),
            false => word.to_string(),
        }
    }

    pub(super) fn finish(mut self, limit: usize) -> Completions {
        // The position in the list settles ties, and the list is always built in the same order.
        let mut order: Vec<usize> = (0..self.found.len()).collect();
        let key = |&i: &usize| {
            let c: &Candidate = &self.found[i];
            (c.score.0, c.distance, c.score.1, c.order, i)
        };
        // A few more than asked for, because of those that repeat.
        let kept = limit.saturating_add(20);
        if order.len() > kept {
            order.select_nth_unstable_by_key(kept, key);
            order.truncate(kept);
        }
        order.sort_unstable_by_key(key);
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for i in order {
            let item = std::mem::replace(&mut self.found[i].item, Item::Relation(0));
            let proposal = self.render(item);
            if seen.insert((proposal.kind, proposal.insert.clone())) {
                items.push(proposal);
            }
        }
        let truncated = items.len() > limit || self.found.len() > kept;
        items.truncate(limit);
        Completions {
            items,
            truncated,
            ..Completions::default()
        }
    }

    fn render(&self, item: Item) -> Proposal {
        let index = self.resolver.index;
        match item {
            Item::Ready(proposal) => *proposal,
            Item::Relation(relation) => {
                let name = index.name(relation);
                let (kind, word) = index.kind(relation);
                let is_visible = self.is_qualified || self.resolver.is_visible(relation);
                let detail = format!("{word} · {}", name.schema);
                plain(
                    &name.name,
                    self.qualified(&name.schema, &name.name, is_visible),
                    kind,
                    detail,
                )
            }
            Item::RelationColumns(relation) => {
                let table = self.render(Item::Relation(relation));
                let insert = table.insert + ".";
                plain(&table.label, insert, table.kind, table.detail)
            }
            Item::Function(i) => {
                let function = &index.functions[i as usize];
                let is_visible = self.is_qualified || self.resolver.rank(function.schema).is_some();
                let schema = &index.schemas[function.schema as usize];
                let insert = self.qualified(schema, &function.name, is_visible);
                let mut detail = signature(&function.arguments, &function.returns);
                if function.versions > 1 {
                    detail.push_str(&format!(" · {} versiones", function.versions));
                }
                self.call(&function.name, insert, Some(&function.arguments), detail)
            }
            Item::Builtin(function) => {
                let arguments = function.arguments;
                let detail = signature(arguments.unwrap_or_default(), function.returns);
                let name = function.name.to_string();
                let mut call = self.call(function.name, name, arguments, detail);
                let rest = rest_of_call(function.name);
                if !rest.is_empty() && !self.has_arguments {
                    call.insert.push_str(&self.keyword(rest));
                    call.caret = call.insert.len() - 1;
                }
                call
            }
            Item::ColumnName(found) => {
                let (table, column) = index.column(&found);
                let place = match found.tables {
                    1 => table.to_string(),
                    many => format!("en {many} tablas"),
                };
                let detail = column_detail(&column.column_type.native, &place);
                let insert = self.write(&column.name).into_owned();
                plain(&column.name, insert, ProposalKind::Column, detail)
            }
        }
    }

    fn qualified(&self, schema: &str, name: &str, is_visible: bool) -> String {
        match is_visible {
            true => self.write(name).into_owned(),
            false => format!("{}.{}", self.write(schema), self.write(name)),
        }
    }

    fn call(
        &self,
        label: &str,
        mut insert: String,
        arguments: Option<&str>,
        detail: String,
    ) -> Proposal {
        let mut caret = insert.len();
        if let Some(arguments) = arguments.filter(|_| !self.has_arguments) {
            insert.push_str("()");
            caret += if arguments.is_empty() { 2 } else { 1 };
        }
        Proposal {
            label: label.to_string(),
            insert,
            caret,
            kind: ProposalKind::Function,
            detail,
        }
    }
}

pub(super) fn ready(label: &str, insert: String, kind: ProposalKind, detail: String) -> Item {
    Item::Ready(Box::new(plain(label, insert, kind, detail)))
}

fn plain(label: &str, insert: String, kind: ProposalKind, detail: String) -> Proposal {
    Proposal {
        label: label.to_string(),
        caret: insert.len(),
        insert,
        kind,
        detail,
    }
}

pub(super) fn column_detail(native: &str, source: &str) -> String {
    match (native, source) {
        ("", source) => source.to_string(),
        (native, "") => native.to_string(),
        (native, source) => format!("{native} · {source}"),
    }
}

fn signature(arguments: &str, returns: &str) -> String {
    match returns {
        "" => format!("({arguments})"),
        returns => format!("({arguments}) → {returns}"),
    }
}
