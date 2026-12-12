use std::{
    io::{self, stdout},
    time::Duration,
};

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyEventKind, MouseEventKind,
    },
    execute,
};
use ratatui::DefaultTerminal;

use crate::{
    Browser, devices, icon_font,
    view::{Areas, draw},
};

pub(crate) fn start(browser: &mut Browser) -> io::Result<()> {
    let mut terminal = ratatui::try_init()?;
    let result = execute!(
        stdout(),
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange
    )
    .and_then(|()| run(&mut terminal, browser));
    let mouse_cleanup = execute!(
        stdout(),
        DisableFocusChange,
        DisableMouseCapture,
        DisableBracketedPaste
    );
    let terminal_cleanup = ratatui::try_restore();
    result
        .and(mouse_cleanup)
        .and(terminal_cleanup)
}

fn run(terminal: &mut DefaultTerminal, browser: &mut Browser) -> io::Result<()> {
    browser.device_monitor = devices::Monitor::start().ok();
    let mut font_request = icon_font::IconFont::load_async();
    let mut font: Option<icon_font::IconFont> = None;
    let mut areas = Areas::default();
    let mut dirty = true;
    let mut geometry = None;
    loop {
        if let Ok(window) = crossterm::terminal::window_size() {
            let size = (window.columns, window.rows, window.width, window.height);
            if geometry.replace(size) != Some(size) {
                if let Some(font) = &mut font {
                    font.invalidate();
                }
                dirty = true;
            }
        }
        dirty |= browser.poll_launches();
        dirty |= browser.poll_transfer();
        dirty |= browser.poll_searches();
        dirty |= browser.poll_directories();
        dirty |= browser.poll_devices();
        dirty |= browser.poll_open_with();
        dirty |= browser.poll_plugins();
        if browser.take_terminal_reset() {
            terminal.clear()?;
            if let Some(font) = &mut font {
                font.invalidate();
            }
            dirty = true;
        }
        dirty |= browser.preview.poll();
        for tab in &mut browser.tabs {
            if let Some(shell) = &mut tab.shell {
                shell.reap_if_ended();
            }
        }
        let active_tab = &browser.tabs[browser.active];
        if active_tab.shell_visible
            && let Some(shell) = &active_tab.shell
        {
            dirty |= shell.take_changed();
            if shell.ended() {
                browser.shell_focused = false;
            }
        }
        if let Some(request) = &font_request {
            match request.try_recv() {
                Ok(loaded) => {
                    font = loaded;
                    font_request = None;
                    dirty = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => font_request = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if dirty {
            if let Some(font) = &mut font {
                font.begin_frame()?;
            }
            terminal.draw(|frame| areas = draw(frame, browser, font.as_mut()))?;
            if areas.shell.is_empty() {
                browser.shell_focused = false;
            }
            if let Some(font) = &mut font {
                font.finish_frame()?;
            }
            dirty = false;
        }
        let busy = browser.tabs.iter().any(|tab| {
            tab.listing.is_some() || tab.search.as_ref().is_some_and(|search| search.running())
        }) || browser.transfer.is_some()
            || !browser.plugin_tasks.is_empty()
            || browser.has_recent_launch()
            || font_request.is_some()
            || browser.preview.pending()
            || browser.device_busy
            || browser
                .open_with
                .as_ref()
                .is_some_and(|picker| picker.names.is_empty() || picker.launching)
            || (browser.tabs[browser.active].shell_visible
                && browser.tabs[browser.active]
                    .shell
                    .as_ref()
                    .is_some_and(|shell| !shell.ended()));
        let timeout = if busy { 40 } else { 250 };
        if !event::poll(Duration::from_millis(timeout))? {
            continue;
        }
        let result = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => browser.key(key),
            Event::Mouse(mouse)
                if !matches!(mouse.kind, MouseEventKind::Up(_) | MouseEventKind::Drag(_)) =>
            {
                browser.mouse(mouse, &areas)
            }
            Event::Paste(text) => browser.paste_text(&text).map(|()| false),
            Event::Resize(_, _) | Event::FocusGained => {
                if let Some(font) = &mut font {
                    font.invalidate();
                }
                Ok(false)
            }
            _ => continue,
        };
        dirty = true;
        match result {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => browser.status = Some(error.to_string()),
        }
    }
}
