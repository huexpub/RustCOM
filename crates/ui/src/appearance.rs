use super::{BG, BLUE, DIM, Direction, GREEN, LINE, PANEL, TEXT};
use gpui::{App, Rgba, Window};
use gpui_component::{Theme, ThemeMode};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    #[default]
    #[serde(alias = "auto")]
    Dark,
    Light,
}

// GPUI renders the desktop and its deferred paint callbacks on the UI thread.
// Keep the resolved palette available to helpers that don't take an App.
thread_local! {
    static LIGHT: Cell<bool> = const { Cell::new(false) };
}

impl Mode {
    pub(super) fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    fn resolve(self) -> ThemeMode {
        match self {
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
        }
    }

    pub(super) fn apply(self, window: &mut Window, cx: &mut App) {
        let mode = self.resolve();
        LIGHT.set(mode == ThemeMode::Light);
        if Theme::global(cx).mode != mode {
            Theme::change(mode, Some(window), cx);
        }
    }
}

pub(crate) fn is_light() -> bool {
    LIGHT.get()
}

pub(super) fn rgb(color: u32) -> Rgba {
    gpui::rgb(if is_light() {
        light_color(color)
    } else {
        color
    })
}

// RX/TX indicators are tiny 12px labels. Dark mode's pastel green and blue
// stay distinct, while light mode uses a darker green and a warm orange so
// the two directions do not collapse into two similar dark tones.
pub(super) fn direction_color(direction: Direction) -> u32 {
    match (is_light(), direction) {
        (true, Direction::Rx) => 0x11783a,
        (true, Direction::Tx) => 0xb7410f,
        (false, Direction::Rx) => GREEN,
        (false, Direction::Tx) => BLUE,
    }
}

// Highlight rules and ANSI sequences can supply a matched pair of colors.
// Keep that pair intact. Only adapt text drawn on the default surface.
pub(super) fn foreground(color: Option<u32>, background: Option<u32>) -> Rgba {
    if let Some(bg) = background {
        let brightness = 299 * (bg >> 16 & 255) + 587 * (bg >> 8 & 255) + 114 * (bg & 255);
        gpui::rgb(color.unwrap_or(if brightness < 128_000 { TEXT } else { BG }))
    } else {
        rgb(color.unwrap_or(TEXT))
    }
}

fn light_color(color: u32) -> u32 {
    match color {
        BG => 0xffffff,
        PANEL => 0xf5f7fa,
        LINE => 0xd9e0e8,
        DIM => 0x526275,
        TEXT | 0xffffff => 0x182535,
        GREEN => 0x286920,
        BLUE => 0x155da5,
        0x0e1014 => 0xeff3f7,
        0x11161c | 0x1c222a => 0xeef2f6,
        0x222832 => 0xe8edf3,
        0x25313a => 0xdcecf9,
        0x2e3947 | 0x364250 => 0xd4dfeb,
        0x667382 => 0x748294,
        0x1b2619 => 0xedf7e9,
        0x243222 | 0x2b4028 => 0xe2f3dc,
        0x34472e | 0x354a31 => 0xcde9c4,
        0x3f6438 => 0x8cc680,
        0x3b1f22 => 0xfde8ea,
        0x4c2529 => 0xf9cfd3,
        0x26231d | 0x382e21 => 0xfff5df,
        0x805b32 => 0xc2985b,
        0xf1c27d | 0xffcf89 | 0xffbb50 | 0xffdb92 => 0x814600,
        0x493b22 => 0xffe6ac,
        0xff8989 | 0xff938b => 0xb32430,
        // Built-in log levels and timestamps on the terminal background.
        0x8492a6 | 0x94a3b8 => 0x526275,
        0x38bdf8 => 0x006994,
        0xef4444 => 0xb32430,
        0xf59e0b | 0xffcc66 => 0x814600,
        0x22c55e => 0x166534,
        0x818cf8 | 0xd3a2ff => 0x6340ac,
        _ => color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_cycle_visits_all_modes() {
        assert_eq!(Mode::Dark.next(), Mode::Light);
        assert_eq!(Mode::Light.next(), Mode::Dark);
    }

    #[test]
    fn explicit_modes_and_legacy_auto_are_supported() {
        assert_eq!(Mode::Dark.resolve(), ThemeMode::Dark);
        assert_eq!(Mode::Light.resolve(), ThemeMode::Light);
        let legacy: Mode = serde_json::from_str("\"auto\"").unwrap();
        assert_eq!(legacy, Mode::Dark);
        assert_eq!(serde_json::to_string(&legacy).unwrap(), "\"dark\"");
    }

    #[test]
    fn light_palette_keeps_text_legible() {
        fn luminance(color: u32) -> f64 {
            let channel = |shift: u32| {
                let c = ((color >> shift) & 255) as f64 / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        for bg in [BG, PANEL, 0x222832, 0x2b4028] {
            for fg in [
                TEXT,
                DIM,
                GREEN,
                BLUE,
                0xf1c27d,
                0xff8989,
                0x11783a,
                0xb7410f,
            ] {
                let contrast =
                    (luminance(light_color(bg)) + 0.05) / (luminance(light_color(fg)) + 0.05);
                assert!(contrast >= 4.5, "{fg:x} on {bg:x} has contrast {contrast}");
            }
        }
    }

    #[test]
    fn direction_colors_keep_dark_palette_and_separate_light_indicators() {
        LIGHT.set(false);
        assert_eq!(direction_color(Direction::Rx), GREEN);
        assert_eq!(direction_color(Direction::Tx), BLUE);

        LIGHT.set(true);
        let rx = direction_color(Direction::Rx);
        let tx = direction_color(Direction::Tx);
        assert_ne!(rx, tx);
        assert_eq!(rgb(rx), gpui::rgb(0x11783a));
        assert_eq!(rgb(tx), gpui::rgb(0xb7410f));
        LIGHT.set(false);
    }
}
