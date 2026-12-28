//! Text written by someone else, prepared so that nothing in it goes unnoticed: what cannot be
//! seen, or looks like something else, is replaced with its code and counted.

use std::borrow::Cow;
use std::ops::Range;

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::sql_lexer::{tokens, Token, TokenKind};
use crate::domain::EngineKind;

/// Why a character is shown as its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// It draws nothing, looks like an ordinary space, or changes how the rest is drawn. Also a
    /// blank of a name or a string that nobody would see where a row is cut.
    Hidden,
    /// The font has no drawing for it, or the one it has means nothing outside this program.
    Undrawable,
    /// It may pass for another one: in SQL code, whatever is not an ordinary Latin letter. In the
    /// rest, a letter drawn like a Latin one in the same word as Latin letters, and a
    /// sign drawn like an ordinary one.
    Foreign,
    /// An accent, or any other sign, written apart from the letter it goes on. Whether it is drawn
    /// depends on the font of that letter, and nobody would know that it is missing.
    Accent,
}

/// A piece to paint: a run of ordinary text, or the code of one marked character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleSegment<'a> {
    pub text: Cow<'a, str>,
    pub mark: Option<Mark>,
    /// The bytes of the original it stands for.
    pub source: Range<usize>,
}

/// How many characters were marked for each reason. Each one counts once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkCounts {
    pub hidden: usize,
    pub undrawable: usize,
    pub foreign: usize,
    pub accents: usize,
}

impl MarkCounts {
    pub fn total(&self) -> usize {
        self.hidden + self.undrawable + self.foreign + self.accents
    }

    fn add(&mut self, mark: Mark) {
        match mark {
            Mark::Hidden => self.hidden += 1,
            Mark::Undrawable => self.undrawable += 1,
            Mark::Foreign => self.foreign += 1,
            Mark::Accent => self.accents += 1,
        }
    }
}

/// The sources of the segments, one after another, are the whole original.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisibleText<'a> {
    pub segments: Vec<VisibleSegment<'a>>,
    pub counts: MarkCounts,
}

/// SQL of several lines. `can_draw` tells whether the font has a character; it is not asked
/// about tabs and line breaks. They stay in the text, except in a quoted name or a string of one
/// line, where they are part of the value.
pub fn visible_sql(
    sql: &str,
    engine: EngineKind,
    can_draw: impl FnMut(char) -> bool,
) -> VisibleText<'_> {
    let mut tokens = tokens(sql, engine).peekable();
    let mut words = Words::new(sql);
    let mut blanks = Blanks::default();
    let foreign = move |at: usize, c: char| {
        while tokens.next_if(|token| token.end <= at).is_some() {}
        // Comments are not tokens.
        let token = tokens.peek().filter(|t| t.start <= at);
        if token.is_some_and(|t| is_blank(c) && blanks.is_unseen(sql, t, at, c)) {
            return true;
        }
        let in_code = token.is_some_and(|t| t.kind != TokenKind::StringLiteral);
        // Asked always too.
        let is_disguised = words.is_disguised(at, c);
        match in_code {
            true => !c.is_ascii() && (!is_latin(c) || imitates_in_latin(c)),
            false => is_disguised || imitates_a_sign(c),
        }
    };
    mark(sql, true, can_draw, foreign)
}

/// A text of one line that is not SQL, such as a name or a reason. Tabs and line breaks are
/// marked too: they could imitate the lines around it. Other alphabets are not, unless they are
/// mixed with Latin letters to look like them.
pub fn visible_line(text: &str, can_draw: impl FnMut(char) -> bool) -> VisibleText<'_> {
    let mut words = Words::new(text);
    mark(text, false, can_draw, move |at, c| {
        words.is_disguised(at, c) || imitates_a_sign(c)
    })
}

/// The first character that no proposal may have: NUL, or a control character other than a tab
/// and those of a line break.
pub fn forbidden_control(text: &str) -> Option<char> {
    text.chars()
        .find(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

fn mark(
    text: &str,
    keeps_lines: bool,
    mut can_draw: impl FnMut(char) -> bool,
    mut is_foreign: impl FnMut(usize, char) -> bool,
) -> VisibleText<'_> {
    let mut out = VisibleText::default();
    let mut plain = 0;
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        // Asked always, because it follows the text.
        let foreign = is_foreign(at, c);
        let layout = match c {
            '\t' | '\n' => true,
            // Alone it is drawn as nothing, and some engines end a comment there.
            '\r' => text.as_bytes().get(end) == Some(&b'\n'),
            _ => false,
        };
        let mark = if layout && keeps_lines && !foreign {
            continue;
        } else if is_hidden(c) || foreign && c == ' ' {
            Mark::Hidden
        } else if is_accent(c) {
            Mark::Accent
        } else if is_private(c) || !can_draw(c) {
            Mark::Undrawable
        } else if foreign {
            Mark::Foreign
        } else {
            continue;
        };
        out.push_plain(text, plain..at);
        out.counts.add(mark);
        out.segments.push(VisibleSegment {
            text: Cow::Owned(format!("⟦U+{:04X}⟧", u32::from(c))),
            mark: Some(mark),
            source: at..end,
        });
        plain = end;
    }
    out.push_plain(text, plain..text.len());
    out
}

impl<'a> VisibleText<'a> {
    fn push_plain(&mut self, text: &'a str, source: Range<usize>) {
        if !source.is_empty() {
            self.segments.push(VisibleSegment {
                text: Cow::Borrowed(&text[source.clone()]),
                mark: None,
                source,
            });
        }
    }
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

/// The blanks between quotes that would not be seen. Where a row is cut nobody can tell how many
/// there are nor which ones, and with others it is another name or another value.
#[derive(Default)]
struct Blanks {
    /// Where the last token asked about starts, and what is between its quotes. Nothing if it
    /// keeps its layout. Each one is read once.
    last: Option<(usize, Option<Range<usize>>)>,
}

impl Blanks {
    fn is_unseen(&mut self, sql: &str, token: &Token, at: usize, c: char) -> bool {
        if self.last.as_ref().map(|(start, _)| *start) != Some(token.start) {
            let text = token.text(sql);
            // A text of several lines is read as such, with its indentation.
            let keeps_layout = token.kind == TokenKind::StringLiteral && text.contains('\n');
            let inside = between_quotes(text).filter(|_| !keeps_layout);
            let inside = inside.map(|i| token.start + i.start..token.start + i.end);
            self.last = Some((token.start, inside));
        }
        let Some((_, Some(inside))) = &self.last else {
            return false;
        };
        let is_at_an_end = at == inside.start || at + 1 == inside.end;
        inside.contains(&at)
            && (c != ' '
                || is_at_an_end
                || sql[..at].ends_with(is_blank)
                || is_in_a_long_piece(sql, at))
    }
}

/// Whether the row could be cut behind the sign before this space, with the space and without it:
/// it needs a sign, and that both sides together do not fit in a row.
fn is_in_a_long_piece(sql: &str, at: usize) -> bool {
    /// Fewer than the narrowest row of the dialog has in the smallest window with a zoom of 1.5.
    const ROW: usize = 60;
    let (before, after) = (&sql[..at], &sql[at + 1..]);
    if !before.ends_with(|c: char| c.is_ascii_punctuation()) {
        return false;
    }
    let before = before.chars().rev().take(ROW);
    let before = before.take_while(|c| !is_blank(*c)).count();
    let after = after.chars().take(ROW);
    before + after.take_while(|c| !is_blank(*c)).count() >= ROW
}

/// What a name or a string has between its quotes, whichever they are.
fn between_quotes(token: &str) -> Option<Range<usize>> {
    let (open, close) = match token.strip_prefix('$') {
        // `$tag$`, the same at both ends.
        Some(rest) => {
            let tag = rest.find('$')? + 2;
            (tag, tag)
        }
        None => (token.find(['\'', '"', '`', '['])? + 1, 1),
    };
    Some(open..token.len().saturating_sub(close))
}

/// Controls, every space but the ordinary one, what Unicode says to draw as nothing
/// (`Default_Ignorable_Code_Point`), and a few that are blank without saying so.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c,
            '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d159}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// Without a meaning of their own. An icon font uses them, so they could imitate the interface.
fn is_private(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}')
}

/// Letters of the languages written in Latin. Not the ones of phonetics, the full-width ones nor
/// the mathematical ones, which imitate the ordinary letters.
fn is_latin(c: char) -> bool {
    matches!(c,
        'ª' | 'º'
        | 'À'..='Ö'
        | 'Ø'..='ö'
        | 'ø'..='\u{1bf}'
        | '\u{1c4}'..='\u{24f}'
        | '\u{1e00}'..='\u{1eff}')
}

/// Finds the words written with letters of two alphabets that look the same: «аdmin» with the
/// first letter in Cyrillic. Each word is read once.
struct Words<'a> {
    text: &'a str,
    /// Where the last word read ends, and whether it is a mixed one.
    end: usize,
    is_mixed: bool,
}

impl<'a> Words<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            end: 0,
            is_mixed: false,
        }
    }

    fn is_disguised(&mut self, at: usize, c: char) -> bool {
        if at >= self.end && !c.is_ascii() && imitates_latin(c) {
            // The Latin letters may come before it, so the word is read from its start.
            let is_in_word = |c: char| c.is_alphanumeric() || is_accent(c);
            let start = self.text[..at].trim_end_matches(is_in_word).len();
            let rest = &self.text[start..];
            let word = &rest[..rest.find(|c| !is_in_word(c)).unwrap_or(rest.len())];
            self.end = start + word.len();
            self.is_mixed = word.chars().any(|c| c.is_ascii_alphabetic() || is_latin(c));
        }
        self.is_mixed && at < self.end && imitates_latin(c)
    }
}

/// Letters of other alphabets drawn like Latin ones, or nearly. Not a whole list of Unicode: the
/// ones of Cyrillic and Greek, and the Latin alphabet itself in full width and in mathematics.
fn imitates_latin(c: char) -> bool {
    matches!(c,
        // Cyrillic.
        'а' | 'в' | 'е' | 'к' | 'м' | 'н' | 'о' | 'р' | 'с' | 'т' | 'у' | 'х' | 'ѕ' | 'і' | 'ї'
        | 'ј' | 'ѵ' | 'һ' | 'ԁ' | 'ԍ' | 'ԛ' | 'ԝ' | 'ӏ' | 'ё' | 'ѐ' | 'ү' | 'ҽ' | 'г' | 'ь' | 'п'
        | 'А' | 'В' | 'Е' | 'К' | 'М' | 'Н' | 'О' | 'Р' | 'С' | 'Т' | 'У' | 'Х' | 'Ѕ' | 'І' | 'Ї'
        | 'Ј' | 'Ѵ' | 'Һ' | 'Ԍ' | 'Ԛ' | 'Ԝ' | 'Ӏ' | 'Ё' | 'Ѐ' | 'Ү' | 'З' | 'Ь'
        // Greek. Not the ones of units and formulas, such as μ, Ω or Δ.
        | 'α' | 'ε' | 'η' | 'ι' | 'κ' | 'ν' | 'ο' | 'ρ' | 'τ' | 'υ' | 'χ' | 'γ' | 'ϲ' | 'ϳ'
        | 'Α' | 'Β' | 'Ε' | 'Ζ' | 'Η' | 'Ι' | 'Κ' | 'Μ' | 'Ν' | 'Ο' | 'Ρ' | 'Τ' | 'Υ' | 'Χ' | 'Ϲ'
        | 'Ϳ'
        // With the dots of a Latin vowel.
        | '\u{4e6}' | '\u{4e7}' | '\u{3aa}' | '\u{3ab}' | '\u{3cb}'
        // One of phonetics, the Kelvin sign, full width, and mathematics.
        | 'ɑ' | 'ɡ' | 'ɩ' | '\u{212a}'
        | '\u{ff21}'..='\u{ff3a}'
        | '\u{ff41}'..='\u{ff5a}'
        | '\u{1d400}'..='\u{1d6a5}')
}

/// Signs that the font of the dialog draws exactly as an ordinary one: `,`, `-`, `.`, `:`, `;`, `{`,
/// `}` and `~`. A comparison would not find the same rows. A test of the dialog looks for more.
fn imitates_a_sign(c: char) -> bool {
    matches!(
        c,
        '\u{375}'
            | '\u{2010}'
            | '\u{2212}'
            | '\u{2024}'
            | '\u{2236}'
            | '\u{37e}'
            | '\u{ff5b}'
            | '\u{ff5d}'
            | '\u{223c}'
    )
}

/// Letters of the Latin alphabet itself that pass for another one, or for two. Where a name is
/// expected it is better to say which one it is, though some languages do use them.
fn imitates_in_latin(c: char) -> bool {
    matches!(c,
        'Ð' | '\u{110}' | 'ı' | 'ȷ' | 'ĸ' | 'ſ' | 'Ƅ' | 'ƅ' | 'Ɩ' | 'Ƨ' | 'ƨ' | 'Ƽ' | 'ƽ' | 'Ʌ'
        | 'Ĳ' | 'ĳ' | 'ŉ' | 'ƍ' | 'Ʒ' | 'ƶ' | 'Ƶ' | 'ƚ' | 'Ȣ' | 'ȣ'
        | '\u{1c4}'..='\u{1cc}'
        | '\u{1f1}'..='\u{1f3}')
}

/// The ones written apart from their letter, as macOS does in the names of files, and the signs of
/// other alphabets that go on a letter: the categories `Mn`, `Mc` and `Me` of Unicode.
fn is_accent(c: char) -> bool {
    !c.is_ascii() && c.general_category_group() == GeneralCategoryGroup::Mark
}

#[cfg(test)]
mod tests;
