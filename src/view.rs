use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::SystemTime,
};

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Padding, Paragraph, Wrap},
};
use time::OffsetDateTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    Browser, Entry, Tab,
    icon_font::{self, IconFont},
};

pub(crate) const TAB_WIDTH: u16 = 20;
const BACKGROUND: Color = Color::Rgb(26, 31, 43);
const TOOLBAR: Color = Color::Rgb(26, 31, 43);
const CHIP: Color = Color::Rgb(40, 48, 64);
const ADDRESS: Color = Color::Rgb(37, 45, 61);
const ADDRESS_FOCUS: Color = Color::Rgb(46, 57, 77);
const BORDER: Color = Color::Rgb(48, 57, 73);
const ACCENT: Color = Color::Rgb(116, 177, 237);
const MUTED: Color = Color::Rgb(146, 159, 181);
const TEXT: Color = Color::Rgb(214, 223, 239);
const SELECTED: Color = Color::Rgb(42, 62, 79);

const SIDEBAR: Color = Color::Rgb(22, 27, 36);
const SELECTION_EDGE: Color = Color::Rgb(126, 190, 217);
const DOCUMENT: Color = Color::Rgb(141, 199, 224);
const CODE: Color = Color::Rgb(222, 137, 99);
const GOLD: Color = Color::Rgb(231, 183, 109);

pub(crate) fn visible_tabs(area: Rect) -> usize {
    usize::from(area.width / TAB_WIDTH).max(1)
}

#[derive(Clone, Copy)]
pub(crate) struct Pane {
    pub outer: Rect,
    pub rows: Rect,
    pub tab: usize,
}

#[derive(Default)]
pub(crate) struct Areas {
    pub location: Rect,
    pub address: Rect,
    pub breadcrumbs: Vec<(Rect, crate::listing::Location)>,
    pub menu_buttons: Vec<(crate::menu::Menu, Rect)>,
    pub menu_items: Rect,
    pub menu_first: usize,
    pub app_dialog: Rect,
    pub app_items: Rect,
    pub app_open: Rect,
    pub app_default: Rect,
    pub app_first: usize,
    pub navigation: [Rect; 3],
    pub search_button: Rect,
    pub connect_server: Rect,
    pub restore_button: Rect,
    pub empty_trash_button: Rect,
    pub delete_confirm: Rect,
    pub delete_cancel: Rect,
    pub shell: Rect,
    pub tabs: Rect,
    pub first_tab: usize,
    pub places: Rect,
    pub place_targets: Vec<Option<PlaceTarget>>,
    pub sidebar_scroll_limit: usize,
    pub panes: [Option<Pane>; 2],
}

fn panel(title: impl Into<Line<'static>>, border: Borders) -> Block<'static> {
    Block::new()
        .title(title)
        .borders(border)
        .border_style(Style::default().fg(BORDER))
}

fn display_name(entry: &Entry) -> String {
    entry.name.to_string_lossy().replace(char::is_control, "�")
}

fn display_path(tab: &Tab) -> String {
    if tab.trash {
        return "Trash".into();
    }
    if tab.remote_uri.as_deref() == Some("network:///") {
        return "Network".into();
    }
    tab.location().label()
}

fn field(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut used = 0;
    for character in text.chars() {
        let cells = character.width().unwrap_or(0);
        if used + cells > width {
            break;
        }
        result.push(character);
        used += cells;
    }
    result.extend(std::iter::repeat_n(' ', width - used));
    result
}

fn size(entry: &Entry) -> String {
    if entry.directory {
        return "—".into();
    }
    let Some(metadata) = &entry.metadata else {
        return "—".into();
    };
    byte_size(metadata.len())
}

fn byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut amount = bytes as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        amount /= 1024.0;
        if amount < 1024.0 {
            return format!("{amount:.1} {unit}");
        }
    }
    unreachable!("u64 byte count fits in EiB")
}

fn modified(metadata: &fs::Metadata) -> String {
    metadata.modified().ok().map_or_else(
        || "—".into(),
        |time| OffsetDateTime::from(time).date().to_string(),
    )
}

fn permissions(metadata: &fs::Metadata) -> String {
    let file_type = metadata.file_type();
    let mut mode = String::from(if file_type.is_symlink() {
        "l"
    } else if file_type.is_dir() {
        "d"
    } else {
        "-"
    });
    let bits = metadata.mode();
    for (read, write, execute, special, letter) in [
        (0o400, 0o200, 0o100, 0o4000, 's'),
        (0o040, 0o020, 0o010, 0o2000, 's'),
        (0o004, 0o002, 0o001, 0o1000, 't'),
    ] {
        mode.push(if bits & read != 0 { 'r' } else { '-' });
        mode.push(if bits & write != 0 { 'w' } else { '-' });
        mode.push(match (bits & execute != 0, bits & special != 0) {
            (true, true) => letter,
            (false, true) => letter.to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    mode
}

fn icon(entry: &Entry) -> (&'static str, Color) {
    if entry.directory {
        return ("󰉋", ACCENT);
    }
    if entry
        .metadata
        .as_ref()
        .is_some_and(|metadata| metadata.is_symlink())
    {
        return ("", Color::Magenta);
    }
    let extension = std::path::Path::new(&entry.name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => ("", Color::Magenta),
        "mp3" | "flac" | "wav" | "ogg" | "opus" => ("", Color::Magenta),
        "mp4" | "mkv" | "webm" | "mov" => ("", Color::Magenta),
        "zip" | "tar" | "gz" | "xz" | "7z" | "zst" => ("", Color::Yellow),
        "pdf" => ("", Color::Red),
        "lock" => ("󰈡", GOLD),
        "rs" | "py" | "js" | "ts" | "c" | "cpp" | "sh" | "json" | "toml" => ("󰈔", CODE),
        "md" | "txt" | "log" => ("󰈙", DOCUMENT),
        _ => ("", Color::Reset),
    }
}

pub(crate) const TILE_HEIGHT: usize = icon_font::ROWS + 4;
fn tile_columns(area: Rect) -> usize {
    (usize::from(area.width) / 18).max(1)
}

pub(crate) fn tile_width(area: Rect) -> usize {
    (usize::from(area.width) / tile_columns(area)).max(1)
}

pub(crate) fn tile_rows(area: Rect) -> usize {
    (usize::from(area.height) / TILE_HEIGHT).max(1)
}

fn draw_tiles(
    frame: &mut Frame,
    rows: Rect,
    tab: &mut Tab,
    active: bool,
    mut font: Option<&mut IconFont>,
) {
    let columns = tile_columns(rows);
    tab.tile_columns = columns;
    let visible_rows = tile_rows(rows);
    if let Some(cursor) = tab.cursor.selected() {
        let active_row = cursor / columns;
        tab.tile_offset = tab
            .tile_offset
            .clamp(active_row.saturating_sub(visible_rows - 1), active_row);
    } else {
        tab.tile_offset = tab.tile_offset.min(
            tab.entries
                .len()
                .div_ceil(columns)
                .saturating_sub(visible_rows),
        );
    }
    let cell_width = tile_width(rows);
    let start = tab.tile_offset * columns;
    for (slot, entry) in tab
        .entries
        .iter()
        .skip(start)
        .take(visible_rows * columns)
        .enumerate()
    {
        let index = start + slot;
        let x = rows.x + (slot % columns * cell_width) as u16;
        let y = rows.y + (slot / columns * TILE_HEIGHT) as u16;
        let mut area = Rect::new(
            x,
            y,
            (cell_width as u16)
                .saturating_sub(1)
                .max(1)
                .min(rows.right() - x),
            rows.bottom().saturating_sub(y).min(TILE_HEIGHT as u16 - 1),
        );
        let (glyph, color) = icon(entry);
        let focused = !tab.selected.is_empty() && tab.cursor.selected() == Some(index) && active;
        let selected = tab.selected.contains(&index);
        let background = if selected || focused {
            SELECTED
        } else {
            BACKGROUND
        };
        if area.width >= 10 && area.height >= 4 {
            if selected || focused {
                let outline = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if focused {
                        SELECTION_EDGE
                    } else {
                        BORDER
                    }))
                    .style(Style::default().bg(background));
                frame.render_widget(outline, area);
            }
            area = Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2);
        }
        let style = Style::default().fg(TEXT).bg(background);
        let color = if color == Color::Reset { MUTED } else { color };
        let mut lines = font
            .as_deref_mut()
            .filter(|_| area.width >= 8 && usize::from(area.height) > icon_font::ROWS)
            .and_then(|font| {
                let glyph = glyph.chars().next()?;
                if font.image(glyph, color, background, area) {
                    Some(vec![Line::default(); icon_font::ROWS])
                } else {
                    font.lines(glyph, color, background)
                }
            })
            .unwrap_or_else(|| {
                let mut lines = Vec::new();
                if area.height >= 3 {
                    lines.push(Line::default());
                }
                lines.push(Line::styled(glyph, Style::default().fg(color)));
                lines
            });
        let name = display_name(entry);
        let width = usize::from(area.width.saturating_sub(1));
        let label = if name.width() > width && width > 0 {
            format!("{}…", field(&name, width - 1).trim_end())
        } else {
            name
        };
        lines.push(Line::from(label));
        frame.render_widget(Paragraph::new(lines).centered().style(style), area);
    }
}

fn draw_pane(
    frame: &mut Frame,
    outer: Rect,
    tab: &mut Tab,
    index: usize,
    active: bool,
    split: bool,
    font: Option<&mut IconFont>,
) -> Pane {
    let block = if split {
        let title = Line::styled(
            format!(" {} ", display_path(tab)),
            Style::default().fg(if active { ACCENT } else { MUTED }),
        );
        panel(title, Borders::TOP).padding(Padding::new(1, 1, 0, 0))
    } else {
        Block::new().padding(Padding::new(1, 1, 1, 0))
    };
    let inner = block.inner(outer);
    frame.render_widget(block, outer);
    let empty = match (tab.listing.is_some(), tab.search.as_ref()) {
        (true, _) => " Loading folder…",
        (_, Some(search)) if search.running() => " Searching subfolders…",
        (_, Some(_)) => " No matching files or folders",
        (_, None) if tab.trash => " Trash is empty",
        (_, None) => " Empty folder",
    };
    if tab.icons {
        if tab.entries.is_empty() {
            frame.render_widget(Paragraph::new(empty), inner);
        } else if !inner.is_empty() {
            draw_tiles(frame, inner, tab, active, font);
        }
        return Pane {
            outer,
            rows: inner,
            tab: index,
        };
    }
    let [header, divider, rows] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);

    let width = usize::from(inner.width);
    let show_details = width >= 49;
    let name_width = if show_details { width - 38 } else { width };
    let columns = |name: &str, size: &str, date: &str, mode: &str| {
        let name = field(name, name_width);
        if show_details {
            format!("{name} │ {size:>9} │ {date:<10} │ {mode}")
        } else {
            name
        }
    };
    frame.render_widget(
        Paragraph::new(columns(" Name ↑", "Size", "Modified", "Perms"))
            .style(Style::default().add_modifier(Modifier::BOLD)),
        header,
    );
    frame.render_widget(
        Paragraph::new("─".repeat(width)).style(Style::default().fg(MUTED)),
        divider,
    );
    if tab.entries.is_empty() {
        frame.render_widget(Paragraph::new(empty), rows);
    } else {
        let cursor = tab.cursor.selected();
        let height = usize::from(rows.height);
        let mut offset = tab
            .cursor
            .offset()
            .min(tab.entries.len().saturating_sub(height));
        if let Some(cursor) = cursor {
            offset = offset.clamp(cursor.saturating_sub(height.saturating_sub(1)), cursor);
        }
        *tab.cursor.offset_mut() = offset;
        let items = tab
            .entries
            .iter()
            .enumerate()
            .skip(offset)
            .take(height)
            .map(|(index, entry)| {
                let marker = if tab.selected.contains(&index) {
                    '▸'
                } else {
                    ' '
                };
                let suffix = if entry.directory { "/" } else { "" };
                let (glyph, color) = icon(entry);
                let label = format!("{marker} {glyph} {}{suffix}", display_name(entry));
                let date = entry.metadata.as_ref().map_or_else(|| "—".into(), modified);
                let mode = entry
                    .metadata
                    .as_ref()
                    .map_or_else(|| "—".into(), permissions);
                let focused = !tab.selected.is_empty() && cursor == Some(index);
                let style = if focused && active {
                    Style::default()
                        .bg(ACCENT)
                        .fg(Color::Black)
                        .add_modifier(Modifier::BOLD)
                } else if tab.selected.contains(&index) {
                    Style::default().fg(color).bg(SELECTED)
                } else if focused {
                    Style::default()
                        .fg(color)
                        .add_modifier(Modifier::UNDERLINED)
                } else {
                    Style::default().fg(color)
                };
                ListItem::new(columns(&label, &size(entry), &date, &mode)).style(style)
            });
        frame.render_widget(List::new(items), rows);
    }

    Pane {
        outer,
        rows,
        tab: index,
    }
}

type PreviewKey = (PathBuf, Option<SystemTime>, u64);

#[derive(Default)]
pub(crate) struct Preview {
    key: Option<PreviewKey>,
    text: Option<String>,
    pending: Option<(PreviewKey, std::sync::mpsc::Receiver<Option<String>>)>,
}

impl Preview {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn poll(&mut self) -> bool {
        let Some((key, receiver)) = &self.pending else {
            return false;
        };
        let text = match receiver.try_recv() {
            Ok(text) => text,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        self.key = Some(key.clone());
        self.text = text;
        self.pending = None;
        true
    }

    fn text(&mut self, tab: &Tab, entry: &Entry) -> Option<&str> {
        let metadata = entry
            .metadata
            .as_ref()
            .filter(|metadata| metadata.is_file())?;
        let key = (
            tab.directory.join(&entry.name),
            metadata.modified().ok(),
            metadata.len(),
        );
        if self.key.as_ref() == Some(&key) {
            return self.text.as_deref();
        }
        if self.pending.is_none() {
            let path = key.0.clone();
            let (sender, receiver) = std::sync::mpsc::channel();
            if std::thread::Builder::new()
                .name("text-preview".into())
                .spawn(move || {
                    let _ = sender.send(read_preview(&path));
                })
                .is_ok()
            {
                self.pending = Some((key, receiver));
            }
        }
        None
    }
}

fn read_preview(path: &std::path::Path) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(2048).read_to_end(&mut bytes).ok()?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    if text.is_empty()
        || text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(text.replace('\t', "    "))
}

fn draw_info(frame: &mut Frame, area: Rect, tab: &Tab, preview: &mut Preview) {
    let mut lines = Vec::new();
    if let Some(entry) = tab
        .cursor
        .selected()
        .and_then(|index| tab.entries.get(index))
    {
        lines.push(Line::styled(
            display_name(entry),
            Style::default().add_modifier(Modifier::BOLD),
        ));
        let kind = if entry
            .metadata
            .as_ref()
            .is_some_and(|metadata| metadata.is_symlink())
        {
            "Symbolic link"
        } else if entry.directory {
            "Folder"
        } else {
            "File"
        };
        lines.push(Line::styled(kind, Style::default().fg(ACCENT)));
        if let Some(uri) = &entry.remote_uri {
            lines.push(Line::default());
            lines.push(Line::styled("Address", Style::default().fg(ACCENT)));
            lines.push(Line::from(uri.replace(char::is_control, "�")));
        }
        if let Some(original) = entry
            .trashed
            .as_ref()
            .and_then(|item| item.original.as_ref())
        {
            lines.push(Line::default());
            lines.push(Line::styled(
                "Original location",
                Style::default().fg(ACCENT),
            ));
            lines.push(Line::from(original.replace(char::is_control, "�")));
        }
        if let Some(metadata) = &entry.metadata {
            lines.push(Line::default());
            if !entry.directory {
                lines.push(Line::from(format!("Size     {}", size(entry))));
            }
            lines.push(Line::from(format!("Modified {}", modified(metadata))));
            lines.push(Line::from(format!("Mode     {}", permissions(metadata))));
            lines.push(Line::from(format!(
                "UID/GID  {}/{}",
                metadata.uid(),
                metadata.gid()
            )));
        }
    }
    if let Some(text) = tab
        .cursor
        .selected()
        .and_then(|index| tab.entries.get(index))
        .and_then(|entry| preview.text(tab, entry))
    {
        lines.push(Line::default());
        lines.push(Line::styled("Preview", Style::default().fg(ACCENT)));
        lines.extend(text.lines().map(Line::from));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(panel(" Info ", Borders::LEFT))
            .wrap(Wrap { trim: false }),
        area,
    );
}

pub(crate) enum PlaceTarget {
    Device(crate::devices::Device),
    Location(crate::listing::Location),
    Trash,
}

fn draw_sidebar(frame: &mut Frame, sidebar: Rect, browser: &mut Browser, areas: &mut Areas) {
    use crate::listing::Location;

    let block = panel("", Borders::RIGHT)
        .style(Style::default().bg(SIDEBAR))
        .padding(Padding::new(0, 0, 1, 0));
    areas.places = block.inner(sidebar);
    let tab = &browser.tabs[browser.active];
    let current = tab.location();
    let mut rows = Vec::new();
    let heading = |text| {
        (
            ListItem::new(text).style(Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            None,
        )
    };
    let place = |label: &str, glyph, active, target| {
        let icon_color = match label {
            "Downloads" => Color::Rgb(125, 194, 172),
            "Music" => CODE,
            "Pictures" => GOLD,
            "Videos" | "Browse Network" => Color::Rgb(168, 150, 216),
            "Trash" => Color::Rgb(203, 124, 123),
            "File System" => MUTED,
            _ => ACCENT,
        };
        let label = label.replace(char::is_control, "�");
        let marker = if active { '▸' } else { ' ' };
        let style = if active {
            Style::default().fg(TEXT).bg(SELECTED)
        } else {
            Style::default()
        };
        (
            ListItem::new(Line::from(vec![
                Span::raw(format!("{marker} ")),
                Span::styled(glyph, Style::default().fg(icon_color)),
                Span::raw(format!(" {label}")),
            ]))
            .style(style),
            Some(target),
        )
    };

    rows.push(heading(" PLACES"));
    let best = browser
        .places
        .iter()
        .filter(|(_, path)| tab.directory.starts_with(path))
        .max_by_key(|(_, path)| path.components().count());
    let exact_bookmark = browser
        .bookmarks
        .iter()
        .any(|bookmark| bookmark.location == current);
    for (label, path) in browser
        .places
        .iter()
        .filter(|(label, _)| *label != "File System")
    {
        let active = !tab.trash
            && tab.remote_uri.is_none()
            && !exact_bookmark
            && best.is_some_and(|(_, best_path)| best_path == path);
        let glyph = match *label {
            "Home" => "\u{f015}",
            "Desktop" => "\u{f108}",
            "Downloads" => "\u{f019}",
            "Music" => "\u{f001}",
            "Pictures" => "\u{f03e}",
            "Videos" => "\u{f008}",
            _ => "\u{f07b}",
        };
        rows.push(place(
            label,
            glyph,
            active,
            PlaceTarget::Location(Location::Local(path.clone())),
        ));
    }
    rows.push(place("Trash", "\u{f1f8}", tab.trash, PlaceTarget::Trash));
    if !browser.bookmarks.is_empty() {
        rows.push(heading(" BOOKMARKS"));
        for bookmark in &browser.bookmarks {
            rows.push(place(
                &bookmark.title,
                "\u{f02e}",
                !tab.trash && bookmark.location == current,
                PlaceTarget::Location(bookmark.location.clone()),
            ));
        }
    }
    rows.push(heading(" DEVICES"));
    rows.push(place(
        "File System",
        "\u{f0a0}",
        !tab.trash
            && tab.remote_uri.is_none()
            && !exact_bookmark
            && best.is_some_and(|(label, _)| *label == "File System"),
        PlaceTarget::Location(Location::Local("/".into())),
    ));
    for device in &browser.devices {
        let active = !tab.trash
            && device
                .location
                .as_ref()
                .is_some_and(|root| crate::devices::contains(root, &current));
        if device.removable && areas.places.width >= 8 {
            let name = format!(
                "{} \u{f287} {}",
                if active { '▸' } else { ' ' },
                device.name.replace(char::is_control, "�")
            );
            let label = field(&name, usize::from(areas.places.width - 3));
            let action = Span::styled(" \u{f052} ", Style::default().fg(ACCENT));
            let item = ListItem::new(Line::from(vec![Span::raw(label), action])).style(if active {
                Style::default().bg(SELECTED)
            } else {
                Style::default()
            });
            rows.push((item, Some(PlaceTarget::Device(device.clone()))));
        } else {
            rows.push(place(
                &device.name,
                "\u{f287}",
                active,
                PlaceTarget::Device(device.clone()),
            ));
        }
    }
    rows.push(heading(" NETWORK"));
    rows.push(place(
        "Browse Network",
        "\u{f0ac}",
        tab.remote_uri.is_some() && !exact_bookmark,
        PlaceTarget::Location(Location::Remote("network:///".into())),
    ));

    let visible = usize::from(areas.places.height);
    areas.sidebar_scroll_limit = rows.len().saturating_sub(visible);
    browser.sidebar_offset = browser.sidebar_offset.min(areas.sidebar_scroll_limit);
    let (items, targets): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .skip(browser.sidebar_offset)
        .take(visible)
        .unzip();
    areas.place_targets = targets;
    frame.render_widget(List::new(items).block(block), sidebar);
}

fn pill_surface(frame: &mut Frame, area: Rect, fill: Color, surround: Color) -> Rect {
    let mut inner = area;
    if area.width >= 4 && !area.is_empty() {
        let edge = Style::default().fg(fill).bg(surround);
        let left = Rect::new(area.x, area.y, 1, area.height);
        let right = Rect::new(area.right() - 1, area.y, 1, area.height);
        frame.render_widget(Paragraph::new("\u{e0b6}").style(edge), left);
        frame.render_widget(Paragraph::new("\u{e0b4}").style(edge), right);
        inner.x += 1;
        inner.width -= 2;
    }
    frame.render_widget(
        Block::new().style(Style::default().fg(TEXT).bg(fill)),
        inner,
    );
    inner
}

fn address_content(frame: &mut Frame, area: Rect, glyph: &str, editing: bool) -> (Rect, Style) {
    let fill = if editing { ADDRESS_FOCUS } else { ADDRESS };
    let style = Style::default().fg(TEXT).bg(fill);
    let mut inner = pill_surface(frame, area, fill, TOOLBAR);
    if inner.width >= 12 {
        inner.x += 1;
        inner.width -= 2;
    }
    if !glyph.is_empty() && inner.width >= 6 {
        frame.render_widget(
            Paragraph::new(format!(" {glyph} ")).style(style.fg(ACCENT)),
            Rect::new(inner.x, inner.y, 3, inner.height),
        );
        inner.x += 3;
        inner.width -= 3;
    }
    (inner, style)
}

fn draw_pill(frame: &mut Frame, area: Rect, text: &str, glyph: &str, editing: bool) {
    if area.is_empty() {
        return;
    }
    let (inner, style) = address_content(frame, area, glyph, editing);
    if editing {
        let width = u16::try_from(text.width()).unwrap_or(u16::MAX);
        let offset = width.saturating_sub(inner.width.saturating_sub(1));
        frame.render_widget(Paragraph::new(text).scroll((0, offset)).style(style), inner);
        frame.set_cursor_position((inner.x + (width - offset), inner.y));
    } else {
        let width = usize::from(inner.width);
        let visible = if text.width() > width {
            let tail = text
                .char_indices()
                .rev()
                .scan(width.saturating_sub(1), |space, (index, ch)| {
                    *space = space.checked_sub(ch.width().unwrap_or(0))?;
                    Some(index)
                })
                .last()
                .unwrap_or(text.len());
            format!("…{}", &text[tail..])
        } else {
            text.to_owned()
        };
        let line = if let Some((parents, leaf)) = visible.rsplit_once('/')
            && !leaf.is_empty()
        {
            Line::from(vec![
                Span::styled(format!("{parents}/"), Style::default().fg(MUTED)),
                Span::styled(leaf, Style::default().add_modifier(Modifier::BOLD)),
            ])
        } else {
            Line::from(visible)
        };
        frame.render_widget(Paragraph::new(line).style(style), inner);
    }
}

fn breadcrumbs(tab: &Tab) -> Vec<(String, crate::listing::Location)> {
    use crate::listing::Location;
    use gio::prelude::FileExt;

    let mut location = tab.location();
    let mut segments = Vec::new();
    loop {
        let (label, parent) = match &location {
            Location::Local(path) => (
                path.file_name()
                    .map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned()),
                path.parent()
                    .map(|parent| Location::Local(parent.to_path_buf())),
            ),
            Location::Remote(uri) => {
                let parent = crate::remote::parent(uri).map(Location::Remote);
                let name = parent
                    .as_ref()
                    .and_then(|_| gio::File::for_uri(uri).basename());
                let label = name.map_or_else(
                    || location.label(),
                    |name| name.to_string_lossy().into_owned(),
                );
                (label, parent)
            }
        };
        let label = label.replace(char::is_control, "�");
        match parent {
            Some(parent) if parent != location => {
                segments.push((label, location));
                location = parent;
            }
            _ => {
                segments.push((label, location));
                break;
            }
        }
    }
    segments.reverse();
    segments
}

fn draw_breadcrumbs(
    frame: &mut Frame,
    area: Rect,
    segments: Vec<(String, crate::listing::Location)>,
    glyph: &str,
    areas: &mut Areas,
) {
    let (inner, style) = address_content(frame, area, glyph, false);
    if inner.is_empty() {
        return;
    }
    let separator = " / ";
    let mut width = 0;
    let mut first = segments.len();
    for (index, (name, _)) in segments.iter().enumerate().rev() {
        let join = if width == 0 {
            0
        } else if name == "/" {
            1
        } else {
            separator.len()
        };
        let next = width + name.width() + join;
        let ellipsis = usize::from(index > 0) * 2;
        if next + ellipsis > usize::from(inner.width) {
            break;
        }
        width = next;
        first = index;
    }
    if first == segments.len() {
        let label = &segments.last().expect("each path has a segment").0;
        let width = usize::from(inner.width);
        let text = format!("{}…", field(label, width - 1).trim_end());
        frame.render_widget(
            Paragraph::new(text).style(style.add_modifier(Modifier::BOLD)),
            inner,
        );
        return;
    }

    let mut x = inner.x;
    let mut spans = Vec::new();
    let muted = Style::default().fg(MUTED);
    if first > 0 {
        spans.push(Span::styled("… ", muted));
        x += 2;
    }
    let last = segments.len() - 1;
    for (index, (name, target)) in segments.into_iter().enumerate().skip(first) {
        let cells = name.width() as u16;
        if index < last {
            areas
                .breadcrumbs
                .push((Rect::new(x, inner.y, cells, 1), target));
            let after = if name == "/" { " " } else { separator };
            spans.push(Span::styled(name, muted));
            spans.push(Span::styled(after, muted));
            x += cells + after.len() as u16;
        } else {
            spans.push(Span::styled(
                name,
                Style::default().add_modifier(Modifier::BOLD),
            ));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(style), inner);
}

fn from_right(area: &mut Rect, width: u16) -> Rect {
    let width = width.min(area.width);
    area.width -= width;
    Rect::new(area.right(), area.y, width, area.height)
}

fn rail_area(area: Rect) -> Rect {
    area.inner(ratatui::layout::Margin {
        horizontal: u16::from(area.width >= 14),
        vertical: 0,
    })
}

fn draw_divider(frame: &mut Frame, area: Rect) {
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(area.width))).style(Style::default().fg(BORDER)),
        area,
    );
}

fn center_address(available: Rect, toolbar: Rect, width: u16) -> Rect {
    let width = width.min(available.width);
    let centered = toolbar.x + (toolbar.width - width) / 2;
    let x = centered.clamp(available.x, available.right() - width);
    Rect::new(x, available.y, width, available.height)
}

fn draw_toolbar(frame: &mut Frame, area: Rect, browser: &Browser, areas: &mut Areas) {
    let mut address = rail_area(area);
    if let Some(input) = &browser.input {
        let text = format!(
            "{}: {}",
            input.label(),
            input.text.replace(char::is_control, "�")
        );
        let width = u16::try_from(text.width().saturating_add(6)).unwrap_or(u16::MAX);
        address = center_address(address, area, width.clamp(32, 80));
        areas.address = address;
        draw_pill(frame, address, &text, "", true);
        return;
    }
    let tab = &browser.tabs[browser.active];
    if tab.trash && address.width >= 26 {
        let control = from_right(&mut address, 15);
        address.width -= 1;
        areas.empty_trash_button = control;
        let inner = pill_surface(frame, control, CHIP, TOOLBAR);
        frame.render_widget(
            Paragraph::new(" Empty Trash")
                .style(Style::default().fg(TEXT))
                .centered(),
            inner,
        );
    }
    let network = tab.remote_uri.as_deref() == Some("network:///");
    let utility = if network && address.width >= 12 {
        Some(if address.width >= 36 {
            (23, "󰒍 Connect to Server…")
        } else {
            (5, "󰒍")
        })
    } else if tab.trash && address.width >= 20 {
        Some((14, "\u{f0e2} Restore"))
    } else if !tab.trash && tab.remote_uri.is_none() && address.width >= 12 {
        Some(if address.width >= 52 {
            (" Search…".width() as u16 + 4, " Search…")
        } else {
            (5, "")
        })
    } else {
        None
    };
    if let Some((width, glyph)) = utility {
        let utility = from_right(&mut address, width);
        address.width -= 1;
        let button = pill_surface(frame, utility, CHIP, TOOLBAR);
        if tab.trash {
            areas.restore_button = utility;
        } else if network {
            areas.connect_server = utility;
        } else {
            areas.search_button = utility;
        }
        frame.render_widget(
            Paragraph::new(glyph)
                .style(Style::default().fg(MUTED).bg(CHIP))
                .centered(),
            button,
        );
    }
    if address.width >= 23 {
        let navigation = Rect::new(address.x, address.y, 11, address.height);
        let buttons = Rect::new(navigation.x + 1, navigation.y, 9, navigation.height);
        for (index, (glyph, enabled)) in [
            (
                "\u{f060}",
                tab.trash || tab.search.is_some() || !tab.back.is_empty(),
            ),
            (
                "\u{f062}",
                tab.trash || tab.remote_uri.is_some() || tab.directory.parent().is_some(),
            ),
            ("\u{f061}", !tab.forward.is_empty()),
        ]
        .into_iter()
        .enumerate()
        {
            let button = Rect::new(buttons.x + index as u16 * 3, buttons.y, 3, buttons.height);
            areas.navigation[index] = button;
            let style = Style::default()
                .bg(TOOLBAR)
                .fg(if enabled { TEXT } else { MUTED });
            frame.render_widget(Paragraph::new(glyph).style(style).centered(), button);
        }
        address.x += 12;
        address.width -= 12;
    }
    let path = display_path(tab);
    let text = tab.search.as_ref().map_or(path.clone(), |search| {
        format!("{path} · {}", search.query.replace(char::is_control, "�"))
    });
    let segments =
        (!tab.trash && tab.search.is_none() && tab.remote_uri.as_deref() != Some("network:///"))
            .then(|| breadcrumbs(tab));
    let glyph = if tab.trash {
        "\u{f1f8}"
    } else if tab.remote_uri.is_some() {
        "\u{f0ac}"
    } else {
        "\u{f115}"
    };
    if address.width >= 12 {
        let label_width = segments.as_ref().map_or_else(
            || text.width(),
            |segments| {
                segments.iter().map(|(name, _)| name.width()).sum::<usize>()
                    + (segments.len() - 1) * 3
            },
        );
        address = center_address(
            address,
            area,
            u16::try_from(label_width + 7).unwrap_or(u16::MAX),
        );
    }
    areas.address = address;
    if let Some(segments) = segments {
        if !address.is_empty() {
            draw_breadcrumbs(frame, address, segments, glyph, areas);
        }
    } else {
        draw_pill(frame, address, &text, glyph, false);
    }
}

fn draw_menu_bar(frame: &mut Frame, area: Rect, browser: &Browser, areas: &mut Areas) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(Block::new().style(Style::default().bg(BACKGROUND)), area);
    let mut x = area.x.saturating_add(1);
    for (menu, label) in crate::menu::BAR {
        let width = (label.len() + 2) as u16;
        if x.saturating_add(width) > area.right() {
            break;
        }
        let rect = Rect::new(x, area.y, width, area.height);
        let active = browser.menu.as_ref().is_some_and(|open| {
            open.menu == menu
                || (open.menu == crate::menu::Menu::Shortcuts && menu == crate::menu::Menu::Help)
        });
        let style = if active {
            Style::default()
                .bg(ADDRESS)
                .fg(TEXT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        let mut letters = label.chars();
        let initial = letters.next().unwrap_or_default().to_string();
        let title = Line::from(vec![
            Span::styled(initial, Style::default().add_modifier(Modifier::UNDERLINED)),
            Span::raw(letters.as_str()),
        ]);
        frame.render_widget(Paragraph::new(title).style(style).centered(), rect);
        areas.menu_buttons.push((menu, rect));
        x += width;
    }
}

fn draw_menu(frame: &mut Frame, bar: Rect, open: &crate::menu::Open, areas: &mut Areas) -> Rect {
    if bar.is_empty() {
        return Rect::default();
    }
    let screen = frame.area();
    let anchor = if open.menu == crate::menu::Menu::Shortcuts {
        crate::menu::Menu::Help
    } else {
        open.menu
    };
    let x = areas
        .menu_buttons
        .iter()
        .find(|(menu, _)| *menu == anchor)
        .map_or(bar.x, |(_, rect)| rect.x);
    let items = open.menu.items();
    let width = items
        .iter()
        .map(|item| item.label.width() + item.shortcut.width() + 7)
        .max()
        .unwrap_or(20)
        .min(usize::from(screen.width)) as u16;
    let preferred = open.anchor.map_or((x, bar.bottom()), |point| {
        (point.x, point.y.saturating_add(1))
    });
    let height = (items.len() as u16 + 2).min(screen.bottom().saturating_sub(bar.bottom()));
    let popup = Rect::new(
        preferred.0.min(screen.right().saturating_sub(width)),
        preferred.1.min(screen.bottom().saturating_sub(height)),
        width,
        height,
    );
    if popup.is_empty() {
        return popup;
    }
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(popup);
    areas.menu_items = inner;
    let visible = usize::from(inner.height);
    areas.menu_first = (open.selection + 1).saturating_sub(visible);
    let labels = items
        .iter()
        .enumerate()
        .skip(areas.menu_first)
        .take(visible)
        .map(|(index, item)| {
            let width = usize::from(inner.width);
            let shortcut = item.shortcut;
            let shortcut_width = shortcut.width();
            let label_width = width.saturating_sub(shortcut_width + 3);
            let text = if label_width >= 5 && !shortcut.is_empty() {
                format!(" {} {shortcut} ", field(item.label, label_width))
            } else {
                format!(" {}", item.label)
            };
            let style =
                if index == open.selection && !matches!(item.command, crate::menu::Command::Text) {
                    Style::default().fg(Color::Black).bg(ACCENT)
                } else {
                    Style::default().fg(TEXT).bg(TOOLBAR)
                };
            ListItem::new(text).style(style)
        });
    frame.render_widget(List::new(labels).block(block), popup);
    popup
}

fn draw_status(frame: &mut Frame, area: Rect, browser: &Browser) {
    if area.is_empty() {
        return;
    }
    let mut rail = rail_area(area);
    let tab = &browser.tabs[browser.active];
    let activity = if let Some(job) = &tab.listing {
        let path = if tab.trash && matches!(job.action, crate::listing::Action::Trash) {
            "Trash".to_owned()
        } else {
            job.target.label()
        };
        Some(format!("Loading {path}  ·  Esc to cancel"))
    } else if tab.trash {
        Some(format!(
            "{} in Trash  ·  {} selected  ·  R Restore  ·  E Empty Trash",
            tab.entries.len(),
            tab.selected.len()
        ))
    } else if let Some(search) = &tab.search {
        if search.running() {
            Some(format!(
                "Searching subfolders…  ·  {} matches  ·  Esc to stop",
                tab.entries.len()
            ))
        } else {
            Some(format!(
                "{} matches  ·  {} selected  ·  Esc to return to folder",
                tab.entries.len(),
                tab.selected.len()
            ))
        }
    } else {
        None
    };
    let transfer = browser
        .transfer
        .as_ref()
        .map(|transfer| transfer.progress());
    let message = transfer
        .as_deref()
        .or(browser.status.as_deref())
        .or(activity.as_deref());
    if let Some(message) = message {
        let inner = pill_surface(frame, rail, ADDRESS, TOOLBAR);
        let text = message.replace(char::is_control, "�");
        let line = Line::from(vec![
            Span::styled(" \u{f05a}  ", Style::default().fg(ACCENT)),
            Span::raw(text),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().fg(TEXT).bg(ADDRESS)),
            inner,
        );
        return;
    }
    let folders = tab.entries.partition_point(|entry| entry.directory);
    let files = tab.entries.len() - folders;
    let total = if tab.listed_bytes > 0 {
        format!(" ({})", byte_size(tab.listed_bytes))
    } else {
        String::new()
    };
    let count = Line::from(vec![
        Span::styled("  ", Style::default().fg(ACCENT)),
        Span::raw(format!("{folders} folders · ")),
        Span::styled(" ", Style::default().fg(MUTED)),
        Span::raw(format!("{files} files{total}")),
    ]);
    let selected_name = if tab.selected.len() == 1 {
        tab.selected
            .first()
            .and_then(|&index| tab.entries.get(index))
            .map(display_name)
    } else {
        None
    };
    let selection = format!(
        "  {} selected{} ",
        tab.selected.len(),
        selected_name.map_or_else(String::new, |name| format!(
            " ({})",
            field(&name, 24).trim_end()
        )),
    );
    let selection_width = selection.width() as u16;
    if usize::from(rail.width) > usize::from(selection_width) + count.width() {
        let badge = from_right(&mut rail, selection_width);
        frame.render_widget(
            Paragraph::new(selection).style(Style::default().fg(TEXT)),
            badge,
        );
    }
    frame.render_widget(Paragraph::new(count).style(Style::default().fg(TEXT)), rail);
}

fn draw_delete_confirmation(
    frame: &mut Frame,
    request: &crate::DeleteConfirmation,
    areas: &mut Areas,
) -> Rect {
    let (title, prompt, action) = match request {
        crate::DeleteConfirmation::EmptyTrash => (
            " Empty Trash? ",
            "Permanently delete everything in Trash?".to_owned(),
            "Empty Trash (Y)",
        ),
        crate::DeleteConfirmation::Items(paths) => (
            " Delete Permanently? ",
            if paths.len() == 1 {
                "Permanently delete the selected item?".to_owned()
            } else {
                format!("Permanently delete {} selected items?", paths.len())
            },
            "Delete (Y)",
        ),
    };
    let screen = frame.area();
    let width = screen.width.min(49);
    let height = screen.height.min(6);
    let popup = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let block = panel(title, Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(Style::default().fg(TEXT).bg(TOOLBAR));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let [message, buttons] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
    frame.render_widget(
        Paragraph::new(prompt).centered().wrap(Wrap { trim: true }),
        message,
    );
    let [cancel, confirm] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(buttons);
    areas.delete_cancel = cancel;
    areas.delete_confirm = confirm;
    frame.render_widget(
        Paragraph::new("Cancel (Esc)")
            .centered()
            .style(Style::default().bg(CHIP)),
        cancel,
    );
    frame.render_widget(
        Paragraph::new(action)
            .centered()
            .style(Style::default().fg(Color::Rgb(239, 151, 143))),
        confirm,
    );
    popup
}

pub(crate) fn draw(
    frame: &mut Frame,
    browser: &mut Browser,
    mut font: Option<&mut IconFont>,
) -> Areas {
    frame.render_widget(
        Block::new().style(Style::default().fg(TEXT).bg(BACKGROUND)),
        frame.area(),
    );
    let show_help = browser.input.is_some();
    let show_shell = browser.tabs[browser.active].shell_visible && frame.area().height >= 9;
    let [
        menu_bar,
        location,
        header_divider,
        tabs,
        body,
        shell_area,
        status_divider,
        status,
        shortcuts,
    ] = Layout::vertical([
        Constraint::Length(u16::from(frame.area().height >= 6)),
        Constraint::Length(1),
        Constraint::Length(u16::from(frame.area().height >= 10)),
        Constraint::Length(u16::from(
            browser.tabs.len() > 1 && frame.area().height >= 7,
        )),
        Constraint::Min(0),
        Constraint::Length(if show_shell {
            (frame.area().height / 3).max(4)
        } else {
            0
        }),
        Constraint::Length(u16::from(frame.area().height >= 10)),
        Constraint::Length(1),
        Constraint::Length(u16::from(show_help && frame.area().height >= 7)),
    ])
    .areas(frame.area());

    let split = browser.split.filter(|_| body.width >= 68);
    let sidebar_width = if body.width >= 56 && (split.is_none() || body.width >= 90) {
        20
    } else {
        0
    };
    let info_width = if browser.show_info && body.width >= if split.is_some() { 110 } else { 68 } {
        24
    } else {
        0
    };
    let [sidebar, files, info] = Layout::horizontal([
        Constraint::Length(sidebar_width),
        Constraint::Min(0),
        Constraint::Length(info_width),
    ])
    .areas(body);

    let mut areas = Areas {
        location,
        tabs,
        shell: shell_area,
        ..Areas::default()
    };
    let active = browser.active;
    draw_menu_bar(frame, menu_bar, browser, &mut areas);
    draw_toolbar(frame, location, browser, &mut areas);
    draw_divider(frame, header_divider);
    draw_divider(frame, status_divider);

    let visible = visible_tabs(tabs);
    areas.first_tab = active.saturating_add(1).saturating_sub(visible);
    if tabs.height > 0 && tabs.width > 0 {
        for (slot, tab) in browser
            .tabs
            .iter()
            .skip(areas.first_tab)
            .take(visible)
            .enumerate()
        {
            let x = tabs.x + slot as u16 * TAB_WIDTH;
            let area = Rect::new(x, tabs.y, TAB_WIDTH.min(tabs.right() - x), 1);
            let style = if areas.first_tab + slot == active {
                Style::default().fg(Color::Black).bg(ACCENT)
            } else {
                Style::default().fg(MUTED)
            };
            frame.render_widget(
                Paragraph::new(format!(" {} ", tab.title())).style(style),
                area,
            );
        }
    }

    if let Some(prompt) = browser.tabs[active].mount_prompt.as_ref()
        && browser.input.is_none()
    {
        draw_mount_prompt(frame, body, prompt);
        return areas;
    }

    if let Some(picker) = &browser.open_with {
        draw_open_with(frame, body, picker, &mut areas);
        return areas;
    }

    if sidebar_width > 0 {
        draw_sidebar(frame, sidebar, browser, &mut areas);
    }

    if let Some(split) = split {
        let [left, right] = Layout::horizontal([Constraint::Percentage(50), Constraint::Fill(1)])
            .spacing(1)
            .areas(files);
        let indices = if split.active_left {
            [active, split.other]
        } else {
            [split.other, active]
        };
        for (slot, (index, area)) in indices.into_iter().zip([left, right]).enumerate() {
            areas.panes[slot] = Some(draw_pane(
                frame,
                area,
                &mut browser.tabs[index],
                index,
                index == active,
                true,
                font.as_deref_mut(),
            ));
        }
    } else {
        areas.panes[0] = Some(draw_pane(
            frame,
            files,
            &mut browser.tabs[active],
            active,
            true,
            false,
            font.as_deref_mut(),
        ));
    }

    if show_shell && let Some(shell) = &mut browser.tabs[active].shell {
        let label = if shell.ended() {
            " Terminal exited · F4 Hide "
        } else {
            " Terminal · F4 Hide · F6 Focus "
        };
        let label = Line::styled(
            label,
            Style::default().fg(if browser.shell_focused { ACCENT } else { MUTED }),
        );
        let block = panel(label, Borders::TOP);
        let inner = block.inner(shell_area);
        frame.render_widget(block, shell_area);
        if !inner.is_empty() {
            if let Err(error) = shell.resize(inner.height, inner.width) {
                browser.status = Some(format!("Could not resize terminal: {error}"));
            }
            shell.draw(
                frame,
                inner,
                browser.shell_focused && browser.input.is_none(),
            );
        }
    }
    let tab = &browser.tabs[active];
    if info_width > 0 {
        draw_info(frame, info, tab, &mut browser.preview);
    }
    draw_status(frame, status, browser);

    let commands = if browser.input.is_some() {
        [
            ("Enter", " Apply "),
            ("Esc", " Cancel "),
            ("Ctrl+U", " Clear "),
            ("", ""),
        ]
    } else {
        [
            ("F3", " Split "),
            ("Ctrl+L", " Location "),
            ("F9", " Info "),
            ("Q", " Quit "),
        ]
    };
    let hints = commands
        .into_iter()
        .flat_map(|(key, label)| {
            [
                Span::styled(key, Style::default().fg(Color::Black).bg(ACCENT)),
                Span::raw(label),
            ]
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(Line::from(hints)), shortcuts);
    if let Some(request) = &browser.delete_confirmation {
        let popup = draw_delete_confirmation(frame, request, &mut areas);
        if let Some(font) = font.as_mut() {
            font.exclude(popup);
        }
    }

    if let Some(open) = &browser.menu {
        let popup = draw_menu(frame, menu_bar, open, &mut areas);
        if let Some(font) = font {
            font.exclude(popup);
        }
    }
    areas
}

fn draw_open_with(
    frame: &mut Frame,
    area: Rect,
    picker: &crate::open_with::Picker,
    areas: &mut Areas,
) {
    let width = area.width.min(62);
    let height = area
        .height
        .min((picker.names.len().clamp(3, 12) + 4) as u16);
    let dialog = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let block = Block::bordered()
        .title(" Open With ")
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(dialog);
    frame.render_widget(block, dialog);
    let [heading, items, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(picker.title.as_str()).style(Style::default().fg(ACCENT)),
        heading,
    );
    areas.app_dialog = dialog;
    areas.app_items = items;
    if picker.launching {
        frame.render_widget(
            Paragraph::new("Working…").style(Style::default().fg(MUTED)),
            help,
        );
    } else if !picker.names.is_empty() {
        let [open, default] =
            Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(help);
        areas.app_open = open;
        areas.app_default = default;
        frame.render_widget(
            Paragraph::new("Open (Enter)")
                .centered()
                .style(Style::default().bg(CHIP)),
            open,
        );
        frame.render_widget(
            Paragraph::new("Set Default (D)")
                .centered()
                .style(Style::default().fg(ACCENT).bg(ADDRESS)),
            default,
        );
    }
    if picker.names.is_empty() {
        frame.render_widget(Paragraph::new("Finding desktop applications…"), items);
        return;
    }
    let visible = usize::from(items.height);
    let start = picker.selection.saturating_add(1).saturating_sub(visible);
    areas.app_first = start;
    let rows = picker
        .names
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(index, name)| {
            let style = if index == picker.selection {
                Style::default().fg(Color::Black).bg(ACCENT)
            } else {
                Style::default().fg(TEXT).bg(TOOLBAR)
            };
            ListItem::new(name.as_str()).style(style)
        });
    frame.render_widget(List::new(rows), items);
}

fn draw_mount_prompt(frame: &mut Frame, body: Rect, prompt: &crate::mount::Prompt) {
    let width = body.width.min(78);
    let height = body.height.min(12);
    let outer = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height - height) / 2,
        width,
        height,
    );
    let block = Block::bordered()
        .title(" Connect to share ")
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(outer);
    frame.render_widget(block, outer);
    let [message, field, help] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(prompt.message.as_str())
            .wrap(Wrap { trim: true })
            .scroll((prompt.message_offset, 0)),
        message,
    );
    let text = prompt.line();
    let text_width = u16::try_from(text.width()).unwrap_or(u16::MAX);
    let shift = if prompt.is_text() {
        text_width.saturating_sub(field.width.saturating_sub(1))
    } else {
        0
    };
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(ACCENT))
            .scroll((0, shift)),
        field,
    );
    frame.render_widget(
        Paragraph::new(prompt.help()).style(Style::default().fg(MUTED)),
        help,
    );
    if prompt.is_text() && !field.is_empty() {
        frame.set_cursor_position((field.x + (text_width - shift).min(field.width - 1), field.y));
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    #[test]
    fn shows_one_file_pane_until_split_is_requested() {
        let mut browser = Browser::new(env::current_dir().unwrap()).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(170, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(areas.panes[0].is_some());
        assert!(areas.panes[1].is_none());

        browser.toggle_split().unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 0);
        assert_eq!(areas.panes[1].unwrap().tab, 1);
        browser.switch_tab(1);
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 0);
        assert_eq!(areas.panes[1].unwrap().tab, 1);

        browser.toggle_split().unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 1);
        assert!(areas.panes[1].is_none());
    }
    #[test]
    fn icon_grid_is_default_and_info_is_opt_in() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("Documents")).unwrap();
        let mut browser = Browser::new(directory.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let tiles = areas.panes[0].unwrap().rows;
        assert!(browser.tabs[0].icons);
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(tiles.x, tiles.y)].bg, BACKGROUND);
        assert!(browser.tabs[0].selected.is_empty());
        assert!(areas.panes[1].is_none());

        browser.tabs[0].icons = false;
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let details = areas.panes[0].unwrap().rows;
        assert_eq!(details.y - tiles.y, 2);
        assert!(browser.tabs[0].tile_columns > 1);

        browser.show_info = true;
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(areas.panes[0].unwrap().rows.width < tiles.width);
    }
    #[test]
    fn menu_items_use_the_same_actions_as_keyboard_shortcuts() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let directory = tempfile::tempdir().unwrap();
        let mut browser = Browser::new(directory.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(86, 26)).unwrap();
        let mut areas = Areas::default();

        browser
            .key(KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE))
            .unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(areas.menu_buttons.len(), 6);
        assert!(!areas.menu_items.is_empty());
        let new_folder = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: areas.menu_items.x + 1,
            row: areas.menu_items.y + 2,
            modifiers: KeyModifiers::NONE,
        };
        assert!(!browser.mouse(new_folder, &areas).unwrap());
        assert!(browser.menu.is_none());
        assert!(matches!(
            browser.input.as_ref().map(|input| &input.action),
            Some(crate::InputAction::NewFolder)
        ));
    }
    #[test]
    fn right_click_context_copy_keeps_the_existing_selection() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("one.txt"), "").unwrap();
        fs::write(directory.path().join("two.txt"), "").unwrap();
        let mut browser = Browser::new(directory.path().to_path_buf()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        browser.tabs[0].select(0, KeyModifiers::NONE);
        browser.tabs[0].select(1, KeyModifiers::SHIFT);
        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();

        let rows = areas.panes[0].unwrap().rows;
        let point = ratatui::layout::Position::new(rows.x + 1, rows.y);
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Right),
                    column: point.x,
                    row: point.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(browser.tabs[0].selected.len(), 2);
        assert!(browser.children.is_empty());
        assert!(matches!(
            browser.menu.as_ref().map(|open| open.menu),
            Some(crate::menu::Menu::Context(crate::menu::Context::LocalItem))
        ));

        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.menu_items.x + 1,
                    row: areas.menu_items.y + 3,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert!(browser.menu.is_none());
        assert_eq!(browser.clipboard.as_ref().unwrap().paths.len(), 2);
    }
    #[test]
    fn mouse_selects_on_first_click_and_opens_a_folder_on_double_click() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        fs::create_dir(&child).unwrap();
        fs::write(root.path().join("file.txt"), "").unwrap();
        let mut browser = Browser::new(root.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let rows = areas.panes[0].unwrap().rows;
        let click = |column| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: rows.y + 1,
            modifiers: KeyModifiers::NONE,
        };
        browser
            .mouse(click(rows.x + tile_width(rows) as u16 + 1), &areas)
            .unwrap();
        assert!(browser.children.is_empty());
        assert_eq!(browser.tabs[0].cursor.selected(), Some(1));

        browser.mouse(click(rows.x + 1), &areas).unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(
            terminal.backend().buffer()[(rows.x, rows.y)].fg,
            SELECTION_EDGE
        );
        let mut blank = click(rows.x + 1);
        blank.row = rows.y + TILE_HEIGHT as u16 - 1;
        browser.mouse(blank, &areas).unwrap();
        assert!(browser.tabs[0].selected.is_empty());
        assert!(browser.tabs[0].cursor.selected().is_none());
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(rows.x, rows.y)].bg, BACKGROUND);

        browser.mouse(click(rows.x + 1), &areas).unwrap();
        assert!(browser.tabs[0].listing.is_none());
        browser.mouse(click(rows.x + 1), &areas).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].directory, child.canonicalize().unwrap());
    }

    #[test]
    fn empty_trash_button_requires_confirmation_and_allows_cancelling() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("fixture"), "").unwrap();
        let mut browser = Browser::new(root.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        browser.tabs[0].trash = true;
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let click = |area: Rect| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(!areas.empty_trash_button.is_empty());
        browser
            .mouse(click(areas.empty_trash_button), &areas)
            .unwrap();
        assert!(matches!(
            browser.delete_confirmation,
            Some(crate::DeleteConfirmation::EmptyTrash)
        ));
        assert!(browser.transfer.is_none());

        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(!areas.delete_confirm.is_empty());
        browser.mouse(click(areas.delete_cancel), &areas).unwrap();
        assert!(browser.delete_confirmation.is_none());
        browser
            .key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE))
            .unwrap();
        assert!(matches!(
            browser.delete_confirmation,
            Some(crate::DeleteConfirmation::EmptyTrash)
        ));
        browser
            .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert!(browser.delete_confirmation.is_none());
        assert!(browser.transfer.is_none());
        assert!(root.path().join("fixture").is_file());
    }

    #[test]
    fn clicking_a_unicode_breadcrumb_jumps_to_the_ancestor() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let root = tempfile::tempdir().unwrap();
        let ancestor = root.path().join("親");
        let child = ancestor.join("middle").join("child");
        fs::create_dir_all(&child).unwrap();
        let mut browser = Browser::new(child.clone()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let parent = crate::listing::Location::Local(ancestor.canonicalize().unwrap());
        let (hit, _) = areas
            .breadcrumbs
            .iter()
            .find(|(_, target)| *target == parent)
            .unwrap();
        assert_eq!(hit.width, 2);
        assert_eq!(terminal.backend().buffer()[(hit.x, hit.y)].symbol(), "親");
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: hit.x + 1,
                    row: hit.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        crate::tests::wait_for_listing(&mut browser);
        assert!(browser.tabs[0].location() == parent);
        assert!(
            browser.tabs[0].back.last()
                == Some(&crate::listing::Location::Local(
                    child.canonicalize().unwrap()
                ))
        );
    }

    #[test]
    fn toolbar_places_up_between_history_buttons_and_fills_the_viewport() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("child");
        fs::create_dir(&child).unwrap();
        let mut browser = Browser::new(child).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(78, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();

        let cell = terminal.backend().buffer();
        for (button, glyph) in areas
            .navigation
            .into_iter()
            .zip(["\u{f060}", "\u{f062}", "\u{f061}"])
        {
            assert_eq!(cell[(button.x + 1, button.y)].symbol(), glyph);
        }
        assert_eq!(areas.search_button.width, " Search…".width() as u16 + 4);
        let address_center = areas.address.x * 2 + areas.address.width;
        assert!(address_center.abs_diff(78) <= 1);
        let search: String = (areas.search_button.x..areas.search_button.right())
            .map(|x| cell[(x, areas.search_button.y)].symbol())
            .collect();
        assert!(search.contains("Search…"));
        assert_eq!(areas.menu_buttons.len(), 6);
        assert!(areas.menu_items.is_empty());
        assert_eq!(cell[(0, 0)].bg, BACKGROUND);
        assert_eq!(cell[(77, 23)].bg, BACKGROUND);
        assert_eq!(cell[(1, 22)].symbol(), "─");

        let up = areas.navigation[1];
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: up.x + 1,
                    row: up.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        crate::tests::wait_for_listing(&mut browser);
        assert_eq!(
            browser.tabs[0].directory,
            root.path().canonicalize().unwrap()
        );

        terminal.backend_mut().resize(42, 16);
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let search = areas.search_button;
        assert!(!search.is_empty() && search.width < 8);
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: search.x,
                    row: search.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert!(matches!(
            browser.input.as_ref().map(|input| &input.action),
            Some(crate::InputAction::Search)
        ));
    }
}
