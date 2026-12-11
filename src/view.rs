use std::{fs, os::unix::fs::MetadataExt};

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Padding, Paragraph, Wrap},
};
use time::OffsetDateTime;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    Browser, Entry, StatusTone, Tab,
    icon_font::{self, IconFont},
    ops::OwnerCache,
    preview::Preview,
    sort::{SortKey, ViewMode},
};

mod dialogs;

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
const SUCCESS: Color = Color::Rgb(126, 206, 158);
const DANGER: Color = Color::Rgb(239, 141, 141);
const SYMLINK: Color = Color::Rgb(198, 154, 232);
const SURFACE_SUBTLE: Color = Color::Rgb(30, 36, 49);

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
    pub menu_toggle: Rect,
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
    pub new_tab_button: Rect,
    pub first_tab: usize,
    pub places: Rect,
    pub place_targets: Vec<Option<PlaceTarget>>,
    pub sidebar_scroll_limit: usize,
    pub panes: [Option<Pane>; 2],
    pub sort_headers: Vec<(Rect, SortKey)>,
    pub status_view_button: Rect,
    pub status_sort_button: Rect,
    pub connect: dialogs::ConnectAreas,
}

fn panel(title: impl Into<Line<'static>>, border: Borders) -> Block<'static> {
    Block::new()
        .title(title)
        .borders(border)
        .border_style(Style::default().fg(BORDER))
}

fn display_name(entry: &Entry) -> String {
    entry.name.to_string_lossy().replace(char::is_control, "")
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
    result.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    result
}

fn truncate_ellipsis(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 1 {
        return "…".into();
    }
    format!("{}…", field(text, width - 1).trim_end())
}

fn size(entry: &Entry) -> String {
    if entry.directory {
        return "—".into();
    }
    let bytes = entry
        .metadata
        .as_ref()
        .map(fs::Metadata::len)
        .or(entry.remote_size);
    match bytes {
        Some(bytes) => byte_size(bytes),
        None => "—".into(),
    }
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

fn modified_datetime(metadata: &fs::Metadata) -> String {
    metadata.modified().ok().map_or_else(
        || "—".into(),
        |time| {
            let dt = OffsetDateTime::from(time);
            format!("{} {:02}:{:02}", dt.date(), dt.hour(), dt.minute())
        },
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
    if entry.is_symlink() {
        return ("", SYMLINK);
    }
    if entry.is_executable() {
        return ("", SUCCESS);
    }
    let extension = std::path::Path::new(&entry.name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    match extension.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" => ("", SYMLINK),
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" => ("", SYMLINK),
        "mp4" | "mkv" | "webm" | "mov" | "avi" => ("", SYMLINK),
        "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "zst" | "tgz" | "txz" => ("", GOLD),
        "pdf" => ("", DANGER),
        "lock" => ("󰈡", GOLD),
        "rs" | "py" | "js" | "ts" | "jsx" | "tsx" | "c" | "cpp" | "h" | "hpp" | "go" | "java"
        | "sh" | "bash" | "zsh" | "fish" | "json" | "toml" | "yaml" | "yml" | "xml" | "html"
        | "css" => ("󰈔", CODE),
        "md" | "txt" | "log" | "rst" | "csv" | "ini" | "conf" => ("󰈙", DOCUMENT),
        _ => ("", TEXT),
    }
}

fn plain_badge(entry: &Entry) -> (&'static str, Color) {
    if entry.directory {
        ("DIR", ACCENT)
    } else if entry.is_symlink() {
        ("LNK", SYMLINK)
    } else if entry.is_executable() {
        ("EXE", SUCCESS)
    } else {
        let (_, color) = icon(entry);
        ("   ", color)
    }
}

fn plain_suffix(entry: &Entry) -> &'static str {
    if entry.directory {
        "/"
    } else if entry.is_symlink() {
        "@"
    } else if entry.is_executable() {
        "*"
    } else {
        ""
    }
}

fn draw_scrollbar(
    frame: &mut Frame,
    area: Rect,
    total: usize,
    visible: usize,
    offset: usize,
) {
    if area.height == 0 || area.width == 0 || total <= visible || visible == 0 {
        return;
    }
    let track_len = usize::from(area.height);
    let thumb_len = ((visible * track_len) / total).clamp(1, track_len);
    let max_offset = total.saturating_sub(visible);
    let thumb_start = (offset.min(max_offset) * (track_len - thumb_len))
        .checked_div(max_offset)
        .unwrap_or(0);
    let buf = frame.buffer_mut();
    for row in 0..track_len {
        let is_thumb = row >= thumb_start && row < thumb_start + thumb_len;
        let (glyph, color) = if is_thumb {
            ("┃", ACCENT)
        } else {
            ("│", BORDER)
        };
        buf.set_string(
            area.x,
            area.y + row as u16,
            glyph,
            Style::default().fg(color).bg(BACKGROUND),
        );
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

pub(crate) fn compact_column_width(area: Rect) -> usize {
    let cols = (usize::from(area.width) / 24).max(1);
    (usize::from(area.width) / cols).max(1)
}

fn draw_tiles(
    frame: &mut Frame,
    rows: Rect,
    tab: &mut Tab,
    active: bool,
    manual_scroll: bool,
    mut font: Option<&mut IconFont>,
) {
    let columns = tile_columns(rows);
    tab.tile_columns = columns;
    let visible_rows = tile_rows(rows);
    tab.page_rows = visible_rows;
    let total_rows = tab.entries.len().div_ceil(columns);
    let max_offset = total_rows.saturating_sub(visible_rows);
    if !manual_scroll
        && let Some(cursor) = tab.cursor.selected()
    {
        let active_row = cursor / columns;
        tab.tile_offset = tab
            .tile_offset
            .clamp(active_row.saturating_sub(visible_rows - 1), active_row)
            .min(max_offset);
    } else {
        tab.tile_offset = tab.tile_offset.min(max_offset);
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
        let color = if color == TEXT { MUTED } else { color };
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
        let label = truncate_ellipsis(&name, width);
        lines.push(Line::from(label));
        frame.render_widget(Paragraph::new(lines).centered().style(style), area);
    }
    if total_rows > visible_rows && rows.width >= 6 {
        let bar = Rect::new(rows.right() - 1, rows.y, 1, rows.height);
        draw_scrollbar(frame, bar, total_rows, visible_rows, tab.tile_offset);
    }
}

fn draw_compact(
    frame: &mut Frame,
    rows: Rect,
    tab: &mut Tab,
    active: bool,
    show_icons: bool,
    manual_scroll: bool,
) {
    let rows_per_col = usize::from(rows.height).max(1);
    let col_width = compact_column_width(rows);
    let visible_cols = (usize::from(rows.width) / col_width).max(1);
    tab.compact_rows = rows_per_col;
    tab.compact_columns = visible_cols;
    tab.page_rows = rows_per_col;

    let total_cols = tab.entries.len().div_ceil(rows_per_col);
    let max_offset = total_cols.saturating_sub(visible_cols);
    if !manual_scroll
        && let Some(cursor) = tab.cursor.selected()
    {
        let active_col = cursor / rows_per_col;
        tab.compact_offset = tab
            .compact_offset
            .clamp(active_col.saturating_sub(visible_cols - 1), active_col)
            .min(max_offset);
    } else {
        tab.compact_offset = tab.compact_offset.min(max_offset);
    }

    let start = tab.compact_offset * rows_per_col;
    let cursor = tab.cursor.selected();
    let buf = frame.buffer_mut();
    for (slot, entry) in tab
        .entries
        .iter()
        .skip(start)
        .take(visible_cols * rows_per_col)
        .enumerate()
    {
        let index = start + slot;
        let col = slot / rows_per_col;
        let row = slot % rows_per_col;
        let x = rows.x + (col * col_width) as u16;
        let y = rows.y + row as u16;
        let max_w = col_width
            .saturating_sub(1)
            .min(usize::from(rows.right().saturating_sub(x)));
        if max_w == 0 {
            continue;
        }
        let marker = if tab.selected.contains(&index) {
            '▸'
        } else {
            ' '
        };
        let suffix = plain_suffix(entry);
        let (glyph, color) = icon(entry);
        let text = if show_icons {
            format!("{marker} {glyph} {}{suffix}", display_name(entry))
        } else {
            format!("{marker} {}{suffix}", display_name(entry))
        };
        let focused = !tab.selected.is_empty() && cursor == Some(index);
        let style = row_style(color, tab.selected.contains(&index), focused, active);
        let padded = field(&truncate_ellipsis(&text, max_w), max_w);
        buf.set_string(x, y, padded, style);
    }
}

fn row_style(color: Color, selected: bool, focused: bool, active: bool) -> Style {
    if focused && active {
        Style::default()
            .bg(ACCENT)
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD)
    } else if selected {
        Style::default().fg(color).bg(SELECTED)
    } else if focused {
        Style::default()
            .fg(color)
            .add_modifier(Modifier::UNDERLINED)
    } else {
        Style::default().fg(color)
    }
}

struct PaneOptions {
    index: usize,
    active: bool,
    split: bool,
    show_icons: bool,
    manual_scroll: bool,
}

fn draw_tabular_list(
    frame: &mut Frame,
    inner: Rect,
    tab: &mut Tab,
    opts: &PaneOptions,
    plain: bool,
    areas: &mut Areas,
) -> Rect {
    let [header, divider, rows] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);

    let has_scrollbar = tab.entries.len() > usize::from(rows.height) && inner.width >= 20;
    let content_width = usize::from(inner.width.saturating_sub(u16::from(has_scrollbar)));
    let show_details = content_width >= 52;
    let name_width = if show_details {
        content_width - 42
    } else {
        content_width
    };

    let sort_arrow = |key: SortKey| {
        if tab.sort.key == key {
            format!(" {}", tab.sort.order.arrow())
        } else {
            String::new()
        }
    };
    let name_hdr = format!(" Name{}", sort_arrow(SortKey::Name));
    let size_hdr = format!("Size{}", sort_arrow(SortKey::Size));
    let mod_hdr = format!("Modified{}", sort_arrow(SortKey::Modified));
    let perms_hdr = "Perms";

    // Record clickable sort headers for the active pane.
    if opts.active && !header.is_empty() {
        let name_w = (name_width as u16).min(header.width);
        areas
            .sort_headers
            .push((Rect::new(header.x, header.y, name_w, 1), SortKey::Name));
        if show_details {
            let size_x = header.x + name_w + 3;
            if size_x < header.right() {
                areas.sort_headers.push((
                    Rect::new(size_x, header.y, 9u16.min(header.right() - size_x), 1),
                    SortKey::Size,
                ));
            }
            let mod_x = size_x + 12;
            if mod_x < header.right() {
                areas.sort_headers.push((
                    Rect::new(mod_x, header.y, 16u16.min(header.right() - mod_x), 1),
                    SortKey::Modified,
                ));
            }
        }
    }

    let columns = |name: &str, size_col: &str, date_col: &str, mode_col: &str| {
        let name = field(name, name_width);
        if show_details {
            format!("{name} │ {size_col:>9} │ {date_col:<16} │ {mode_col}")
        } else {
            name
        }
    };
    frame.render_widget(
        Paragraph::new(columns(&name_hdr, &size_hdr, &mod_hdr, perms_hdr))
            .style(Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
        header,
    );
    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(inner.width))).style(Style::default().fg(BORDER)),
        divider,
    );
    if tab.entries.is_empty() {
        return rows;
    }

    let height = usize::from(rows.height);
    tab.page_rows = height.max(1);
    let cursor = tab.cursor.selected();
    let max_offset = tab.entries.len().saturating_sub(height);
    let mut offset = tab.cursor.offset().min(max_offset);
    if !opts.manual_scroll
        && let Some(cursor) = cursor
    {
        offset = offset.clamp(cursor.saturating_sub(height.saturating_sub(1)), cursor);
    }
    *tab.cursor.offset_mut() = offset;

    let list_area = Rect::new(
        rows.x,
        rows.y,
        rows.width.saturating_sub(u16::from(has_scrollbar)),
        rows.height,
    );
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
            let suffix = plain_suffix(entry);
            let (label, color) = if plain {
                let (tag, color) = plain_badge(entry);
                (
                    format!("{marker} [{tag}] {}{suffix}", display_name(entry)),
                    color,
                )
            } else if opts.show_icons {
                let (glyph, color) = icon(entry);
                (
                    format!("{marker} {glyph} {}{suffix}", display_name(entry)),
                    color,
                )
            } else {
                let (_, color) = icon(entry);
                (format!("{marker} {}{suffix}", display_name(entry)), color)
            };
            let date = entry
                .metadata
                .as_ref()
                .map_or_else(|| "—".into(), modified_datetime);
            let mode = entry
                .metadata
                .as_ref()
                .map_or_else(|| "—".into(), permissions);
            let focused = !tab.selected.is_empty() && cursor == Some(index);
            let style = row_style(color, tab.selected.contains(&index), focused, opts.active);
            let row_text = columns(&truncate_ellipsis(&label, name_width), &size(entry), &date, &mode);
            ListItem::new(row_text).style(style)
        });
    frame.render_widget(List::new(items), list_area);
    if has_scrollbar {
        let bar = Rect::new(rows.right() - 1, rows.y, 1, rows.height);
        draw_scrollbar(frame, bar, tab.entries.len(), height, offset);
    }
    rows
}

fn draw_miller_columns(
    frame: &mut Frame,
    inner: Rect,
    tab: &mut Tab,
    opts: &PaneOptions,
    preview: &mut Preview,
    owners: &mut OwnerCache,
) -> Rect {
    let active = opts.active;
    let show_icons = opts.show_icons;
    let manual_scroll = opts.manual_scroll;
    let show_parent = inner.width >= 56 && tab.remote_uri.is_none() && !tab.trash;
    let show_preview = inner.width >= 44;

    let (parent_area, current_area, preview_area) = match (show_parent, show_preview) {
        (true, true) => {
            let [l, m, r] = Layout::horizontal([
                Constraint::Percentage(23),
                Constraint::Percentage(42),
                Constraint::Percentage(35),
            ])
            .areas(inner);
            (Some(l), m, Some(r))
        }
        (false, true) => {
            let [m, r] =
                Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                    .areas(inner);
            (None, m, Some(r))
        }
        _ => (None, inner, None),
    };

    // Left column: parent directory listing
    if let Some(area) = parent_area {
        let block = panel("", Borders::RIGHT);
        let col_inner = block.inner(area);
        frame.render_widget(block, area);
        if let Some(parent_dir) = tab.directory.parent() {
            let current_name = tab
                .directory
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entries = preview.parent_entries(parent_dir, tab.show_hidden);
            let current_idx = entries
                .iter()
                .position(|e| e.name == current_name)
                .unwrap_or(0);
            let visible = usize::from(col_inner.height);
            let start = current_idx
                .saturating_add(1)
                .saturating_sub(visible);
            let items = entries
                .iter()
                .skip(start)
                .take(visible)
                .map(|entry| {
                    let is_current = entry.name == current_name;
                    let prefix = if show_icons {
                        if entry.directory { "󰉋 " } else { " " }
                    } else {
                        ""
                    };
                    let suffix = if entry.directory { "/" } else { "" };
                    let text = truncate_ellipsis(
                        &format!(" {prefix}{}{suffix}", entry.name),
                        usize::from(col_inner.width),
                    );
                    let style = if is_current {
                        Style::default()
                            .fg(TEXT)
                            .bg(SELECTED)
                            .add_modifier(Modifier::BOLD)
                    } else if entry.directory {
                        Style::default().fg(ACCENT)
                    } else {
                        Style::default().fg(MUTED)
                    };
                    ListItem::new(field(&text, usize::from(col_inner.width))).style(style)
                });
            frame.render_widget(List::new(items), col_inner);
        }
    }

    // Middle column: active directory listing
    let mid_block = if preview_area.is_some() {
        panel("", Borders::RIGHT)
    } else {
        Block::new()
    };
    let rows = mid_block.inner(current_area);
    frame.render_widget(mid_block, current_area);
    if !tab.entries.is_empty() && !rows.is_empty() {
        let height = usize::from(rows.height);
        tab.page_rows = height.max(1);
        let cursor = tab.cursor.selected();
        let max_offset = tab.entries.len().saturating_sub(height);
        let mut offset = tab.cursor.offset().min(max_offset);
        if !manual_scroll
            && let Some(cursor) = cursor
        {
            offset = offset.clamp(cursor.saturating_sub(height.saturating_sub(1)), cursor);
        }
        *tab.cursor.offset_mut() = offset;
        let has_scrollbar = tab.entries.len() > height && rows.width >= 10;
        let list_w = usize::from(rows.width.saturating_sub(u16::from(has_scrollbar)));
        let list_area = Rect::new(rows.x, rows.y, list_w as u16, rows.height);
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
                let (glyph, color) = icon(entry);
                let suffix = plain_suffix(entry);
                let label = if show_icons {
                    format!("{marker} {glyph} {}{suffix}", display_name(entry))
                } else {
                    format!("{marker} {}{suffix}", display_name(entry))
                };
                let focused = !tab.selected.is_empty() && cursor == Some(index);
                let style = row_style(color, tab.selected.contains(&index), focused, active);
                ListItem::new(field(&truncate_ellipsis(&label, list_w), list_w)).style(style)
            });
        frame.render_widget(List::new(items), list_area);
        if has_scrollbar {
            let bar = Rect::new(rows.right() - 1, rows.y, 1, rows.height);
            draw_scrollbar(frame, bar, tab.entries.len(), height, offset);
        }
    }

    // Right column: preview of focused directory or file
    if let Some(area) = preview_area {
        let pad = Block::new().padding(Padding::new(1, 1, 0, 0));
        let prev_inner = pad.inner(area);
        frame.render_widget(pad, area);
        if let Some(entry) = tab
            .cursor
            .selected()
            .and_then(|i| tab.entries.get(i))
        {
            if entry.directory && tab.remote_uri.is_none() && !tab.trash {
                if let Some(children) = preview.directory_entries(
                    &tab.directory,
                    &entry.name,
                    entry.metadata.as_ref(),
                    tab.show_hidden,
                ) {
                    if children.is_empty() {
                        frame.render_widget(
                            Paragraph::new("Empty folder").style(Style::default().fg(MUTED)),
                            prev_inner,
                        );
                    } else {
                        let items = children
                            .iter()
                            .take(usize::from(prev_inner.height))
                            .map(|child| {
                                let prefix = if show_icons {
                                    if child.directory { "󰉋 " } else { " " }
                                } else {
                                    ""
                                };
                                let suffix = if child.directory { "/" } else { "" };
                                let text = truncate_ellipsis(
                                    &format!("{prefix}{}{suffix}", child.name),
                                    usize::from(prev_inner.width),
                                );
                                let color = if child.directory { ACCENT } else { TEXT };
                                ListItem::new(text).style(Style::default().fg(color))
                            });
                        frame.render_widget(List::new(items), prev_inner);
                    }
                } else {
                    frame.render_widget(
                        Paragraph::new("Loading preview…").style(Style::default().fg(MUTED)),
                        prev_inner,
                    );
                }
            } else {
                let lines = build_info_lines(tab, entry, preview, owners, show_icons);
                frame.render_widget(
                    Paragraph::new(lines).wrap(Wrap { trim: false }),
                    prev_inner,
                );
            }
        }
    }

    rows
}

fn draw_filter_bar(frame: &mut Frame, area: Rect, tab: &Tab) {
    if area.is_empty() {
        return;
    }
    let Some(filter) = &tab.filter else {
        return;
    };
    let bg = if tab.filter_editing {
        ADDRESS_FOCUS
    } else {
        SURFACE_SUBTLE
    };
    frame.render_widget(Block::new().style(Style::default().bg(bg)), area);
    let badge = format!(" ({}/{}) · Esc clear ", tab.entries.len(), tab.total_entries());
    let badge_w = (badge.width() as u16).min(area.width);
    let label = " Filter: ";
    let label_w = (label.width() as u16).min(area.width.saturating_sub(badge_w));
    let input_w = area.width.saturating_sub(label_w + badge_w);

    frame.render_widget(
        Paragraph::new(label).style(Style::default().fg(ACCENT).bg(bg).add_modifier(Modifier::BOLD)),
        Rect::new(area.x, area.y, label_w, 1),
    );
    let input_area = Rect::new(area.x + label_w, area.y, input_w, 1);
    let cursor_col = u16::try_from(filter.prefix().width()).unwrap_or(u16::MAX);
    let scroll = cursor_col.saturating_sub(input_area.width.saturating_sub(1));
    frame.render_widget(
        Paragraph::new(filter.text.as_str())
            .style(Style::default().fg(TEXT).bg(bg))
            .scroll((0, scroll)),
        input_area,
    );
    if tab.filter_editing && !input_area.is_empty() {
        frame.set_cursor_position((
            input_area.x + (cursor_col - scroll).min(input_area.width.saturating_sub(1)),
            input_area.y,
        ));
    }
    if badge_w > 0 {
        frame.render_widget(
            Paragraph::new(badge).style(Style::default().fg(MUTED).bg(bg)),
            Rect::new(area.right() - badge_w, area.y, badge_w, 1),
        );
    }
}

struct RenderServices<'a> {
    font: Option<&'a mut IconFont>,
    preview: &'a mut Preview,
    owners: &'a mut OwnerCache,
}

fn draw_pane(
    frame: &mut Frame,
    outer: Rect,
    tab: &mut Tab,
    opts: &PaneOptions,
    services: &mut RenderServices<'_>,
    areas: &mut Areas,
) -> Pane {
    let block = if opts.split {
        let title = Line::styled(
            format!(" {} ", display_path(tab)),
            Style::default()
                .fg(if opts.active { ACCENT } else { MUTED })
                .add_modifier(if opts.active {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        );
        panel(title, Borders::TOP)
            .border_style(Style::default().fg(if opts.active { ACCENT } else { BORDER }))
            .padding(Padding::new(1, 1, 0, 0))
    } else {
        Block::new().padding(Padding::new(1, 1, 1, 0))
    };
    let full_inner = block.inner(outer);
    frame.render_widget(block, outer);

    let (inner, filter_area) = if tab.filter.is_some() && full_inner.height >= 3 {
        let [top, bottom] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(full_inner);
        (top, Some(bottom))
    } else {
        (full_inner, None)
    };

    let empty = match (tab.listing.is_some(), tab.search.as_ref(), tab.filter.is_some()) {
        (true, _, _) => " Loading folder…",
        (_, Some(search), _) if search.running() => " Searching subfolders…",
        (_, Some(_), _) => " No matching files or folders",
        (_, None, true) => " No items match filter · Esc to clear",
        (_, None, false) if tab.trash => " Trash is empty",
        (_, None, false) => " Empty folder · F7 New folder · Ctrl+H Toggle hidden",
    };

    let rows = match tab.view_mode {
        ViewMode::Icons => {
            if tab.entries.is_empty() {
                frame.render_widget(
                    Paragraph::new(empty).style(Style::default().fg(MUTED)),
                    inner,
                );
            } else if !inner.is_empty() {
                draw_tiles(
                    frame,
                    inner,
                    tab,
                    opts.active,
                    opts.manual_scroll,
                    services.font.as_deref_mut(),
                );
            }
            inner
        }
        ViewMode::Compact => {
            if tab.entries.is_empty() {
                frame.render_widget(
                    Paragraph::new(empty).style(Style::default().fg(MUTED)),
                    inner,
                );
            } else if !inner.is_empty() {
                draw_compact(
                    frame,
                    inner,
                    tab,
                    opts.active,
                    opts.show_icons,
                    opts.manual_scroll,
                );
            }
            inner
        }
        ViewMode::Details | ViewMode::Plain => {
            let plain = tab.view_mode == ViewMode::Plain;
            let rows = draw_tabular_list(frame, inner, tab, opts, plain, areas);
            if tab.entries.is_empty() {
                frame.render_widget(
                    Paragraph::new(empty).style(Style::default().fg(MUTED)),
                    rows,
                );
            }
            rows
        }
        ViewMode::Columns => {
            if tab.entries.is_empty() {
                frame.render_widget(
                    Paragraph::new(empty).style(Style::default().fg(MUTED)),
                    inner,
                );
                inner
            } else {
                draw_miller_columns(frame, inner, tab, opts, services.preview, services.owners)
            }
        }
    };

    if let Some(filter_rect) = filter_area {
        draw_filter_bar(frame, filter_rect, tab);
    }

    Pane {
        outer,
        rows,
        tab: opts.index,
    }
}

fn build_info_lines(
    tab: &Tab,
    entry: &Entry,
    preview: &mut Preview,
    owners: &mut OwnerCache,
    show_icons: bool,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    lines.push(Line::styled(
        display_name(entry),
        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
    ));
    let kind = if entry.is_symlink() {
        "Symbolic link"
    } else if entry.directory {
        "Folder"
    } else if entry.is_executable() {
        "Executable file"
    } else {
        "File"
    };
    lines.push(Line::styled(kind, Style::default().fg(ACCENT)));

    // Instant MIME type guess from filename (zero blocking I/O).
    if !entry.directory {
        let (mime, _) = gio::content_type_guess(Some(entry.name.as_os_str()), None);
        lines.push(Line::styled(
            mime.to_string(),
            Style::default().fg(MUTED),
        ));
    }

    if entry.is_symlink()
        && tab.remote_uri.is_none()
        && let Ok(target) = fs::read_link(tab.directory.join(&entry.name))
    {
        lines.push(Line::default());
        lines.push(Line::styled("Target", Style::default().fg(SYMLINK)));
        lines.push(Line::from(
            target.to_string_lossy().replace(char::is_control, ""),
        ));
    }
    if let Some(uri) = &entry.remote_uri {
        lines.push(Line::default());
        lines.push(Line::styled("Address", Style::default().fg(ACCENT)));
        lines.push(Line::from(uri.replace(char::is_control, "")));
    }
    if let Some(trashed) = &entry.trashed {
        if let Some(original) = &trashed.original {
            lines.push(Line::default());
            lines.push(Line::styled(
                "Original location",
                Style::default().fg(ACCENT),
            ));
            lines.push(Line::from(original.replace(char::is_control, "")));
        }
        if let Some(date) = &trashed.deletion_date {
            lines.push(Line::from(format!(
                "Deleted  {}",
                date.replace('T', " ")
            )));
        }
    }
    if let Some(metadata) = &entry.metadata {
        lines.push(Line::default());
        if !entry.directory {
            lines.push(Line::from(format!("Size     {}", size(entry))));
        }
        lines.push(Line::from(format!(
            "Modified {}",
            modified_datetime(metadata)
        )));
        lines.push(Line::from(format!(
            "Mode     {} ({:o})",
            permissions(metadata),
            metadata.mode() & 0o7777
        )));
        lines.push(Line::from(format!(
            "Owner    {}",
            owners.format(metadata.uid(), metadata.gid())
        )));
    } else if entry.remote_size.is_some() {
        lines.push(Line::default());
        lines.push(Line::from(format!("Size     {}", size(entry))));
    }

    if entry.directory && tab.remote_uri.is_none() && !tab.trash {
        if let Some(children) = preview.directory_entries(
            &tab.directory,
            &entry.name,
            entry.metadata.as_ref(),
            tab.show_hidden,
        ) {
            lines.push(Line::default());
            lines.push(Line::styled(
                format!("Contents ({})", children.len()),
                Style::default().fg(ACCENT),
            ));
            if children.is_empty() {
                lines.push(Line::styled("Empty folder", Style::default().fg(MUTED)));
            } else {
                for child in children.iter().take(20) {
                    let prefix = if show_icons {
                        if child.directory { "󰉋 " } else { " " }
                    } else {
                        ""
                    };
                    let suffix = if child.directory { "/" } else { "" };
                    let color = if child.directory { ACCENT } else { TEXT };
                    lines.push(Line::styled(
                        format!("{prefix}{}{suffix}", child.name),
                        Style::default().fg(color),
                    ));
                }
            }
        }
    } else if let Some(metadata) = entry.metadata.as_ref().filter(|m| m.is_file())
        && let Some(text) = preview.text(&tab.directory, &entry.name, metadata)
    {
        lines.push(Line::default());
        lines.push(Line::styled("Preview", Style::default().fg(ACCENT)));
        lines.extend(text.lines().take(30).map(|l| Line::from(l.to_owned())));
    }
    lines
}

fn draw_info(
    frame: &mut Frame,
    area: Rect,
    tab: &Tab,
    preview: &mut Preview,
    owners: &mut OwnerCache,
    show_icons: bool,
) {
    let lines = if let Some(entry) = tab
        .cursor
        .selected()
        .and_then(|index| tab.entries.get(index))
    {
        build_info_lines(tab, entry, preview, owners, show_icons)
    } else {
        vec![
            Line::styled(
                tab.title(),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Line::styled("Current folder", Style::default().fg(ACCENT)),
            Line::default(),
            Line::from(format!("Folders  {}", tab.folder_count)),
            Line::from(format!(
                "Files    {}",
                tab.entries.len().saturating_sub(tab.folder_count)
            )),
            Line::from(format!("Size     {}", byte_size(tab.listed_bytes))),
        ]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(panel(" Info ", Borders::LEFT).padding(Padding::new(1, 1, 0, 0)))
            .wrap(Wrap { trim: false }),
        area,
    );
}

pub(crate) enum PlaceTarget {
    Device(crate::devices::Device),
    Location(crate::listing::Location),
    Trash,
    ConnectServer,
}

fn draw_sidebar(frame: &mut Frame, sidebar: Rect, browser: &mut Browser, areas: &mut Areas) {
    use crate::listing::Location;

    let block = panel("", Borders::RIGHT)
        .style(Style::default().bg(SIDEBAR))
        .padding(Padding::new(0, 0, 1, 0));
    areas.places = block.inner(sidebar);
    let tab = &browser.tabs[browser.active];
    let current = tab.location();
    let show_icons = browser.show_icons;
    let mut rows = Vec::new();
    let heading = |text| {
        (
            ListItem::new(text).style(Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            None,
        )
    };
    let place = |label: &str, glyph: &str, plain_marker: &str, active: bool, target| {
        let icon_color = match label {
            "Downloads" => Color::Rgb(125, 194, 172),
            "Music" => CODE,
            "Pictures" => GOLD,
            "Videos" | "Browse Network" => Color::Rgb(168, 150, 216),
            "Trash" => Color::Rgb(203, 124, 123),
            "File System" => MUTED,
            _ => ACCENT,
        };
        let label = label.replace(char::is_control, "");
        let marker = if active { '▸' } else { ' ' };
        let style = if active {
            Style::default().fg(TEXT).bg(SELECTED)
        } else {
            Style::default()
        };
        let symbol = if show_icons { glyph } else { plain_marker };
        (
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{marker} "),
                    Style::default().fg(if active { ACCENT } else { MUTED }),
                ),
                Span::styled(symbol.to_owned(), Style::default().fg(icon_color)),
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
        let (glyph, plain_sym) = match *label {
            "Home" => ("\u{f015}", "~"),
            "Desktop" => ("\u{f108}", "D"),
            "Downloads" => ("\u{f019}", "v"),
            "Music" => ("\u{f001}", "♪"),
            "Pictures" => ("\u{f03e}", "P"),
            "Videos" => ("\u{f008}", "V"),
            _ => ("\u{f07b}", "/"),
        };
        rows.push(place(
            label,
            glyph,
            plain_sym,
            active,
            PlaceTarget::Location(Location::Local(path.clone())),
        ));
    }
    rows.push(place("Trash", "\u{f1f8}", "x", tab.trash, PlaceTarget::Trash));
    if !browser.bookmarks.is_empty() {
        rows.push(heading(" BOOKMARKS"));
        for bookmark in &browser.bookmarks {
            rows.push(place(
                &bookmark.title,
                "\u{f02e}",
                "*",
                !tab.trash && bookmark.location == current,
                PlaceTarget::Location(bookmark.location.clone()),
            ));
        }
    }
    rows.push(heading(" DEVICES"));
    rows.push(place(
        "File System",
        "\u{f0a0}",
        "/",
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
        let dev_glyph = if show_icons { "\u{f287}" } else { "#" };
        let eject_glyph = if show_icons { " \u{f052} " } else { " ^ " };
        if device.removable && areas.places.width >= 8 {
            let name = format!(
                "{} {dev_glyph} {}",
                if active { '▸' } else { ' ' },
                device.name.replace(char::is_control, "")
            );
            let label = field(&name, usize::from(areas.places.width - 3));
            let action = Span::styled(eject_glyph, Style::default().fg(ACCENT));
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
                "#",
                active,
                PlaceTarget::Device(device.clone()),
            ));
        }
    }
    rows.push(heading(" NETWORK"));
    rows.push(place(
        "Browse Network",
        "\u{f0ac}",
        "@",
        tab.remote_uri.is_some() && !exact_bookmark,
        PlaceTarget::Location(Location::Remote("network:///".into())),
    ));
    rows.push(place(
        "Connect to Server…",
        "󰒍",
        "+",
        browser.connect_dialog.is_some(),
        PlaceTarget::ConnectServer,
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

fn draw_pill(
    frame: &mut Frame,
    area: Rect,
    text: &str,
    glyph: &str,
    editing: bool,
    cursor_cols: Option<usize>,
) {
    if area.is_empty() {
        return;
    }
    let (inner, style) = address_content(frame, area, glyph, editing);
    if editing {
        let cursor_width = u16::try_from(cursor_cols.unwrap_or_else(|| text.width())).unwrap_or(u16::MAX);
        let offset = cursor_width.saturating_sub(inner.width.saturating_sub(1));
        frame.render_widget(Paragraph::new(text).scroll((0, offset)).style(style), inner);
        frame.set_cursor_position((inner.x + (cursor_width - offset), inner.y));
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
        let label = label.replace(char::is_control, "");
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
        let text = truncate_ellipsis(label, width);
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
    let show_icons = browser.show_icons;
    if let Some(input) = &browser.input {
        let prefix_label = format!("{}: ", input.label());
        let text = format!(
            "{prefix_label}{}",
            input.buffer.text.replace(char::is_control, "")
        );
        let cursor_cols = prefix_label.width()
            + input
                .buffer
                .prefix()
                .replace(char::is_control, "")
                .width();
        let width = u16::try_from(text.width().saturating_add(6)).unwrap_or(u16::MAX);
        address = center_address(address, area, width.clamp(32, 86));
        areas.address = address;
        draw_pill(frame, address, &text, "", true, Some(cursor_cols));
        return;
    }
    let tab = &browser.tabs[browser.active];
    if tab.trash && address.width >= 26 {
        let control = from_right(&mut address, 15);
        address.width -= 1;
        areas.empty_trash_button = control;
        let inner = pill_surface(frame, control, CHIP, TOOLBAR);
        let label = if show_icons {
            " Empty Trash"
        } else {
            "Empty Trash"
        };
        frame.render_widget(
            Paragraph::new(label)
                .style(Style::default().fg(TEXT))
                .centered(),
            inner,
        );
    }
    let network = tab.remote_uri.as_deref() == Some("network:///");
    let utility = if network && address.width >= 12 {
        Some(if address.width >= 36 {
            (
                23,
                if show_icons {
                    "󰒍 Connect to Server…"
                } else {
                    "Connect to Server…"
                },
            )
        } else {
            (5, if show_icons { "󰒍" } else { "+" })
        })
    } else if tab.trash && address.width >= 20 {
        Some((14, if show_icons { "\u{f0e2} Restore" } else { "Restore" }))
    } else if !tab.trash && tab.remote_uri.is_none() && address.width >= 12 {
        Some(if address.width >= 52 {
            let label = if show_icons { " Search…" } else { "Search…" };
            (label.width() as u16 + 4, label)
        } else {
            (5, if show_icons { "" } else { "?" })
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
        let nav_glyphs = if show_icons {
            ["\u{f060}", "\u{f062}", "\u{f061}"]
        } else {
            ["←", "↑", "→"]
        };
        for (index, (glyph, enabled)) in [
            (
                nav_glyphs[0],
                tab.trash || tab.search.is_some() || !tab.back.is_empty(),
            ),
            (
                nav_glyphs[1],
                tab.trash || tab.remote_uri.is_some() || tab.directory.parent().is_some(),
            ),
            (nav_glyphs[2], !tab.forward.is_empty()),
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
        format!("{path} · {}", search.query.replace(char::is_control, ""))
    });
    let segments =
        (!tab.trash && tab.search.is_none() && tab.remote_uri.as_deref() != Some("network:///"))
            .then(|| breadcrumbs(tab));
    let glyph = if !show_icons {
        ""
    } else if tab.trash {
        "\u{f1f8}"
    } else if tab.remote_uri.is_some() {
        "\u{f0ac}"
    } else {
        "\u{f115}"
    };
    areas.address = address;
    if let Some(segments) = segments {
        if !address.is_empty() {
            draw_breadcrumbs(frame, address, segments, glyph, areas);
        }
    } else {
        draw_pill(frame, address, &text, glyph, false, None);
    }
}

fn draw_menu_bar(frame: &mut Frame, area: Rect, browser: &Browser, areas: &mut Areas) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(Block::new().style(Style::default().bg(TOOLBAR)), area);
    let toggle_width = if area.width >= 14 { 10 } else { 3 };
    let toggle = Rect::new(
        area.x.saturating_add(1),
        area.y,
        toggle_width,
        area.height,
    );
    areas.menu_toggle = toggle;
    let glyph = if browser.settings.show_menu_bar {
        "‹ Menus"
    } else {
        "› Menus"
    };
    let surface = pill_surface(frame, toggle, CHIP, TOOLBAR);
    frame.render_widget(
        Paragraph::new(glyph)
            .style(Style::default().fg(ACCENT).bg(CHIP).add_modifier(Modifier::BOLD))
            .centered(),
        surface,
    );
    if !browser.settings.show_menu_bar {
        return;
    }
    let mut x = toggle.right().saturating_add(1);
    for (menu, label) in crate::menu::BAR {
        let width = (label.width() + 4) as u16;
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
                .fg(TEXT)
                .bg(ADDRESS)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(MUTED).bg(TOOLBAR)
        };
        frame.render_widget(Paragraph::new(format!(" {label} ")).style(style).centered(), rect);
        areas.menu_buttons.push((menu, rect));
        x = x.saturating_add(width + 1);
    }
}

fn draw_status(frame: &mut Frame, area: Rect, browser: &mut Browser, areas: &mut Areas) {
    if area.is_empty() {
        return;
    }
    let mut rail = rail_area(area);
    let show_icons = browser.show_icons;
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

    if let Some(transfer) = &browser.transfer {
        let inner = pill_surface(frame, rail, ADDRESS, TOOLBAR);
        let pct = (transfer.fraction() * 100.0).round() as usize;
        let bar_slots = 10usize;
        let filled = ((pct * bar_slots) / 100).min(bar_slots);
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(bar_slots - filled));
        let line = Line::from(vec![
            Span::styled(format!(" {bar} "), Style::default().fg(ACCENT)),
            Span::styled(format!("{pct:>3}%  "), Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
            Span::raw(transfer.progress()),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().fg(TEXT).bg(ADDRESS)),
            inner,
        );
        return;
    }

    let message = browser.status.as_deref().or(activity.as_deref());
    if let Some(message) = message {
        let tone_color = if browser.status.is_some() {
            match browser.status_tone {
                StatusTone::Info => ACCENT,
                StatusTone::Success => SUCCESS,
                StatusTone::Error => DANGER,
            }
        } else {
            ACCENT
        };
        let inner = pill_surface(frame, rail, ADDRESS, TOOLBAR);
        let text = message.replace(char::is_control, "");
        let marker = if show_icons {
            match browser.status_tone {
                StatusTone::Error if browser.status.is_some() => "   ",
                StatusTone::Success if browser.status.is_some() => "   ",
                _ => " \u{f05a}  ",
            }
        } else {
            match browser.status_tone {
                StatusTone::Error if browser.status.is_some() => " ! ",
                StatusTone::Success if browser.status.is_some() => " ✓ ",
                _ => " i ",
            }
        };
        let line = Line::from(vec![
            Span::styled(marker, Style::default().fg(tone_color)),
            Span::raw(text),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().fg(TEXT).bg(ADDRESS)),
            inner,
        );
        return;
    }

    // Right-side clickable View & Sort chips + selection badge
    let view_label = format!(" {} ", tab.view_mode.label());
    let view_w = view_label.width() as u16;
    if rail.width >= view_w + 30 {
        let chip = from_right(&mut rail, view_w);
        areas.status_view_button = chip;
        frame.render_widget(
            Paragraph::new(view_label).style(Style::default().fg(ACCENT).bg(CHIP)),
            chip,
        );
        if rail.width > 1 {
            from_right(&mut rail, 1);
        }
    }
    let sort_label = format!(" {} ", tab.sort.badge());
    let sort_w = sort_label.width() as u16;
    if rail.width >= sort_w + 30 {
        let chip = from_right(&mut rail, sort_w);
        areas.status_sort_button = chip;
        frame.render_widget(
            Paragraph::new(sort_label).style(Style::default().fg(MUTED).bg(SURFACE_SUBTLE)),
            chip,
        );
        if rail.width > 1 {
            from_right(&mut rail, 1);
        }
    }

    let folders = tab.folder_count;
    let files = tab.entries.len().saturating_sub(folders);
    let total = if tab.listed_bytes > 0 {
        format!(" ({})", byte_size(tab.listed_bytes))
    } else {
        String::new()
    };
    let free_space = if tab.remote_uri.is_none() && !tab.trash {
        let dir = tab.directory.clone();
        browser
            .disk_space
            .free_and_total(&dir)
            .map(|(free, _)| format!(" · {} free", byte_size(free)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let tab = &browser.tabs[browser.active];
    let hidden_tag = if tab.show_hidden { " · +hidden" } else { "" };
    let clip_tag = browser.clipboard.as_ref().map_or_else(String::new, |cb| {
        let verb = if cb.mode == crate::transfer::Mode::Move {
            "cut"
        } else {
            "copied"
        };
        format!(" · {} {verb}", cb.paths.len())
    });

    let mut left_spans = if show_icons {
        vec![
            Span::styled("  ", Style::default().fg(ACCENT)),
            Span::raw(format!("{folders} folders · ")),
            Span::styled(" ", Style::default().fg(MUTED)),
            Span::raw(format!("{files} files{total}")),
        ]
    } else {
        vec![Span::raw(format!(
            " {folders} folders · {files} files{total}"
        ))]
    };
    if !free_space.is_empty() {
        left_spans.push(Span::styled(free_space, Style::default().fg(MUTED)));
    }
    if !hidden_tag.is_empty() {
        left_spans.push(Span::styled(hidden_tag, Style::default().fg(GOLD)));
    }
    if !clip_tag.is_empty() {
        left_spans.push(Span::styled(clip_tag, Style::default().fg(SUCCESS)));
    }
    let count = Line::from(left_spans);

    let selected_detail = if tab.selected.len() == 1 {
        tab.selected
            .first()
            .and_then(|&index| tab.entries.get(index))
            .map(|entry| format!(" ({})", truncate_ellipsis(&display_name(entry), 24)))
    } else if tab.selected.len() > 1 {
        let sel_bytes = tab.selected_bytes();
        (sel_bytes > 0).then(|| format!(" ({})", byte_size(sel_bytes)))
    } else {
        None
    };
    let sel_prefix = if show_icons { "  " } else { " " };
    let selection = format!(
        "{sel_prefix}{} selected{} ",
        tab.selected.len(),
        selected_detail.unwrap_or_default(),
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
        _top_margin,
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
        Constraint::Length(u16::from(frame.area().height >= 12)),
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
    let info_width = if browser.show_info
        && body.width >= if split.is_some() { 110 } else { 68 }
    {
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
        let mut next_x = tabs.x;
        for (slot, tab) in browser
            .tabs
            .iter()
            .skip(areas.first_tab)
            .take(visible)
            .enumerate()
        {
            let x = tabs.x + slot as u16 * TAB_WIDTH;
            let width = TAB_WIDTH.min(tabs.right() - x);
            let area = Rect::new(x, tabs.y, width, 1);
            next_x = area.right();
            let is_active = areas.first_tab + slot == active;
            let style = if is_active {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MUTED).bg(SURFACE_SUBTLE)
            };
            let title_space = usize::from(width.saturating_sub(4));
            let title = field(&truncate_ellipsis(&tab.title(), title_space), title_space);
            let close = if browser.tabs.len() > 1 { "× " } else { "  " };
            frame.render_widget(
                Paragraph::new(format!(" {title} {close}")).style(style),
                area,
            );
        }
        if next_x + 3 <= tabs.right() {
            let plus = Rect::new(next_x, tabs.y, 3, 1);
            areas.new_tab_button = plus;
            frame.render_widget(
                Paragraph::new(" + ").style(Style::default().fg(ACCENT).bg(BACKGROUND)),
                plus,
            );
        }
    }

    if let Some(prompt) = browser.tabs[active].mount_prompt.as_ref()
        && browser.input.is_none()
    {
        dialogs::draw_mount_prompt(frame, body, prompt);
        return areas;
    }

    if let Some(picker) = &browser.open_with {
        dialogs::draw_open_with(frame, body, picker, &mut areas);
        return areas;
    }

    if sidebar_width > 0 {
        draw_sidebar(frame, sidebar, browser, &mut areas);
    }

    let show_icons = browser.show_icons;
    let manual_scroll = browser.manual_scroll;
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
            let opts = PaneOptions {
                index,
                active: index == active,
                split: true,
                show_icons,
                manual_scroll: manual_scroll && index == active,
            };
            let mut services = RenderServices {
                font: font.as_deref_mut(),
                preview: &mut browser.preview,
                owners: &mut browser.owners,
            };
            areas.panes[slot] = Some(draw_pane(
                frame,
                area,
                &mut browser.tabs[index],
                &opts,
                &mut services,
                &mut areas,
            ));
        }
    } else {
        let opts = PaneOptions {
            index: active,
            active: true,
            split: false,
            show_icons,
            manual_scroll,
        };
        let mut services = RenderServices {
            font: font.as_deref_mut(),
            preview: &mut browser.preview,
            owners: &mut browser.owners,
        };
        areas.panes[0] = Some(draw_pane(
            frame,
            files,
            &mut browser.tabs[active],
            &opts,
            &mut services,
            &mut areas,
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
        let block = panel(label, Borders::TOP).border_style(Style::default().fg(
            if browser.shell_focused {
                ACCENT
            } else {
                BORDER
            },
        ));
        let inner = block.inner(shell_area);
        frame.render_widget(block, shell_area);
        if !inner.is_empty() {
            if let Err(error) = shell.resize(inner.height, inner.width) {
                browser.status_tone = StatusTone::Error;
                browser.status = Some(format!("Could not resize terminal: {error}"));
            }
            shell.draw(
                frame,
                inner,
                browser.shell_focused && browser.input.is_none(),
            );
        }
    }
    if info_width > 0 {
        let tab = &browser.tabs[active];
        draw_info(
            frame,
            info,
            tab,
            &mut browser.preview,
            &mut browser.owners,
            show_icons,
        );
    }
    draw_status(frame, status, browser, &mut areas);

    if show_help && !shortcuts.is_empty() {
        let is_location = browser
            .input
            .as_ref()
            .is_some_and(|i| matches!(i.action, crate::InputAction::Location));
        let commands = if is_location {
            [
                ("Enter", " Open "),
                ("Tab", " Complete "),
                ("Ctrl+U", " Clear "),
                ("Esc", " Cancel "),
            ]
        } else {
            [
                ("Enter", " Apply "),
                ("←/→", " Cursor "),
                ("Ctrl+U", " Clear "),
                ("Esc", " Cancel "),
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
    }

    if let Some(dialog) = &browser.connect_dialog {
        let popup = dialogs::draw_connect_dialog(frame, body, dialog, &mut areas);
        if let Some(font) = font.as_mut() {
            font.exclude(popup);
        }
    }

    if let Some(bulk) = &browser.bulk_rename {
        let popup = dialogs::draw_bulk_rename(frame, body, bulk);
        if let Some(font) = font.as_mut() {
            font.exclude(popup);
        }
    }

    if let Some(request) = &browser.delete_confirmation {
        let popup = dialogs::draw_delete_confirmation(frame, request, &mut areas);
        if let Some(font) = font.as_mut() {
            font.exclude(popup);
        }
    }

    if let Some(open) = &browser.menu {
        let popup = dialogs::draw_menu(frame, menu_bar, browser, open, &mut areas);
        if let Some(font) = font {
            font.exclude(popup);
        }
    }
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
        assert_eq!(browser.tabs[0].view_mode, ViewMode::Icons);
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(tiles.x, tiles.y)].bg, BACKGROUND);
        assert!(browser.tabs[0].selected.is_empty());
        assert!(areas.panes[1].is_none());

        browser.tabs[0].view_mode = ViewMode::Details;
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
    fn plain_view_and_icon_less_mode_render_no_nerd_font_glyphs() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("Docs")).unwrap();
        fs::write(directory.path().join("hello.rs"), "fn main() {}").unwrap();
        let mut browser = Browser::new(directory.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        browser.tabs[0].view_mode = ViewMode::Plain;
        browser.show_icons = false;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let rows = areas.panes[0].unwrap().rows;
        let buf = terminal.backend().buffer();
        let mut row_text = String::new();
        for y in rows.y..rows.y + 2 {
            for x in rows.x..rows.right() {
                let sym = buf[(x, y)].symbol();
                for ch in sym.chars() {
                    let cp = ch as u32;
                    assert!(
                        !(0xE000..=0xF8FF).contains(&cp) && !(0xF0000..=0xFFFFF).contains(&cp),
                        "unexpected private-use icon U+{cp:X} in plain view"
                    );
                }
                row_text.push_str(sym);
            }
        }
        assert!(row_text.contains("[DIR] Docs/"));
        assert!(row_text.contains("hello.rs"));
    }

    #[test]
    fn compact_and_miller_columns_views_render_and_navigate() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("inside.txt"), "hi").unwrap();
        for i in 0..30 {
            fs::write(root.path().join(format!("item_{i:02}.txt")), "x").unwrap();
        }
        let mut browser = Browser::new(root.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        let mut areas = Areas::default();

        // Compact view (Alt+3)
        browser
            .key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT))
            .unwrap();
        assert_eq!(browser.tabs[0].view_mode, ViewMode::Compact);
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(browser.tabs[0].compact_columns >= 2);
        browser.tabs[0].select(0, KeyModifiers::NONE);
        browser
            .key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(
            browser.tabs[0].cursor.selected(),
            Some(browser.tabs[0].compact_rows)
        );

        // Columns (Miller) view (Alt+5)
        browser
            .key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::ALT))
            .unwrap();
        assert_eq!(browser.tabs[0].view_mode, ViewMode::Columns);
        browser.tabs[0].select(0, KeyModifiers::NONE); // "sub" folder is first
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        browser
            .key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE))
            .unwrap();
        crate::tests::wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].directory, sub.canonicalize().unwrap());
        browser
            .key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE))
            .unwrap();
        crate::tests::wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].directory, root.path().canonicalize().unwrap());
    }

    #[test]
    fn clicking_sort_header_sorts_listing() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a_small.txt"), "1").unwrap();
        fs::write(dir.path().join("b_big.txt"), "1234567890").unwrap();
        let mut browser = Browser::new(dir.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        browser.tabs[0].view_mode = ViewMode::Details;
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let (size_hdr, _) = areas
            .sort_headers
            .iter()
            .find(|(_, key)| *key == SortKey::Size)
            .copied()
            .unwrap();
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: size_hdr.x + 1,
                    row: size_hdr.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(browser.tabs[0].sort.key, SortKey::Size);
        assert_eq!(browser.tabs[0].entries[0].name, "b_big.txt");
    }

    #[test]
    fn status_chips_cycle_view_and_sort_and_wheel_scrolls_without_clearing_selection() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let dir = tempfile::tempdir().unwrap();
        for i in 0..40 {
            fs::write(dir.path().join(format!("file_{i:02}.txt")), "abc").unwrap();
        }
        let mut browser = Browser::new(dir.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        browser.tabs[0].view_mode = ViewMode::Details;
        browser.tabs[0].select(0, KeyModifiers::NONE);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        let mut areas = Areas::default();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();

        // Scroll down with mouse wheel: viewport moves, selection stays on item 0.
        let rows = areas.panes[0].unwrap().rows;
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: rows.x + 2,
                    row: rows.y + 2,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(browser.tabs[0].cursor.offset(), 3);
        assert_eq!(browser.tabs[0].selected, std::collections::BTreeSet::from([0]));

        // Click status view badge to cycle Details -> Compact.
        assert!(!areas.status_view_button.is_empty());
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.status_view_button.x + 1,
                    row: areas.status_view_button.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(browser.tabs[0].view_mode, ViewMode::Compact);

        // Clear status so sort badge renders, then click sort badge to cycle Name -> Size.
        browser.clear_status();
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(!areas.status_sort_button.is_empty());
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.status_sort_button.x + 1,
                    row: areas.status_sort_button.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(browser.tabs[0].sort.key, SortKey::Size);
    }

    #[test]
    fn connect_to_server_dialog_opens_from_shortcut_and_sidebar_and_handles_clicks() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let dir = tempfile::tempdir().unwrap();
        let mut browser = Browser::new(dir.path().to_owned()).unwrap();
        crate::tests::wait_for_listing(&mut browser);
        let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
        let mut areas = Areas::default();

        // Open via Ctrl+K
        browser
            .key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL))
            .unwrap();
        assert!(browser.connect_dialog.is_some());
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        assert!(!areas.connect.dialog.is_empty());
        assert_eq!(areas.connect.protocols.len(), 6);

        // Click the SFTP protocol pill
        let (sftp_rect, _) = areas
            .connect
            .protocols
            .iter()
            .find(|(_, p)| *p == crate::connect::Protocol::Sftp)
            .copied()
            .unwrap();
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: sftp_rect.x + 1,
                    row: sftp_rect.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert_eq!(
            browser.connect_dialog.as_ref().unwrap().protocol,
            crate::connect::Protocol::Sftp
        );

        // Click bookmark checkbox
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.connect.bookmark.x + 1,
                    row: areas.connect.bookmark.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert!(browser.connect_dialog.as_ref().unwrap().bookmark);

        // Click Cancel to close
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.connect.cancel_button.x + 1,
                    row: areas.connect.cancel_button.y,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert!(browser.connect_dialog.is_none());

        // Re-open by clicking "Connect to Server…" in the sidebar
        terminal
            .draw(|frame| areas = draw(frame, &mut browser, None))
            .unwrap();
        let connect_row = areas
            .place_targets
            .iter()
            .position(|t| matches!(t, Some(PlaceTarget::ConnectServer)))
            .expect("Connect to Server entry in sidebar");
        browser
            .mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: areas.places.x + 2,
                    row: areas.places.y + connect_row as u16,
                    modifiers: KeyModifiers::NONE,
                },
                &areas,
            )
            .unwrap();
        assert!(browser.connect_dialog.is_some());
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
        assert!(!areas.menu_buttons.is_empty());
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
        assert_eq!(areas.address.x, areas.navigation[2].right() + 2);
        assert_eq!(areas.address.right(), areas.search_button.x - 1);
        let search: String = (areas.search_button.x..areas.search_button.right())
            .map(|x| cell[(x, areas.search_button.y)].symbol())
            .collect();
        assert!(search.contains("Search…"));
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
