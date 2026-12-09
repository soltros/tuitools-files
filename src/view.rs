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
    widgets::{Block, BorderType, List, ListItem, Paragraph, Wrap},
};
use time::OffsetDateTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{Browser, Entry, Tab};

pub(crate) const TAB_WIDTH: u16 = 20;
const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::Gray;

pub(crate) fn visible_tabs(area: Rect) -> usize {
    usize::from(area.width / TAB_WIDTH).max(1)
}

#[derive(Clone, Copy)]
pub(crate) struct Pane {
    pub outer: Rect,
    pub rows: Rect,
    pub tab: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Areas {
    pub location: Rect,
    pub toolbar: bool,
    pub split_button: Rect,
    pub tabs: Rect,
    pub first_tab: usize,
    pub places: Rect,
    pub panes: [Option<Pane>; 2],
}

fn panel(title: impl Into<Line<'static>>, active: bool) -> Block<'static> {
    Block::bordered()
        .title(title)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if active { ACCENT } else { MUTED }))
}

fn display_name(entry: &Entry) -> String {
    entry.name.to_string_lossy().replace(char::is_control, "�")
}

fn display_path(tab: &Tab) -> String {
    tab.directory
        .to_string_lossy()
        .replace(char::is_control, "�")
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
    let bytes = metadata.len();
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

fn draw_pane(frame: &mut Frame, outer: Rect, tab: &mut Tab, index: usize, active: bool) -> Pane {
    let title = format!(" {} ", display_path(tab));
    let block = panel(title, active);
    let inner = block.inner(outer);
    frame.render_widget(block, outer);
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
        frame.render_widget(Paragraph::new(" Empty folder"), rows);
    } else {
        let items = tab.entries.iter().enumerate().map(|(index, entry)| {
            let marker = if tab.selected.contains(&index) {
                '▸'
            } else {
                ' '
            };
            let suffix = if entry.directory { "/" } else { "" };
            let label = format!("{marker} {}{suffix}", display_name(entry));
            let date = entry.metadata.as_ref().map_or_else(|| "—".into(), modified);
            let mode = entry
                .metadata
                .as_ref()
                .map_or_else(|| "—".into(), permissions);
            let color = if entry.directory {
                ACCENT
            } else {
                Color::Reset
            };
            ListItem::new(columns(&label, &size(entry), &date, &mode))
                .style(Style::default().fg(color))
        });
        let highlight = if active {
            Style::default()
                .bg(ACCENT)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::UNDERLINED)
        };
        frame.render_stateful_widget(
            List::new(items).highlight_style(highlight),
            rows,
            &mut tab.cursor,
        );
    }
    Pane {
        outer,
        rows,
        tab: index,
    }
}

#[derive(Default)]
pub(crate) struct Preview {
    key: Option<(PathBuf, Option<SystemTime>, u64)>,
    text: Option<String>,
}

impl Preview {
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
        if self.key.as_ref() != Some(&key) {
            self.text = read_preview(&key.0);
            self.key = Some(key);
        }
        self.text.as_deref()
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
            .block(panel(" Info ", false))
            .wrap(Wrap { trim: false }),
        area,
    );
}

pub(crate) fn draw(frame: &mut Frame, browser: &mut Browser) -> Areas {
    let [location, tabs, body, status, shortcuts] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(
            browser.tabs.len() > 1 && frame.area().height >= 7,
        )),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(u16::from(frame.area().height >= 7)),
    ])
    .areas(frame.area());

    let split = browser.split.as_ref().filter(|_| body.width >= 68);
    let sidebar_width = if body.width >= 56 && (split.is_none() || body.width >= 90) {
        18
    } else {
        0
    };
    let info_width = if body.width >= if split.is_some() { 160 } else { 104 } {
        26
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
        ..Areas::default()
    };
    let active = browser.active;
    if let Some(input) = &browser.location {
        let input = input.replace(char::is_control, "�");
        let width = u16::try_from(input.width()).unwrap_or(u16::MAX);
        let offset = width.saturating_sub(location.width.saturating_sub(1));
        frame.render_widget(Paragraph::new(input).scroll((0, offset)), location);
        if location.width > 0 && location.height > 0 {
            frame.set_cursor_position((location.x + (width - offset), location.y));
        }
    } else {
        areas.toolbar = location.width >= 68;
        let path = display_path(&browser.tabs[active]);
        let mut toolbar = Vec::new();
        let mut location = location;
        if areas.toolbar {
            areas.split_button = Rect::new(location.right() - 13, location.y, 13, location.height);
            location.width -= 13;
            let split_text = if browser.split.is_some() {
                "[ F3 Single ]"
            } else {
                "[ F3 Split ]"
            };
            frame.render_widget(
                Paragraph::new(split_text).style(Style::default().fg(ACCENT)),
                areas.split_button,
            );
            let tab = &browser.tabs[active];
            for (label, enabled) in [
                ("[ Back ] ", !tab.back.is_empty()),
                ("[ Forward ]", !tab.forward.is_empty()),
                ("[ Up ]", tab.directory.parent().is_some()),
                ("[ Home ]", true),
            ] {
                toolbar.push(Span::styled(
                    label,
                    Style::default().fg(if enabled { Color::Reset } else { MUTED }),
                ));
            }
        }
        toolbar.push(Span::styled(
            format!(" {path}"),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
        frame.render_widget(Paragraph::new(Line::from(toolbar)), location);
    }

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

    if sidebar_width > 0 {
        let block = panel(" Places ", false);
        areas.places = block.inner(sidebar);
        let directory = &browser.tabs[active].directory;
        let best = browser
            .places
            .iter()
            .filter(|(_, path)| directory.starts_with(path))
            .max_by_key(|(_, path)| path.components().count());
        let items = browser.places.iter().map(|place| {
            let current = best == Some(place);
            let marker = if current { '▸' } else { ' ' };
            let style = if current {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            ListItem::new(format!("{marker} {}", place.0)).style(style)
        });
        frame.render_widget(List::new(items).block(block), sidebar);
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
            ));
        }
    } else {
        areas.panes[0] = Some(draw_pane(
            frame,
            files,
            &mut browser.tabs[active],
            active,
            true,
        ));
    }

    let tab = &browser.tabs[active];
    if info_width > 0 {
        draw_info(frame, info, tab, &mut browser.preview);
    }
    let summary = format!(
        " {} items · {} selected",
        tab.entries.len(),
        tab.selected.len()
    );
    let message = browser.status.as_deref().unwrap_or(&summary);
    frame.render_widget(
        Paragraph::new(message).style(Style::default().fg(MUTED)),
        status,
    );

    let commands = if browser.location.is_some() {
        [
            ("Enter", " Go "),
            ("Esc", " Cancel "),
            ("Ctrl+U", " Clear "),
            ("", ""),
        ]
    } else {
        [
            ("F3", " Split "),
            ("Ctrl+L", " Location "),
            ("Ctrl+T", " New tab "),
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
    areas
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
            .draw(|frame| areas = draw(frame, &mut browser))
            .unwrap();
        assert!(areas.panes[0].is_some());
        assert!(areas.panes[1].is_none());

        browser.toggle_split().unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 0);
        assert_eq!(areas.panes[1].unwrap().tab, 1);
        browser.switch_tab(1);
        terminal
            .draw(|frame| areas = draw(frame, &mut browser))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 0);
        assert_eq!(areas.panes[1].unwrap().tab, 1);

        browser.toggle_split().unwrap();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser))
            .unwrap();
        assert_eq!(areas.panes[0].unwrap().tab, 1);
        assert!(areas.panes[1].is_none());
    }
}
