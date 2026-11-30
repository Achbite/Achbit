//! Window-local presentation. The GUI's original rest frames are the only artwork input.
//! Cell renditions: Achbit Team, CC BY-NC 4.0. See docs/product/composer-pet-art-license.md.
use crate::i18n::Language;
use image::{imageops, ImageFormat, RgbaImage};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use std::{env, sync::OnceLock};

pub const STAMP_COLS: u16 = 4;
pub const STAMP_ROWS: u16 = 2;
pub const PREVIEW_COLS: u16 = 12;
pub const PREVIEW_ROWS: u16 = 5;

pub struct Choice {
    pub id: &'static str,
    name_key: &'static str,
    atlas: &'static [u8],
    atlas_rows: u32,
    art: OnceLock<Option<(Raster, Raster)>>,
}

macro_rules! pet {
    ($id:literal, $rows:literal) => {
        Choice {
            id: $id,
            name_key: concat!("tui.pet.", $id),
            atlas: include_bytes!(concat!(
                "../../../userspace/gui/src/ui-plugins/composer-pet/sprites/",
                $id,
                ".png"
            )),
            atlas_rows: $rows,
            art: OnceLock::new(),
        }
    };
}

pub static CHOICES: [Choice; 6] = [
    pet!("feiwan", 5),
    pet!("jiangyuan", 5),
    pet!("ahuang", 3),
    pet!("sixi", 3),
    pet!("huajuan", 3),
    Choice {
        id: "text",
        name_key: "tui.pet.text",
        atlas: &[],
        atlas_rows: 0,
        art: OnceLock::new(),
    },
];

impl Choice {
    pub fn name(&self, language: Language) -> &'static str {
        language.text(self.name_key)
    }
    pub fn raster(&self, preview: bool) -> Option<&Raster> {
        self.art
            .get_or_init(|| {
                let source = rest_frame(self.atlas, self.atlas_rows)?;
                Some((
                    Raster::new(&source, STAMP_COLS, STAMP_ROWS),
                    Raster::new(&source, PREVIEW_COLS, PREVIEW_ROWS),
                ))
            })
            .as_ref()
            .map(|(stamp, large)| if preview { large } else { stamp })
    }
}

// Crop before scaling. Missing/invalid/fully transparent art becomes the text role, not a broken mark.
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
fn mean(pixels: &[[u8; 3]]) -> [u8; 3] {
    std::array::from_fn(|c| {
        (pixels.iter().map(|p| u32::from(p[c])).sum::<u32>() / pixels.len() as u32) as u8
    })
}

struct Tile {
    glyph: char,
    fg: Option<[u8; 3]>,
    bg: Option<[u8; 3]>,
}
// Two by four Braille dots per character. Background stays transparent at the silhouette;
// inside it two local colours keep details such as eyes and the octopuses' tentacles.
fn tile(samples: [Option<[u8; 3]>; 8]) -> Tile {
    const BITS: [u8; 8] = [1, 8, 2, 16, 4, 32, 64, 128];
    let colors: Vec<_> = samples.iter().flatten().copied().collect();
    if colors.is_empty() {
        return Tile {
            glyph: ' ',
            fg: None,
            bg: None,
        };
    }
    let mut fg = mean(&colors);
    let mut bg = None;
    if colors.len() == 8 {
        let a = *colors.iter().max_by_key(|&&c| distance(c, fg)).unwrap();
        let b = *colors.iter().max_by_key(|&&c| distance(c, a)).unwrap();
        let (lights, darks): (Vec<_>, Vec<_>) = colors
            .iter()
            .copied()
            .partition(|&c| distance(c, a) <= distance(c, b));
        if !darks.is_empty() {
            fg = mean(&lights);
            bg = Some(mean(&darks));
        } else {
            bg = Some(fg);
        }
    }
    let bits = samples
        .iter()
        .zip(BITS)
        .filter_map(|(p, bit)| {
            p.filter(|&c| bg.is_none_or(|b| distance(c, fg) <= distance(c, b)))
                .map(|_| bit)
        })
        .fold(0, |mask, b| mask | b);
    let glyph = match bits {
        0 => ' ',
        255 => '█',
        _ => char::from_u32(0x2800 + u32::from(bits)).unwrap(),
    };
    Tile {
        glyph,
        fg: Some(fg),
        bg,
    }
}

pub struct Raster(Vec<Vec<Tile>>);
impl Raster {
    fn new(source: &RgbaImage, cols: u16, rows: u16) -> Self {
        let (w, h) = (u32::from(cols) * 2, u32::from(rows) * 4);
        let scale = (w as f64 / source.width() as f64).min(h as f64 / source.height() as f64);
        let sw = ((source.width() as f64 * scale).round() as u32).clamp(1, w);
        let sh = ((source.height() as f64 * scale).round() as u32).clamp(1, h);
        let small = imageops::resize(source, sw, sh, imageops::FilterType::Triangle);
        let mut canvas = RgbaImage::new(w, h);
        imageops::replace(
            &mut canvas,
            &small,
            i64::from((w - sw) / 2),
            i64::from((h - sh) / 2),
        );
        Self(
            (0..u32::from(rows))
                .map(|y| {
                    (0..u32::from(cols))
                        .map(|x| {
                            tile(std::array::from_fn(|i| {
                                let [r, g, b, a] = canvas
                                    .get_pixel(x * 2 + (i % 2) as u32, y * 4 + (i / 2) as u32)
                                    .0;
                                (a >= 96).then_some([r, g, b])
                            }))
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
                let stamps: Vec<_> = CHOICES[..5]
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
        assert!(CHOICES.last().unwrap().raster(false).is_none());
        assert!(rest_frame(b"broken", 3).is_none());
    }
}
