use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

use crate::{Browser, menu};

use super::{
    ACCENT, ADDRESS, Areas, BORDER, CHIP, DANGER, MUTED, SELECTED, SUCCESS, TEXT, TOOLBAR, field,
    panel,
};

pub(super) fn draw_menu(
    frame: &mut Frame,
    bar: Rect,
    browser: &Browser,
    open: &menu::Open,
    areas: &mut Areas,
) -> Rect {
    if bar.is_empty() {
        return Rect::default();
    }
    let screen = frame.area();
    let x = if let Some(point) = open.anchor {
        point.x
    } else {
        areas
            .menu_buttons
            .iter()
            .find(|(menu, _)| {
                *menu == open.menu
                    || (open.menu == menu::Menu::PluginManager && *menu == menu::Menu::Plugins)
            })
            .map_or(bar.x, |(_, rect)| rect.x)
    };
    let items = &open.items;
    let width = items
        .iter()
        .map(|item| item.label.as_ref().width() + item.shortcut.as_ref().width() + 9)
        .max()
        .unwrap_or(24)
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
        .border_type(BorderType::Rounded)
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(popup);
    areas.menu_items = inner;
    let visible = usize::from(inner.height);
    areas.menu_first = (open.selection + 1).saturating_sub(visible);
    let tab = &browser.tabs[browser.active];
    let labels = items
        .iter()
        .enumerate()
        .skip(areas.menu_first)
        .take(visible)
        .map(|(index, item)| {
            let width = usize::from(inner.width);
            if item.command == menu::Command::Separator {
                return ListItem::new("─".repeat(width))
                    .style(Style::default().fg(BORDER).bg(TOOLBAR));
            }
            let checked = is_menu_checked(browser, tab, item.command);
            let check = if checked { "✓ " } else { "  " };
            let shortcut = item.shortcut.as_ref();
            let shortcut_width = shortcut.width();
            let label_width = width.saturating_sub(shortcut_width + 4);
            let highlighted =
                index == open.selection && !matches!(item.command, menu::Command::Text);
            let (base_style, shortcut_style) = if highlighted {
                (
                    Style::default()
                        .fg(Color::Black)
                        .bg(ACCENT)
                        .add_modifier(Modifier::BOLD),
                    Style::default().fg(Color::Black).bg(ACCENT),
                )
            } else {
                (
                    Style::default().fg(TEXT).bg(TOOLBAR),
                    Style::default().fg(MUTED).bg(TOOLBAR),
                )
            };
            let line = if label_width >= 5 && !shortcut.is_empty() {
                Line::from(vec![
                    Span::styled(
                        check,
                        if highlighted {
                            base_style
                        } else {
                            Style::default().fg(ACCENT).bg(TOOLBAR)
                        },
                    ),
                    Span::styled(field(item.label.as_ref(), label_width), base_style),
                    Span::styled(format!(" {shortcut} "), shortcut_style),
                ])
            } else {
                Line::from(vec![
                    Span::styled(
                        check,
                        if highlighted {
                            base_style
                        } else {
                            Style::default().fg(ACCENT).bg(TOOLBAR)
                        },
                    ),
                    Span::styled(field(item.label.as_ref(), width.saturating_sub(2)), base_style),
                ])
            };
            ListItem::new(line)
        });
    frame.render_widget(List::new(labels).block(block), popup);
    popup
}

fn is_menu_checked(browser: &Browser, tab: &crate::Tab, command: menu::Command) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match command {
        menu::Command::SetView(mode) => tab.view_mode == mode,
        menu::Command::SetDefaultView(mode) => browser.settings.default_view == mode,
        menu::Command::ToggleDefaultIcons => browser.settings.show_icons,
        menu::Command::ToggleDefaultInfo => browser.settings.show_info,
        menu::Command::Plugin(_) | menu::Command::ReloadPlugins => false,
        menu::Command::ToggleIcons => browser.show_icons,
        menu::Command::SortBy(key) => tab.sort.key == key,
        menu::Command::ToggleDirsFirst => tab.sort.directories_first,
        menu::Command::Key(KeyCode::Char('h'), KeyModifiers::CONTROL) => tab.show_hidden,
        menu::Command::Key(KeyCode::F(9), KeyModifiers::NONE) => browser.show_info,
        menu::Command::Key(KeyCode::F(3), KeyModifiers::NONE) => browser.split.is_some(),
        menu::Command::Key(KeyCode::F(4), KeyModifiers::NONE) => tab.shell_visible,
        _ => false,
    }
}

pub(super) fn draw_delete_confirmation(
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
        .border_style(Style::default().fg(DANGER))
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
            .style(Style::default().fg(DANGER).add_modifier(Modifier::BOLD)),
        confirm,
    );
    popup
}

pub(super) fn draw_open_with(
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
    frame.render_widget(Clear, dialog);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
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
            Paragraph::new("Open · Enter / double-click")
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
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT).bg(TOOLBAR)
            };
            ListItem::new(name.as_str()).style(style)
        });
    frame.render_widget(List::new(rows), items);
}

pub(super) fn draw_mount_prompt(frame: &mut Frame, body: Rect, prompt: &crate::mount::Prompt) {
    let width = body.width.min(78);
    let height = body.height.min(12);
    let outer = Rect::new(
        body.x + (body.width - width) / 2,
        body.y + (body.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, outer);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" Connect to share ")
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(outer);
    frame.render_widget(block, outer);
    let [message, field_area, help] = Layout::vertical([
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
        text_width.saturating_sub(field_area.width.saturating_sub(1))
    } else {
        0
    };
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(ACCENT))
            .scroll((0, shift)),
        field_area,
    );
    frame.render_widget(
        Paragraph::new(prompt.help()).style(Style::default().fg(MUTED)),
        help,
    );
    if prompt.is_text() && !field_area.is_empty() {
        frame.set_cursor_position((
            field_area.x + (text_width - shift).min(field_area.width - 1),
            field_area.y,
        ));
    }
}

pub(super) fn draw_bulk_rename(
    frame: &mut Frame,
    area: Rect,
    bulk: &crate::ops::BulkRename,
) -> Rect {
    let width = area.width.min(76);
    let height = area.height.min(18).max(10.min(area.height));
    let dialog = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, dialog);
    let title = format!(" Bulk Rename ({} items) ", bulk.originals.len());
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title)
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(dialog);
    frame.render_widget(block, dialog);
    if inner.height < 6 || inner.width < 20 {
        return dialog;
    }

    let [fields_area, divider, preview_area, footer] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let field_specs = [
        ("Find        ", &bulk.find),
        ("Replace     ", &bulk.replace),
        ("Prefix ({n})", &bulk.prefix),
        ("Suffix ({n})", &bulk.suffix),
    ];
    for (idx, (label, buf)) in field_specs.iter().enumerate() {
        let row = Rect::new(fields_area.x, fields_area.y + idx as u16, fields_area.width, 1);
        let active = idx == bulk.active_field;
        let label_width = 13u16.min(row.width);
        let input_area = Rect::new(
            row.x + label_width,
            row.y,
            row.width.saturating_sub(label_width),
            1,
        );
        frame.render_widget(
            Paragraph::new(*label).style(Style::default().fg(if active { ACCENT } else { MUTED })),
            Rect::new(row.x, row.y, label_width, 1),
        );
        let bg = if active { SELECTED } else { ADDRESS };
        let cursor_col = u16::try_from(buf.prefix().width()).unwrap_or(u16::MAX);
        let scroll = cursor_col.saturating_sub(input_area.width.saturating_sub(1));
        frame.render_widget(
            Paragraph::new(buf.text.as_str())
                .style(Style::default().fg(TEXT).bg(bg))
                .scroll((0, scroll)),
            input_area,
        );
        if active && !input_area.is_empty() {
            frame.set_cursor_position((
                input_area.x + (cursor_col - scroll).min(input_area.width.saturating_sub(1)),
                input_area.y,
            ));
        }
    }

    frame.render_widget(
        Paragraph::new("─".repeat(usize::from(divider.width))).style(Style::default().fg(BORDER)),
        divider,
    );

    let preview = bulk.preview();
    let half = usize::from(preview_area.width.saturating_sub(4)) / 2;
    let items: Vec<ListItem> = preview
        .iter()
        .skip(bulk.scroll)
        .take(usize::from(preview_area.height))
        .map(|(orig, new_name, valid)| {
            let changed = orig != new_name;
            let new_style = if !valid {
                Style::default().fg(DANGER)
            } else if changed {
                Style::default().fg(SUCCESS).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(MUTED)
            };
            ListItem::new(Line::from(vec![
                Span::styled(field(orig, half), Style::default().fg(MUTED)),
                Span::styled(" → ", Style::default().fg(BORDER)),
                Span::styled(field(new_name, half), new_style),
            ]))
        })
        .collect();
    frame.render_widget(List::new(items), preview_area);
    frame.render_widget(
        Paragraph::new("Tab/↑↓ Switch field · PgUp/Dn Scroll preview · Enter Apply · Esc Cancel")
            .style(Style::default().fg(MUTED)),
        footer,
    );
    dialog
}

#[derive(Default)]
pub(crate) struct ConnectAreas {
    pub dialog: Rect,
    pub protocols: Vec<(Rect, crate::connect::Protocol)>,
    pub fields: Vec<(Rect, crate::connect::Focus)>,
    pub bookmark: Rect,
    pub recent_list: Rect,
    pub recent_first: usize,
    pub connect_button: Rect,
    pub cancel_button: Rect,
}

pub(super) fn draw_connect_dialog(
    frame: &mut Frame,
    area: Rect,
    dialog: &crate::connect::Dialog,
    areas: &mut Areas,
) -> Rect {
    use crate::connect::{Focus, Protocol};

    let recent_rows = if dialog.recent.is_empty() {
        0u16
    } else {
        (dialog.recent.len().min(4) as u16) + 2
    };
    let desired_height = 12 + recent_rows;
    let width = area.width.min(74);
    let height = area.height.min(desired_height).max(11.min(area.height));
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" Connect to Server ")
        .style(Style::default().bg(TOOLBAR).fg(TEXT))
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    areas.connect.dialog = popup;
    if inner.height < 8 || inner.width < 28 {
        return popup;
    }

    let [
        proto_row,
        host_row,
        port_row,
        path_row,
        user_row,
        bookmark_row,
        preview_row,
        recent_area,
        buttons_row,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);

    let label_w = 14u16.min(inner.width / 2);

    // Protocol selector row
    frame.render_widget(
        Paragraph::new("Protocol").style(Style::default().fg(if dialog.focus == Focus::Protocol {
            ACCENT
        } else {
            MUTED
        })),
        Rect::new(proto_row.x, proto_row.y, label_w, 1),
    );
    let mut px = proto_row.x + label_w;
    for proto in Protocol::ALL {
        let label = format!(" {} ", proto.label());
        let w = label.width() as u16;
        if px + w > proto_row.right() {
            break;
        }
        let rect = Rect::new(px, proto_row.y, w, 1);
        let active = dialog.protocol == proto;
        let style = if active && dialog.focus == Focus::Protocol {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else if active {
            Style::default()
                .fg(ACCENT)
                .bg(SELECTED)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED).bg(ADDRESS)
        };
        frame.render_widget(Paragraph::new(label).style(style), rect);
        areas.connect.protocols.push((rect, proto));
        px += w + 1;
    }

    // Structured text fields
    let port_placeholder = format!("default {}", dialog.protocol.default_port());
    let field_specs: [(Rect, Focus, &str, &crate::sort::TextBuffer, &str); 4] = [
        (host_row, Focus::Host, "Server", &dialog.host, "e.g. nas.local or 192.168.1.10"),
        (port_row, Focus::Port, "Port", &dialog.port, &port_placeholder),
        (path_row, Focus::Path, dialog.protocol.path_label(), &dialog.path, "optional"),
        (user_row, Focus::Username, "Username", &dialog.username, "optional (password prompted on connect)"),
    ];
    for (row, focus, label, buf, placeholder) in field_specs {
        let active = dialog.focus == focus;
        frame.render_widget(
            Paragraph::new(label).style(Style::default().fg(if active { ACCENT } else { MUTED })),
            Rect::new(row.x, row.y, label_w, 1),
        );
        let input_area = Rect::new(
            row.x + label_w,
            row.y,
            row.width.saturating_sub(label_w),
            1,
        );
        areas.connect.fields.push((input_area, focus));
        let bg = if active { SELECTED } else { ADDRESS };
        if buf.text.is_empty() && !active {
            frame.render_widget(
                Paragraph::new(placeholder).style(Style::default().fg(MUTED).bg(bg)),
                input_area,
            );
        } else {
            let cursor_col = u16::try_from(buf.prefix().width()).unwrap_or(u16::MAX);
            let scroll = cursor_col.saturating_sub(input_area.width.saturating_sub(1));
            if buf.text.is_empty() {
                frame.render_widget(
                    Paragraph::new(placeholder).style(Style::default().fg(MUTED).bg(bg)),
                    input_area,
                );
            } else {
                frame.render_widget(
                    Paragraph::new(buf.text.as_str())
                        .style(Style::default().fg(TEXT).bg(bg))
                        .scroll((0, scroll)),
                    input_area,
                );
            }
            if active && !input_area.is_empty() {
                frame.set_cursor_position((
                    input_area.x + (cursor_col - scroll).min(input_area.width.saturating_sub(1)),
                    input_area.y,
                ));
            }
        }
    }

    // Bookmark toggle row
    let bm_area = Rect::new(
        bookmark_row.x + label_w,
        bookmark_row.y,
        bookmark_row.width.saturating_sub(label_w),
        1,
    );
    areas.connect.bookmark = bm_area;
    let check = if dialog.bookmark { "[✓]" } else { "[ ]" };
    let bm_style = if dialog.focus == Focus::Bookmark {
        Style::default()
            .fg(ACCENT)
            .bg(SELECTED)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT).bg(TOOLBAR)
    };
    frame.render_widget(
        Paragraph::new(format!("{check} Save server to Bookmarks")).style(bm_style),
        bm_area,
    );

    // Live URI preview or error line
    if let Some(error) = &dialog.error {
        frame.render_widget(
            Paragraph::new(format!("! {error}")).style(Style::default().fg(DANGER)),
            preview_row,
        );
    } else {
        let preview = dialog.preview_uri();
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Address ", Style::default().fg(MUTED)),
                Span::styled("→ ", Style::default().fg(BORDER)),
                Span::styled(preview, Style::default().fg(ACCENT)),
            ])),
            preview_row,
        );
    }

    // Recent servers section
    if !dialog.recent.is_empty() && recent_area.height >= 2 {
        let [sep_row, heading_row, list_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(recent_area);
        frame.render_widget(
            Paragraph::new("─".repeat(usize::from(sep_row.width))).style(Style::default().fg(BORDER)),
            sep_row,
        );
        frame.render_widget(
            Paragraph::new("Recent Servers (Enter connect · Space fill · Del remove)")
                .style(Style::default().fg(if dialog.focus == Focus::Recent {
                    ACCENT
                } else {
                    MUTED
                })),
            heading_row,
        );
        if !list_area.is_empty() {
            let visible = usize::from(list_area.height);
            let start = dialog.recent_selection.saturating_add(1).saturating_sub(visible);
            areas.connect.recent_list = list_area;
            areas.connect.recent_first = start;
            let items = dialog
                .recent
                .iter()
                .enumerate()
                .skip(start)
                .take(visible)
                .map(|(index, uri)| {
                    let selected = dialog.focus == Focus::Recent && index == dialog.recent_selection;
                    let style = if selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(ACCENT)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(TEXT).bg(TOOLBAR)
                    };
                    let marker = if selected { "▸ " } else { "  " };
                    ListItem::new(format!("{marker}{uri}")).style(style)
                });
            frame.render_widget(List::new(items), list_area);
        }
    }

    // Bottom buttons
    let [cancel_btn, connect_btn] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(buttons_row);
    areas.connect.cancel_button = cancel_btn;
    areas.connect.connect_button = connect_btn;
    frame.render_widget(
        Paragraph::new("Cancel (Esc)")
            .centered()
            .style(Style::default().fg(TEXT).bg(CHIP)),
        cancel_btn,
    );
    frame.render_widget(
        Paragraph::new("Connect (Enter)")
            .centered()
            .style(
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
        connect_btn,
    );
    popup
}
