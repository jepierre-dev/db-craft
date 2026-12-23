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

/// Semantic color tokens for DB Craft's design system.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    // Layered surfaces
    pub bg_canvas: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_hover: Color32,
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

    // Grid NULL badge
    pub null_fg: Color32,
    pub null_bg: Color32,

    // SQL syntax highlighting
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

    pub fn dark() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(13, 17, 23),   // #0D1117
            bg_panel: Color32::from_rgb(19, 25, 34),    // #131922
            bg_elevated: Color32::from_rgb(27, 35, 48), // #1B2330
            bg_input: Color32::from_rgb(11, 15, 21),    // #0B0F15
            bg_hover: Color32::from_rgb(34, 44, 60),    // #222C3C
            bg_selected: Color32::from_rgb(29, 53, 87), // #1D3557
            row_stripe: Color32::from_rgb(17, 22, 31),  // #11161F

            border: Color32::from_rgb(38, 48, 66), // #263042
            border_subtle: Color32::from_rgb(28, 37, 51), // #1C2533

            text_primary: Color32::from_rgb(230, 237, 243), // #E6EDF3
            text_secondary: Color32::from_rgb(148, 163, 184), // #94A3B8
            text_muted: Color32::from_rgb(100, 116, 139),   // #64748B

            accent: Color32::from_rgb(59, 130, 246), // #3B82F6
            accent_hover: Color32::from_rgb(96, 165, 250), // #60A5FA
            accent_bg: Color32::from_rgb(23, 37, 64), // #172540
            accent_text: Color32::WHITE,

            success: Color32::from_rgb(34, 197, 94), // #22C55E
            success_bg: Color32::from_rgb(16, 46, 30), // #102E1E

            warning: Color32::from_rgb(245, 158, 11), // #F59E0B
            warning_bg: Color32::from_rgb(54, 38, 14), // #36260E

            danger: Color32::from_rgb(239, 68, 68), // #EF4444
            danger_bg: Color32::from_rgb(56, 22, 26), // #38161A
            danger_border: Color32::from_rgb(127, 29, 29), // #7F1D1D

            pg_fg: Color32::from_rgb(96, 165, 250), // #60A5FA
            pg_bg: Color32::from_rgb(23, 37, 64),   // #172540
            sqlite_fg: Color32::from_rgb(45, 212, 191), // #2DD4BF
            sqlite_bg: Color32::from_rgb(17, 46, 48), // #112E30

            null_fg: Color32::from_rgb(120, 134, 156),
            null_bg: Color32::from_rgb(26, 33, 45),

            sql_keyword: Color32::from_rgb(121, 184, 255), // soft electric blue
            sql_string: Color32::from_rgb(134, 239, 172),  // soft emerald
            sql_comment: Color32::from_rgb(107, 119, 140), // muted slate
            sql_number: Color32::from_rgb(251, 191, 36),   // warm amber
            sql_operator: Color32::from_rgb(244, 114, 182), // subtle pink/rose
            sql_identifier: Color32::from_rgb(196, 181, 253), // soft violet
        }
    }

    pub fn light() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(248, 250, 252),   // #F8FAFC
            bg_panel: Color32::from_rgb(255, 255, 255),    // #FFFFFF
            bg_elevated: Color32::from_rgb(241, 245, 249), // #F1F5F9
            bg_input: Color32::from_rgb(255, 255, 255),    // #FFFFFF
            bg_hover: Color32::from_rgb(226, 232, 240),    // #E2E8F0
            bg_selected: Color32::from_rgb(219, 234, 254), // #DBEAFE
            row_stripe: Color32::from_rgb(248, 250, 252),  // #F8FAFC

            border: Color32::from_rgb(203, 213, 225), // #CBD5E1
            border_subtle: Color32::from_rgb(226, 232, 240), // #E2E8F0

            text_primary: Color32::from_rgb(15, 23, 42), // #0F172A
            text_secondary: Color32::from_rgb(71, 85, 105), // #475569
            text_muted: Color32::from_rgb(148, 163, 184), // #94A3B8

            accent: Color32::from_rgb(37, 99, 235), // #2563EB
            accent_hover: Color32::from_rgb(29, 78, 216), // #1D4ED8
            accent_bg: Color32::from_rgb(219, 234, 254), // #DBEAFE
            accent_text: Color32::WHITE,

            success: Color32::from_rgb(22, 163, 74), // #16A34A
            success_bg: Color32::from_rgb(220, 252, 231), // #DCFCE7

            warning: Color32::from_rgb(217, 119, 6), // #D97706
            warning_bg: Color32::from_rgb(254, 243, 199), // #FEF3C7

            danger: Color32::from_rgb(220, 38, 38), // #DC2626
            danger_bg: Color32::from_rgb(254, 226, 226), // #FEE2E2
            danger_border: Color32::from_rgb(252, 165, 165), // #FCA5A5

            pg_fg: Color32::from_rgb(29, 78, 216),   // #1D4ED8
            pg_bg: Color32::from_rgb(219, 234, 254), // #DBEAFE
            sqlite_fg: Color32::from_rgb(15, 118, 110), // #0F766E
            sqlite_bg: Color32::from_rgb(204, 251, 241), // #CCFBF1

            null_fg: Color32::from_rgb(100, 116, 139),
            null_bg: Color32::from_rgb(226, 232, 240),

            sql_keyword: Color32::from_rgb(29, 78, 216), // crisp royal blue
            sql_string: Color32::from_rgb(21, 128, 61),  // deep emerald
            sql_comment: Color32::from_rgb(148, 163, 184), // slate
            sql_number: Color32::from_rgb(180, 83, 9),   // deep amber
            sql_operator: Color32::from_rgb(190, 24, 93), // rose
            sql_identifier: Color32::from_rgb(109, 40, 217), // violet
        }
    }
}
