//! Text to write in, with one glyph for each character.
//!
//! egui finds the cursor by counting glyphs, and since it shapes the text there can be more of them
//! than characters: in Arabic and Hebrew, and in letters that the font draws in two pieces (`ḍ`).
//! From there on, a click or an arrow falls on another place, down to another statement. Every
//! text box that is written in is laid out here.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, LayoutSection, TextFormat};
use egui::{FontSelection, Galley, TextBuffer, Ui};
use unicode_segmentation::UnicodeSegmentation as _;

#[cfg(test)]
thread_local! {
    /// As if this file did not find the way, to test what is done then.
    pub static AS_EGUI_DOES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lays the text out so that its glyphs are its characters, one by one and in the same order.
pub fn layout(ui: &Ui, job: LayoutJob) -> Arc<Galley> {
    let galley = lay_out(ui, job);
    #[cfg(test)]
    if AS_EGUI_DOES.get() {
        return galley;
    }
    if let Some(exact) = Known::of(ui, |known| known.find(&galley)) {
        return exact;
    }
    let wrong: Vec<_> = paragraphs(&galley).filter(|p| !p.is_exact()).collect();
    if wrong.is_empty() {
        return galley;
    }
    let (job, spare) = apart(ui, &galley.job, &wrong);
    let mut exact = lay_out(ui, job);
    remove(Arc::make_mut(&mut exact), &spare);
    Known::of(ui, |known| known.add(galley, exact.clone()));
    exact
}

/// What was laid out for the previous frame. egui gives the same one back while the text does not
/// change, and a long one would be done again in every frame.
#[derive(Clone, Default)]
struct Known {
    frame: u64,
    pairs: Vec<Pair>,
}

#[derive(Clone)]
struct Pair {
    given: Arc<Galley>,
    exact: Arc<Galley>,
    used: u64,
}

impl Known {
    fn of<R>(ui: &Ui, use_it: impl FnOnce(&mut Self) -> R) -> R {
        let frame = ui.ctx().cumulative_pass_nr();
        ui.data_mut(|data| {
            let known: &mut Self = data.get_temp_mut_or_default(egui::Id::unique("exact_text"));
            known.frame = frame;
            known.pairs.retain(|pair| pair.used + 1 >= frame);
            use_it(known)
        })
    }

    fn find(&mut self, given: &Arc<Galley>) -> Option<Arc<Galley>> {
        let mut pairs = self.pairs.iter_mut();
        let pair = pairs.find(|pair| Arc::ptr_eq(&pair.given, given))?;
        pair.used = self.frame;
        Some(pair.exact.clone())
    }

    fn add(&mut self, given: Arc<Galley>, exact: Arc<Galley>) {
        let used = self.frame;
        self.pairs.push(Pair { given, exact, used });
    }
}

/// Whether the place of the cursor can be trusted. If not, nobody knows what it points at.
pub fn is_exact(galley: &Galley) -> bool {
    paragraphs(galley).all(|p| p.is_exact())
}

/// For a text box of one line.
pub fn line() -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<Galley> {
    line_in(FontSelection::Default)
}

pub fn line_in(
    font: impl Into<FontSelection>,
) -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<Galley> {
    let font = font.into();
    move |ui, text, _| one_line(ui, text.as_str().to_owned(), &font)
}

/// For a text box of one line that can be `hidden`, which has to be told so too: who lays the text
/// out is who covers it.
pub fn password(hidden: bool) -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<Galley> {
    move |ui, text, _| {
        let text = match hidden {
            true => "•".repeat(text.as_str().chars().count()),
            false => text.as_str().to_owned(),
        };
        one_line(ui, text, &FontSelection::Default)
    }
}

/// For a text box of several lines without colors.
pub fn lines() -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<Galley> {
    lines_in(FontSelection::Default)
}

pub fn lines_in(
    font: impl Into<FontSelection>,
) -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> Arc<Galley> {
    let font = font.into();
    move |ui, text, width| {
        let (text, font) = (text.as_str().to_owned(), font.clone().resolve(ui.style()));
        let job = LayoutJob::simple(text, font, ui.visuals().text_color(), width);
        layout(ui, as_egui_does(ui, job))
    }
}

fn one_line(ui: &Ui, text: String, font: &FontSelection) -> Arc<Galley> {
    let font = font.clone().resolve(ui.style());
    let job = LayoutJob::simple_singleline(text, font, ui.visuals().text_color());
    layout(ui, as_egui_does(ui, job))
}

/// What a text box does to the text that it lays out itself.
fn as_egui_does(ui: &Ui, mut job: LayoutJob) -> LayoutJob {
    job.keep_trailing_whitespace = true;
    for section in &mut job.sections {
        let row = ui.fonts_mut(|f| f.row_height(&section.format.font_id));
        section.format.line_height = Some(row + ui.spacing().extra_text_line_spacing);
    }
    job
}

fn lay_out(ui: &Ui, job: LayoutJob) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A line of the text, which takes several rows if it does not fit in one.
struct Paragraph {
    number: usize,
    bytes: Range<usize>,
    chars: usize,
    glyphs: usize,
}

impl Paragraph {
    /// It never lacks glyphs: egui fills in the ones that a character does not have.
    fn is_exact(&self) -> bool {
        self.glyphs == self.chars
    }
}

fn paragraphs(galley: &Galley) -> impl Iterator<Item = Paragraph> + '_ {
    let text = galley.text();
    let (mut start, mut rows) = (Some(0), galley.rows.iter());
    (0..).map_while(move |number| {
        let from = start?;
        let end = match galley.job.break_on_newline {
            true => text[from..].find('\n').map(|at| from + at),
            false => None,
        };
        start = end.map(|end| end + 1);
        let bytes = from..end.unwrap_or(text.len());
        let mut glyphs = 0;
        for row in rows.by_ref() {
            glyphs += row.glyphs.len();
            if row.ends_with_newline {
                break;
            }
        }
        let chars = text[bytes.clone()].chars().count();
        Some(Paragraph {
            number,
            bytes,
            chars,
            glyphs,
        })
    })
}

/// The glyphs that are left over in a paragraph, by their place in it.
struct Spare {
    paragraph: usize,
    /// How many it should have in all. If it does not, nothing is known about it.
    glyphs: usize,
    places: Vec<Range<usize>>,
}

/// Puts each character that is not plain apart from the rest: alone, there is no other one it can
/// change places with, and it is known how many glyphs it has. Those characters are the ones egui
/// draws together, accents included, so they look the same.
fn apart(ui: &Ui, job: &LayoutJob, wrong: &[Paragraph]) -> (LayoutJob, Vec<Spare>) {
    let mut sections = Vec::with_capacity(job.sections.len());
    let mut spare: Vec<Spare> = Vec::with_capacity(wrong.len());
    let mut known = HashMap::new();
    let mut next = 0;
    for section in &job.sections {
        let range = section.byte_range.start.0..section.byte_range.end.0;
        let mut pieces = Pieces { section, sections };
        let mut done = range.start;
        // The last one may go on in the next section.
        while let Some(paragraph) = wrong.get(next).filter(|p| p.bytes.start < range.end) {
            let from = paragraph.bytes.start.max(range.start);
            let to = paragraph.bytes.end.min(range.end);
            if from < to {
                pieces.push(done..from);
                if spare.last().map(|s| s.paragraph) != Some(paragraph.number) {
                    spare.push(Spare {
                        paragraph: paragraph.number,
                        glyphs: 0,
                        places: Vec::new(),
                    });
                }
                let spare = spare.last_mut().expect("just added");
                let mut cut = from;
                for (at, cluster) in job.text[from..to].grapheme_indices(true) {
                    let at = from + at;
                    if cluster.is_ascii() {
                        spare.glyphs += cluster.len();
                        continue;
                    }
                    let font = &section.format.font_id;
                    let key = (cluster, font.size.to_bits(), &font.family);
                    let glyphs = *known
                        .entry(key)
                        .or_insert_with(|| glyphs_of(ui, cluster, &section.format));
                    let chars = cluster.chars().count();
                    if glyphs > chars {
                        let first = spare.glyphs;
                        spare.places.push(first + chars..first + glyphs);
                    }
                    spare.glyphs += glyphs;
                    pieces.push(cut..at);
                    cut = at + cluster.len();
                    pieces.push(at..cut);
                }
                pieces.push(cut..to);
                done = to;
            }
            if paragraph.bytes.end > range.end {
                break;
            }
            next += 1;
        }
        pieces.push(done..range.end);
        sections = pieces.sections;
    }
    let job = LayoutJob {
        sections,
        ..job.clone()
    };
    (job, spare)
}

/// Cuts a section into several, one after another.
struct Pieces<'a> {
    section: &'a LayoutSection,
    sections: Vec<LayoutSection>,
}

impl Pieces<'_> {
    fn push(&mut self, bytes: Range<usize>) {
        if bytes.is_empty() {
            return;
        }
        let is_first = bytes.start == self.section.byte_range.start.0;
        self.sections.push(LayoutSection {
            leading_space: if is_first {
                self.section.leading_space
            } else {
                0.0
            },
            byte_range: bytes.start.into()..bytes.end.into(),
            ..self.section.clone()
        });
    }
}

fn glyphs_of(ui: &Ui, cluster: &str, format: &TextFormat) -> usize {
    let mut job = LayoutJob::single_section(cluster.to_owned(), format.clone());
    job.wrap.max_width = f32::INFINITY;
    job.break_on_newline = false;
    let galley = lay_out(ui, job);
    galley.rows.iter().map(|row| row.glyphs.len()).sum()
}

/// Takes the glyphs that are left over out of the count. What is drawn stays, as it is apart.
fn remove(galley: &mut Galley, spare: &[Spare]) {
    let known: Vec<_> = paragraphs(galley).map(|p| p.glyphs).collect();
    let mut wanted = spare.iter().peekable();
    let (mut number, mut seen, mut place) = (0, 0, 0);
    for row in &mut galley.rows {
        while wanted.next_if(|s| s.paragraph < number).is_some() {}
        let total = known.get(number).copied();
        let here = wanted
            .peek()
            .filter(|s| s.paragraph == number && Some(s.glyphs) == total);
        let count = row.glyphs.len();
        if let Some(spare) = here.filter(|s| !s.places.is_empty()) {
            let places = &spare.places;
            let mut at = seen;
            Arc::make_mut(&mut row.row).glyphs.retain(|_| {
                while places.get(place).is_some_and(|p| p.end <= at) {
                    place += 1;
                }
                let is_spare = places.get(place).is_some_and(|p| p.contains(&at));
                at += 1;
                !is_spare
            });
        }
        seen += count;
        if row.ends_with_newline {
            (number, seen, place) = (number + 1, 0, 0);
        }
    }
}

#[cfg(test)]
#[path = "exact_text_tests.rs"]
mod tests;
