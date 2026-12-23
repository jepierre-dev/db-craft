mod collector;
mod columns;
mod enums;
mod following;
mod joins;
mod keywords;
mod objects;
mod qualified;

use std::borrow::Cow;

use dbcraft_core::EngineKind;

use collector::{ready, Collector};
use objects::returns_rows;

use crate::context::{self, Clause, Frame, Place, Scope};
use crate::cursor::Cursor;
use crate::index::Function;
use crate::names;
use crate::query::Source;
use crate::resolve::Resolver;
use crate::text::{Span, Text};
use crate::{Completions, ProposalKind, Request, SchemaIndex};

/// Everything known about the point where the proposals go.
struct Site<'a> {
    resolver: &'a Resolver<'a>,
    text: &'a Text<'a>,
    frames: Vec<Frame>,
    scope: Scope,
    /// Position of the cursor.
    hole: usize,
    /// Where the name under the cursor starts, with its qualifiers.
    anchor: usize,
    /// What goes before it, with a dot: schema, table or alias.
    qualifiers: Vec<String>,
}

pub(crate) fn propose(index: &SchemaIndex, request: &Request, cursor: &Cursor) -> Completions {
    let resolver = Resolver::new(index, request.search_path);
    let (text, hole) = (&cursor.text, cursor.hole);
    let mut found = Collector::new(&resolver, &cursor.partial);
    found.is_quoted = cursor.is_quoted;
    found.is_lowercase = is_lowercase(text, &cursor.partial);
    found.has_arguments = text.symbol(hole + 1) == "(";

    let start = context::statement_start(text, hole);
    let frames = context::frames(text, hole, start);
    let scope = context::scope(text, hole, &frames);
    let mut site = Site {
        resolver: &resolver,
        text,
        frames,
        scope,
        hole,
        anchor: hole,
        qualifiers: Vec::new(),
    };
    if let Some(literal) = cursor.literal {
        if let Some(values) = site.expected_enum() {
            site.quoted_enum_values(values, literal, &mut found);
        }
        return Completions {
            replace: cursor.replace.clone(),
            ..found.finish(request.limit)
        };
    }
    if hole > 0 && text.symbol(hole - 1) == "." {
        let Some((path, anchor)) = text.path_before(hole - 1) else {
            // Something like `1.|` or `f().|`.
            return Completions::default();
        };
        site.qualifiers = path;
        site.anchor = anchor;
    }
    let place = context::place(text, &site.frames, site.anchor);
    if site.qualifiers.is_empty() {
        site.fill(place, &mut found);
    } else {
        found.is_qualified = true;
        site.fill_qualified(place, &mut found);
    }
    Completions {
        replace: cursor.replace.clone(),
        may_be_new_name: site.may_be_new_name(place),
        ..found.finish(request.limit)
    }
}

/// As the first keyword of the statement, or else as the word under the cursor.
fn is_lowercase(text: &Text, partial: &str) -> bool {
    let first = (0..text.len()).find(|&i| !text.keyword(i).is_empty());
    let sample = first.map_or(partial, |i| text.raw(i));
    !sample.is_empty() && !sample.chars().any(char::is_uppercase)
}

impl Site<'_> {
    fn fill(&self, place: Place, found: &mut Collector) {
        match place {
            Place::Nothing => {}
            Place::AfterWith => self.keywords(keywords::after_with(self.text.engine), 0, found),
            Place::Statement if !self.is_explained() => {
                self.keywords(keywords::statement(self.text.engine), 0, found)
            }
            Place::Statement => match self.text.engine {
                EngineKind::Postgres => {
                    let words = keywords::after_with(self.text.engine).chain(["WITH"]);
                    self.keywords(words, 0, found)
                }
                EngineKind::Sqlite => {
                    let words = keywords::statement(self.text.engine);
                    self.keywords(words.filter(|w| *w != "EXPLAIN"), 0, found)
                }
            },
            Place::Query => self.keywords(keywords::QUERY.iter().copied(), 0, found),
            Place::Keywords(words) => self.keywords(words.iter().copied(), 0, found),
            Place::Table {
                is_target,
                is_group,
            } => {
                self.tables(is_target, found);
                if is_group {
                    self.keywords(keywords::QUERY.iter().copied(), 6, found);
                }
            }
            Place::Operand(clause) => self.operand(clause, found),
            Place::AfterOperand(clause) => {
                self.keywords(self.open_case().iter().copied(), 0, found);
                let mut words = keywords::after_operand(clause, self.text.engine);
                words.retain(|word| self.fits(clause, word));
                self.keywords(words.into_iter(), 1, found);
            }
            Place::InsertColumn => self.target_columns(true, &self.listed_columns(), found),
            Place::ConflictColumn | Place::TableColumn => self.target_columns(false, &[], found),
            Place::SetColumn => self.target_columns(true, &self.assigned_columns(), found),
            Place::UsingColumn => self.shared_columns(found),
            Place::Procedure => self.functions(0, |f| f.is_procedure, found),
            Place::Type => self.types(found),
        }
    }

    fn operand(&self, clause: Clause, found: &mut Collector) {
        if let Some(found_enum) = self.expected_enum() {
            self.enum_values(found_enum, found);
        }
        if clause == Clause::On && self.text.keyword(self.anchor - 1) == "ON" {
            self.join_conditions(1, found);
        }
        if self.frames.len() == 1 {
            match clause {
                Clause::OrderBy => self.output_names(2, found),
                // Many of them are aggregates, which cannot be grouped.
                Clause::GroupBy => self.output_names(7, found),
                _ => {}
            }
        }
        if self.is_new_row() {
            // It does not come from any table.
            let is_known = self.text.engine == EngineKind::Postgres;
            self.keywords(is_known.then_some("DEFAULT").into_iter(), 1, found);
        } else {
            self.scope_columns(3, found);
            self.source_names(7, found);
        }
        let is_first = self.frames.last().is_some_and(|f| f.span.0 == self.anchor);
        let previous = self.text.keyword(self.anchor.wrapping_sub(1));
        let extra: &[&str] = match previous {
            "SELECT" => &["DISTINCT"],
            "EXISTS" => &[],
            _ if is_first && self.takes_query() => &["SELECT"],
            _ => &[],
        };
        self.keywords(extra.iter().chain(keywords::OPERAND).copied(), 8, found);
        let can_be_rows = self.can_be_rows(clause);
        let is_wanted = |f: &Function| !f.is_procedure && (can_be_rows || !returns_rows(f));
        self.functions(9, is_wanted, found);
        self.builtins(10, |f| can_be_rows || !f.returns_rows, found);
        self.schemas(11, |schema| self.is_useful(schema), found);
        if self.scope.levels.is_empty() && !found.pattern.is_empty() {
            self.any_column(12, found);
        }
    }

    /// Only PostgreSQL takes a function that returns rows as an expression, and only there.
    fn can_be_rows(&self, clause: Clause) -> bool {
        self.text.engine == EngineKind::Postgres && clause == Clause::Select
    }

    fn is_explained(&self) -> bool {
        self.frames[0].span.0 > 0
    }

    /// Whether a subquery fits in the parenthesis around the cursor. It does not in a call.
    fn takes_query(&self) -> bool {
        !self.is_call() && self.text.keyword(self.before_group()) != "VALUES"
    }

    /// Whether the parenthesis around the cursor has the arguments of a function.
    fn is_call(&self) -> bool {
        let before = self.before_group();
        let is_list = ["any", "all", "some", "array"];
        self.text.name(before).is_some()
            && !is_list.iter().any(|word| self.text.is_word(before, word))
    }

    /// Position before the parenthesis around the cursor.
    fn before_group(&self) -> usize {
        let open = self.frames.last().and_then(|frame| frame.open);
        open.map_or(usize::MAX, |open| open.wrapping_sub(1))
    }

    /// Inside the `VALUES` of an `INSERT`.
    fn is_new_row(&self) -> bool {
        let mut frames = self.frames.iter().rev();
        let open = frames.next().and_then(|frame| frame.open);
        let clause = open.zip(frames.next());
        let clause = clause.map(|(open, outer)| context::clause(self.text, outer.span, open));
        clause == Some(Clause::Values)
    }

    /// The parenthesis around the cursor, or the whole statement.
    fn span(&self) -> Span {
        self.frames.last().map_or((0, 0), |frame| frame.span)
    }

    fn keywords(
        &self,
        words: impl Iterator<Item = &'static str>,
        distance: u8,
        found: &mut Collector,
    ) {
        // What is already there is not needed again.
        let next = self.text.keyword(self.hole + 1);
        for (i, word) in words.enumerate() {
            if !next.is_empty() && word.split(' ').next() == Some(next) {
                continue;
            }
            let written = found.keyword(word);
            found.push_word(word, distance, i as u32, || {
                let word = written;
                ready(&word, word.clone(), ProposalKind::Keyword, String::new())
            });
        }
    }

    fn is_same(&self, a: &str, b: &str) -> bool {
        names::same(self.text.engine, a, b)
    }

    fn write<'n>(&self, name: &'n str) -> Cow<'n, str> {
        names::write(self.text.engine, name)
    }

    /// How to qualify the columns of a source, ready to be inserted.
    fn written_qualifier(&self, source: &Source) -> Option<String> {
        match source.alias {
            Some(alias) if source.fixed_name.is_none() => Some(self.text.raw(alias).to_string()),
            _ => {
                let name = self.resolver.qualifier(self.text, source)?;
                Some(self.write(&name).into_owned())
            }
        }
    }
}
