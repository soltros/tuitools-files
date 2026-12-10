use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    io::{self, Write, stdout},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use crossterm::{
    cursor::{MoveTo, RestorePosition, SavePosition},
    queue,
    style::Print,
    terminal::window_size,
};
use ratatui::layout::Rect;

pub(crate) const COLUMNS: u16 = 6;
const CHUNK: usize = 4096;

pub(crate) fn supported() -> bool {
    if env::var_os("TMUX").is_some() || env::var_os("STY").is_some() {
        return false;
    }
    matches!(
        env::var("TERM").as_deref(),
        Ok("xterm-ghostty" | "xterm-kitty")
    ) || matches!(env::var("TERM_PROGRAM").as_deref(), Ok("ghostty"))
}

pub(crate) fn pixel_size(rows: usize) -> (usize, usize) {
    let actual = window_size().ok().and_then(|window| {
        let width = window.width.checked_div(window.columns)?;
        let height = window.height.checked_div(window.rows)?;
        ((4..=64).contains(&width) && (8..=128).contains(&height)).then_some((width, height))
    });
    let (width, height) = actual.unwrap_or((14, 28));
    (usize::from(width * COLUMNS), usize::from(height) * rows)
}

pub(crate) struct Graphics {
    id: u32,
    images: BTreeMap<u32, (usize, usize, String)>,
    uploaded: BTreeSet<u32>,
    previous: BTreeMap<(u16, u16), (u32, u16)>,
    next: BTreeMap<(u16, u16), (u32, u16)>,
    rebuild: bool,
}

impl Graphics {
    pub(crate) fn new() -> Self {
        let uuid = gio::glib::uuid_string_random();
        let id = u32::from_str_radix(&uuid[..8], 16).unwrap_or_else(|_| std::process::id());
        Self {
            id,
            images: BTreeMap::new(),
            uploaded: BTreeSet::new(),
            previous: BTreeMap::new(),
            next: BTreeMap::new(),
            rebuild: false,
        }
    }

    pub(crate) fn begin_frame(&mut self) {
        self.next.clear();
    }

    pub(crate) fn invalidate(&mut self) {
        self.rebuild = true;
        self.uploaded.clear();
    }

    pub(crate) fn add(&mut self, width: usize, height: usize, rgba: Vec<u8>) -> u32 {
        self.id = self.id.wrapping_add(1).max(1);
        self.images
            .insert(self.id, (width, height, STANDARD.encode(rgba)));
        self.id
    }

    pub(crate) fn place(&mut self, id: u32, area: Rect) {
        self.next.insert((area.x, area.y), (id, area.height));
    }

    pub(crate) fn exclude(&mut self, area: Rect) {
        self.next.retain(|&(x, y), &mut (_, height)| {
            Rect::new(x, y, COLUMNS, height)
                .intersection(area)
                .is_empty()
        });
    }

    pub(crate) fn finish_frame(&mut self) -> io::Result<()> {
        if self.previous == self.next && !self.rebuild {
            return Ok(());
        }
        let mut output = stdout().lock();
        queue!(output, SavePosition)?;
        for (&(x, y), &(id, rows)) in &self.previous {
            if self.rebuild || self.next.get(&(x, y)) != Some(&(id, rows)) {
                let placement = placement_id(x, y);
                queue!(
                    output,
                    Print(format_args!("\x1b_Ga=d,d=i,i={id},p={placement},q=2\x1b\\"))
                )?;
            }
        }
        for &(id, _) in self.next.values() {
            if !self.uploaded.insert(id) {
                continue;
            }
            let (width, height, data) = &self.images[&id];
            let chunk_count = data.len().div_ceil(CHUNK);
            for (index, chunk) in data.as_bytes().chunks(CHUNK).enumerate() {
                let more = u8::from(index + 1 < chunk_count);
                if index == 0 {
                    write!(
                        output,
                        "\x1b_Ga=t,f=32,t=d,q=2,i={id},s={width},v={height},m={more};"
                    )?;
                } else {
                    write!(output, "\x1b_Gm={more};")?;
                }
                output.write_all(chunk)?;
                output.write_all(b"\x1b\\")?;
            }
        }
        for (&(x, y), &(id, rows)) in &self.next {
            if self.rebuild || self.previous.get(&(x, y)) != Some(&(id, rows)) {
                let placement = placement_id(x, y);
                queue!(
                    output,
                    MoveTo(x, y),
                    Print(format_args!(
                        "\x1b_Ga=p,i={id},p={placement},c={COLUMNS},r={rows},C=1,q=2\x1b\\"
                    ))
                )?;
            }
        }
        std::mem::swap(&mut self.previous, &mut self.next);
        self.rebuild = false;
        queue!(output, RestorePosition)?;
        output.flush()
    }

    pub(crate) fn clear(&mut self) -> io::Result<()> {
        if self.images.is_empty() {
            return Ok(());
        }
        let mut output = stdout().lock();
        for id in self.images.keys() {
            queue!(
                output,
                Print(format_args!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"))
            )?;
        }
        self.previous.clear();
        self.next.clear();
        self.images.clear();
        self.uploaded.clear();
        output.flush()
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

fn placement_id(x: u16, y: u16) -> u32 {
    (u32::from(y) << 16 | u32::from(x)).wrapping_add(1).max(1)
}
