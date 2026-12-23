use std::path::PathBuf;

use dbcraft_diagram::{to_mermaid, to_svg, DiagramScene, SvgTheme};
use egui::Color32;

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::Palette;

pub fn save_svg(app: &DbCraftApp, p: &Palette) {
    if let Some(scene) = drawing(app) {
        save(app, "svg", "SVG", to_svg(&scene, &svg_theme(p)));
    }
}

pub fn save_mermaid(app: &DbCraftApp) {
    if let Some(scene) = drawing(app) {
        save(app, "mmd", "Mermaid", to_mermaid(scene.graph()));
    }
}

pub fn copy_mermaid(app: &DbCraftApp, ctx: &egui::Context) {
    if let Some(scene) = drawing(app) {
        ctx.copy_text(to_mermaid(scene.graph()));
    }
}

/// While editing, the database as it would be: what goes away is not part of it.
fn drawing(app: &DbCraftApp) -> Option<DiagramScene> {
    let diagram = app.diagram.as_ref()?;
    let scene = diagram.scene.as_ref()?;
    Some(match diagram.has_unapplied_changes() {
        true => scene.without_removed(),
        false => scene.clone(),
    })
}

pub fn save_script(app: &DbCraftApp) {
    let editing = app.diagram.as_ref().and_then(|d| d.editing.as_ref());
    let plan = editing.and_then(|e| e.review.as_ref()?.plan());
    if let Some(plan) = plan {
        save(app, "sql", "SQL", crate::runtime::script_text(plan));
    }
}

/// The script of a design that may not have been reviewed.
pub fn save_design_script(app: &mut DbCraftApp) {
    if let Some(path) = choose_file(app, "sql", "SQL") {
        app.save_design_script(path);
    }
}

fn save(app: &DbCraftApp, extension: &str, filter: &str, content: String) {
    if let Some(path) = choose_file(app, extension, filter) {
        app.worker.send(UiCommand::SaveTextFile {
            path,
            content,
            note: None,
        });
    }
}

fn choose_file(app: &DbCraftApp, extension: &str, filter: &str) -> Option<PathBuf> {
    let title = app.diagram.as_ref().map(|d| d.title()).unwrap_or_default();
    rfd::FileDialog::new()
        .set_file_name(format!("{}.{extension}", file_stem(&title)))
        .add_filter(filter, &[extension])
        .save_file()
}

/// Titles come from database names, which may have characters a file name does not admit.
fn file_stem(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            let forbidden = c.is_control() || r#"<>:"/\|?*"#.contains(c);
            if forbidden {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// The file looks like the canvas does in the current theme.
fn svg_theme(p: &Palette) -> SvgTheme {
    let hex = |c: Color32| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    SvgTheme {
        canvas: hex(p.bg_canvas),
        card: hex(p.bg_panel),
        header: hex(p.bg_elevated),
        border: hex(p.bg_active),
        text: hex(p.text_primary),
        muted: hex(p.text_muted),
        line: hex(p.text_muted.lerp_to_gamma(p.bg_canvas, 0.35)),
        primary_key: hex(p.warning),
        foreign_key: hex(p.accent_fg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_never_leave_their_folder() {
        assert_eq!(file_stem(r"..\a/b:c"), ".._a_b_c");
    }

    #[test]
    fn colors_are_written_as_svg_expects() {
        assert_eq!(svg_theme(&Palette::light()).canvas, "#FFFFFF");
        assert_eq!(svg_theme(&Palette::dark()).canvas, "#1E1F22");
    }
}
