use egui::Color32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(&mut self) {
        *self = match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark)
    }
}

/// Semantic color tokens modeled after JetBrains DataGrip New UI (Dark / Light).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    // Layered surfaces
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_hover: Color32,
    pub bg_active: Color32,
    pub bg_selected: Color32,
    pub row_stripe: Color32,

    // Borders
    pub border: Color32,
    pub border_subtle: Color32,

    // Typography
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,

    // Accents & status
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_bg: Color32,
    /// Text over `accent`.
    pub accent_text: Color32,
    /// Accent used as text (links, tags): `accent` itself is too dark or too light to read.
    pub accent_fg: Color32,

    pub success: Color32,
    pub success_bg: Color32,

    pub warning: Color32,
    pub warning_bg: Color32,

    pub danger: Color32,
    pub danger_bg: Color32,
    pub danger_border: Color32,

    // Engine badges
    pub pg_fg: Color32,
    pub pg_bg: Color32,
    pub sqlite_fg: Color32,
    pub sqlite_bg: Color32,

    // Grid NULL style
    pub null_fg: Color32,

    // SQL syntax highlighting (Darcula / JetBrains Light)
    pub sql_keyword: Color32,
    pub sql_string: Color32,
    pub sql_comment: Color32,
    pub sql_number: Color32,
    pub sql_operator: Color32,
    pub sql_identifier: Color32,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    /// Maps an environment color tag (`"prod"`, `"staging"`, `"dev"`, `"local"`) to its DataGrip color.
    pub fn env_tag_color(tag: Option<&str>) -> Option<Color32> {
        match tag {
            Some("prod") => Some(Color32::from_rgb(239, 68, 68)), // #EF4444
            Some("staging") => Some(Color32::from_rgb(224, 165, 70)), // #E0A546
            Some("dev") => Some(Color32::from_rgb(87, 150, 92)),  // #57965C
            Some("local") => Some(Color32::from_rgb(53, 116, 240)), // #3574F0
            _ => None,
        }
    }

    /// JetBrains New UI Dark (Darcula / Islands).
    pub fn dark() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(30, 31, 34),    // #1E1F22
            bg_panel: Color32::from_rgb(43, 45, 48),     // #2B2D30
            bg_elevated: Color32::from_rgb(53, 55, 59),  // #35373B
            bg_input: Color32::from_rgb(30, 31, 34),     // #1E1F22
            bg_hover: Color32::from_rgb(67, 69, 74),     // #43454A
            bg_active: Color32::from_rgb(78, 81, 87),    // #4E5157
            bg_selected: Color32::from_rgb(46, 67, 110), // #2E436E
            row_stripe: Color32::from_rgb(35, 37, 40),   // #232528

            border: Color32::from_rgb(57, 59, 64), // #393B40
            border_subtle: Color32::from_rgb(49, 51, 56), // #313338

            text_primary: Color32::from_rgb(223, 225, 229), // #DFE1E5
            text_secondary: Color32::from_rgb(181, 184, 191), // #B5B8BF
            text_muted: Color32::from_rgb(146, 150, 158),   // #92969E

            accent: Color32::from_rgb(48, 111, 235), // #306FEB
            accent_hover: Color32::from_rgb(70, 130, 250), // #4682FA
            accent_bg: Color32::from_rgb(46, 67, 110), // #2E436E
            accent_text: Color32::WHITE,
            accent_fg: Color32::from_rgb(120, 180, 255), // #78B4FF

            success: Color32::from_rgb(106, 169, 111), // #6AA96F
            success_bg: Color32::from_rgb(37, 54, 39), // #253627

            warning: Color32::from_rgb(224, 165, 70), // #E0A546
            warning_bg: Color32::from_rgb(61, 50, 32), // #3D3220

            danger: Color32::from_rgb(240, 109, 117), // #F06D75
            danger_bg: Color32::from_rgb(64, 41, 41), // #402929
            danger_border: Color32::from_rgb(122, 54, 59), // #7A363B

            pg_fg: Color32::from_rgb(86, 168, 245), // #56A8F5
            pg_bg: Color32::from_rgb(37, 50, 77),   // #25324D
            sqlite_fg: Color32::from_rgb(42, 172, 184), // #2AACB8
            sqlite_bg: Color32::from_rgb(31, 54, 58), // #1F363A

            null_fg: Color32::from_rgb(136, 140, 147), // #888C93

            sql_keyword: Color32::from_rgb(207, 142, 109), // #CF8E6D (Darcula orange)
            sql_string: Color32::from_rgb(106, 171, 115),  // #6AAB73 (Darcula green)
            sql_comment: Color32::from_rgb(131, 135, 142), // #83878E
            sql_number: Color32::from_rgb(42, 172, 184),   // #2AACB8 (Darcula cyan)
            sql_operator: Color32::from_rgb(188, 190, 196), // #BCBEC4
            sql_identifier: Color32::from_rgb(86, 168, 245), // #56A8F5
        }
    }

    /// JetBrains New UI Light.
    pub fn light() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(255, 255, 255),   // #FFFFFF
            bg_panel: Color32::from_rgb(247, 248, 250),    // #F7F8FA
            bg_elevated: Color32::from_rgb(235, 236, 240), // #EBECF0
            bg_input: Color32::from_rgb(255, 255, 255),    // #FFFFFF
            bg_hover: Color32::from_rgb(223, 225, 229),    // #DFE1E5
            bg_active: Color32::from_rgb(208, 212, 220),   // #D0D4DC
            bg_selected: Color32::from_rgb(212, 226, 255), // #D4E2FF
            row_stripe: Color32::from_rgb(247, 248, 250),  // #F7F8FA

            border: Color32::from_rgb(223, 225, 229), // #DFE1E5
            border_subtle: Color32::from_rgb(235, 236, 240), // #EBECF0

            text_primary: Color32::from_rgb(30, 31, 34), // #1E1F22
            text_secondary: Color32::from_rgb(90, 93, 107), // #5A5D6B
            text_muted: Color32::from_rgb(110, 112, 118), // #6E7076

            accent: Color32::from_rgb(48, 111, 235), // #306FEB
            accent_hover: Color32::from_rgb(46, 101, 212), // #2E65D4
            accent_bg: Color32::from_rgb(212, 226, 255), // #D4E2FF
            accent_text: Color32::WHITE,
            accent_fg: Color32::from_rgb(38, 93, 204), // #265DCC

            success: Color32::from_rgb(18, 124, 46), // #127C2E
            success_bg: Color32::from_rgb(220, 245, 226), // #DCF5E2

            warning: Color32::from_rgb(150, 84, 0), // #965400
            warning_bg: Color32::from_rgb(254, 243, 199), // #FEF3C7

            danger: Color32::from_rgb(190, 59, 67), // #BE3B43
            danger_bg: Color32::from_rgb(253, 231, 233), // #FDE7E9
            danger_border: Color32::from_rgb(241, 169, 174), // #F1A9AE

            pg_fg: Color32::from_rgb(0, 51, 179),     // #0033B3
            pg_bg: Color32::from_rgb(212, 226, 255),  // #D4E2FF
            sqlite_fg: Color32::from_rgb(0, 98, 122), // #00627A
            sqlite_bg: Color32::from_rgb(214, 242, 245), // #D6F2F5

            null_fg: Color32::from_rgb(110, 112, 118), // #6E7076

            sql_keyword: Color32::from_rgb(0, 51, 179), // #0033B3
            sql_string: Color32::from_rgb(6, 125, 23),  // #067D17
            sql_comment: Color32::from_rgb(114, 114, 114), // #727272
            sql_number: Color32::from_rgb(23, 80, 235), // #1750EB
            sql_operator: Color32::from_rgb(8, 8, 8),   // #080808
            sql_identifier: Color32::from_rgb(0, 98, 122), // #00627A
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_color_is_readable_on_the_surfaces_it_is_used_on() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = Palette::for_mode(mode);
            let pairs = [
                ("primary/hover", p.text_primary, p.bg_hover),
                ("primary/selected", p.text_primary, p.bg_selected),
                ("secondary/panel", p.text_secondary, p.bg_panel),
                ("secondary/elevated", p.text_secondary, p.bg_elevated),
                ("secondary/selected", p.text_secondary, p.bg_selected),
                ("muted/panel", p.text_muted, p.bg_panel),
                ("muted/canvas", p.text_muted, p.bg_canvas),
                ("muted/stripe", p.text_muted, p.row_stripe),
                ("on accent", p.accent_text, p.accent),
                ("accent_fg/panel", p.accent_fg, p.bg_panel),
                ("accent_fg/elevated", p.accent_fg, p.bg_elevated),
                ("accent_fg/accent_bg", p.accent_fg, p.accent_bg),
                ("success", p.success, p.success_bg),
                ("success/panel", p.success, p.bg_panel),
                ("warning", p.warning, p.warning_bg),
                ("warning/elevated", p.warning, p.bg_elevated),
                ("danger", p.danger, p.danger_bg),
                ("danger/panel", p.danger, p.bg_panel),
                ("postgres", p.pg_fg, p.pg_bg),
                ("sqlite", p.sqlite_fg, p.sqlite_bg),
                ("null", p.null_fg, p.bg_canvas),
                ("null/stripe", p.null_fg, p.row_stripe),
                ("comment", p.sql_comment, p.bg_canvas),
                ("string", p.sql_string, p.bg_canvas),
                ("keyword", p.sql_keyword, p.bg_canvas),
            ];
            for (name, fg, bg) in pairs {
                let ratio = contrast(fg, bg);
                assert!(ratio >= 4.5, "{mode:?} {name}: {ratio:.2}");
            }
        }
    }
}
