//! The colour theme system: a `static AtomicU8` selecting the active palette,
//! and a free-function accessor per colour role.
//!
//! Every renderer calls these (`theme::bg()`, …, and `theme::track_color` by
//! colour slot through `Display::track_color`) rather than hard-coding a
//! colour, so switching theme in the settings modal recolours the whole UI with no
//! other state. The chosen index is persisted
//! (`SettingsData.theme_index`) and re-applied at startup. Layout / font-size
//! constants live at the bottom. See `030-ui-design.md`.
//!
//! The 30 palettes themselves and the `ThemePalette` shape are in `palettes.rs`;
//! the UI font (IBM Plex Sans) is installed by `fonts.rs`.
//!
//! egui's own light/dark theme is pinned to the active palette
//! ([`pin_egui_theme`]), never left to follow the OS appearance.

pub(crate) mod fonts;
mod palettes;

use std::sync::atomic::{AtomicU8, Ordering};

use egui::{Color32, Context, Rgba, Theme, ThemePreference};

use palettes::{THEMES, ThemePalette};

/// Index into `THEMES` of the active palette. Process-wide; read on every
/// colour lookup.
static ACTIVE_THEME: AtomicU8 = AtomicU8::new(29);

/// The active [`ThemePalette`] (modular index, so a stale value can't panic).
fn active_palette() -> &'static ThemePalette {
    &THEMES[active_theme_index()]
}

/// Number of available themes.
pub(crate) fn theme_count() -> usize {
    THEMES.len()
}

/// Name of theme `idx` (empty string if out of range).
pub(crate) fn theme_name(idx: usize) -> &'static str {
    THEMES.get(idx).map(|t| t.name).unwrap_or("")
}

/// Index of the currently active theme.
pub(crate) fn active_theme_index() -> usize {
    ACTIVE_THEME.load(Ordering::Relaxed) as usize % THEMES.len()
}

/// Makes theme `idx` the active one — the saved theme at startup, a pick in
/// the settings modal. Modular so a stale saved index (e.g. after `THEMES`
/// shrinks in a later edit) degrades to a valid theme instead of panicking.
pub(crate) fn set_active_theme(idx: usize) {
    ACTIVE_THEME.store((idx % THEMES.len()) as u8, Ordering::Relaxed);
}

/// The active theme's `bg` colour.
pub(crate) fn bg() -> Color32 {
    active_palette().bg
}

/// The active theme's `bg_panel` colour.
pub(crate) fn bg_panel() -> Color32 {
    active_palette().bg_panel
}

/// The active theme's `bg_timeline` colour.
pub(crate) fn bg_timeline() -> Color32 {
    active_palette().bg_timeline
}

/// The active theme's `separator` colour.
pub(crate) fn separator() -> Color32 {
    active_palette().separator
}

/// The active theme's `grid_major` colour.
pub(crate) fn grid_major() -> Color32 {
    active_palette().grid_major
}

/// The active theme's `fg` colour.
pub(crate) fn fg() -> Color32 {
    active_palette().fg
}

/// The active theme's `fg_dim` colour.
pub(crate) fn fg_dim() -> Color32 {
    active_palette().fg_dim
}

/// The active theme's `accent` colour.
pub(crate) fn accent() -> Color32 {
    active_palette().accent
}

/// The active theme's `playhead` colour.
pub(crate) fn playhead() -> Color32 {
    active_palette().playhead
}

/// The active theme's `region` colour.
pub(crate) fn region() -> Color32 {
    active_palette().region
}

/// How far a white key sits from the black key towards the palette's
/// `piano_key_white`: at full strength the keys were the brightest thing on
/// screen, louder than the notes beside them (`030-ui-design.md` § Piano Roll).
const PIANO_KEY_WHITE_STRENGTH: f32 = 0.6;

/// The active theme's white piano key: its `piano_key_white`, pulled towards
/// the black key by [`PIANO_KEY_WHITE_STRENGTH`] (an opaque blend, so
/// brightness rather than alpha). Every key drawing reads it, the piano roll
/// and the performance lane's strip alike.
pub(crate) fn piano_key_white() -> Color32 {
    let palette = active_palette();
    palette
        .piano_key_black
        .lerp_to_gamma(palette.piano_key_white, PIANO_KEY_WHITE_STRENGTH)
}

/// The active theme's `piano_key_black` colour.
pub(crate) fn piano_key_black() -> Color32 {
    active_palette().piano_key_black
}

/// Fill for a lit **S** (solo) track-header button.
pub(crate) fn track_solo() -> Color32 {
    active_palette().track_solo
}

/// Fill for a lit **M** (mute) track-header button.
pub(crate) fn track_mute() -> Color32 {
    active_palette().track_mute
}

/// Linear intensity at or above which a background counts as light: about
/// sRGB mid-grey (`#777777`).
const LIGHT_BG_INTENSITY: f32 = 0.18;

/// The egui theme a palette with background `bg` wants. It decides more than
/// widget colours: egui's dark style draws text with a coverage curve that
/// thickens light text on a dark background
/// (`FontColorTransferFunction::DARK_MODE_DEFAULT`), its light style with none,
/// so the wrong one draws Stev's text noticeably thinner. It also picks the
/// text cursor and selection colours of the `TextEdit` fields and the native
/// window's title bar.
fn egui_theme_for(bg: Color32) -> Theme {
    if Rgba::from(bg).intensity() >= LIGHT_BG_INTENSITY {
        Theme::Light
    } else {
        Theme::Dark
    }
}

/// Pins egui's theme to the active palette's, so a change of the OS
/// appearance can't swap it. Left at egui's default
/// (`ThemePreference::System`), a Mac in light mode drew Stev's dark themes
/// with the light style's text curve. Called at startup and every frame, so
/// a theme change, from anywhere, is followed without each path having to
/// remember; it writes only when the theme differs.
pub(crate) fn pin_egui_theme(ctx: &Context) {
    let preference = ThemePreference::from(egui_theme_for(bg()));
    if ctx.options(|o| o.theme_preference) != preference {
        ctx.set_theme(preference);
    }
}

// --- Track accent colors ---
/// The active theme's track colour number `color_slot` (`Track::color_slot`),
/// cycling past the palette's last.
pub(crate) fn track_color(color_slot: usize) -> Color32 {
    let tracks = &active_palette().tracks;
    tracks[color_slot % tracks.len()]
}

// --- Layout ---
/// Header bar height, pixels.
pub(crate) const HEADER_H: f32 = 48.0;

/// Status bar height, pixels.
pub(crate) const STATUS_H: f32 = 28.0;

// --- Font sizes ---
/// The header display well's value size (BPM, meter, position, time), and
/// its fields', pixels. Kept modest so the values read as information, not
/// headlines, and so caption and value stack in the well.
pub(crate) const FONT_SIZE_HEADER_VALUE: f32 = 16.0;

/// The header's caption size (`BPM`, `POSITION`, `DSP`…), tracked caps over
/// each value, pixels.
pub(crate) const FONT_SIZE_HEADER_CAPTION: f32 = 9.0;

/// The header diagnostics' value size (the DSP percentage, `OVR`, `XRUN`),
/// pixels: a step below the well's, the app reporting on itself rather than
/// on the music.
pub(crate) const FONT_SIZE_HEADER_DIAG: f32 = 13.0;

/// Timeline font size, pixels.
pub(crate) const FONT_SIZE_TL: f32 = 12.0;

/// Small dim label font size (header chip labels, the footer message), pixels.
pub(crate) const FONT_SIZE_LABEL: f32 = 13.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_backgrounds_pick_their_theme() {
        assert_eq!(egui_theme_for(Color32::BLACK), Theme::Dark);
        assert_eq!(egui_theme_for(Color32::from_gray(0x40)), Theme::Dark);
        assert_eq!(egui_theme_for(Color32::from_gray(0xC0)), Theme::Light);
        assert_eq!(egui_theme_for(Color32::WHITE), Theme::Light);
    }

    /// Every palette today is dark, so egui is pinned to its dark style —
    /// the one whose text curve suits light text on a dark background. A
    /// light palette added later lands here on purpose: check its text
    /// weight, then update this test.
    #[test]
    fn every_palette_uses_the_dark_theme() {
        for palette in &THEMES {
            assert_eq!(egui_theme_for(palette.bg), Theme::Dark, "{}", palette.name);
        }
    }
}
