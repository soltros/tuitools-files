use std::{
    collections::{BTreeSet, HashMap},
    env,
    ffi::OsString,
    fs,
    io::{self, stdout},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
};
use ratatui::{
    DefaultTerminal,
    layout::{Position, Rect},
    widgets::ListState,
};

struct Entry {
    name: OsString,
    directory: bool,
    metadata: Option<fs::Metadata>,
}

struct Tab {
    directory: PathBuf,
    entries: Vec<Entry>,
    cursor: ListState,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    icons: bool,
    tile_columns: usize,
    tile_offset: usize,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    show_hidden: bool,
}

impl Tab {
    fn new(directory: PathBuf, entries: Vec<Entry>, show_hidden: bool) -> Self {
        let selected = (!entries.is_empty()).then_some(0);
        Self {
            directory,
            entries,
            cursor: ListState::default().with_selected(selected),
            selected: selected.into_iter().collect(),
            anchor: selected,
            icons: false,
            tile_columns: 1,
            tile_offset: 0,
            back: Vec::new(),
            forward: Vec::new(),
            show_hidden,
        }
    }

    fn select(&mut self, index: usize, modifiers: KeyModifiers) {
        let previous = self.cursor.selected();
        self.cursor.select(Some(index));
        if modifiers.contains(KeyModifiers::SHIFT) {
            let anchor = *self.anchor.get_or_insert(previous.unwrap_or(index));
            self.selected = (anchor.min(index)..=anchor.max(index)).collect();
        } else if modifiers.contains(KeyModifiers::CONTROL) {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
            self.anchor = Some(index);
        } else {
            self.selected.clear();
            self.selected.insert(index);
            self.anchor = Some(index);
        }
    }

    fn move_cursor(&mut self, delta: isize, modifiers: KeyModifiers) {
        if let Some(index) = self.cursor.selected() {
            let next = index
                .saturating_add_signed(delta)
                .min(self.entries.len() - 1);
            if modifiers == KeyModifiers::CONTROL {
                self.cursor.select(Some(next));
            } else {
                self.select(next, modifiers);
            }
        }
    }

    fn title(&self) -> String {
        self.directory
            .file_name()
            .unwrap_or(self.directory.as_os_str())
            .to_string_lossy()
            .replace(char::is_control, "�")
    }
}

struct Split {
    other: usize,
    active_left: bool,
}

struct Browser {
    tabs: Vec<Tab>,
    active: usize,
    split: Option<Split>,
    show_info: bool,
    preview: view::Preview,
    clipboard: Option<Clipboard>,
    transfer: Option<Transfer>,
    places: Vec<(&'static str, PathBuf)>,
    location: Option<String>,
    status: Option<String>,
    children: Vec<Child>,
    last_click: Option<(usize, Instant)>,
}

impl Browser {
    fn new(directory: PathBuf) -> io::Result<Self> {
        let mut places = vec![("File System", PathBuf::from("/"))];
        if let Some(home) = env::home_dir() {
            places.insert(0, ("Home", home.clone()));
            for name in [
                "Desktop",
                "Documents",
                "Downloads",
                "Music",
                "Pictures",
                "Videos",
            ] {
                let path = home.join(name);
                if path.is_dir() {
                    places.push((name, path));
                }
            }
        }
        let directory = directory.canonicalize()?;
        let entries = Self::read(&directory, false)?;
        Ok(Self {
            tabs: vec![Tab::new(directory, entries, false)],
            active: 0,
            split: None,
            show_info: false,
            preview: view::Preview::default(),
            clipboard: None,
            transfer: None,
            places,
            location: None,
            status: None,
            children: Vec::new(),
            last_click: None,
        })
    }

    fn new_tab(&mut self) -> io::Result<()> {
        let directory = self.tabs[self.active].directory.clone();
        let entries = Self::read(&directory, self.tabs[self.active].show_hidden)?;
        self.tabs.push(Tab::new(
            directory,
            entries,
            self.tabs[self.active].show_hidden,
        ));
        self.switch_tab(self.tabs.len() - 1);
        Ok(())
    }

    fn toggle_split(&mut self) -> io::Result<()> {
        if self.split.take().is_none() {
            let other = if self.tabs.len() > 1 {
                if self.active == 0 { 1 } else { self.active - 1 }
            } else {
                let tab = &self.tabs[self.active];
                let entries = Self::read(&tab.directory, tab.show_hidden)?;
                self.tabs
                    .push(Tab::new(tab.directory.clone(), entries, tab.show_hidden));
                1
            };
            self.split = Some(Split {
                other,
                active_left: true,
            });
        }
        Ok(())
    }

    fn switch_tab(&mut self, index: usize) {
        if let Some(split) = &mut self.split
            && index == split.other
        {
            split.other = self.active;
            split.active_left = !split.active_left;
        }
        self.active = index;
        self.status = None;
        self.last_click = None;
    }

    fn read(directory: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(directory)? {
            let item = item?;
            let name = item.file_name();
            if show_hidden || !name.as_encoded_bytes().starts_with(b".") {
                entries.push(Entry {
                    name,
                    directory: item.path().is_dir(),
                    metadata: fs::symlink_metadata(item.path()).ok(),
                });
            }
        }
        entries.sort_by(|left, right| {
            right
                .directory
                .cmp(&left.directory)
                .then_with(|| left.name.cmp(&right.name))
        });
        Ok(entries)
    }

    fn replace_listing(&mut self, entries: Vec<Entry>, preferred: Option<&OsString>) {
        let cursor = preferred
            .and_then(|name| entries.iter().position(|entry| &entry.name == name))
            .or_else(|| (!entries.is_empty()).then_some(0));
        let tab = &mut self.tabs[self.active];
        tab.entries = entries;
        tab.cursor = ListState::default().with_selected(cursor);
        tab.selected = cursor.into_iter().collect();
        tab.anchor = cursor;
        tab.tile_offset = 0;
        self.last_click = None;
        self.status = None;
    }

    fn refresh_tab(tab: &mut Tab, show_hidden: bool) -> io::Result<()> {
        let entries = Self::read(&tab.directory, show_hidden)?;
        let lookup: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (&entry.name, index))
            .collect();
        let remap = |index: usize| lookup.get(&tab.entries[index].name).copied();
        let cursor = tab
            .cursor
            .selected()
            .and_then(remap)
            .or_else(|| (!entries.is_empty()).then_some(0));
        let anchor = tab.anchor.and_then(remap).or(cursor);
        let selected = tab.selected.iter().copied().filter_map(remap).collect();
        tab.entries = entries;
        tab.cursor.select(cursor);
        tab.selected = selected;
        tab.anchor = anchor;
        tab.show_hidden = show_hidden;
        Ok(())
    }

    fn refresh_listing(&mut self, show_hidden: bool) -> io::Result<()> {
        Self::refresh_tab(&mut self.tabs[self.active], show_hidden)?;
        self.last_click = None;
        self.status = None;
        Ok(())
    }

    fn load(&mut self, directory: PathBuf) -> io::Result<PathBuf> {
        let entries = Self::read(&directory, self.tabs[self.active].show_hidden)?;
        let previous = std::mem::replace(&mut self.tabs[self.active].directory, directory);
        let preferred = previous
            .strip_prefix(&self.tabs[self.active].directory)
            .ok()
            .and_then(|relative| relative.components().next())
            .map(|component| component.as_os_str().to_os_string());
        self.replace_listing(entries, preferred.as_ref());
        Ok(previous)
    }

    fn navigate(&mut self, directory: PathBuf) -> io::Result<()> {
        if directory != self.tabs[self.active].directory {
            let previous = self.load(directory)?;
            self.tabs[self.active].back.push(previous);
            self.tabs[self.active].forward.clear();
        }
        Ok(())
    }

    fn history(&mut self, backwards: bool) -> io::Result<()> {
        let history = if backwards {
            &self.tabs[self.active].back
        } else {
            &self.tabs[self.active].forward
        };
        if let Some(directory) = history.last().cloned() {
            let previous = self.load(directory)?;
            if backwards {
                self.tabs[self.active].back.pop();
                self.tabs[self.active].forward.push(previous);
            } else {
                self.tabs[self.active].forward.pop();
                self.tabs[self.active].back.push(previous);
            }
        }
        Ok(())
    }

    fn parent(&mut self) -> io::Result<()> {
        if let Some(parent) = self.tabs[self.active].directory.parent() {
            self.navigate(parent.to_path_buf())?;
        }
        Ok(())
    }

    fn open(&mut self) -> io::Result<()> {
        if let Some(entry) = self.tabs[self.active]
            .cursor
            .selected()
            .and_then(|index| self.tabs[self.active].entries.get(index))
        {
            let path = self.tabs[self.active].directory.join(&entry.name);
            if entry.directory {
                self.navigate(path)?;
            } else {
                let child = Command::new("xdg-open")
                    .arg(&path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                self.children.push(child);
            }
        }
        Ok(())
    }

    fn poll_launches(&mut self) {
        self.children.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(exit)) if exit.success() => false,
            Ok(Some(exit)) => {
                self.status = Some(format!("Open failed ({exit})"));
                false
            }
            Err(error) => {
                self.status = Some(error.to_string());
                false
            }
        });
    }

    fn edit_location(&mut self) {
        self.location = Some(
            self.tabs[self.active]
                .directory
                .to_string_lossy()
                .into_owned(),
        );
        self.status = None;
    }

    fn queue_selection(&mut self, mode: Mode) {
        if self.transfer.is_some() {
            return;
        }
        let tab = &self.tabs[self.active];
        let paths: Vec<_> = tab
            .selected
            .iter()
            .map(|&index| tab.directory.join(&tab.entries[index].name))
            .collect();
        if paths.is_empty() {
            self.status = Some("Select at least one item first".into());
            return;
        }
        let verb = if mode == Mode::Move { "cut" } else { "copied" };
        self.status = Some(format!(
            "{} {verb} to clipboard · Ctrl+V to paste",
            paths.len()
        ));
        self.clipboard = Some(Clipboard { paths, mode });
    }

    fn paste(&mut self) -> io::Result<()> {
        if self.transfer.is_some() {
            return Ok(());
        }
        if let Some(clipboard) = &self.clipboard {
            self.transfer = Some(Transfer::start(
                clipboard,
                self.tabs[self.active].directory.clone(),
            )?);
            self.status = None;
        } else {
            self.status = Some("The file clipboard is empty".into());
        }
        Ok(())
    }

    fn poll_transfer(&mut self) {
        if let (Some(transfer), Some(clipboard)) = (&mut self.transfer, &mut self.clipboard)
            && let Some(status) = transfer.poll(clipboard)
        {
            self.transfer = None;
            if clipboard.paths.is_empty() {
                self.clipboard = None;
            }
            for tab in &mut self.tabs {
                let _ = Self::refresh_tab(tab, tab.show_hidden);
            }
            self.last_click = None;
            self.status = Some(status);
        }
    }

    fn key(&mut self, key: KeyEvent) -> io::Result<bool> {
        if let Some(location) = &mut self.location {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => self.location = None,
                (KeyCode::Enter, _) => {
                    let path = self.tabs[self.active].directory.join(Path::new(location));
                    self.navigate(path.canonicalize()?)?;
                    self.location = None;
                }
                (KeyCode::Backspace, _) => {
                    location.pop();
                }
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => location.clear(),
                (KeyCode::Char(character), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                    location.push(character)
                }
                _ => {}
            }
            return Ok(false);
        }

        self.last_click = None;
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) if self.transfer.is_some() => {
                if let Some(transfer) = &self.transfer {
                    transfer.cancel();
                }
            }
            (KeyCode::Char('q') | KeyCode::Esc, KeyModifiers::NONE) => {
                return Ok(self.transfer.is_none());
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Copy),
            (KeyCode::Char('x'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Move),
            (KeyCode::Char('v'), KeyModifiers::CONTROL) => self.paste()?,
            (KeyCode::Char('1'), KeyModifiers::ALT) => self.tabs[self.active].icons = true,
            (KeyCode::Char('2'), KeyModifiers::ALT) => self.tabs[self.active].icons = false,
            (KeyCode::F(3), _) => self.toggle_split()?,
            (KeyCode::F(9), _) => self.show_info = !self.show_info,
            (KeyCode::Tab, KeyModifiers::NONE) if self.split.is_some() => {
                if let Some(split) = &self.split {
                    self.switch_tab(split.other);
                }
            }
            (KeyCode::Char('t'), KeyModifiers::CONTROL) => self.new_tab()?,
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                if self.tabs.len() == 1 {
                    return Ok(self.transfer.is_none());
                }
                let next = self
                    .split
                    .take()
                    .map_or(self.active.min(self.tabs.len() - 2), |split| {
                        split.other - usize::from(split.other > self.active)
                    });
                self.tabs.remove(self.active);
                self.switch_tab(next);
            }
            (KeyCode::Tab | KeyCode::PageDown, KeyModifiers::CONTROL) => {
                self.switch_tab((self.active + 1) % self.tabs.len());
            }
            (KeyCode::BackTab, modifiers) if modifiers.contains(KeyModifiers::CONTROL) => {
                self.switch_tab(self.active.checked_sub(1).unwrap_or(self.tabs.len() - 1));
            }
            (KeyCode::PageUp, KeyModifiers::CONTROL) => {
                self.switch_tab(self.active.checked_sub(1).unwrap_or(self.tabs.len() - 1));
            }
            (KeyCode::Char('l'), KeyModifiers::CONTROL) => self.edit_location(),
            (KeyCode::Char('a'), KeyModifiers::CONTROL) => {
                let tab = &mut self.tabs[self.active];
                tab.selected = (0..tab.entries.len()).collect();
            }
            (KeyCode::Char(' '), KeyModifiers::CONTROL) => {
                let tab = &mut self.tabs[self.active];
                if let Some(index) = tab.cursor.selected() {
                    tab.select(index, KeyModifiers::CONTROL);
                }
            }
            (KeyCode::Char('h'), KeyModifiers::CONTROL) => {
                self.refresh_listing(!self.tabs[self.active].show_hidden)?;
            }
            (KeyCode::F(5), _) => self.refresh_listing(self.tabs[self.active].show_hidden)?,
            (KeyCode::Left, KeyModifiers::ALT) => self.history(true)?,
            (KeyCode::Right, KeyModifiers::ALT) => self.history(false)?,
            (KeyCode::Up, KeyModifiers::ALT) | (KeyCode::Backspace, _) => self.parent()?,
            (KeyCode::Up | KeyCode::Down, modifiers) => {
                let tab = &mut self.tabs[self.active];
                let step = if tab.icons {
                    tab.tile_columns as isize
                } else {
                    1
                };
                tab.move_cursor(
                    if key.code == KeyCode::Up { -step } else { step },
                    modifiers,
                );
            }
            (KeyCode::Left | KeyCode::Right, modifiers) if self.tabs[self.active].icons => {
                self.tabs[self.active]
                    .move_cursor(if key.code == KeyCode::Left { -1 } else { 1 }, modifiers);
            }
            (KeyCode::Home, modifiers) if !self.tabs[self.active].entries.is_empty() => {
                self.tabs[self.active].select(0, modifiers)
            }
            (KeyCode::End, modifiers) if !self.tabs[self.active].entries.is_empty() => {
                let tab = &mut self.tabs[self.active];
                tab.select(tab.entries.len() - 1, modifiers);
            }
            (KeyCode::Enter, _) => self.open()?,
            _ => {}
        }
        Ok(false)
    }

    fn mouse(&mut self, mouse: MouseEvent, areas: Areas) -> io::Result<()> {
        if self.location.is_some() {
            return Ok(());
        }

        let point = Position::new(mouse.column, mouse.row);
        let pane = areas
            .panes
            .iter()
            .flatten()
            .find(|pane| pane.outer.contains(point))
            .copied();
        if let Some(pane) = pane
            && pane.tab != self.active
            && matches!(
                mouse.kind,
                MouseEventKind::Down(MouseButton::Left)
                    | MouseEventKind::ScrollDown
                    | MouseEventKind::ScrollUp
            )
        {
            self.switch_tab(pane.tab);
        }
        let files = pane.map_or(Rect::default(), |pane| pane.rows);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if areas.tabs.contains(point) => {
                let index = areas.first_tab + usize::from((point.x - areas.tabs.x) / TAB_WIDTH);
                if index < self.tabs.len() && index < areas.first_tab + visible_tabs(areas.tabs) {
                    self.switch_tab(index);
                }
            }
            MouseEventKind::Down(MouseButton::Left) if areas.info_button.contains(point) => {
                self.show_info = !self.show_info;
            }
            MouseEventKind::Down(MouseButton::Left) if areas.view_button.contains(point) => {
                let tab = &mut self.tabs[self.active];
                tab.icons = !tab.icons;
            }
            MouseEventKind::Down(MouseButton::Left) if areas.split_button.contains(point) => {
                self.toggle_split()?;
            }
            MouseEventKind::Down(MouseButton::Left) if areas.location.contains(point) => {
                match point.x - areas.location.x {
                    0..=8 if areas.toolbar => self.history(true)?,
                    9..=19 if areas.toolbar => self.history(false)?,
                    20..=25 if areas.toolbar => self.parent()?,
                    26..=33 if areas.toolbar => {
                        if let Some(home) = env::home_dir() {
                            self.navigate(home)?;
                        }
                    }
                    _ => self.edit_location(),
                }
            }
            MouseEventKind::Down(MouseButton::Left) if areas.places.contains(point) => {
                if let Some((_, place)) = self.places.get(usize::from(point.y - areas.places.y)) {
                    self.navigate(place.clone())?;
                }
            }
            MouseEventKind::Down(MouseButton::Left) if files.contains(point) => {
                let tab = &self.tabs[self.active];
                let row = usize::from(point.y - files.y);
                let index = if tab.icons {
                    let column = usize::from(point.x - files.x) / view::tile_width(files);
                    if column >= tab.tile_columns
                        || row / view::TILE_HEIGHT >= view::tile_rows(files)
                    {
                        return Ok(());
                    }
                    (tab.tile_offset + row / view::TILE_HEIGHT) * tab.tile_columns + column
                } else {
                    tab.cursor.offset() + row
                };
                if index < self.tabs[self.active].entries.len() {
                    self.tabs[self.active].select(index, mouse.modifiers);
                    let double_click = self.last_click.take().is_some_and(|(previous, time)| {
                        mouse.modifiers.is_empty()
                            && previous == index
                            && time.elapsed() <= Duration::from_millis(450)
                    });
                    if mouse.modifiers.is_empty() {
                        if double_click || !self.tabs[self.active].entries[index].directory {
                            self.open()?;
                        } else {
                            self.last_click = Some((index, Instant::now()));
                        }
                    }
                }
            }
            MouseEventKind::ScrollDown if areas.tabs.contains(point) => {
                self.switch_tab((self.active + 1).min(self.tabs.len() - 1));
            }
            MouseEventKind::ScrollUp if areas.tabs.contains(point) => {
                self.switch_tab(self.active.saturating_sub(1));
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if files.contains(point) => {
                self.last_click = None;
                let tab = &mut self.tabs[self.active];
                let step = if tab.icons {
                    tab.tile_columns as isize
                } else {
                    3
                };
                tab.move_cursor(
                    if mouse.kind == MouseEventKind::ScrollUp {
                        -step
                    } else {
                        step
                    },
                    KeyModifiers::CONTROL,
                );
            }
            _ => {}
        }
        Ok(())
    }
}

mod transfer;
mod view;
use transfer::{Clipboard, Mode, Transfer};
use view::{Areas, TAB_WIDTH, draw, visible_tabs};

fn run(terminal: &mut DefaultTerminal, browser: &mut Browser) -> io::Result<()> {
    loop {
        browser.poll_launches();
        browser.poll_transfer();
        let mut areas = Areas::default();
        terminal.draw(|frame| areas = draw(frame, browser))?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let result = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => browser.key(key),
            Event::Mouse(mouse) => browser.mouse(mouse, areas).map(|()| false),
            _ => continue,
        };
        match result {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => browser.status = Some(error.to_string()),
        }
    }
}

fn main() -> io::Result<()> {
    let mut arguments = env::args_os().skip(1);
    let directory = match arguments.next() {
        Some(argument) if argument == "--help" || argument == "-h" => {
            println!("Usage: tuitools-files [DIRECTORY]");
            return Ok(());
        }
        Some(argument) => PathBuf::from(argument),
        None => env::current_dir()?,
    };
    if arguments.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: tuitools-files [DIRECTORY]",
        ));
    }
    let mut browser = Browser::new(directory)?;
    let mut terminal = ratatui::try_init()?;
    let result =
        execute!(stdout(), EnableMouseCapture).and_then(|()| run(&mut terminal, &mut browser));
    let mouse_cleanup = execute!(stdout(), DisableMouseCapture);
    let terminal_cleanup = ratatui::try_restore();
    result.and(mouse_cleanup).and(terminal_cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_selection_keeps_its_anchor_when_reversed() {
        let mut tab = test_tab();
        tab.select(2, KeyModifiers::NONE);
        tab.move_cursor(2, KeyModifiers::SHIFT);
        assert_eq!(tab.selected, BTreeSet::from([2, 3, 4]));
        tab.move_cursor(-3, KeyModifiers::SHIFT);
        assert_eq!(tab.selected, BTreeSet::from([1, 2]));
    }

    #[test]
    fn cursor_and_discontiguous_selection_can_move_independently() {
        let mut tab = test_tab();
        tab.move_cursor(3, KeyModifiers::CONTROL);
        assert_eq!(tab.cursor.selected(), Some(3));
        assert_eq!(tab.selected, BTreeSet::from([0]));
        tab.select(3, KeyModifiers::CONTROL);
        assert_eq!(tab.selected, BTreeSet::from([0, 3]));
        tab.select(3, KeyModifiers::CONTROL);
        assert_eq!(tab.selected, BTreeSet::from([0]));
        assert_eq!(tab.cursor.selected(), Some(3));
    }

    fn test_tab() -> Tab {
        let entries = (0..5)
            .map(|index| Entry {
                name: index.to_string().into(),
                directory: false,
                metadata: None,
            })
            .collect();
        Tab::new(PathBuf::from("/"), entries, false)
    }
}
