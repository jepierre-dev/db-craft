use egui::{FontData, FontDefinitions, FontFamily};

const INTER_TTF: &[u8] = include_bytes!("../../assets/fonts/Inter-Variable.ttf");
const JETBRAINS_MONO_TTF: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");

/// Installs embedded Inter (Proportional UI) and JetBrains Mono (SQL / Grid Monospace)
/// while keeping egui's built-in fonts as glyph fallbacks.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    fonts
        .font_data
        .insert("inter".to_owned(), FontData::from_static(INTER_TTF).into());
    fonts.font_data.insert(
        "jetbrains_mono".to_owned(),
        FontData::from_static(JETBRAINS_MONO_TTF).into(),
    );

    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, "inter".to_owned());
    }
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        family.insert(0, "jetbrains_mono".to_owned());
    }

    ctx.set_fonts(fonts);
}
