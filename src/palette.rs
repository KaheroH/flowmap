//! Colours now come from the shared `palette` crate (KaheroH/palette), which loads the active
//! theme from `~/.config/theme/palette.toml` and reloads it live.
//!
//! The functions re-exported here read the live theme. The constants are Carnation's compiled-in
//! values, kept so apps that still use them compile. They do not follow theme changes.

use ratatui::style::Color;

pub use ::palette::tui::*;

use ::palette::{CARNATION_BASE16 as B, CARNATION_ROLES as R};

macro_rules! deprecated_consts {
    ($($name:ident = $value:expr, $use:literal;)*) => {
        $(
            #[deprecated(note = $use)]
            pub const $name: Color = color($value);
        )*
    };
}

deprecated_consts! {
    BASE00 = B.base00, "use palette::tui::base(0x0)";
    BASE01 = B.base01, "use palette::tui::base(0x1)";
    BASE02 = B.base02, "use palette::tui::base(0x2)";
    BASE03 = B.base03, "use palette::tui::base(0x3)";
    BASE04 = B.base04, "use palette::tui::base(0x4)";
    BASE05 = B.base05, "use palette::tui::base(0x5)";
    BASE06 = B.base06, "use palette::tui::base(0x6)";
    BASE07 = B.base07, "use palette::tui::base(0x7)";
    BASE08 = B.base08, "use palette::tui::base(0x8)";
    BASE09 = B.base09, "use palette::tui::base(0x9)";
    BASE0A = B.base0A, "use palette::tui::base(0xA)";
    BASE0B = B.base0B, "use palette::tui::base(0xB)";
    BASE0C = B.base0C, "use palette::tui::base(0xC)";
    BASE0D = B.base0D, "use palette::tui::base(0xD)";
    BASE0E = B.base0E, "use palette::tui::base(0xE)";
    BASE0F = B.base0F, "use palette::tui::base(0xF)";
    PINK = R.highlight, "use palette::tui::extra(\"pink\")";
    BG = R.bg, "use palette::tui::bg()";
    SURFACE = R.surface, "use palette::tui::surface()";
    SELECTION = R.selection, "use palette::tui::selection()";
    MUTED = R.muted, "use palette::tui::muted()";
    SUBTLE = R.subtle, "use palette::tui::subtle()";
    FG = R.fg, "use palette::tui::fg()";
    FG_BRIGHT = R.fg_bright, "use palette::tui::fg_bright()";
    OK = R.ok, "use palette::tui::ok()";
    WARN = R.warn, "use palette::tui::warn()";
    ERROR = R.error, "use palette::tui::error()";
    ACCENT = R.accent, "use palette::tui::accent()";
    HIGHLIGHT = R.highlight, "use palette::tui::highlight()";
    INFO = R.info, "use palette::tui::info()";
}
