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
    pub accent_text: Color32,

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
            text_secondary: Color32::from_rgb(157, 160, 168), // #9DA0A8
            text_muted: Color32::from_rgb(111, 115, 122),   // #6F737A

            accent: Color32::from_rgb(53, 116, 240), // #3574F0
            accent_hover: Color32::from_rgb(70, 130, 250), // #4682FA
            accent_bg: Color32::from_rgb(46, 67, 110), // #2E436E
            accent_text: Color32::WHITE,

            success: Color32::from_rgb(87, 150, 92), // #57965C (JetBrains Run green)
            success_bg: Color32::from_rgb(37, 54, 39), // #253627

            warning: Color32::from_rgb(224, 165, 70), // #E0A546
            warning_bg: Color32::from_rgb(61, 50, 32), // #3D3220

            danger: Color32::from_rgb(219, 88, 96), // #DB5860
            danger_bg: Color32::from_rgb(64, 41, 41), // #402929
            danger_border: Color32::from_rgb(122, 54, 59), // #7A363B

            pg_fg: Color32::from_rgb(86, 168, 245), // #56A8F5
            pg_bg: Color32::from_rgb(37, 50, 77),   // #25324D
            sqlite_fg: Color32::from_rgb(42, 172, 184), // #2AACB8
            sqlite_bg: Color32::from_rgb(31, 54, 58), // #1F363A

            null_fg: Color32::from_rgb(122, 126, 133), // #7A7E85

            sql_keyword: Color32::from_rgb(207, 142, 109), // #CF8E6D (Darcula orange)
            sql_string: Color32::from_rgb(106, 171, 115),  // #6AAB73 (Darcula green)
            sql_comment: Color32::from_rgb(122, 126, 133), // #7A7E85 (Darcula gray)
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
            text_muted: Color32::from_rgb(140, 140, 140), // #8C8C8C

            accent: Color32::from_rgb(53, 116, 240), // #3574F0
            accent_hover: Color32::from_rgb(46, 101, 212), // #2E65D4
            accent_bg: Color32::from_rgb(212, 226, 255), // #D4E2FF
            accent_text: Color32::WHITE,

            success: Color32::from_rgb(32, 138, 60), // #208A3C
            success_bg: Color32::from_rgb(220, 245, 226), // #DCF5E2

            warning: Color32::from_rgb(194, 125, 14), // #C27D0E
            warning_bg: Color32::from_rgb(254, 243, 199), // #FEF3C7

            danger: Color32::from_rgb(219, 88, 96), // #DB5860
            danger_bg: Color32::from_rgb(253, 231, 233), // #FDE7E9
            danger_border: Color32::from_rgb(241, 169, 174), // #F1A9AE

            pg_fg: Color32::from_rgb(0, 51, 179),     // #0033B3
            pg_bg: Color32::from_rgb(212, 226, 255),  // #D4E2FF
            sqlite_fg: Color32::from_rgb(0, 98, 122), // #00627A
            sqlite_bg: Color32::from_rgb(214, 242, 245), // #D6F2F5

            null_fg: Color32::from_rgb(140, 140, 140), // #8C8C8C

            sql_keyword: Color32::from_rgb(0, 51, 179), // #0033B3
            sql_string: Color32::from_rgb(6, 125, 23),  // #067D17
            sql_comment: Color32::from_rgb(140, 140, 140), // #8C8C8C
            sql_number: Color32::from_rgb(23, 80, 235), // #1750EB
            sql_operator: Color32::from_rgb(8, 8, 8),   // #080808
            sql_identifier: Color32::from_rgb(0, 98, 122), // #00627A
        }
    }
}
