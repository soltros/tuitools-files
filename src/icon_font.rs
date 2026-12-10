use std::{
    collections::HashMap,
    fs,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
    sync::Arc,
    sync::mpsc::{self, Receiver},
    thread,
};

use fontdue::{Font, FontSettings};
use ratatui::{
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
};

use crate::{kitty_graphics, sixel};

const MAX_IMAGE_CACHE_ENTRIES: usize = 256;
const MAX_MASK_CACHE_ENTRIES: usize = 256;

pub(crate) const ROWS: usize = 4;
const WIDTH: usize = 8;
const HEIGHT: usize = ROWS * 2;
type Mask = [[u8; WIDTH]; HEIGHT];
type ImageKey = (char, Color, Color);

pub(crate) struct IconFont {
    font: Font,
    masks: HashMap<char, Option<Mask>>,
    sixel_cell: Option<(u16, u16)>,
    kitty: Option<kitty_graphics::Graphics>,
    kitty_size: (usize, usize),
    kitty_icons: HashMap<(char, Color), Option<u32>>,
    images: Vec<sixel::Image>,
    image_cache: HashMap<ImageKey, Option<Arc<str>>>,
}

impl IconFont {
    pub(crate) fn load_async() -> Option<Receiver<Option<Self>>> {
        let (sender, result) = mpsc::channel();
        thread::Builder::new()
            .name("icon-font".into())
            .spawn(move || {
                let _ = sender.send(Self::load());
            })
            .ok()?;
        Some(result)
    }

    fn load() -> Option<Self> {
        let output = Command::new("fc-match")
            .args(["-f", "%{file}\\n", "Symbols Nerd Font Mono:charset=f07b"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let file = output.stdout.split(|byte| *byte == b'\n').next()?;
        let bytes = fs::read(Path::new(std::ffi::OsStr::from_bytes(file))).ok()?;
        let font = Font::from_bytes(bytes, FontSettings::default()).ok()?;
        if font.lookup_glyph_index('\u{f07b}') == 0 {
            return None;
        }
        Some(Self {
            font,
            masks: HashMap::new(),
            sixel_cell: None,
            kitty: kitty_graphics::supported().then(kitty_graphics::Graphics::new),
            kitty_size: (0, 0),
            kitty_icons: HashMap::new(),
            images: Vec::new(),
            image_cache: HashMap::new(),
        })
    }

    pub(crate) fn invalidate(&mut self) {
        if let Some(kitty) = &mut self.kitty {
            kitty.invalidate();
        }
    }

    pub(crate) fn begin_frame(&mut self) -> std::io::Result<()> {
        if let Some(kitty) = &mut self.kitty {
            let size = kitty_graphics::pixel_size(ROWS);
            if self.kitty_size != size {
                kitty.clear()?;
                self.kitty_icons.clear();
                self.kitty_size = size;
            }
            kitty.begin_frame();
            return Ok(());
        }
        let cell = sixel::cell_size();
        sixel::erase(&self.images)?;
        self.images.clear();
        if self.sixel_cell != cell {
            self.sixel_cell = cell;
            self.image_cache.clear();
        }
        Ok(())
    }

    pub(crate) fn exclude(&mut self, area: Rect) {
        if let Some(kitty) = &mut self.kitty {
            kitty.exclude(area);
        } else {
            self.images
                .retain(|image| image.area.intersection(area).is_empty());
        }
    }

    pub(crate) fn finish_frame(&mut self) -> std::io::Result<()> {
        if let Some(kitty) = &mut self.kitty {
            kitty.finish_frame()
        } else {
            sixel::paint(&self.images)
        }
    }

    pub(crate) fn image(
        &mut self,
        glyph: char,
        foreground: Color,
        background: Color,
        area: Rect,
    ) -> bool {
        if let Some(kitty) = &mut self.kitty {
            let columns = kitty_graphics::COLUMNS;
            if area.width < columns || usize::from(area.height) <= ROWS {
                return false;
            }
            let (width, height) = self.kitty_size;
            if self.kitty_icons.len() >= MAX_IMAGE_CACHE_ENTRIES
                && !self.kitty_icons.contains_key(&(glyph, foreground))
            {
                let _ = kitty.clear();
                self.kitty_icons.clear();
            }
            let id = *self
                .kitty_icons
                .entry((glyph, foreground))
                .or_insert_with(|| {
                    let mask = high_resolution_mask(&self.font, glyph, width, height)?;
                    let Color::Rgb(r, g, b) = blend(foreground, background, 255) else {
                        return None;
                    };
                    let rgba = mask
                        .into_iter()
                        .flat_map(|alpha| [r, g, b, alpha])
                        .collect();
                    Some(kitty.add(width, height, rgba))
                });
            if let Some(id) = id {
                let area = Rect::new(
                    area.x + (area.width - columns) / 2,
                    area.y,
                    columns,
                    ROWS as u16,
                );
                kitty.place(id, area);
                return true;
            }
            return false;
        }
        let Some((cell_width, cell_height)) = self.sixel_cell else {
            return false;
        };
        if area.width < sixel::COLUMNS || usize::from(area.height) <= ROWS {
            return false;
        }
        let width = usize::from(cell_width * sixel::COLUMNS);
        let height = usize::from(cell_height) * ROWS;
        let key = (glyph, foreground, background);
        if self.image_cache.len() >= MAX_IMAGE_CACHE_ENTRIES && !self.image_cache.contains_key(&key)
        {
            self.image_cache.clear();
        }
        let Some(data) = self
            .image_cache
            .entry(key)
            .or_insert_with(|| {
                let bitmap = high_resolution_mask(&self.font, glyph, width, height)?;
                Some(Arc::from(sixel::encode(width, height, &bitmap, |alpha| {
                    let Color::Rgb(r, g, b) = blend(foreground, background, alpha) else {
                        unreachable!()
                    };
                    [r, g, b]
                })))
            })
            .clone()
        else {
            return false;
        };
        let area = Rect::new(
            area.x + (area.width - sixel::COLUMNS) / 2,
            area.y,
            sixel::COLUMNS,
            ROWS as u16,
        );
        self.images.push(sixel::Image {
            area,
            background,
            data,
        });
        true
    }

    pub(crate) fn lines(
        &mut self,
        glyph: char,
        foreground: Color,
        background: Color,
    ) -> Option<Vec<Line<'static>>> {
        if self.masks.len() >= MAX_MASK_CACHE_ENTRIES && !self.masks.contains_key(&glyph) {
            self.masks.clear();
        }
        let mask = self
            .masks
            .entry(glyph)
            .or_insert_with(|| rasterize(&self.font, glyph))
            .as_ref()?;
        Some(
            mask.as_chunks::<2>()
                .0
                .iter()
                .map(|rows| {
                    let cells = (0..WIDTH)
                        .map(|x| {
                            Span::styled(
                                "▀",
                                Style::default()
                                    .fg(blend(foreground, background, rows[0][x]))
                                    .bg(blend(foreground, background, rows[1][x])),
                            )
                        })
                        .collect::<Vec<_>>();
                    Line::from(cells)
                })
                .collect(),
        )
    }
}

fn high_resolution_mask(font: &Font, glyph: char, width: usize, height: usize) -> Option<Vec<u8>> {
    if font.lookup_glyph_index(glyph) == 0 {
        return None;
    }
    let usable_width = (width * 9 / 10).max(1);
    let usable_height = (height * 4 / 5).max(1);
    let (metrics, _) = font.rasterize(glyph, 48.0);
    if metrics.width == 0 || metrics.height == 0 {
        return None;
    }
    let ratio = (usable_width as f32 / metrics.width as f32)
        .min(usable_height as f32 / metrics.height as f32);
    let (metrics, pixels) = font.rasterize(glyph, (ratio * 48.0).max(1.0));
    let glyph_width = metrics.width.min(width);
    let glyph_height = metrics.height.min(height);
    let x = (width - glyph_width) / 2;
    let y = (height - glyph_height) / 2;
    let mut mask = vec![0; width * height];
    for row in 0..glyph_height {
        let start = (y + row) * width + x;
        mask[start..start + glyph_width]
            .copy_from_slice(&pixels[row * metrics.width..row * metrics.width + glyph_width]);
    }
    Some(mask)
}

fn rasterize(font: &Font, glyph: char) -> Option<Mask> {
    if font.lookup_glyph_index(glyph) == 0 {
        return None;
    }
    let (metrics, bitmap) = font.rasterize(glyph, 40.0);
    if metrics.width == 0 || metrics.height == 0 {
        return None;
    }
    let ratio = (WIDTH as f32 / metrics.width as f32).min(HEIGHT as f32 / metrics.height as f32);
    let width = ((metrics.width as f32 * ratio).round() as usize).clamp(1, WIDTH);
    let height = ((metrics.height as f32 * ratio).round() as usize).clamp(1, HEIGHT);
    let mut mask = [[0; WIDTH]; HEIGHT];
    for (y, row) in mask
        .iter_mut()
        .skip((HEIGHT - height) / 2)
        .take(height)
        .enumerate()
    {
        for (x, pixel) in row
            .iter_mut()
            .skip((WIDTH - width) / 2)
            .take(width)
            .enumerate()
        {
            let mut total = 0u32;
            let mut samples = 0u32;
            let y_end = ((y + 1) * metrics.height).div_ceil(height);
            let x_end = ((x + 1) * metrics.width).div_ceil(width);
            for source_y in (y * metrics.height / height)..y_end {
                for source_x in (x * metrics.width / width)..x_end {
                    total += u32::from(bitmap[source_y * metrics.width + source_x]);
                    samples += 1;
                }
            }
            *pixel = (total / samples) as u8;
        }
    }
    Some(mask)
}

fn blend(foreground: Color, background: Color, alpha: u8) -> Color {
    let rgb = |color| match color {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Magenta => [201, 145, 220],
        Color::Yellow => [232, 191, 115],
        Color::Red => [235, 133, 141],
        _ => [174, 187, 209],
    };
    let alpha = u16::from(alpha);
    let fg = rgb(foreground);
    let bg = rgb(background);
    let [r, g, b] = std::array::from_fn(|i| {
        ((u16::from(fg[i]) * alpha + u16::from(bg[i]) * (255 - alpha)) / 255) as u8
    });
    Color::Rgb(r, g, b)
}
