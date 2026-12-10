use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Position;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Menu {
    File,
    Edit,
    View,
    Go,
    Bookmarks,
    Help,
    Shortcuts,
    Context(Context),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    LocalItem,
    RemoteItem,
    TrashedItem,
    LocalFolder,
    RemoteFolder,
    TrashFolder,
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Key(KeyCode, KeyModifiers),
    Home,
    Network,
    ConnectServer,
    Trash,
    Shortcuts,
    Text,
    ShowInfo,
    OpenWith,
    NewFile,
}

pub(crate) struct Item {
    pub label: &'static str,
    pub shortcut: &'static str,
    pub command: Command,
}

const CTRL: KeyModifiers = KeyModifiers::CONTROL;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const ALT: KeyModifiers = KeyModifiers::ALT;
const NONE: KeyModifiers = KeyModifiers::NONE;

const fn key(
    label: &'static str,
    shortcut: &'static str,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Item {
    Item {
        label,
        shortcut,
        command: Command::Key(code, modifiers),
    }
}

const fn item(label: &'static str, shortcut: &'static str, command: Command) -> Item {
    Item {
        label,
        shortcut,
        command,
    }
}

pub(crate) const BAR: [(Menu, &str); 6] = [
    (Menu::File, "File"),
    (Menu::Edit, "Edit"),
    (Menu::View, "View"),
    (Menu::Go, "Go"),
    (Menu::Bookmarks, "Bookmarks"),
    (Menu::Help, "Help"),
];

use KeyCode::{Char, Delete, Enter, F, Left, Right, Up};

const FILE_ITEMS: &[Item] = &[
    key("Open", "Enter", Enter, NONE),
    key("New tab", "Ctrl+T", Char('t'), CTRL),
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    item("Open With…", "", Command::OpenWith),
    key("Close tab", "Ctrl+W", Char('w'), CTRL),
    key("Quit", "Q", Char('q'), NONE),
];

const EDIT_ITEMS: &[Item] = &[
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    key("Select all", "Ctrl+A", Char('a'), CTRL),
    key("Select by Pattern…", "Ctrl+S", Char('s'), CTRL),
    key("Rename", "F2", F(2), NONE),
    key("Move to Trash", "Delete", Delete, NONE),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    key("Restore from Trash", "R", Char('r'), NONE),
];

const VIEW_ITEMS: &[Item] = &[
    key("Icons", "Alt+1", Char('1'), ALT),
    key("Details", "Alt+2", Char('2'), ALT),
    key("Toggle Info", "F9", F(9), NONE),
    key("Toggle Split", "F3", F(3), NONE),
    key("Toggle Terminal", "F4", F(4), NONE),
    key("Show or hide hidden files", "Ctrl+H", Char('h'), CTRL),
    key("Refresh", "F5", F(5), NONE),
];

const GO_ITEMS: &[Item] = &[
    key("Back", "Alt+Left", Left, ALT),
    key("Forward", "Alt+Right", Right, ALT),
    key("Up", "Alt+Up", Up, ALT),
    item("Home", "", Command::Home),
    key("Open location", "Ctrl+L", Char('l'), CTRL),
    key("Search files", "Ctrl+F", Char('f'), CTRL),
    item("Trash", "", Command::Trash),
    item("Browse Network", "", Command::Network),
    item("Connect to Server…", "", Command::ConnectServer),
];

const BOOKMARKS_ITEMS: &[Item] = &[
    key("Add current folder", "Ctrl+D", Char('d'), CTRL),
    key("Remove current bookmark", "Alt+D", Char('d'), ALT),
];

const HELP_ITEMS: &[Item] = &[item("Keyboard shortcuts", "", Command::Shortcuts)];

const SHORTCUTS_ITEMS: &[Item] = &[
    item("Open menu bar", "F10", Command::Text),
    item("Extend selection", "Shift+Arrow", Command::Text),
    item("Switch tabs", "Ctrl+PgUp/Dn", Command::Text),
    item("Switch terminal focus", "F6", Command::Text),
    item("Dismiss menu", "Esc", Command::Text),
];

const LOCAL_ITEM: &[Item] = &[
    key("Open", "Enter", Enter, NONE),
    item("Open With…", "", Command::OpenWith),
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    key("Rename", "F2", F(2), NONE),
    key("Move to Trash", "Delete", Delete, NONE),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    item("Show Info", "", Command::ShowInfo),
];

const REMOTE_ITEM: &[Item] = &[
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    key("Rename", "F2", F(2), NONE),
    key("Open", "Enter", Enter, NONE),
    item("Open With…", "", Command::OpenWith),
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    item("Show Info", "", Command::ShowInfo),
];

const TRASHED_ITEM: &[Item] = &[
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    key("Restore", "R", Char('r'), NONE),
    key("Empty Trash…", "E", Char('e'), NONE),
    item("Show Info", "", Command::ShowInfo),
];

const LOCAL_FOLDER: &[Item] = &[
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    key("Search files", "Ctrl+F", Char('f'), CTRL),
    key("Refresh", "F5", F(5), NONE),
];

const REMOTE_FOLDER: &[Item] = &[
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    key("Refresh", "F5", F(5), NONE),
];

const TRASH_FOLDER: &[Item] = &[
    key("Empty Trash…", "E", Char('e'), NONE),
    key("Refresh", "F5", F(5), NONE),
];

impl Menu {
    pub(crate) fn from_letter(ch: char) -> Option<Self> {
        match ch {
            'f' => Some(Self::File),
            'v' => Some(Self::View),
            'g' => Some(Self::Go),
            'b' => Some(Self::Bookmarks),
            'h' => Some(Self::Help),
            _ => None,
        }
    }

    pub(crate) fn neighbor(self, delta: isize) -> Self {
        let index = BAR
            .iter()
            .position(|(menu, _)| *menu == self)
            .unwrap_or(BAR.len() - 1);
        BAR[(index as isize + delta).rem_euclid(BAR.len() as isize) as usize].0
    }

    pub(crate) fn items(self) -> &'static [Item] {
        match self {
            Self::File => FILE_ITEMS,
            Self::Edit => EDIT_ITEMS,
            Self::View => VIEW_ITEMS,
            Self::Go => GO_ITEMS,
            Self::Bookmarks => BOOKMARKS_ITEMS,
            Self::Help => HELP_ITEMS,
            Self::Shortcuts => SHORTCUTS_ITEMS,
            Self::Context(context) => match context {
                Context::LocalItem => LOCAL_ITEM,
                Context::RemoteItem => REMOTE_ITEM,
                Context::TrashedItem => TRASHED_ITEM,
                Context::LocalFolder => LOCAL_FOLDER,
                Context::RemoteFolder => REMOTE_FOLDER,
                Context::TrashFolder => TRASH_FOLDER,
            },
        }
    }
}

pub(crate) struct Open {
    pub menu: Menu,
    pub selection: usize,
    pub anchor: Option<Position>,
}

impl Open {
    pub(crate) fn new(menu: Menu) -> Self {
        Self {
            menu,
            selection: 0,
            anchor: None,
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Option<Command> {
        match key.code {
            KeyCode::Left if !matches!(self.menu, Menu::Context(_)) => {
                *self = Self::new(self.menu.neighbor(-1))
            }
            KeyCode::Right if !matches!(self.menu, Menu::Context(_)) => {
                *self = Self::new(self.menu.neighbor(1))
            }
            KeyCode::Up => self.selection = self.selection.saturating_sub(1),
            KeyCode::Down => self.selection = (self.selection + 1).min(self.menu.items().len() - 1),
            KeyCode::Home => self.selection = 0,
            KeyCode::End => self.selection = self.menu.items().len() - 1,
            KeyCode::Enter => {
                return self
                    .menu
                    .items()
                    .get(self.selection)
                    .map(|item| item.command);
            }
            _ => {}
        }
        None
    }
}
