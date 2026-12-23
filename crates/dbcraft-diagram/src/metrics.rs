//! Size of a table card. The canvas and the SVG exporter draw with these same numbers.

use crate::graph::Table;

pub const HEADER_HEIGHT: f32 = 34.0;
pub const ROW_HEIGHT: f32 = 24.0;
/// Space under the last column.
pub const FOOTER_HEIGHT: f32 = 6.0;
/// Horizontal padding, on both sides.
pub const PADDING: f32 = 12.0;
/// From the left border to the column name: leaves room for the key marks.
pub const NAME_INDENT: f32 = 32.0;
pub const NAME_FONT: f32 = 12.5;
pub const TYPE_FONT: f32 = 11.0;
pub const TITLE_FONT: f32 = 13.5;

const MIN_WIDTH: f32 = 176.0;
const MAX_WIDTH: f32 = 340.0;
// Average advance over the font size, on the generous side: the text is not measured here.
const PROPORTIONAL_ADVANCE: f32 = 0.58;
const MONOSPACE_ADVANCE: f32 = 0.61;
const TITLE_ADVANCE: f32 = 0.64;

pub fn name_width(text: &str) -> f32 {
    text.chars().count() as f32 * NAME_FONT * PROPORTIONAL_ADVANCE
}

pub fn type_width(text: &str) -> f32 {
    text.chars().count() as f32 * TYPE_FONT * MONOSPACE_ADVANCE
}

pub fn title_width(text: &str) -> f32 {
    text.chars().count() as f32 * TITLE_FONT * TITLE_ADVANCE
}

/// Width and height of a table with all its columns. Long names are cut when drawing.
pub fn table_size(table: &Table) -> (f32, f32) {
    let schema = if table.schema.is_empty() {
        0.0
    } else {
        type_width(&table.schema) + 14.0
    };
    let header = PADDING * 2.0 + title_width(&table.name) + schema;
    let widest = table
        .columns
        .iter()
        .map(|c| NAME_INDENT + name_width(&c.name) + 16.0 + type_width(&c.data_type) + PADDING)
        .fold(header, f32::max);
    let height = if table.columns.is_empty() {
        HEADER_HEIGHT
    } else {
        HEADER_HEIGHT + table.columns.len() as f32 * ROW_HEIGHT + FOOTER_HEIGHT
    };
    (widest.clamp(MIN_WIDTH, MAX_WIDTH).ceil(), height)
}

/// Distance from the top of the card to the middle of a column, or of the header if there is no
/// such column.
pub fn anchor_offset(table: &Table, column: Option<usize>) -> f32 {
    match column.filter(|&c| c < table.columns.len()) {
        Some(column) => HEADER_HEIGHT + (column as f32 + 0.5) * ROW_HEIGHT,
        None => HEADER_HEIGHT * 0.5,
    }
}
