use dbcraft_diagram::{to_mermaid, to_svg, SvgTheme};
use egui::Color32;

use super::Request;
use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::Palette;

pub fn run(app: &DbCraftApp, ctx: &egui::Context, p: &Palette, request: Request) {
    let Some(diagram) = &app.diagram else {
        return;
    };
    let Some(scene) = &diagram.scene else {
        return;
    };
    let (extension, filter, content) = match request {
        Request::SaveSvg => ("svg", "SVG", to_svg(scene, &svg_theme(p))),
        Request::SaveMermaid => ("mmd", "Mermaid", to_mermaid(scene.graph())),
        Request::CopyMermaid => {
            ctx.copy_text(to_mermaid(scene.graph()));
            return;
        }
    };
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{}.{extension}", file_stem(&diagram.title)))
        .add_filter(filter, &[extension])
        .save_file()
    else {
        return;
    };
    app.worker.send(UiCommand::SaveTextFile {
        path,
        content,
        note: None,
    });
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
