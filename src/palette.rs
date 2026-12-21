//! Carnation: the shared dark palette, from Sargent's "Carnation, Lily, Lily, Rose".
//!
//! The canonical copy is `themes/carnation.nix` in the nixos repo. These values must match it.
//! Names are base16 slots, plus the roles my TUIs use them for.

use ratatui::style::Color;

const fn hex(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const BASE00: Color = hex(0x0d1412);
pub const BASE01: Color = hex(0x162326);
pub const BASE02: Color = hex(0x22343a);
pub const BASE03: Color = hex(0x52646c);
pub const BASE04: Color = hex(0x8a9aa3);
pub const BASE05: Color = hex(0xd2c0c8);
pub const BASE06: Color = hex(0xe2d6db);
pub const BASE07: Color = hex(0xf0e8ea);
pub const BASE08: Color = hex(0xd46673);
pub const BASE09: Color = hex(0xe48d5d);
pub const BASE0A: Color = hex(0xe4ad71);
pub const BASE0B: Color = hex(0x458a72);
pub const BASE0C: Color = hex(0x41897f);
pub const BASE0D: Color = hex(0x537fb9);
pub const BASE0E: Color = hex(0xa391c3);
pub const BASE0F: Color = hex(0xae6591);
pub const PINK: Color = hex(0xd87f9c);

// Roles.
pub const BG: Color = BASE00;
pub const SURFACE: Color = BASE01;
pub const SELECTION: Color = BASE02;
pub const MUTED: Color = BASE03;
pub const SUBTLE: Color = BASE04;
pub const FG: Color = BASE05;
pub const FG_BRIGHT: Color = BASE07;
pub const OK: Color = BASE0B;
pub const WARN: Color = BASE0A;
pub const ERROR: Color = BASE08;
pub const ACCENT: Color = BASE0E;
pub const HIGHLIGHT: Color = PINK;
pub const INFO: Color = BASE0D;
