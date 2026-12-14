//! Shared colors for terminal views, reports and clap's help and diagnostics.
use clap::builder::styling::{Ansi256Color, Color, RgbColor, Style, Styles};
use std::{env, sync::LazyLock};

pub(super) struct Palette {
    pub accent: Style,
    pub success: Style,
    pub warning: Style,
    pub error: Style,
    pub link: Style,
    pub secondary: Style,
    pub heading: Style,
    pub highlight: Style,
}

/// Whether the terminal advertises 24-bit color. Terminal.app does not.
pub(super) fn supports_truecolor() -> bool {
    matches!(env::var("COLORTERM").as_deref(), Ok("truecolor" | "24bit"))
        || env::var("TERM").is_ok_and(|term| term.ends_with("-direct"))
}

/// Nearest xterm-256 index (6x6x6 cube or grayscale ramp) for an RGB color.
pub(super) fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| -> u8 {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            ((v as u16 - 35) / 40) as u8
        }
    };
    let steps = [0u8, 95, 135, 175, 215, 255];
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = 16 + 36 * ri + 6 * gi + bi;
    let dist = |a: (u8, u8, u8), c: (u8, u8, u8)| -> i32 {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a.0, c.0) + d(a.1, c.1) + d(a.2, c.2)
    };
    let cube_rgb = (steps[ri as usize], steps[gi as usize], steps[bi as usize]);
    let avg = ((r as u16 + g as u16 + b as u16) / 3) as u8;
    let gray_idx = if avg < 8 {
        0
    } else {
        ((avg as u16 - 8) / 10).min(23) as u8
    };
    let gv = 8 + 10 * gray_idx;
    if dist((r, g, b), (gv, gv, gv)) < dist((r, g, b), cube_rgb) {
        232 + gray_idx
    } else {
        cube
    }
}

pub(super) static PALETTE: LazyLock<Palette> = LazyLock::new(|| {
    Palette::new(
        &env::var("COLORFGBG").unwrap_or_default(),
        supports_truecolor(),
    )
});

impl Palette {
    fn new(colorfgbg: &str, rgb: bool) -> Self {
        // Use the terminal's hint without querying stdin during interactive input.
        // Only infer the background for conventional black/gray/white slots.
        let color = |hex: u32, index| {
            if rgb {
                Color::Rgb(RgbColor((hex >> 16) as u8, (hex >> 8) as u8, hex as u8))
            } else {
                Color::Ansi256(Ansi256Color(index))
            }
        };
        let fg = |hex, index| color(hex, index).on_default();
        match colorfgbg.rsplit(';').next() {
            Some("0" | "8") => Self {
                accent: fg(0x94bfdf, 110),
                success: fg(0x9bc7a3, 114),
                warning: fg(0xe5b77b, 180),
                error: fg(0xea9993, 174),
                link: fg(0x84c6c1, 116),
                secondary: fg(0xa1abb6, 248),
                heading: color(0xd9ebfa, 153).on(color(0x334c63, 24)).bold(),
                highlight: color(0xffe5b4, 223).on(color(0x60492f, 58)).bold(),
            },
            Some("7" | "15") => Self {
                accent: fg(0x365e88, 24),
                success: fg(0x38694e, 22),
                warning: fg(0x89581f, 94),
                error: fg(0xa54249, 124),
                link: fg(0x296969, 23),
                secondary: fg(0x646e79, 242),
                heading: color(0x2b4763, 24).on(color(0xd8e8f5, 153)).bold(),
                highlight: color(0x50391e, 52).on(color(0xf5dfaf, 223)).bold(),
            },
            // Midtones work on either background when the terminal gives no hint.
            _ => Self {
                accent: fg(0x527ca6, 67),
                success: fg(0x538361, 65),
                warning: fg(0xa46c32, 137),
                error: fg(0xbd5960, 131),
                link: fg(0x388482, 66),
                secondary: Style::new().dimmed(),
                heading: color(0xd9ebfa, 153).on(color(0x334c63, 24)).bold(),
                highlight: color(0x50391e, 52).on(color(0xf5dfaf, 223)).bold(),
            },
        }
    }
}

pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(Style::new().bold())
        .usage(Style::new().bold())
        .literal(PALETTE.accent.bold())
        .placeholder(PALETTE.secondary)
        .valid(PALETTE.success)
        .invalid(PALETTE.error.bold())
        .error(PALETTE.error.bold())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_background_and_color_depth() {
        for rgb in [true, false] {
            let dark = Palette::new("15;0", rgb);
            let light = Palette::new("0;default;15", rgb);
            let neutral = Palette::new("", rgb);
            assert_ne!(dark.accent, light.accent);
            assert_eq!(neutral.accent, Palette::new("2;4", rgb).accent);
            for palette in [dark, light, neutral] {
                for style in [palette.heading, palette.highlight] {
                    assert!(style.get_bg_color().is_some());
                    assert_ne!(style.get_fg_color(), style.get_bg_color());
                }
                assert_eq!(
                    matches!(palette.accent.get_fg_color(), Some(Color::Rgb(_))),
                    rgb
                );
            }
        }
    }
}
