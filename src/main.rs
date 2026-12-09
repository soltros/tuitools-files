use std::{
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
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Modifier, Style},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};
use unicode_width::UnicodeWidthStr;

struct Entry {
    name: OsString,
    directory: bool,
}

struct Tab {
    directory: PathBuf,
    entries: Vec<Entry>,
    selection: ListState,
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
            selection: ListState::default().with_selected(selected),
            back: Vec::new(),
            forward: Vec::new(),
            show_hidden,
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

struct Browser {
    tabs: Vec<Tab>,
    active: usize,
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
        self.tabs.insert(
            self.active + 1,
            Tab::new(directory, entries, self.tabs[self.active].show_hidden),
        );
        self.switch_tab(self.active + 1);
        Ok(())
    }

    fn switch_tab(&mut self, index: usize) {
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

    fn set_entries(&mut self, entries: Vec<Entry>, preferred: Option<&OsString>) {
        let selected = preferred
            .and_then(|name| entries.iter().position(|entry| &entry.name == name))
            .or_else(|| (!entries.is_empty()).then_some(0));
        self.tabs[self.active].entries = entries;
        self.tabs[self.active].selection = ListState::default().with_selected(selected);
        self.last_click = None;
        self.status = None;
    }

    fn reload(&mut self, preferred: Option<&OsString>) -> io::Result<()> {
        let entries = Self::read(
            &self.tabs[self.active].directory,
            self.tabs[self.active].show_hidden,
        )?;
        self.set_entries(entries, preferred);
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
        self.set_entries(entries, preferred.as_ref());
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
            .selection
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
            (KeyCode::Char('q') | KeyCode::Esc, KeyModifiers::NONE)
            | (KeyCode::Char('c'), KeyModifiers::CONTROL) => return Ok(true),
            (KeyCode::Char('t'), KeyModifiers::CONTROL) => self.new_tab()?,
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                if self.tabs.len() == 1 {
                    return Ok(true);
                }
                self.tabs.remove(self.active);
                self.switch_tab(self.active.min(self.tabs.len() - 1));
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
            (KeyCode::Char('h'), KeyModifiers::CONTROL) => {
                let selected = self.tabs[self.active]
                    .selection
                    .selected()
                    .map(|index| self.tabs[self.active].entries[index].name.clone());
                let entries = Self::read(
                    &self.tabs[self.active].directory,
                    !self.tabs[self.active].show_hidden,
                )?;
                self.tabs[self.active].show_hidden = !self.tabs[self.active].show_hidden;
                self.set_entries(entries, selected.as_ref());
            }
            (KeyCode::F(5), _) => {
                let selected = self.tabs[self.active]
                    .selection
                    .selected()
                    .map(|index| self.tabs[self.active].entries[index].name.clone());
                self.reload(selected.as_ref())?;
            }
            (KeyCode::Left, KeyModifiers::ALT) => self.history(true)?,
            (KeyCode::Right, KeyModifiers::ALT) => self.history(false)?,
            (KeyCode::Up, KeyModifiers::ALT) | (KeyCode::Backspace, _) => self.parent()?,
            (KeyCode::Up, _) => self.move_selection(-1),
            (KeyCode::Down, _) => self.move_selection(1),
            (KeyCode::Home, _) if !self.tabs[self.active].entries.is_empty() => {
                self.tabs[self.active].selection.select(Some(0))
            }
            (KeyCode::End, _) if !self.tabs[self.active].entries.is_empty() => {
                let tab = &mut self.tabs[self.active];
                tab.selection.select(Some(tab.entries.len() - 1));
            }
            (KeyCode::Enter, _) => self.open()?,
            _ => {}
        }
        Ok(false)
    }

    fn move_selection(&mut self, delta: isize) {
        if let Some(index) = self.tabs[self.active].selection.selected() {
            let next = index
                .saturating_add_signed(delta)
                .min(self.tabs[self.active].entries.len() - 1);
            self.tabs[self.active].selection.select(Some(next));
        }
    }

    fn mouse(&mut self, mouse: MouseEvent, areas: Areas) -> io::Result<()> {
        if self.location.is_some() {
            return Ok(());
        }

        let point = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if areas.tabs.contains(point) => {
                let index = areas.first_tab + usize::from((point.x - areas.tabs.x) / TAB_WIDTH);
                if index < self.tabs.len() && index < areas.first_tab + visible_tabs(areas.tabs) {
                    self.switch_tab(index);
                }
            }
            MouseEventKind::Down(MouseButton::Left) if areas.location.contains(point) => {
                self.edit_location()
            }
            MouseEventKind::Down(MouseButton::Left) if areas.places.contains(point) => {
                if let Some((_, place)) = self.places.get(usize::from(point.y - areas.places.y)) {
                    self.navigate(place.clone())?;
                }
            }
            MouseEventKind::Down(MouseButton::Left) if areas.files.contains(point) => {
                let index = self.tabs[self.active].selection.offset()
                    + usize::from(point.y - areas.files.y);
                if index < self.tabs[self.active].entries.len() {
                    self.tabs[self.active].selection.select(Some(index));
                    let double_click = self.last_click.take().is_some_and(|(previous, time)| {
                        previous == index && time.elapsed() <= Duration::from_millis(450)
                    });
                    if double_click {
                        self.open()?;
                    } else {
                        self.last_click = Some((index, Instant::now()));
                    }
                }
            }
            MouseEventKind::ScrollDown if areas.tabs.contains(point) => {
                self.switch_tab((self.active + 1).min(self.tabs.len() - 1));
            }
            MouseEventKind::ScrollUp if areas.tabs.contains(point) => {
                self.switch_tab(self.active.saturating_sub(1));
            }
            MouseEventKind::ScrollDown if areas.files.contains(point) => {
                self.last_click = None;
                self.move_selection(3);
            }
            MouseEventKind::ScrollUp if areas.files.contains(point) => {
                self.last_click = None;
                self.move_selection(-3);
            }
            _ => {}
        }
        Ok(())
    }
}

const TAB_WIDTH: u16 = 20;

fn visible_tabs(area: Rect) -> usize {
    usize::from(area.width / TAB_WIDTH).max(1)
}

#[derive(Clone, Copy, Default)]
struct Areas {
    location: Rect,
    tabs: Rect,
    first_tab: usize,
    places: Rect,
    files: Rect,
}

fn draw(frame: &mut Frame, browser: &mut Browser) -> Areas {
    let [location, tabs, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::from(
            browser.tabs.len() > 1 && frame.area().height >= 5,
        )),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let [sidebar, file_area] = Layout::horizontal([
        Constraint::Length(if body.width >= 56 { 19 } else { 0 }),
        Constraint::Min(0),
    ])
    .areas(body);

    if let Some(input) = &browser.location {
        let input = input.replace(char::is_control, "�");
        let width = u16::try_from(input.width()).unwrap_or(u16::MAX);
        let offset = width.saturating_sub(location.width.saturating_sub(1));
        frame.render_widget(Paragraph::new(input).scroll((0, offset)), location);
        if location.width > 0 && location.height > 0 {
            frame.set_cursor_position((location.x + width - offset, location.y));
        }
    } else {
        let path = browser.tabs[browser.active]
            .directory
            .to_string_lossy()
            .replace(char::is_control, "�");
        frame.render_widget(
            Paragraph::new(path).style(Style::default().add_modifier(Modifier::BOLD)),
            location,
        );
    }

    let places_block = Block::bordered().title("Places");
    let files_block = Block::bordered().title("Files");
    let visible = visible_tabs(tabs);
    let first_tab = browser.active.saturating_add(1).saturating_sub(visible);
    if tabs.height > 0 {
        for (slot, tab) in browser
            .tabs
            .iter()
            .skip(first_tab)
            .take(visible)
            .enumerate()
        {
            let x = tabs.x + slot as u16 * TAB_WIDTH;
            let area = Rect::new(x, tabs.y, TAB_WIDTH.min(tabs.right() - x), 1);
            let style = if first_tab + slot == browser.active {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(format!(" {} ", tab.title())).style(style),
                area,
            );
        }
    }
    let areas = Areas {
        tabs,
        first_tab,
        location,
        places: places_block.inner(sidebar),
        files: files_block.inner(file_area),
    };
    if sidebar.width > 0 {
        frame.render_widget(
            List::new(browser.places.iter().map(|(name, _)| *name)).block(places_block),
            sidebar,
        );
    }

    let tab = &mut browser.tabs[browser.active];
    if tab.entries.is_empty() {
        frame.render_widget(Paragraph::new("Empty folder").block(files_block), file_area);
    } else {
        let items = tab.entries.iter().map(|entry| {
            let mut label = entry.name.to_string_lossy().replace(char::is_control, "�");
            if entry.directory {
                label.push('/');
            }
            ListItem::new(label)
        });
        frame.render_stateful_widget(
            List::new(items)
                .block(files_block)
                .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
            file_area,
            &mut tab.selection,
        );
    }

    let help = if browser.location.is_some() {
        "Enter Go   Esc Cancel   Ctrl+U Clear"
    } else {
        "Enter Open   Alt+↑ Parent   Ctrl+L Location   Ctrl+T New tab   Q Quit"
    };
    frame.render_widget(
        Paragraph::new(browser.status.as_deref().unwrap_or(help)),
        footer,
    );
    areas
}

fn run(terminal: &mut DefaultTerminal, browser: &mut Browser) -> io::Result<()> {
    loop {
        browser.poll_launches();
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
