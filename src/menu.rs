use std::borrow::Cow;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Position;

use crate::sort::{SortKey, ViewMode};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Menu {
    File,
    Edit,
    View,
    Go,
    Bookmarks,
    Places,
    Plugins,
    PluginManager,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Key(KeyCode, KeyModifiers),
    Home,
    Network,
    ConnectServer,
    Trash,
    TrashSelection,
    Shortcuts,
    Text,
    Separator,
    ShowInfo,
    OpenWith,
    NewFile,
    Duplicate,
    CopyPath,
    CreateSymlink,
    ToggleExecutable,
    Compress,
    Extract,
    OpenTerminalHere,
    BulkRename,
    Undo,
    InvertSelection,
    CopyToOtherPane,
    MoveToOtherPane,
    SetView(ViewMode),
    IconZoomIn,
    IconZoomOut,
    IconZoomReset,
    SetDefaultView(ViewMode),
    ToggleDefaultIcons,
    ToggleDefaultInfo,
    ToggleMenuBar,
    OpenBookmark(usize),
    GoToPlace(usize),
    ToggleIcons,
    SortBy(SortKey),
    ToggleSortOrder,
    ToggleDirsFirst,
    StartFilter,
    Plugin(usize),
    ReloadPlugins,
    ManagePlugins,
    TogglePlugin(usize),
}

#[derive(Clone)]
pub(crate) struct Item {
    pub label: Cow<'static, str>,
    pub shortcut: Cow<'static, str>,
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
        label: Cow::Borrowed(label),
        shortcut: Cow::Borrowed(shortcut),
        command: Command::Key(code, modifiers),
    }
}

const fn item(label: &'static str, shortcut: &'static str, command: Command) -> Item {
    Item {
        label: Cow::Borrowed(label),
        shortcut: Cow::Borrowed(shortcut),
        command,
    }
}

fn item_owned(label: &str, command: Command) -> Item {
    Item {
        label: Cow::Owned(label.to_owned()),
        shortcut: Cow::Borrowed(""),
        command,
    }
}

const fn sep() -> Item {
    Item {
        label: Cow::Borrowed(""),
        shortcut: Cow::Borrowed(""),
        command: Command::Separator,
    }
}

pub(crate) const BAR: [(Menu, &str); 8] = [
    (Menu::File, "File"),
    (Menu::Edit, "Edit"),
    (Menu::View, "View"),
    (Menu::Go, "Go"),
    (Menu::Bookmarks, "Bookmarks"),
    (Menu::Places, "Places"),
    (Menu::Plugins, "Plugins"),
    (Menu::Help, "Help"),
];

use KeyCode::{Char, Delete, Enter, F, Left, Right, Up};

const FILE_ITEMS: &[Item] = &[
    key("Open", "Enter", Enter, NONE),
    key("New tab", "Ctrl+T", Char('t'), CTRL),
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    item("Open With…", "", Command::OpenWith),
    item("Open in Terminal", "", Command::OpenTerminalHere),
    sep(),
    item("Compress to .tar.gz…", "", Command::Compress),
    item("Extract archive here", "", Command::Extract),
    sep(),
    key("Close tab", "Ctrl+W", Char('w'), CTRL),
    key("Quit", "Q", Char('q'), NONE),
];

const EDIT_ITEMS: &[Item] = &[
    item("Undo", "Ctrl+Z", Command::Undo),
    sep(),
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    item("Duplicate", "Ctrl+Shift+D", Command::Duplicate),
    item("Copy path", "Ctrl+Shift+C", Command::CopyPath),
    item("Create symlink…", "", Command::CreateSymlink),
    sep(),
    item("Copy to other pane", "F5", Command::CopyToOtherPane),
    item("Move to other pane", "F6", Command::MoveToOtherPane),
    sep(),
    key("Select all", "Ctrl+A", Char('a'), CTRL),
    item("Invert selection", "", Command::InvertSelection),
    key("Select by Pattern…", "Ctrl+S", Char('s'), CTRL),
    sep(),
    key("Rename / Bulk rename", "F2", F(2), NONE),
    item("Bulk rename…", "", Command::BulkRename),
    item("Move to Trash", "F8 / Delete", Command::TrashSelection),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    key("Restore from Trash", "R", Char('r'), NONE),
];

const VIEW_ITEMS: &[Item] = &[
    item("Hide menu bar", "Ctrl+Shift+M", Command::ToggleMenuBar),
    sep(),
    item("Icons", "Alt+1", Command::SetView(ViewMode::Icons)),
    item("Details", "Alt+2", Command::SetView(ViewMode::Details)),
    item("Compact", "Alt+3", Command::SetView(ViewMode::Compact)),
    item(
        "Plain (icon-less)",
        "Alt+4",
        Command::SetView(ViewMode::Plain),
    ),
    item(
        "Columns (Miller)",
        "Alt+5",
        Command::SetView(ViewMode::Columns),
    ),
    item("List", "Alt+6", Command::SetView(ViewMode::List)),
    item("Gallery", "Alt+7", Command::SetView(ViewMode::Gallery)),
    sep(),
    item("Zoom icons in", "Ctrl++", Command::IconZoomIn),
    item("Zoom icons out", "Ctrl+-", Command::IconZoomOut),
    item("Reset icon zoom", "Ctrl+0", Command::IconZoomReset),
    sep(),
    item(
        "Default view: Icons",
        "",
        Command::SetDefaultView(ViewMode::Icons),
    ),
    item(
        "Default view: Details",
        "",
        Command::SetDefaultView(ViewMode::Details),
    ),
    item(
        "Default view: Compact",
        "",
        Command::SetDefaultView(ViewMode::Compact),
    ),
    item(
        "Default view: Plain",
        "",
        Command::SetDefaultView(ViewMode::Plain),
    ),
    item(
        "Default view: Columns",
        "",
        Command::SetDefaultView(ViewMode::Columns),
    ),
    item(
        "Default view: List",
        "",
        Command::SetDefaultView(ViewMode::List),
    ),
    item(
        "Default view: Gallery",
        "",
        Command::SetDefaultView(ViewMode::Gallery),
    ),
    item("Default: Show icons", "", Command::ToggleDefaultIcons),
    item("Default: Show Info", "", Command::ToggleDefaultInfo),
    sep(),
    item("Show icons", "Alt+I", Command::ToggleIcons),
    key("Show hidden files", "Ctrl+H", Char('h'), CTRL),
    item("Filter current folder", "/", Command::StartFilter),
    sep(),
    item("Sort by Name", "", Command::SortBy(SortKey::Name)),
    item("Sort by Size", "", Command::SortBy(SortKey::Size)),
    item("Sort by Modified", "", Command::SortBy(SortKey::Modified)),
    item("Sort by Type", "", Command::SortBy(SortKey::Extension)),
    item("Reverse sort order", "Alt+R", Command::ToggleSortOrder),
    item("Folders first", "", Command::ToggleDirsFirst),
    sep(),
    key("Toggle Info", "F9", F(9), NONE),
    key("Maximize / restore active panel", "F3", F(3), NONE),
    key("Toggle Terminal", "F4", F(4), NONE),
    key("Refresh", "Ctrl+R", Char('r'), CTRL),
];

const GO_ITEMS: &[Item] = &[
    key("Back", "Alt+Left", Left, ALT),
    key("Forward", "Alt+Right", Right, ALT),
    key("Up", "Alt+Up", Up, ALT),
    item("Home", "", Command::Home),
    key("Open location", "Ctrl+L", Char('l'), CTRL),
    key("Search files", "Ctrl+F", Char('f'), CTRL),
    item("Filter folder", "/", Command::StartFilter),
    sep(),
    item("Trash", "", Command::Trash),
    item("Browse Network", "", Command::Network),
    item("Connect to Server…", "Ctrl+K", Command::ConnectServer),
];

const BOOKMARKS_ITEMS: &[Item] = &[
    key("Add current folder", "Ctrl+D", Char('d'), CTRL),
    key("Remove current bookmark", "Alt+D", Char('d'), ALT),
];

const PLACES_ITEMS: &[Item] = &[];

const HELP_ITEMS: &[Item] = &[item("Keyboard shortcuts", "F1", Command::Shortcuts)];

const PLUGINS_ITEMS: &[Item] = &[
    item("Manage plugins…", "", Command::ManagePlugins),
    item("Reload plugins", "", Command::ReloadPlugins),
];
const PLUGIN_MANAGER_ITEMS: &[Item] = &[];

const SHORTCUTS_ITEMS: &[Item] = &[
    item(
        "Views (Icons/Det/Cmp/Plain/Col/List/Gallery)",
        "Alt+1..7",
        Command::Text,
    ),
    item("Toggle icons on/off", "Alt+I", Command::Text),
    item("Quick filter folder", "/", Command::Text),
    item("Cycle sort / Reverse", "Alt+S / Alt+R", Command::Text),
    item("Duplicate / Copy path", "Ctrl+Shift+D/C", Command::Text),
    item("Undo last action", "Ctrl+Z", Command::Text),
    item("Rename / Bulk rename", "F2", Command::Text),
    item("Quick Info preview", "Space / F9", Command::Text),
    item(
        "Panels / Shell / Copy / Move",
        "F3 / F4 / F5 / F6",
        Command::Text,
    ),
    item("Switch tabs", "Ctrl+PgUp/Dn", Command::Text),
    item("Connect to Server", "Ctrl+K", Command::Text),
    item("Open menu / Context", "F10 / Shift+F10", Command::Text),
    item("Show / hide menus", "Ctrl+Shift+M", Command::Text),
];

const LOCAL_ITEM: &[Item] = &[
    key("Open", "Enter", Enter, NONE),
    item("Open With…", "", Command::OpenWith),
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    item("Duplicate", "Ctrl+Shift+D", Command::Duplicate),
    item("Copy path", "Ctrl+Shift+C", Command::CopyPath),
    item("Create symlink…", "", Command::CreateSymlink),
    sep(),
    key("Rename", "F2", F(2), NONE),
    item("Toggle executable", "", Command::ToggleExecutable),
    item("Compress to .tar.gz…", "", Command::Compress),
    item("Extract archive here", "", Command::Extract),
    item("Open in Terminal", "", Command::OpenTerminalHere),
    sep(),
    key("Move to Trash", "Delete", Delete, NONE),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    item("Show Info", "F9", Command::ShowInfo),
];

const REMOTE_ITEM: &[Item] = &[
    key("Open", "Enter", Enter, NONE),
    item("Open With…", "", Command::OpenWith),
    key("Cut", "Ctrl+X", Char('x'), CTRL),
    key("Copy", "Ctrl+C", Char('c'), CTRL),
    item("Copy address", "Ctrl+Shift+C", Command::CopyPath),
    key("Rename", "F2", F(2), NONE),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    item("Show Info", "F9", Command::ShowInfo),
];

const TRASHED_ITEM: &[Item] = &[
    key("Restore", "R", Char('r'), NONE),
    key("Delete permanently…", "Shift+Delete", Delete, SHIFT),
    key("Empty Trash…", "E", Char('e'), NONE),
    item("Show Info", "F9", Command::ShowInfo),
];

const LOCAL_FOLDER: &[Item] = &[
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    item("Copy folder path", "Ctrl+Shift+C", Command::CopyPath),
    sep(),
    item("Open in Terminal", "F4", Command::OpenTerminalHere),
    item("Filter folder", "/", Command::StartFilter),
    key("Search files", "Ctrl+F", Char('f'), CTRL),
    key("Refresh", "Ctrl+R", Char('r'), CTRL),
];

const REMOTE_FOLDER: &[Item] = &[
    key("New folder", "F7", F(7), NONE),
    item("New empty file…", "", Command::NewFile),
    key("Paste", "Ctrl+V", Char('v'), CTRL),
    item("Copy address", "Ctrl+Shift+C", Command::CopyPath),
    key("Refresh", "Ctrl+R", Char('r'), CTRL),
];

const TRASH_FOLDER: &[Item] = &[
    key("Empty Trash…", "E", Char('e'), NONE),
    key("Refresh", "Ctrl+R", Char('r'), CTRL),
];

impl Menu {
    pub(crate) fn from_letter(ch: char) -> Option<Self> {
        match ch.to_ascii_lowercase() {
            'f' => Some(Self::File),
            'v' => Some(Self::View),
            'g' => Some(Self::Go),
            'b' => Some(Self::Bookmarks),
            'l' => Some(Self::Places),
            'p' => Some(Self::Plugins),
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
            Self::Places => PLACES_ITEMS,
            Self::Plugins => PLUGINS_ITEMS,
            Self::PluginManager => PLUGIN_MANAGER_ITEMS,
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
    pub items: Vec<Item>,
    plugins: Vec<crate::plugins::Plugin>,
    bookmarks: Vec<crate::bookmarks::Bookmark>,
    places: Vec<(&'static str, std::path::PathBuf)>,
}

impl Open {
    pub(crate) fn new(menu: Menu, plugins: &[crate::plugins::Plugin]) -> Self {
        let mut items = menu.items().to_vec();
        let plugin_items: Vec<_> = plugins
            .iter()
            .enumerate()
            .filter(|(_, plugin)| {
                plugin.enabled
                    && (menu == Menu::Plugins
                        || (plugin.context_menu
                            && match menu {
                                Menu::Context(Context::RemoteItem | Context::RemoteFolder) => {
                                    !plugin.local_only
                                }
                                Menu::Context(Context::LocalItem | Context::LocalFolder) => {
                                    !plugin.remote_only
                                }
                                Menu::Context(Context::TrashedItem | Context::TrashFolder) => false,
                                _ => false,
                            }))
            })
            .collect();
        let include_plugins = matches!(menu, Menu::Plugins | Menu::Context(_));
        if include_plugins && !plugin_items.is_empty() {
            if menu != Menu::Plugins {
                items.push(sep());
            }
            for (index, plugin) in plugin_items {
                items.push(Item {
                    label: Cow::Owned(format!("{}", plugin.name)),
                    shortcut: Cow::Borrowed(""),
                    command: Command::Plugin(index),
                });
            }
        }
        Self {
            menu,
            selection: 0,
            anchor: None,
            items,
            plugins: plugins.to_vec(),
            bookmarks: Vec::new(),
            places: Vec::new(),
        }
    }

    pub(crate) fn with_locations(
        menu: Menu,
        plugins: &[crate::plugins::Plugin],
        bookmarks: &[crate::bookmarks::Bookmark],
        places: &[(&'static str, std::path::PathBuf)],
    ) -> Self {
        let mut open = Self::new(menu, plugins);
        open.bookmarks = bookmarks.to_vec();
        open.places = places.to_vec();
        match menu {
            Menu::Bookmarks if !bookmarks.is_empty() => {
                open.items.push(sep());
                open.items
                    .extend(bookmarks.iter().enumerate().map(|(index, bookmark)| {
                        item_owned(&bookmark.title, Command::OpenBookmark(index))
                    }));
            }
            Menu::Places => {
                open.items.extend(
                    places
                        .iter()
                        .enumerate()
                        .filter(|(_, (name, _))| *name != "File System")
                        .map(|(index, (name, _))| item(*name, "", Command::GoToPlace(index))),
                );
            }
            _ => {}
        }
        open
    }

    pub(crate) fn plugin_manager(plugins: &[crate::plugins::Plugin]) -> Self {
        let mut items: Vec<_> = plugins
            .iter()
            .enumerate()
            .map(|(index, plugin)| Item {
                label: Cow::Owned(format!(
                    "{}  {}",
                    if plugin.enabled {
                        "Enabled"
                    } else {
                        "Disabled"
                    },
                    plugin.name
                )),
                shortcut: Cow::Borrowed(""),
                command: Command::TogglePlugin(index),
            })
            .collect();
        if items.is_empty() {
            items.push(item("No plugins found", "", Command::Text));
        }
        Self {
            menu: Menu::PluginManager,
            selection: 0,
            anchor: None,
            items,
            plugins: plugins.to_vec(),
            bookmarks: Vec::new(),
            places: Vec::new(),
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Option<Command> {
        let items = &self.items;
        match key.code {
            KeyCode::Left if BAR.iter().any(|(menu, _)| *menu == self.menu) => {
                *self = Self::with_locations(
                    self.menu.neighbor(-1),
                    &self.plugins,
                    &self.bookmarks,
                    &self.places,
                )
            }
            KeyCode::Right if BAR.iter().any(|(menu, _)| *menu == self.menu) => {
                *self = Self::with_locations(
                    self.menu.neighbor(1),
                    &self.plugins,
                    &self.bookmarks,
                    &self.places,
                )
            }
            KeyCode::Up => {
                let mut next = self.selection;
                while next > 0 {
                    next -= 1;
                    if items[next].command != Command::Separator {
                        self.selection = next;
                        break;
                    }
                }
            }
            KeyCode::Down => {
                let mut next = self.selection;
                while next + 1 < items.len() {
                    next += 1;
                    if items[next].command != Command::Separator {
                        self.selection = next;
                        break;
                    }
                }
            }
            KeyCode::Home => self.selection = 0,
            KeyCode::End => self.selection = items.len().saturating_sub(1),
            KeyCode::Enter => {
                return items
                    .get(self.selection)
                    .filter(|item| item.command != Command::Separator)
                    .map(|item| item.command);
            }
            _ => {}
        }
        None
    }
}
