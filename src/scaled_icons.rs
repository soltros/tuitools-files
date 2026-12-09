use std::{
    env,
    io::{self, Write, stdout},
};

use crossterm::{
    cursor::{MoveTo, RestorePosition, SavePosition, position},
    queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::size,
};

pub(crate) struct Icon {
    pub x: u16,
    pub y: u16,
    pub glyph: &'static str,
    pub foreground: Color,
    pub background: Color,
}

const SCALE: u16 = 2;
const SIZED_TEXT: &str = "\x1b]66;s=2:w=1;";

pub(crate) fn supported() -> bool {
    if env::var_os("KITTY_WINDOW_ID").is_none()
        || env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("xterm-kitty"))
        || env::var_os("TMUX").is_some()
        || env::var_os("STY").is_some()
    {
        return false;
    }
    probe().unwrap_or(false)
}

fn probe() -> io::Result<bool> {
    let (width, height) = size()?;
    if width <= SCALE || height < SCALE {
        return Ok(false);
    }
    {
        let mut output = stdout().lock();
        queue!(
            output,
            SavePosition,
            MoveTo(0, 0),
            Print(SIZED_TEXT),
            Print(" "),
            Print("\x1b\\")
        )?;
        output.flush()?;
    }
    let result = position();
    let mut output = stdout().lock();
    queue!(output, RestorePosition)?;
    output.flush()?;
    Ok(result? == (SCALE, 0))
}

pub(crate) fn erase(icons: &[Icon]) -> io::Result<()> {
    if icons.is_empty() {
        return Ok(());
    }
    let (width, height) = size()?;
    let mut output = stdout().lock();
    queue!(output, SavePosition)?;
    for icon in icons {
        if icon.x < width && icon.y < height {
            // Overwriting the top-left cell removes the entire OSC 66 glyph.
            queue!(
                output,
                SetBackgroundColor(icon.background),
                MoveTo(icon.x, icon.y),
                Print(" ")
            )?;
        }
    }
    queue!(output, ResetColor, RestorePosition)?;
    output.flush()
}

pub(crate) fn paint(icons: &[Icon]) -> io::Result<()> {
    if icons.is_empty() {
        return Ok(());
    }
    let mut output = stdout().lock();
    queue!(output, SavePosition)?;
    for icon in icons {
        queue!(
            output,
            MoveTo(icon.x, icon.y),
            SetForegroundColor(icon.foreground),
            SetBackgroundColor(icon.background),
            Print(SIZED_TEXT),
            Print(icon.glyph),
            Print("\x1b\\")
        )?;
    }
    queue!(output, ResetColor, RestorePosition)?;
    output.flush()
}
