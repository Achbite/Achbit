//! Window-local portraits use the original rest-frame palettes at two terminal resolutions.
//! Cell renditions: Achbit Team, CC BY-NC 4.0. See docs/product/composer-pet-art-license.md.
use crate::i18n::Language;
use image::{imageops, ImageFormat, RgbaImage};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use std::{env, sync::OnceLock};

mod portraits;

pub const STAMP_COLS: u16 = 6;
pub const STAMP_ROWS: u16 = 2;
pub const PREVIEW_COLS: u16 = 16;
pub const PREVIEW_ROWS: u16 = 6;

pub struct Choice {
    pub id: &'static str,
    name_key: &'static str,
    atlas: &'static [u8],
    atlas_rows: u32,
    portrait: Option<&'static portraits::Portrait>,
    art: OnceLock<Option<(Raster, Raster)>>,
}

macro_rules! pet {
    ($id:literal, $rows:literal, $art:ident) => {
        Choice {
            id: $id,
            name_key: concat!("tui.pet.", $id),
            atlas: include_bytes!(concat!(
                "../../../userspace/gui/src/ui-plugins/composer-pet/sprites/",
                $id,
                ".png"
            )),
            atlas_rows: $rows,
            portrait: Some(&portraits::$art),
            art: OnceLock::new(),
        }
    };
}

pub static CHOICES: [Choice; 6] = [
    Choice {
        id: "text",
        name_key: "tui.pet.text",
        atlas: &[],
        atlas_rows: 0,
        portrait: None,
        art: OnceLock::new(),
    },
    pet!("feiwan", 5, FEIWAN),
    pet!("jiangyuan", 5, JIANGYUAN),
    pet!("ahuang", 3, AHUANG),
    pet!("sixi", 3, SIXI),
    pet!("huajuan", 3, HUAJUAN),
];

impl Choice {
    pub fn name(&self, language: Language) -> &'static str {
        language.text(self.name_key)
    }
    pub fn raster(&self, preview: bool) -> Option<&Raster> {
        self.art
            .get_or_init(|| {
                let portrait = self.portrait?;
                let source = rest_frame(self.atlas, self.atlas_rows)?;
                let mut colors = portrait.colors;
                for color in &mut colors {
                    *color = source
                        .pixels()
                        .filter(|p| p[3] >= 224)
                        .map(|p| [p[0], p[1], p[2]])
                        .min_by_key(|rgb| distance(*rgb, *color))?;
                }
                Some((
                    Raster::new(&portrait.stamp, colors),
                    Raster::new(&portrait.preview, colors),
                ))
            })
            .as_ref()
            .map(|(stamp, large)| if preview { large } else { stamp })
    }
}

// Sample only the cropped rest frame. Missing/invalid/fully transparent art becomes the text role, not a broken mark.
fn rest_frame(atlas: &[u8], rows: u32) -> Option<RgbaImage> {
    if rows == 0 {
        return None;
    }
    let image = image::load_from_memory_with_format(atlas, ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let (w, h) = image.dimensions();
    if w % 2 != 0 || h % rows != 0 {
        return None;
    }
    let (w, h) = (w / 2, h / rows);
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if image.get_pixel(x, y)[3] >= 96 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + 1);
                bottom = bottom.max(y + 1);
            }
        }
    }
    (right > left && bottom > top)
        .then(|| imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    Mono,
    Indexed,
    Rgb,
}
impl Palette {
    pub fn accent(self) -> Color {
        self.color([151, 183, 217])
    }

    pub fn secondary(self) -> Color {
        self.color([155, 165, 180])
    }

    pub fn diagnostic(self) -> Color {
        self.color([239, 149, 129])
    }

    pub fn terminal() -> Self {
        let term = env::var("TERM").unwrap_or_default();
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(|k| env::var(k).ok().filter(|v| !v.is_empty()));
        if env::var_os("NO_COLOR").is_some_and(|s| !s.is_empty())
            || matches!(term.as_str(), "dumb" | "linux")
            || matches!(locale.as_deref(), Some("C" | "POSIX"))
        {
            return Self::Mono;
        }
        if matches!(env::var("COLORTERM").as_deref(), Ok("truecolor" | "24bit"))
            || term.contains("direct")
        {
            Self::Rgb
        } else if term.contains("256color") || env::var_os("WT_SESSION").is_some() {
            Self::Indexed
        } else {
            Self::Mono
        }
    }
    pub fn color(self, rgb: [u8; 3]) -> Color {
        let [r, g, b] = rgb;
        match self {
            Self::Mono => Color::Reset,
            Self::Rgb => Color::Rgb(r, g, b),
            Self::Indexed => {
                // Compare the nearest colour cube entry with the xterm grayscale ramp.
                const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
                let [i, j, k] = rgb.map(|c| (0..6).min_by_key(|&n| c.abs_diff(STEPS[n])).unwrap());
                let gray = ((i32::from(r) + i32::from(g) + i32::from(b)) / 3 - 8 + 5)
                    .div_euclid(10)
                    .clamp(0, 23) as u8;
                if distance(rgb, [8 + 10 * gray; 3]) < distance(rgb, [STEPS[i], STEPS[j], STEPS[k]])
                {
                    Color::Indexed(232 + gray)
                } else {
                    Color::Indexed((16 + 36 * i + 6 * j + k) as u8)
                }
            }
        }
    }
}

fn distance(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3)
        .map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2))
        .sum()
}
struct Tile {
    glyph: char,
    fg: Option<[u8; 3]>,
    bg: Option<[u8; 3]>,
}

pub struct Raster(Vec<Vec<Tile>>);
impl Raster {
    // Each half block occupies a square pixel in a typical 1:2 terminal cell.
    // Keep empty halves transparent, including the edges of ears and tentacles.
    fn new<const W: usize>(pixels: &[&[u8; W]], [body, shade, highlight]: [[u8; 3]; 3]) -> Self {
        let color = |pixel| match pixel {
            b'o' => Some(body),
            b's' => Some(shade),
            b'h' => Some(highlight),
            b'X' => Some([49, 29, 38]),
            b'p' => Some([255, 159, 146]),
            b'.' => None,
            _ => unreachable!("invalid portrait swatch"),
        };
        Self(
            pixels
                .chunks_exact(2)
                .map(|pair| {
                    (0..W)
                        .map(|x| {
                            let top = color(pair[0][x]);
                            let bottom = color(pair[1][x]);
                            let (glyph, fg, bg) = match (top, bottom) {
                                (None, None) => (' ', None, None),
                                (None, _) => ('▄', bottom, None),
                                (_, None) => ('▀', top, None),
                                _ if top == bottom => ('█', top, None),
                                _ => ('▀', top, bottom),
                            };
                            Tile { glyph, fg, bg }
                        })
                        .collect()
                })
                .collect(),
        )
    }
    pub fn row(&self, index: usize, palette: Palette) -> Line<'static> {
        Line::from(
            self.0[index]
                .iter()
                .map(|t| {
                    let mut style = Style::default();
                    if let Some(c) = t.fg {
                        style = style.fg(palette.color(c));
                    }
                    if let Some(c) = t.bg {
                        style = style.bg(palette.color(c));
                    }
                    Span::styled(t.glyph.to_string(), style)
                })
                .collect::<Vec<_>>(),
        )
    }
}

#[derive(Clone, Copy)]
pub struct Appearance {
    pub pet: usize,
    pub picker: Option<usize>,
    pub palette: Palette,
    pub motion: bool,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            pet: 0,
            picker: None,
            palette: Palette::terminal(),
            motion: env::var("ACHBIT_TUI_REDUCED_MOTION").as_deref() != Ok("1"),
        }
    }
}
impl Appearance {
    pub fn move_picker(&mut self, delta: isize) {
        if let Some(i) = self.picker {
            self.picker = Some((i as isize + delta).rem_euclid(CHOICES.len() as isize) as usize);
        }
    }
    pub fn art(&self, index: usize, large: bool) -> Option<&'static Raster> {
        if self.palette == Palette::Mono {
            None
        } else {
            CHOICES[index].raster(large)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_rest_frames_make_distinct_stamps_and_previews_in_both_palettes() {
        for palette in [Palette::Indexed, Palette::Rgb] {
            for large in [false, true] {
                let stamps: Vec<_> = CHOICES[1..]
                    .iter()
                    .map(|p| {
                        let raster = p.raster(large).unwrap();
                        let rows: Vec<_> = (0..raster.0.len())
                            .map(|y| raster.row(y, palette))
                            .collect();
                        assert!(rows.iter().all(|row| row.width()
                            == usize::from(if large { PREVIEW_COLS } else { STAMP_COLS })));
                        rows
                    })
                    .collect();
                for (i, stamp) in stamps.iter().enumerate() {
                    assert!(!stamps[..i].contains(stamp));
                }
            }
        }
        assert!(CHOICES.first().unwrap().raster(false).is_none());
        assert!(rest_frame(b"broken", 3).is_none());
    }
}

#[cfg(test)]
mod terminal_art_tests {
    use super::*;

    #[test]
    fn default_is_wordmark_and_both_sizes_use_solid_pixels() {
        assert_eq!(CHOICES[Appearance::default().pet].id, "text");
        for palette in [Palette::Indexed, Palette::Rgb] {
            for choice in CHOICES.iter().filter(|choice| choice.id != "text") {
                for large in [false, true] {
                    let image = choice.raster(large).unwrap();
                    let (cols, rows) = if large { (16, 6) } else { (6, 2) };
                    assert_eq!(image.0.len(), rows);
                    for y in 0..rows {
                        let line = image.row(y, palette);
                        assert_eq!(line.width(), cols);
                        assert!(line.spans.iter().all(|s| s
                            .content
                            .chars()
                            .all(|c| matches!(c, ' ' | '▀' | '▄' | '█'))));
                    }
                }
            }
        }
    }
}
