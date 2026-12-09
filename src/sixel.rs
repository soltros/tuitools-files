use std::{
    env,
    fmt::Write as _,
    io::{self, Write, stdout},
    sync::Arc,
};

use crossterm::{
    cursor::{MoveTo, RestorePosition, SavePosition},
    queue,
    style::{Print, ResetColor, SetBackgroundColor},
    terminal::window_size,
};
use ratatui::{backend::IntoCrossterm, layout::Rect, style::Color};

const LEVELS: u8 = 8;
pub(crate) const COLUMNS: u16 = 6;

pub(crate) fn cell_size() -> Option<(u16, u16)> {
    let term = env::var("TERM").ok()?;
    if !(term == "foot" || term.starts_with("foot-"))
        || env::var_os("TMUX").is_some()
        || env::var_os("STY").is_some()
    {
        return None;
    }
    let size = window_size().ok()?;
    let w = size.width.checked_div(size.columns)?;
    let h = size.height.checked_div(size.rows)?;
    ((4..=64).contains(&w) && (8..=128).contains(&h)).then_some((w, h))
}

pub(crate) struct Image {
    pub area: Rect,
    pub background: Color,
    pub data: Arc<str>,
}

pub(crate) fn erase(images: &[Image]) -> io::Result<()> {
    if images.is_empty() {
        return Ok(());
    }
    let screen = crossterm::terminal::size()?;
    let mut out = stdout().lock();
    queue!(out, SavePosition)?;
    for image in images {
        let area = image.area.intersection(Rect::new(0, 0, screen.0, screen.1));
        if area.is_empty() {
            continue;
        }
        queue!(out, SetBackgroundColor(image.background.into_crossterm()))?;
        for y in area.y..area.bottom() {
            queue!(
                out,
                MoveTo(area.x, y),
                Print(format_args!("\x1b[{}X", area.width))
            )?;
        }
    }
    queue!(out, ResetColor, RestorePosition)?;
    out.flush()
}

pub(crate) fn paint(images: &[Image]) -> io::Result<()> {
    if images.is_empty() {
        return Ok(());
    }
    let mut out = stdout().lock();
    queue!(out, SavePosition)?;
    for image in images {
        queue!(
            out,
            MoveTo(image.area.x, image.area.y),
            Print(image.data.as_ref())
        )?;
    }
    queue!(out, RestorePosition)?;
    out.flush()
}

pub(crate) fn encode(
    width: usize,
    height: usize,
    mask: &[u8],
    palette: impl Fn(u8) -> [u8; 3],
) -> String {
    let mut output = format!("\x1bP0;1;0q\"1;1;{width};{height}");
    let quantized: Vec<_> = mask
        .iter()
        .map(|&alpha| ((u16::from(alpha) * u16::from(LEVELS) + 127) / 255) as u8)
        .collect();
    for shade in 1..=LEVELS {
        let [red, green, blue] = palette(((u16::from(shade) * 255) / u16::from(LEVELS)) as u8);
        let [red, green, blue] =
            [red, green, blue].map(|value| (u16::from(value) * 100 + 127) / 255);
        let _ = write!(output, "#{shade};2;{red};{green};{blue}");
    }
    let mut band = vec![0u8; width];
    for y in (0..height).step_by(6) {
        for shade in 1..=LEVELS {
            band.fill(0);
            for yy in y..(y + 6).min(height) {
                for (x, &value) in quantized[yy * width..(yy + 1) * width].iter().enumerate() {
                    if value == shade {
                        band[x] |= 1 << (yy - y);
                    }
                }
            }
            let Some(last) = band.iter().rposition(|&bits| bits != 0) else {
                continue;
            };
            let _ = write!(output, "#{shade}");
            output.extend(band[..=last].iter().map(|&bits| char::from(b'?' + bits)));
            output.push('$');
        }
        if y + 6 < height {
            output.push('-');
        }
    }
    output.push_str("\x1b\\");
    output
}
