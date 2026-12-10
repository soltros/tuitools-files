use std::{
    collections::{BTreeSet, HashMap},
    env,
    ffi::{CString, OsStr, OsString},
    fs,
    io::{self, stdout},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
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
    trashed: Option<trash::Item>,
    remote_uri: Option<String>,
}

impl Entry {
    fn identity(&self) -> &OsStr {
        self.trashed
            .as_ref()
            .map(|item| &item.uri)
            .or(self.remote_uri.as_ref())
            .map_or(self.name.as_os_str(), OsStr::new)
    }

    fn from_path(name: OsString, path: &Path) -> Self {
        let metadata = fs::symlink_metadata(path).ok();
        let directory = metadata
            .as_ref()
            .is_some_and(|metadata| metadata.is_dir() || (metadata.is_symlink() && path.is_dir()));
        Self {
            name,
            directory,
            metadata,
            trashed: None,
            remote_uri: None,
        }
    }
}

struct Tab {
    directory: PathBuf,
    entries: Vec<Entry>,
    listed_bytes: u64,
    cursor: ListState,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    icons: bool,
    tile_columns: usize,
    tile_offset: usize,
    back: Vec<Location>,
    forward: Vec<Location>,
    remote_uri: Option<String>,
    show_hidden: bool,
    search: Option<Search>,
    listing: Option<listing::Job>,
    mount_prompt: Option<mount::Prompt>,
    trash: bool,
    shell: Option<shell::Shell>,
    shell_visible: bool,
}

impl Tab {
    fn new(directory: PathBuf, entries: Vec<Entry>, show_hidden: bool) -> Self {
        Self {
            directory,
            listed_bytes: Self::listed_bytes(&entries),
            entries,
            cursor: ListState::default(),
            selected: BTreeSet::new(),
            anchor: None,
            icons: true,
            tile_columns: 1,
            tile_offset: 0,
            back: Vec::new(),
            forward: Vec::new(),
            remote_uri: None,
            show_hidden,
            search: None,
            listing: None,
            mount_prompt: None,
            trash: false,
            shell: None,
            shell_visible: false,
        }
    }

    fn listed_bytes(entries: &[Entry]) -> u64 {
        entries
            .iter()
            .filter(|entry| !entry.directory)
            .filter_map(|entry| entry.metadata.as_ref().map(fs::Metadata::len))
            .fold(0, u64::saturating_add)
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

    fn clear_selection(&mut self) {
        let offset = self.cursor.offset();
        self.cursor.select(None);
        *self.cursor.offset_mut() = offset;
        self.selected.clear();
        self.anchor = None;
    }

    fn move_cursor(&mut self, delta: isize, modifiers: KeyModifiers) {
        if self.entries.is_empty() {
            return;
        }
        let next = self.cursor.selected().map_or(0, |index| {
            index
                .saturating_add_signed(delta)
                .min(self.entries.len() - 1)
        });
        if modifiers == KeyModifiers::CONTROL {
            self.cursor.select(Some(next));
        } else {
            self.select(next, modifiers);
        }
    }

    fn location(&self) -> Location {
        self.remote_uri.as_ref().map_or_else(
            || Location::Local(self.directory.clone()),
            |uri| Location::Remote(uri.clone()),
        )
    }

    fn title(&self) -> String {
        if self.trash {
            return "Trash".into();
        }
        if let Some(uri) = &self.remote_uri {
            return if uri == "network:///" {
                "Network".into()
            } else {
                uri.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(uri)
                    .replace(char::is_control, "�")
            };
        }
        self.directory
            .file_name()
            .unwrap_or(self.directory.as_os_str())
            .to_string_lossy()
            .replace(char::is_control, "�")
    }
}

#[derive(Clone, Copy)]
struct Split {
    other: usize,
    active_left: bool,
}

enum InputAction {
    Location,
    ConnectServer,
    NewFolder,
    NewFile,
    Search,
    SelectPattern,
    Rename(Location),
}

struct Input {
    text: String,
    action: InputAction,
}

impl Input {
    fn label(&self) -> &'static str {
        match self.action {
            InputAction::Location => "Location",
            InputAction::ConnectServer => "Server address (smb://, sftp://, davs://, ftp://…)",
            InputAction::NewFolder => "New folder",
            InputAction::NewFile => "New file",
            InputAction::Search => "Search filenames",
            InputAction::SelectPattern => "Select by pattern (* or ?)",
            InputAction::Rename(_) => "Rename",
        }
    }
}

enum DeleteConfirmation {
    EmptyTrash,
    Items(Vec<Location>),
}

struct Browser {
    tabs: Vec<Tab>,
    active: usize,
    split: Option<Split>,
    show_info: bool,
    menu: Option<menu::Open>,
    open_with: Option<open_with::Picker>,
    shell_focused: bool,
    preview: view::Preview,
    clipboard: Option<Clipboard>,
    transfer: Option<Transfer>,
    delete_confirmation: Option<DeleteConfirmation>,
    places: Vec<(&'static str, PathBuf)>,
    bookmarks: Vec<bookmarks::Bookmark>,
    sidebar_offset: usize,
    device_monitor: Option<devices::Monitor>,
    devices: Vec<devices::Device>,
    device_busy: bool,
    releasing: Option<Location>,
    input: Option<Input>,
    status: Option<String>,
    children: Vec<Child>,
    last_click: Option<(usize, Instant)>,
}

impl Browser {
    #[cfg(test)]
    fn new(directory: PathBuf) -> io::Result<Self> {
        Self::start(Location::Local(directory), BTreeSet::new(), false)
    }

    fn start(target: Location, reveal: BTreeSet<OsString>, show_hidden: bool) -> io::Result<Self> {
        let mut places = Vec::new();
        if let Some(home) = env::home_dir() {
            places.push(("Home", home.clone()));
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
        places.push(("File System", PathBuf::from("/")));
        let action = if reveal.is_empty() {
            listing::Action::Refresh(None)
        } else {
            listing::Action::Reveal(reveal)
        };
        let directory = match &target {
            Location::Local(path) => path.clone(),
            Location::Remote(_) => env::current_dir()?,
        };
        let mut tab = Tab::new(directory, Vec::new(), show_hidden);
        tab.listing = Some(listing::Job::start(target, action, show_hidden)?);
        let (bookmarks, status) = match bookmarks::load() {
            Ok(bookmarks) => (bookmarks, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Could not load bookmarks: {error}")),
            ),
        };
        Ok(Self {
            tabs: vec![tab],
            active: 0,
            split: None,
            show_info: false,
            menu: None,
            open_with: None,
            shell_focused: false,
            preview: view::Preview::default(),
            clipboard: None,
            transfer: None,
            delete_confirmation: None,
            places,
            bookmarks,
            sidebar_offset: 0,
            device_monitor: None,
            devices: Vec::new(),
            device_busy: false,
            releasing: None,
            input: None,
            status,
            children: Vec::new(),
            last_click: None,
        })
    }

    fn duplicate_location(tab: &Tab) -> io::Result<Tab> {
        let target = tab
            .listing
            .as_ref()
            .map_or_else(|| tab.location(), |job| job.target.clone());
        let mut new_tab = Tab::new(tab.directory.clone(), Vec::new(), tab.show_hidden);
        new_tab.listing = Some(listing::Job::start(
            target,
            listing::Action::Refresh(None),
            tab.show_hidden,
        )?);
        Ok(new_tab)
    }

    fn new_tab(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if tab.trash {
            return self.new_trash_tab();
        }
        self.tabs.push(Self::duplicate_location(tab)?);
        self.switch_tab(self.tabs.len() - 1);
        Ok(())
    }

    fn open_trash(&mut self) -> io::Result<()> {
        if let Some(index) = self.tabs.iter().position(|tab| tab.trash) {
            self.switch_tab(index);
            return self.refresh_listing(false);
        }
        self.new_trash_tab()
    }

    fn new_trash_tab(&mut self) -> io::Result<()> {
        let directory = self.tabs[self.active].directory.clone();
        let mut tab = Tab::new(directory.clone(), Vec::new(), true);
        tab.trash = true;
        tab.listing = Some(listing::Job::start(
            Location::Local(directory),
            listing::Action::Trash,
            true,
        )?);
        self.tabs.push(tab);
        self.switch_tab(self.tabs.len() - 1);
        Ok(())
    }

    fn request_empty_trash(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.trash && tab.listing.is_none() && self.transfer.is_none() {
            if tab.entries.is_empty() {
                self.status = Some("Trash is already empty".into());
            } else {
                self.delete_confirmation = Some(DeleteConfirmation::EmptyTrash);
            }
        }
    }

    fn confirm_delete(&mut self) -> io::Result<()> {
        let Some(request) = self.delete_confirmation.take() else {
            return Ok(());
        };
        self.transfer = Some(match request {
            DeleteConfirmation::EmptyTrash => Transfer::empty_trash()?,
            DeleteConfirmation::Items(paths) => Transfer::delete(paths)?,
        });
        self.status = None;
        Ok(())
    }

    fn request_delete(&mut self) {
        if self.transfer.is_some() || self.device_busy {
            return;
        }
        let tab = &self.tabs[self.active];
        let paths = if tab.trash {
            tab.selected
                .iter()
                .filter_map(|&index| tab.entries[index].trashed.as_ref())
                .map(|item| Location::Remote(item.uri.clone()))
                .collect()
        } else {
            self.selected_paths()
        };
        if paths.is_empty() {
            self.status = Some("Select at least one item first".into());
        } else {
            self.delete_confirmation = Some(DeleteConfirmation::Items(paths));
        }
    }

    fn restore_selection(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if !tab.trash || self.transfer.is_some() || tab.listing.is_some() {
            return Ok(());
        }
        let paths: Vec<_> = tab
            .selected
            .iter()
            .filter_map(|&index| tab.entries[index].trashed.as_ref())
            .map(|item| Location::Remote(item.uri.clone()))
            .collect();
        if paths.is_empty() {
            self.status = Some("Select at least one item to restore".into());
        } else {
            self.transfer = Some(Transfer::restore(paths)?);
            self.status = None;
        }
        Ok(())
    }

    fn toggle_split(&mut self) -> io::Result<()> {
        if self.split.take().is_none() {
            let other = if self.tabs.len() > 1 {
                if self.active == 0 { 1 } else { self.active - 1 }
            } else {
                self.tabs
                    .push(Self::duplicate_location(&self.tabs[self.active])?);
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
        self.shell_focused = false;
        self.status = None;
        self.last_click = None;
    }

    fn read(directory: &Path, show_hidden: bool, cancel: &AtomicBool) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(directory)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Directory load cancelled",
                ));
            }
            let item = item?;
            let name = item.file_name();
            if show_hidden || !name.as_encoded_bytes().starts_with(b".") {
                entries.push(Entry::from_path(name, &item.path()));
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

    fn set_listing(tab: &mut Tab, entries: Vec<Entry>, preferred: Option<&OsString>) {
        let cursor =
            preferred.and_then(|name| entries.iter().position(|entry| &entry.name == name));
        tab.listed_bytes = Tab::listed_bytes(&entries);
        tab.entries = entries;
        tab.cursor = ListState::default().with_selected(cursor);
        tab.selected = cursor.into_iter().collect();
        tab.anchor = cursor;
        tab.tile_offset = 0;
    }

    fn refresh_tab(tab: &mut Tab, show_hidden: bool) -> io::Result<()> {
        if tab.listing.as_ref().is_some_and(|job| {
            !matches!(
                job.action,
                listing::Action::Refresh(_) | listing::Action::Trash
            )
        }) {
            return Ok(());
        }
        if tab.trash {
            tab.listing = Some(listing::Job::start(
                Location::Local(tab.directory.clone()),
                listing::Action::Trash,
                true,
            )?);
            return Ok(());
        }
        if let Some(search) = &tab.search {
            return Self::start_search(tab, search.query.clone(), show_hidden);
        }
        tab.listing = Some(listing::Job::start(
            tab.location(),
            listing::Action::Refresh(None),
            show_hidden,
        )?);
        Ok(())
    }

    fn apply_refresh(
        tab: &mut Tab,
        entries: Vec<Entry>,
        show_hidden: bool,
        preferred: Option<&OsString>,
    ) {
        if let Some(preferred) = preferred {
            Self::set_listing(tab, entries, Some(preferred));
            tab.show_hidden = show_hidden;
            return;
        }
        let lookup: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.identity(), index))
            .collect();
        let remap = |index: usize| lookup.get(tab.entries[index].identity()).copied();
        let selected: BTreeSet<_> = tab.selected.iter().copied().filter_map(remap).collect();
        let cursor = tab
            .cursor
            .selected()
            .and_then(remap)
            .or_else(|| selected.first().copied());
        let anchor = tab.anchor.and_then(remap).or(cursor);
        tab.listed_bytes = Tab::listed_bytes(&entries);
        tab.entries = entries;
        tab.cursor.select(cursor);
        tab.selected = selected;
        tab.anchor = anchor;
        tab.show_hidden = show_hidden;
    }

    fn refresh_listing(&mut self, show_hidden: bool) -> io::Result<()> {
        Self::refresh_tab(&mut self.tabs[self.active], show_hidden)?;
        self.last_click = None;
        self.status = None;
        Ok(())
    }

    fn request_directory(
        &mut self,
        directory: Location,
        action: listing::Action,
    ) -> io::Result<()> {
        let tab = &mut self.tabs[self.active];
        tab.listing = Some(listing::Job::start(directory, action, tab.show_hidden)?);
        tab.mount_prompt = None;
        if let Some(search) = &mut tab.search {
            search.cancel();
        }
        self.status = None;
        self.last_click = None;
        Ok(())
    }

    fn navigate(&mut self, directory: PathBuf) -> io::Result<()> {
        if !self.tabs[self.active].trash
            && self.tabs[self.active].remote_uri.is_none()
            && directory == self.tabs[self.active].directory
            && self.tabs[self.active].listing.is_none()
        {
            self.exit_search()?;
            return Ok(());
        }
        self.request_directory(Location::Local(directory), listing::Action::Navigate)
    }

    fn poll_directories(&mut self) -> bool {
        let mut changed = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if let Some(prompt) = tab.listing.as_ref().and_then(listing::Job::prompt) {
                tab.mount_prompt = Some(prompt);
                changed = true;
            }
            let Some(result) = tab.listing.as_ref().and_then(listing::Job::poll) else {
                continue;
            };
            let Some(job) = tab.listing.take() else {
                continue;
            };
            tab.mount_prompt = None;
            if index == self.active
                && self
                    .menu
                    .as_ref()
                    .is_some_and(|open| matches!(open.menu, menu::Menu::Context(_)))
            {
                self.menu = None;
            }
            changed = true;
            let (directory, entries) = match result {
                Ok(result) => result,
                Err(error) => {
                    if index == self.active {
                        self.status =
                            Some(format!("Could not open {}: {error}", job.target.label()));
                    }
                    continue;
                }
            };
            match &job.action {
                listing::Action::Trash => Self::apply_refresh(tab, entries, true, None),
                listing::Action::Reveal(names) => {
                    Self::set_location(tab, directory);
                    Self::set_listing(tab, entries, None);
                    tab.selected = tab
                        .entries
                        .iter()
                        .enumerate()
                        .filter_map(|(index, entry)| {
                            names.contains(entry.identity()).then_some(index)
                        })
                        .collect();
                    let first = tab.selected.first().copied();
                    tab.cursor.select(first);
                    tab.anchor = first;
                    if index == self.active && tab.selected.len() < names.len() {
                        self.status =
                            Some("Some requested items were not found in this folder".into());
                    }
                }
                listing::Action::Refresh(preferred) => {
                    Self::set_location(tab, directory);
                    Self::apply_refresh(tab, entries, job.show_hidden, preferred.as_ref());
                }
                _ => {
                    tab.search = None;
                    let from_trash = std::mem::take(&mut tab.trash);
                    let previous = tab.location();
                    let changed_location = previous != directory;
                    let preferred = if let (Location::Local(old), Location::Local(new)) =
                        (&previous, &directory)
                    {
                        old.strip_prefix(new)
                            .ok()
                            .and_then(|relative| relative.components().next())
                            .map(|component| component.as_os_str().to_os_string())
                    } else {
                        None
                    };
                    Self::set_location(tab, directory);
                    Self::set_listing(tab, entries, preferred.as_ref());
                    match job.action {
                        listing::Action::Navigate if !from_trash && changed_location => {
                            tab.back.push(previous);
                            tab.forward.clear();
                        }
                        listing::Action::Back => {
                            tab.back.pop();
                            tab.forward.push(previous);
                        }
                        listing::Action::Forward => {
                            tab.forward.pop();
                            tab.back.push(previous);
                        }
                        _ => {}
                    }
                }
            }
            if index == self.active {
                self.last_click = None;
            }
        }
        changed
    }

    fn set_location(tab: &mut Tab, location: Location) {
        match location {
            Location::Local(path) => {
                tab.directory = path;
                tab.remote_uri = None;
            }
            Location::Remote(uri) => tab.remote_uri = Some(uri),
        }
    }

    fn start_search(tab: &mut Tab, query: String, show_hidden: bool) -> io::Result<()> {
        let job = Search::start(tab.directory.clone(), query, show_hidden)?;
        tab.listing = None;
        tab.search = Some(job);
        tab.show_hidden = show_hidden;
        Self::set_listing(tab, Vec::new(), None);
        Ok(())
    }

    fn edit_search(&mut self) {
        let text = self.tabs[self.active]
            .search
            .as_ref()
            .map_or_else(String::new, |search| search.query.clone());
        self.start_input(InputAction::Search, text);
    }

    fn exit_search(&mut self) -> io::Result<bool> {
        let tab = &self.tabs[self.active];
        if tab.search.is_none() {
            return Ok(false);
        }
        self.request_directory(tab.location(), listing::Action::LeaveSearch)?;
        Ok(true)
    }

    fn poll_searches(&mut self) -> bool {
        let mut changed = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            for _ in 0..4 {
                let Some(update) = tab.search.as_mut().and_then(Search::poll) else {
                    break;
                };
                changed = true;
                match update {
                    search::Update::Matches(entries) if tab.entries.is_empty() => {
                        Self::set_listing(tab, entries, None);
                    }
                    search::Update::Matches(entries) => tab.entries.extend(entries),
                    search::Update::Finished(Ok(skipped))
                        if index == self.active && skipped > 0 =>
                    {
                        self.status = Some(format!(
                            "{} matches · {skipped} entries could not be read",
                            tab.entries.len()
                        ));
                    }
                    search::Update::Finished(Err(error)) if index == self.active => {
                        self.status = Some(format!("Search failed: {error}"));
                    }
                    search::Update::Finished(_) => {}
                }
            }
        }
        changed
    }

    fn history(&mut self, backwards: bool) -> io::Result<()> {
        if backwards && self.tabs[self.active].trash {
            return self.navigate(self.tabs[self.active].directory.clone());
        }
        if backwards && self.exit_search()? {
            return Ok(());
        }
        let history = if backwards {
            &self.tabs[self.active].back
        } else {
            &self.tabs[self.active].forward
        };
        if let Some(directory) = history.last().cloned() {
            let action = if backwards {
                listing::Action::Back
            } else {
                listing::Action::Forward
            };
            self.request_directory(directory, action)?;
        }
        Ok(())
    }

    fn parent(&mut self) -> io::Result<()> {
        if self.tabs[self.active].trash {
            return self.navigate(self.tabs[self.active].directory.clone());
        }
        if let Some(uri) = &self.tabs[self.active].remote_uri {
            if let Some(parent) = remote::parent(uri) {
                return self.request_directory(Location::Remote(parent), listing::Action::Navigate);
            }
            return Ok(());
        }
        if let Some(parent) = self.tabs[self.active].directory.parent() {
            self.navigate(parent.to_path_buf())?;
        }
        Ok(())
    }

    fn open(&mut self) -> io::Result<()> {
        if self.tabs[self.active].selected.is_empty() {
            return Ok(());
        }
        if self.tabs[self.active].trash {
            self.status = Some("Press R to restore the selection to its original location".into());
            return Ok(());
        }
        if let Some(entry) = self.tabs[self.active]
            .cursor
            .selected()
            .and_then(|index| self.tabs[self.active].entries.get(index))
        {
            if let Some(uri) = &entry.remote_uri {
                let uri = uri.clone();
                if entry.directory {
                    return self
                        .request_directory(Location::Remote(uri), listing::Action::Navigate);
                }
                return self.launch(&uri);
            }
            let path = self.tabs[self.active].directory.join(&entry.name);
            if entry.directory {
                self.navigate(path)?;
            } else {
                self.launch(path.as_os_str())?;
            }
        }
        Ok(())
    }

    fn launch(&mut self, target: impl AsRef<OsStr>) -> io::Result<()> {
        let child = Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        self.children.push(child);
        Ok(())
    }

    fn poll_launches(&mut self) -> bool {
        let mut changed = false;
        self.children.retain_mut(|child| match child.try_wait() {
            Ok(None) => true,
            Ok(Some(exit)) if exit.success() => false,
            Ok(Some(exit)) => {
                changed = true;
                self.status = Some(format!("Open failed ({exit})"));
                false
            }
            Err(error) => {
                changed = true;
                self.status = Some(error.to_string());
                false
            }
        });
        changed
    }

    fn edit_location(&mut self) {
        let tab = &self.tabs[self.active];
        let location = if tab.trash {
            "trash:///".to_owned()
        } else {
            tab.remote_uri
                .clone()
                .unwrap_or_else(|| tab.directory.to_string_lossy().into_owned())
        };
        self.start_input(InputAction::Location, location);
    }

    fn start_input(&mut self, action: InputAction, text: String) {
        self.input = Some(Input { text, action });
        self.status = None;
    }

    fn select_pattern(&mut self, pattern: &str) -> io::Result<()> {
        use gio::glib::ffi;

        if pattern.is_empty() {
            return Ok(());
        }
        let pattern = CString::new(pattern).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pattern contains a null character",
            )
        })?;
        let tab = &mut self.tabs[self.active];
        // GLib copies the pattern. Each candidate is a null-terminated UTF-8 display name.
        let spec = unsafe { ffi::g_pattern_spec_new(pattern.as_ptr()) };
        tab.selected = tab
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let name = if tab.search.is_some() {
                    Path::new(&entry.name).file_name().unwrap_or(&entry.name)
                } else {
                    &entry.name
                };
                let name = CString::new(name.to_string_lossy().as_bytes()).ok()?;
                let matches = unsafe { ffi::g_pattern_match_string(spec, name.as_ptr()) != 0 };
                matches.then_some(index)
            })
            .collect();
        // The matcher is local to this call and no references to it escape.
        unsafe { ffi::g_pattern_spec_free(spec) };
        if let Some(first) = tab.selected.first().copied() {
            tab.cursor.select(Some(first));
            tab.anchor = Some(first);
        } else {
            self.status = Some("No items matched the pattern".into());
        }
        Ok(())
    }

    fn start_rename(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.selected.len() != 1 {
            self.status = Some("Select one item to rename".into());
        } else if let Some(entry) = tab
            .selected
            .first()
            .and_then(|&index| tab.entries.get(index))
        {
            let text = Path::new(&entry.name)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned();
            let source = entry.remote_uri.as_ref().map_or_else(
                || Location::Local(tab.directory.join(&entry.name)),
                |uri| Location::Remote(uri.clone()),
            );
            self.start_input(InputAction::Rename(source), text);
        }
    }

    fn submit_input(&mut self) -> io::Result<()> {
        let Some(input) = self.input.take() else {
            return Ok(());
        };
        let result = self.apply_input(&input);
        if result.is_err() {
            self.input = Some(input);
        }
        result
    }

    fn apply_input(&mut self, input: &Input) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if matches!(input.action, InputAction::ConnectServer) {
            let uri = input.text.trim();
            if bookmarks::is_safe_location_uri(uri)
                && let Location::Remote(uri) = launch_location(OsStr::new(uri))?
                && !matches!(uri.as_str(), "trash:///" | "network:///")
            {
                return self.request_directory(Location::Remote(uri), listing::Action::Navigate);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a server URL such as smb://server/share without a password",
            ));
        }
        if matches!(input.action, InputAction::Location) {
            if input.text == "trash:///" {
                return self.open_trash();
            }
            if input.text.starts_with("file://") {
                let path = gio::prelude::FileExt::path(&gio::File::for_uri(&input.text))
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Invalid file URI")
                    })?;
                return self.navigate(path);
            }
            if input.text.contains("://") {
                return self.request_directory(
                    Location::Remote(input.text.clone()),
                    listing::Action::Navigate,
                );
            }
            if let Some(uri) = &tab.remote_uri
                && !input.text.starts_with('/')
            {
                let parent = gio::File::for_uri(uri);
                let child = gio::prelude::FileExt::resolve_relative_path(&parent, &input.text);
                return self.request_directory(
                    Location::Remote(gio::prelude::FileExt::uri(&child).to_string()),
                    listing::Action::Navigate,
                );
            }
            let path = tab.directory.join(&input.text);
            return self.navigate(path);
        }
        if matches!(input.action, InputAction::Search) {
            let query = input.text.trim();
            if query.is_empty() {
                self.exit_search()?;
            } else {
                let tab = &mut self.tabs[self.active];
                Self::start_search(tab, query.to_owned(), tab.show_hidden)?;
            }
            return Ok(());
        }
        if matches!(input.action, InputAction::SelectPattern) {
            return self.select_pattern(&input.text);
        }
        let name = &input.text;
        if name.is_empty() || matches!(name.as_str(), "." | "..") || name.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a single file or folder name",
            ));
        }
        match &input.action {
            InputAction::Location
            | InputAction::ConnectServer
            | InputAction::Search
            | InputAction::SelectPattern => {
                unreachable!()
            }
            InputAction::NewFolder => {
                if let Some(uri) = &tab.remote_uri {
                    self.transfer = Some(Transfer::create_folder(uri, name)?);
                    return Ok(());
                }
                fs::create_dir(tab.directory.join(name))?;
            }
            InputAction::NewFile => {
                if let Some(uri) = &tab.remote_uri {
                    self.transfer = Some(Transfer::create_file(uri, name)?);
                    return Ok(());
                }
                fs::File::create_new(tab.directory.join(name))?;
            }
            InputAction::Rename(Location::Remote(uri)) => {
                self.transfer = Some(Transfer::rename_remote(uri.clone(), name.clone())?);
                return Ok(());
            }
            InputAction::Rename(Location::Local(source)) => {
                let path = source.with_file_name(name);
                transfer::rename(source, &path)?;
                if let Some(clipboard) = &mut self.clipboard {
                    for queued in &mut clipboard.paths {
                        if let Location::Local(queued) = queued
                            && let Ok(relative) = queued.strip_prefix(source)
                        {
                            *queued = if relative.as_os_str().is_empty() {
                                path.clone()
                            } else {
                                path.join(relative)
                            };
                        }
                    }
                }
            }
        }
        self.refresh_tabs();
        let tab = &mut self.tabs[self.active];
        if let Some(job) = &mut tab.listing
            && matches!(job.action, listing::Action::Refresh(_))
        {
            job.action = listing::Action::Refresh(Some(name.into()));
        }
        Ok(())
    }

    fn selected_paths(&self) -> Vec<Location> {
        let tab = &self.tabs[self.active];
        tab.selected
            .iter()
            .map(|&index| {
                let entry = &tab.entries[index];
                entry.remote_uri.as_ref().map_or_else(
                    || Location::Local(tab.directory.join(&entry.name)),
                    |uri| Location::Remote(uri.clone()),
                )
            })
            .collect()
    }

    fn queue_selection(&mut self, mode: Mode) {
        if self.transfer.is_some() {
            return;
        }
        let paths = self.selected_paths();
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
        if self.device_busy {
            self.status = Some("Wait for the device operation to finish".into());
            return Ok(());
        }
        if self.transfer.is_some() {
            return Ok(());
        }
        if let Some(clipboard) = &self.clipboard {
            self.transfer = Some(Transfer::paste(
                clipboard,
                self.tabs[self.active].location(),
            )?);
            self.status = None;
        } else {
            self.status = Some("The file clipboard is empty".into());
        }
        Ok(())
    }

    fn trash_selection(&mut self) -> io::Result<()> {
        if self.device_busy {
            self.status = Some("Wait for the device operation to finish".into());
            return Ok(());
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.status = Some("Select at least one item first".into());
        } else if self.transfer.is_none() {
            self.transfer = Some(Transfer::trash(paths)?);
            self.status = None;
        }
        Ok(())
    }

    fn refresh_tabs(&mut self) {
        for tab in &mut self.tabs {
            let _ = Self::refresh_tab(tab, tab.show_hidden);
        }
        self.last_click = None;
    }

    fn poll_transfer(&mut self) -> bool {
        let before = self.transfer.as_ref().map(Transfer::processed);
        if let Some(transfer) = &mut self.transfer
            && let Some(status) = transfer.poll(&mut self.clipboard)
        {
            self.transfer = None;
            if self
                .clipboard
                .as_ref()
                .is_some_and(|clipboard| clipboard.paths.is_empty())
            {
                self.clipboard = None;
            }
            self.refresh_tabs();
            self.status = Some(status);
        }
        before != self.transfer.as_ref().map(Transfer::processed)
    }

    fn toggle_shell(&mut self) -> io::Result<()> {
        let tab = &mut self.tabs[self.active];
        if tab.shell_visible {
            tab.shell_visible = false;
            self.shell_focused = false;
        } else if tab.trash || tab.remote_uri.is_some() || tab.listing.is_some() {
            self.status = Some("Open a local folder before starting a shell".into());
        } else {
            if tab.shell.as_ref().is_none_or(shell::Shell::ended) {
                tab.shell = Some(shell::Shell::start(&tab.directory, 10, 80)?);
            }
            tab.shell_visible = true;
            self.shell_focused = true;
            self.status = None;
        }
        Ok(())
    }

    fn paste_text(&mut self, text: &str) -> io::Result<()> {
        if let Some(input) = &mut self.input {
            input
                .text
                .extend(text.chars().filter(|ch| !ch.is_control()));
        } else if let Some(prompt) = &mut self.tabs[self.active].mount_prompt {
            prompt.paste(text);
        } else if self.shell_focused
            && let Some(shell) = &self.tabs[self.active].shell
        {
            shell.paste(text)?;
        }
        Ok(())
    }

    fn bookmark_current(&mut self, remove: bool) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if tab.trash || tab.listing.is_some() {
            self.status = Some("Open a folder before changing its bookmark".into());
            return Ok(());
        }
        let (bookmarks, changed) = if remove {
            bookmarks::remove(&tab.location())?
        } else {
            bookmarks::add(tab.location(), tab.title())?
        };
        self.bookmarks = bookmarks;
        self.status = Some(
            match (remove, changed) {
                (true, true) => "Bookmark removed",
                (true, false) => "This folder has no bookmark",
                (false, true) => "Bookmark added to Places",
                (false, false) => "This folder is already bookmarked",
            }
            .into(),
        );
        Ok(())
    }

    fn visit_place(&mut self, target: &view::PlaceTarget) -> io::Result<()> {
        match target {
            view::PlaceTarget::Trash => self.open_trash(),
            view::PlaceTarget::Device(device) => match &device.location {
                Some(Location::Local(path)) => self.navigate(path.clone()),
                Some(Location::Remote(uri)) => {
                    self.request_directory(Location::Remote(uri.clone()), listing::Action::Navigate)
                }
                None => self.device_request(devices::Request::Mount(device.key.clone())),
            },
            view::PlaceTarget::Location(Location::Local(path)) => self.navigate(path.clone()),
            view::PlaceTarget::Location(Location::Remote(uri)) => {
                self.request_directory(Location::Remote(uri.clone()), listing::Action::Navigate)
            }
        }
    }

    fn device_request(&mut self, request: devices::Request) -> io::Result<()> {
        if self.device_busy || self.transfer.is_some() {
            self.status = Some("Wait for the current operation to finish".into());
            return Ok(());
        }
        let Some(monitor) = &self.device_monitor else {
            return Err(io::Error::other("Device monitor is unavailable"));
        };
        let releasing = match &request {
            devices::Request::Release(key) => self
                .devices
                .iter()
                .find(|device| &device.key == key)
                .and_then(|device| device.location.clone()),
            devices::Request::Mount(_) => None,
        };
        monitor.request(request)?;
        self.releasing = releasing;
        self.device_busy = true;
        self.status = Some("Working on device…".into());
        Ok(())
    }

    fn release_current_device(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if tab.trash {
            return Ok(());
        }
        let location = tab.location();
        if let Some(device) = self
            .devices
            .iter()
            .filter_map(|device| {
                let root = device.location.as_ref()?;
                if !device.removable || !devices::contains(root, &location) {
                    return None;
                }
                let depth = match root {
                    Location::Local(path) => path.components().count(),
                    Location::Remote(uri) => uri.len(),
                };
                Some((depth, device))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, device)| device)
        {
            self.device_request(devices::Request::Release(device.key.clone()))?;
        } else {
            self.status = Some("This folder is not on a removable mount".into());
        }
        Ok(())
    }

    fn poll_devices(&mut self) -> bool {
        let mut changed = false;
        while let Some(update) = self
            .device_monitor
            .as_ref()
            .and_then(|monitor| monitor.updates.try_recv().ok())
        {
            changed = true;
            match update {
                devices::Update::Finished(result) => {
                    self.device_busy = false;
                    if let Some(root) = self.releasing.take()
                        && result.is_ok()
                    {
                        self.devices
                            .retain(|device| device.location.as_ref() != Some(&root));
                        self.leave_removed_mount(&root);
                    }
                    self.status = Some(
                        match result {
                            Ok(message) => message,
                            Err(error) => format!("Device operation failed: {error}"),
                        }
                        .replace(char::is_control, "�"),
                    );
                }
                devices::Update::List(devices) => {
                    let previous = std::mem::replace(&mut self.devices, devices);
                    for device in previous {
                        if self.devices.iter().any(|present| present.key == device.key) {
                            continue;
                        }
                        if let Some(root) = device.location {
                            self.leave_removed_mount(&root);
                        }
                    }
                }
            }
        }
        changed
    }

    fn leave_removed_mount(&mut self, root: &Location) {
        if let Some(clipboard) = &mut self.clipboard {
            clipboard
                .paths
                .retain(|path| !devices::contains(root, path));
            if clipboard.paths.is_empty() {
                self.clipboard = None;
            }
        }
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if tab.trash {
                continue;
            }
            if let Some(job) = &tab.listing
                && devices::contains(root, &job.target)
            {
                tab.listing = None;
                tab.mount_prompt = None;
            }
            if devices::contains(root, &tab.location()) {
                if index == self.active {
                    self.input = None;
                    self.open_with = None;
                    self.shell_focused = false;
                    self.last_click = None;
                }
                let fallback = env::home_dir()
                    .map(Location::Local)
                    .filter(|home| !devices::contains(root, home))
                    .unwrap_or_else(|| Location::Local("/".into()));
                tab.search = None;
                tab.back
                    .retain(|location| !devices::contains(root, location));
                tab.forward
                    .retain(|location| !devices::contains(root, location));
                Self::set_listing(tab, Vec::new(), None);
                Self::set_location(tab, fallback.clone());
                tab.listing =
                    listing::Job::start(fallback, listing::Action::Refresh(None), tab.show_hidden)
                        .ok();
            }
        }
    }

    fn item_at(tab: &Tab, rows: Rect, point: Position) -> Option<usize> {
        if !rows.contains(point) {
            return None;
        }
        let row = usize::from(point.y - rows.y);
        let index = if tab.icons {
            let x = usize::from(point.x - rows.x);
            let tile_width = view::tile_width(rows);
            if (tile_width > 1 && x % tile_width == tile_width - 1)
                || row % view::TILE_HEIGHT == view::TILE_HEIGHT - 1
            {
                return None;
            }
            let column = x / tile_width;
            let row = row / view::TILE_HEIGHT;
            if column >= tab.tile_columns || row >= view::tile_rows(rows) {
                return None;
            }
            (tab.tile_offset + row) * tab.tile_columns + column
        } else {
            tab.cursor.offset() + row
        };
        (index < tab.entries.len()).then_some(index)
    }

    fn open_context(&mut self, index: Option<usize>, anchor: Option<Position>) {
        use menu::Context;
        let tab = &mut self.tabs[self.active];
        if tab.listing.is_some() {
            return;
        }
        if let Some(index) = index {
            if tab.selected.contains(&index) {
                tab.cursor.select(Some(index));
            } else {
                tab.select(index, KeyModifiers::NONE);
            }
        }
        let context = match (tab.trash, tab.remote_uri.is_some(), index.is_some()) {
            (true, _, true) => Context::TrashedItem,
            (true, _, false) => Context::TrashFolder,
            (false, true, true) => Context::RemoteItem,
            (false, true, false) => Context::RemoteFolder,
            (false, false, true) => Context::LocalItem,
            (false, false, false) => Context::LocalFolder,
        };
        self.shell_focused = false;
        self.last_click = None;
        let mut open = menu::Open::new(menu::Menu::Context(context));
        open.anchor = anchor;
        self.menu = Some(open);
    }

    fn choose_application(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        let Some(entry) = tab
            .cursor
            .selected()
            .and_then(|index| tab.entries.get(index))
        else {
            return Ok(());
        };
        if tab.trash || tab.listing.is_some() || entry.directory {
            self.status = Some("Focus a file to choose an application".into());
            return Ok(());
        }
        let location = entry.remote_uri.as_ref().map_or_else(
            || Location::Local(tab.directory.join(&entry.name)),
            |uri| Location::Remote(uri.clone()),
        );
        let title = entry.name.to_string_lossy().replace(char::is_control, "�");
        self.open_with = Some(open_with::Picker::start(location, title)?);
        self.shell_focused = false;
        self.status = None;
        Ok(())
    }

    fn poll_open_with(&mut self) -> bool {
        let Some(picker) = &mut self.open_with else {
            return false;
        };
        match picker.poll() {
            Some(open_with::Update::Apps(names)) => {
                picker.names = names;
                true
            }
            Some(open_with::Update::Finished(result)) => {
                self.open_with = None;
                self.status = Some(match result {
                    Ok(message) => message,
                    Err(error) => format!("Open With: {error}").replace(char::is_control, "�"),
                });
                true
            }
            None => false,
        }
    }

    fn menu_command(&mut self, command: menu::Command) -> io::Result<bool> {
        if matches!(command, menu::Command::Text) {
            return Ok(false);
        }
        self.menu = None;
        match command {
            menu::Command::Key(code, modifiers) => return self.key(KeyEvent::new(code, modifiers)),
            menu::Command::Home => {
                if let Some(home) = env::home_dir() {
                    self.navigate(home)?;
                }
            }
            menu::Command::Network => self.visit_place(&view::PlaceTarget::Location(
                Location::Remote("network:///".into()),
            ))?,
            menu::Command::Trash => self.open_trash()?,
            menu::Command::Shortcuts => self.menu = Some(menu::Open::new(menu::Menu::Shortcuts)),
            menu::Command::ShowInfo => self.show_info = true,
            menu::Command::OpenWith => self.choose_application()?,
            menu::Command::ConnectServer => {
                self.start_input(InputAction::ConnectServer, String::new())
            }
            menu::Command::NewFile => {
                let tab = &self.tabs[self.active];
                if !tab.trash
                    && tab.listing.is_none()
                    && tab.search.is_none()
                    && self.transfer.is_none()
                {
                    self.start_input(InputAction::NewFile, String::new());
                } else {
                    self.status = Some("Open a folder to create a file".into());
                }
            }
            menu::Command::Text => {}
        }
        Ok(false)
    }

    fn toggle_menu(&mut self, selection: menu::Menu) {
        let same = self
            .menu
            .as_ref()
            .is_some_and(|open| open.menu == selection);
        self.menu = (!same).then(|| menu::Open::new(selection));
        self.shell_focused = false;
    }

    fn key(&mut self, key: KeyEvent) -> io::Result<bool> {
        if self.delete_confirmation.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'N') => {
                    self.delete_confirmation = None
                }
                KeyCode::Char('y' | 'Y') => self.confirm_delete()?,
                _ => {}
            }
            return Ok(false);
        }
        if let Some(input) = &mut self.input {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => {
                    self.input = None;
                    self.status = None;
                }
                (KeyCode::Enter, _) => {
                    self.status = None;
                    self.submit_input()?;
                }
                (KeyCode::Backspace, _) => {
                    input.text.pop();
                }
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => input.text.clear(),
                (KeyCode::Char(character), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                    input.text.push(character)
                }
                _ => {}
            }
            return Ok(false);
        }

        if let Some(prompt) = &mut self.tabs[self.active].mount_prompt {
            if key.code == KeyCode::Esc {
                self.tabs[self.active].mount_prompt = None;
                self.tabs[self.active].listing = None;
                self.status = Some("Connection cancelled".into());
            } else if prompt.handle(key) {
                self.tabs[self.active].mount_prompt = None;
            }
            return Ok(false);
        }

        if let Some(picker) = &mut self.open_with {
            match key.code {
                KeyCode::Esc => self.open_with = None,
                KeyCode::Up => picker.move_selection(-1),
                KeyCode::Down => picker.move_selection(1),
                KeyCode::PageUp => picker.move_selection(-8),
                KeyCode::PageDown => picker.move_selection(8),
                KeyCode::Enter => picker.choose(open_with::Action::Open)?,
                KeyCode::Char('d' | 'D') => picker.choose(open_with::Action::SetDefault)?,
                _ => {}
            }
            return Ok(false);
        }

        if let Some(open) = &mut self.menu {
            if matches!(key.code, KeyCode::Esc | KeyCode::F(10)) {
                self.menu = None;
            } else if let Some(command) = open.key(key) {
                return self.menu_command(command);
            }
            return Ok(false);
        }
        if !self.shell_focused {
            if key.code == KeyCode::F(10) && key.modifiers == KeyModifiers::SHIFT {
                let index = self.tabs[self.active].cursor.selected();
                self.open_context(index, None);
                return Ok(false);
            }
            let requested = match (key.code, key.modifiers) {
                (KeyCode::F(10), KeyModifiers::NONE) => Some(menu::Menu::File),
                (KeyCode::Char(ch), KeyModifiers::ALT) if ch != 'e' => menu::Menu::from_letter(ch),
                _ => None,
            };
            if let Some(requested) = requested {
                self.toggle_menu(requested);
                return Ok(false);
            }
        }

        if key.code == KeyCode::F(4) && key.modifiers.is_empty() {
            self.toggle_shell()?;
            return Ok(false);
        }
        if key.code == KeyCode::F(6)
            && key.modifiers.is_empty()
            && self.tabs[self.active].shell_visible
        {
            self.shell_focused = !self.shell_focused;
            return Ok(false);
        }
        if self.shell_focused
            && let Some(shell) = self.tabs[self.active]
                .shell
                .as_ref()
                .filter(|shell| !shell.ended())
        {
            shell.key(key)?;
            return Ok(false);
        }

        if self.tabs[self.active].listing.is_some()
            && matches!(
                (key.code, key.modifiers),
                (
                    KeyCode::F(2) | KeyCode::F(7) | KeyCode::Delete | KeyCode::Enter,
                    _
                ) | (KeyCode::Char('c' | 'x' | 'v' | 'f'), KeyModifiers::CONTROL)
                    | (KeyCode::Char('n' | 'N'), _)
            )
        {
            return Ok(false);
        }
        if self.tabs[self.active].remote_uri.is_some()
            && matches!(
                (key.code, key.modifiers),
                (KeyCode::Delete, KeyModifiers::NONE) | (KeyCode::Char('f'), KeyModifiers::CONTROL)
            )
        {
            self.status = Some("This action currently needs a local folder".into());
            return Ok(false);
        }
        if self.tabs[self.active].trash {
            match (key.code, key.modifiers) {
                (KeyCode::Char('r'), KeyModifiers::NONE) => {
                    self.restore_selection()?;
                    return Ok(false);
                }
                (KeyCode::F(2) | KeyCode::F(7), _)
                | (KeyCode::Delete, KeyModifiers::NONE)
                | (KeyCode::Char('c' | 'x' | 'v' | 'f' | 'h'), KeyModifiers::CONTROL) => {
                    return Ok(false);
                }
                (KeyCode::Char('n' | 'N'), modifiers)
                    if modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
                {
                    return Ok(false);
                }
                _ => {}
            }
        }
        self.last_click = None;
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) if self.transfer.is_some() => {
                if let Some(transfer) = &self.transfer {
                    transfer.cancel();
                }
            }
            (KeyCode::Esc, KeyModifiers::NONE) if self.tabs[self.active].listing.is_some() => {
                self.tabs[self.active].listing = None;
                self.status = Some("Directory load cancelled".into());
            }
            (KeyCode::Esc, KeyModifiers::NONE) if self.tabs[self.active].search.is_some() => {
                self.exit_search()?;
            }
            (KeyCode::Char('q') | KeyCode::Esc, KeyModifiers::NONE) => {
                return Ok(self.transfer.is_none());
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Copy),
            (KeyCode::Char('x'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Move),
            (KeyCode::Char('v'), KeyModifiers::CONTROL) => self.paste()?,
            (KeyCode::Char('1'), KeyModifiers::ALT) => self.tabs[self.active].icons = true,
            (KeyCode::Char('2'), KeyModifiers::ALT) => self.tabs[self.active].icons = false,
            (KeyCode::F(2), _) if self.transfer.is_none() => self.start_rename(),
            (KeyCode::F(7), _) if self.transfer.is_none() => {
                self.start_input(InputAction::NewFolder, String::new());
            }
            (KeyCode::Char('n' | 'N'), modifiers)
                if modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT
                    && self.transfer.is_none() =>
            {
                self.start_input(InputAction::NewFolder, String::new());
            }
            (KeyCode::Delete, KeyModifiers::NONE) => self.trash_selection()?,
            (KeyCode::Delete, KeyModifiers::SHIFT) => self.request_delete(),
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
            (KeyCode::Char('d'), KeyModifiers::CONTROL) => self.bookmark_current(false)?,
            (KeyCode::Char('d'), KeyModifiers::ALT) => self.bookmark_current(true)?,
            (KeyCode::Char('e'), KeyModifiers::ALT) => self.release_current_device()?,
            (KeyCode::Char('e'), KeyModifiers::NONE) if self.tabs[self.active].trash => {
                self.request_empty_trash()
            }

            (KeyCode::Char('f'), KeyModifiers::CONTROL) => self.edit_search(),
            (KeyCode::Char('s'), KeyModifiers::CONTROL) => {
                self.start_input(InputAction::SelectPattern, String::new());
            }
            (KeyCode::Char('a'), KeyModifiers::CONTROL) => {
                let tab = &mut self.tabs[self.active];
                tab.selected = (0..tab.entries.len()).collect();
                if tab.cursor.selected().is_none() && !tab.selected.is_empty() {
                    tab.cursor.select(Some(0));
                    tab.anchor = Some(0);
                }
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

    fn mouse(&mut self, mouse: MouseEvent, areas: &Areas) -> io::Result<bool> {
        if self.input.is_some() || self.tabs[self.active].mount_prompt.is_some() {
            return Ok(false);
        }

        let previous_tab = self.active;
        let previous_click = if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            self.last_click.take()
        } else {
            None
        };
        let point = Position::new(mouse.column, mouse.row);
        if self.delete_confirmation.is_some() {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                if areas.delete_confirm.contains(point) {
                    self.confirm_delete()?;
                } else if areas.delete_cancel.contains(point) {
                    self.delete_confirmation = None;
                }
            }
            return Ok(false);
        }
        if let Some(picker) = &mut self.open_with {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) if areas.app_items.contains(point) => {
                    let index = areas.app_first + usize::from(point.y - areas.app_items.y);
                    if !picker.launching && index < picker.names.len() {
                        picker.selection = index;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) if areas.app_open.contains(point) => {
                    picker.choose(open_with::Action::Open)?;
                }
                MouseEventKind::Down(MouseButton::Left) if areas.app_default.contains(point) => {
                    picker.choose(open_with::Action::SetDefault)?;
                }
                MouseEventKind::Down(MouseButton::Left) if !areas.app_dialog.contains(point) => {
                    self.open_with = None;
                }
                MouseEventKind::ScrollUp if areas.app_dialog.contains(point) => {
                    picker.move_selection(-3)
                }
                MouseEventKind::ScrollDown if areas.app_dialog.contains(point) => {
                    picker.move_selection(3)
                }
                _ => {}
            }
            return Ok(false);
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((menu, _)) = areas
                .menu_buttons
                .iter()
                .find(|(_, area)| area.contains(point))
            {
                self.toggle_menu(*menu);
                return Ok(false);
            }
            if let Some(open) = &self.menu {
                if areas.menu_items.contains(point) {
                    let row = areas.menu_first + usize::from(point.y - areas.menu_items.y);
                    if let Some(item) = open.menu.items().get(row) {
                        return self.menu_command(item.command);
                    }
                } else {
                    self.menu = None;
                }
                return Ok(false);
            }
        } else if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            self.menu = None;
        } else if self.menu.is_some() {
            return Ok(false);
        }
        if areas.shell.contains(point) {
            if let Some(shell) = &self.tabs[self.active].shell {
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => self.shell_focused = !shell.ended(),
                    MouseEventKind::ScrollUp => shell.scroll(3),
                    MouseEventKind::ScrollDown => shell.scroll(-3),
                    _ => {}
                }
            }
            return Ok(false);
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.shell_focused = false;
        }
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
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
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
            MouseEventKind::Down(MouseButton::Left) if areas.empty_trash_button.contains(point) => {
                self.request_empty_trash();
            }
            MouseEventKind::Down(MouseButton::Left) if areas.restore_button.contains(point) => {
                self.restore_selection()?;
            }
            MouseEventKind::Down(MouseButton::Left)
                if areas.search_button.contains(point)
                    && self.tabs[self.active].listing.is_none()
                    && self.tabs[self.active].remote_uri.is_none() =>
            {
                self.edit_search()
            }
            MouseEventKind::Down(MouseButton::Left) if areas.connect_server.contains(point) => {
                self.start_input(InputAction::ConnectServer, String::new());
            }
            MouseEventKind::Down(MouseButton::Left) if areas.location.contains(point) => {
                match areas
                    .navigation
                    .iter()
                    .position(|area| area.contains(point))
                {
                    Some(0) => self.history(true)?,
                    Some(1) => self.parent()?,
                    Some(2) => self.history(false)?,
                    _ if areas.address.contains(point) => {
                        if let Some((_, location)) = areas
                            .breadcrumbs
                            .iter()
                            .find(|(area, _)| area.contains(point))
                        {
                            self.request_directory(location.clone(), listing::Action::Navigate)?;
                        } else {
                            self.edit_location();
                        }
                    }
                    _ => {}
                }
            }

            MouseEventKind::Down(MouseButton::Left) if areas.places.contains(point) => {
                let row = usize::from(point.y - areas.places.y);
                if let Some(Some(target)) = areas.place_targets.get(row) {
                    if let view::PlaceTarget::Device(device) = target
                        && device.removable
                        && point.x >= areas.places.right().saturating_sub(3)
                    {
                        self.device_request(devices::Request::Release(device.key.clone()))?;
                    } else {
                        self.visit_place(target)?;
                    }
                }
            }
            MouseEventKind::ScrollUp if areas.places.contains(point) => {
                self.sidebar_offset = self.sidebar_offset.saturating_sub(3);
            }
            MouseEventKind::ScrollDown if areas.places.contains(point) => {
                self.sidebar_offset = (self.sidebar_offset + 3).min(areas.sidebar_scroll_limit);
            }
            MouseEventKind::Down(MouseButton::Right) if files.contains(point) => {
                let index = Self::item_at(&self.tabs[self.active], files, point);
                self.open_context(index, Some(point));
            }
            MouseEventKind::Down(MouseButton::Left)
                if pane.is_some() && self.tabs[self.active].listing.is_none() =>
            {
                if let Some(index) = Self::item_at(&self.tabs[self.active], files, point) {
                    self.tabs[self.active].select(index, mouse.modifiers);
                    let double_click = previous_click.is_some_and(|(previous, time)| {
                        previous_tab == self.active
                            && mouse.modifiers.is_empty()
                            && previous == index
                            && time.elapsed() <= Duration::from_millis(450)
                    });
                    if mouse.modifiers.is_empty() && !self.tabs[self.active].trash {
                        if double_click {
                            self.open()?;
                        } else {
                            self.last_click = Some((index, Instant::now()));
                        }
                    }
                } else if mouse.modifiers.is_empty() {
                    self.tabs[self.active].clear_selection();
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
        Ok(false)
    }
}

mod bookmarks;
mod desktop;
mod devices;
mod icon_font;
mod kitty_graphics;
mod listing;
mod menu;
mod mount;
mod open_with;
mod remote;
mod remote_transfer;
mod search;
mod shell;
mod sixel;
mod transfer;
mod trash;
use listing::Location;
use search::Search;
mod view;
use transfer::{Clipboard, Mode, Transfer};
use view::{Areas, TAB_WIDTH, draw, visible_tabs};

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
        let busy =
            browser.tabs.iter().any(|tab| {
                tab.listing.is_some() || tab.search.as_ref().is_some_and(Search::running)
            }) || browser.transfer.is_some()
                || !browser.children.is_empty()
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
                if !matches!(
                    mouse.kind,
                    MouseEventKind::Moved | MouseEventKind::Up(_) | MouseEventKind::Drag(_)
                ) =>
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

fn launch_location(argument: &OsStr) -> io::Result<Location> {
    use gio::prelude::FileExt;

    if let Some(uri) = argument.to_str().filter(|text| {
        text.split_once("://")
            .is_some_and(|(scheme, _)| !scheme.contains('/'))
    }) {
        if !bookmarks::is_safe_location_uri(uri) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an escaped URI without an embedded password",
            ));
        }
        let file = gio::File::for_uri(uri);
        return Ok(match file.path() {
            Some(path) => Location::Local(path),
            None => Location::Remote(file.uri().to_string()),
        });
    }
    std::path::absolute(argument).map(Location::Local)
}

fn launch_item(location: &Location) -> io::Result<(Location, OsString, bool)> {
    use gio::prelude::FileExt;

    let no_parent = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Requested item must have a parent folder and a name",
        )
    };
    let (parent, identity, name) = match location {
        Location::Local(path) => {
            let parent = path.parent().ok_or_else(no_parent)?.canonicalize()?;
            let name = path.file_name().ok_or_else(no_parent)?.to_os_string();
            (Location::Local(parent), name.clone(), name)
        }
        Location::Remote(uri) => {
            let file = gio::File::for_uri(uri);
            let parent = file.parent().ok_or_else(no_parent)?;
            let name = file.basename().ok_or_else(no_parent)?.into_os_string();
            (Location::Remote(parent.uri().to_string()), uri.into(), name)
        }
    };
    Ok((parent, identity, name.as_encoded_bytes().starts_with(b".")))
}

fn ghostty_command(executable: &Path) -> Command {
    let mut command = Command::new("ghostty");
    command
        .args([
            "--window-padding-x=0",
            "--window-padding-y=0",
            "--window-padding-balance=false",
            "--window-padding-color=extend-always",
            "--window-decoration=none",
            "--gtk-single-instance=false",
            "--class=io.github.soltros.TuitoolsFiles",
            "-e",
        ])
        .arg(executable);

    command
}

fn main() -> io::Result<()> {
    const USAGE: &str = "Usage: tuitools-files [--ghostty-window] [DIRECTORY]
       tuitools-files [--ghostty-window] --select ITEM [ITEM ...]
       tuitools-files [--ghostty-window] --properties ITEM [ITEM ...]
       tuitools-files --file-manager-service";
    let mut arguments = env::args_os().skip(1).peekable();
    if arguments
        .next_if(|argument| argument == "--file-manager-service")
        .is_some()
    {
        if arguments.next().is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
        }
        return desktop::serve();
    }
    let ghostty_window = arguments
        .next_if(|argument| argument == "--ghostty-window")
        .is_some();
    let properties = arguments
        .next_if(|argument| argument == "--properties")
        .is_some();
    let select = properties
        || arguments
            .next_if(|argument| argument == "--select")
            .is_some();
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
    let targets = arguments.collect::<Vec<_>>();
    if !select && targets.len() == 1 && (targets[0] == "--help" || targets[0] == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let mut reveal = BTreeSet::new();
    let mut show_hidden = false;
    let targets = targets
        .iter()
        .map(|arg| launch_location(arg))
        .collect::<io::Result<Vec<_>>>()?;
    let directory = if select {
        let mut parent = None;
        for target in &targets {
            let (folder, identity, hidden) = launch_item(target)?;
            if parent.as_ref().is_some_and(|previous| previous != &folder) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Items to select must share a parent folder",
                ));
            }
            parent = Some(folder);
            reveal.insert(identity);
            show_hidden |= hidden;
        }
        parent.ok_or_else(invalid)?
    } else {
        match targets.as_slice() {
            [] => Location::Local(env::current_dir()?),
            [target] => target.clone(),
            _ => return Err(invalid()),
        }
    };
    if ghostty_window {
        let executable = env::current_exe()?;
        let mut launch_arguments = Vec::new();
        if select {
            launch_arguments.push(OsStr::new(if properties {
                "--properties"
            } else {
                "--select"
            }));
            launch_arguments.extend(targets.iter().map(Location::argument));
        } else {
            launch_arguments.push(directory.argument());
        }
        let error = ghostty_command(&executable).args(launch_arguments).exec();
        return Err(io::Error::new(
            error.kind(),
            format!("Could not launch Ghostty: {error}"),
        ));
    }
    let mut browser = Browser::start(directory, reveal, show_hidden)?;
    browser.show_info = properties;
    let mut terminal = ratatui::try_init()?;
    let result = execute!(
        stdout(),
        EnableMouseCapture,
        EnableBracketedPaste,
        EnableFocusChange
    )
    .and_then(|()| run(&mut terminal, &mut browser));
    let mouse_cleanup = execute!(
        stdout(),
        DisableFocusChange,
        DisableMouseCapture,
        DisableBracketedPaste
    );
    let terminal_cleanup = ratatui::try_restore();
    result.and(mouse_cleanup).and(terminal_cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_delete_requires_confirmation_and_does_not_follow_links() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("files");
        let selected = directory.join("selected");
        let outside = workspace.path().join("outside");
        fs::create_dir_all(&selected).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), "untouched").unwrap();
        fs::write(selected.join("contents"), "delete").unwrap();
        std::os::unix::fs::symlink(&outside, selected.join("link")).unwrap();
        let mut browser = Browser::new(directory).unwrap();
        wait_for_listing(&mut browser);
        browser
            .key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE))
            .unwrap();
        let delete = KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT);
        browser.key(delete).unwrap();
        assert!(selected.exists());
        browser
            .key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(selected.exists());
        browser.key(delete).unwrap();
        browser
            .key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.transfer.is_some() {
            assert!(Instant::now() < deadline);
            browser.poll_transfer();
            std::thread::sleep(Duration::from_millis(1));
        }
        wait_for_listing(&mut browser);
        assert!(!selected.exists());
        assert_eq!(
            fs::read_to_string(outside.join("keep")).unwrap(),
            "untouched"
        );
        assert!(browser.tabs[0].entries.is_empty());
    }

    #[test]
    fn new_empty_file_selects_the_result_and_does_not_replace_existing_content() {
        let directory = tempfile::tempdir().unwrap();
        let existing = directory.path().join("existing");
        fs::write(&existing, "keep").unwrap();
        let mut browser = Browser::new(directory.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);
        assert!(!browser.menu_command(menu::Command::NewFile).unwrap());
        browser.input.as_mut().unwrap().text = "existing".into();
        assert_eq!(
            browser.submit_input().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(existing).unwrap(), "keep");

        browser.input.as_mut().unwrap().text = "new file".into();
        browser.submit_input().unwrap();
        wait_for_listing(&mut browser);
        let tab = &browser.tabs[0];
        assert_eq!(tab.entries[tab.cursor.selected().unwrap()].name, "new file");
        assert_eq!(
            fs::metadata(directory.path().join("new file"))
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn select_pattern_replaces_the_selection_via_keyboard() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.txt", "貝.pdf", "猫.pdf", "two.pdf", "z.PDF"] {
            fs::write(directory.path().join(name), "").unwrap();
        }
        let mut browser = Browser::new(directory.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);
        browser
            .key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL))
            .unwrap();
        for ch in "?.pdf".chars() {
            browser
                .key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
                .unwrap();
        }
        browser
            .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        let tab = &browser.tabs[0];
        let selected: Vec<_> = tab
            .selected
            .iter()
            .map(|&i| tab.entries[i].name.as_os_str())
            .collect();
        assert_eq!(selected, [OsStr::new("猫.pdf"), OsStr::new("貝.pdf")]);
        assert_eq!(tab.cursor.selected(), tab.selected.first().copied());
    }

    #[test]
    fn startup_reveals_only_requested_items_including_dotfiles() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["aaa", ".hidden file", "wanted"] {
            fs::write(directory.path().join(name), "").unwrap();
        }
        let uri = format!("file://{}/.hidden%20file", directory.path().display());
        let (folder, hidden, show_hidden) =
            launch_item(&launch_location(OsStr::new(&uri)).unwrap()).unwrap();
        let mut browser = Browser::start(
            folder,
            BTreeSet::from([hidden, "wanted".into()]),
            show_hidden,
        )
        .unwrap();
        wait_for_listing(&mut browser);
        let tab = &browser.tabs[0];
        let selected: Vec<_> = tab
            .selected
            .iter()
            .map(|&index| tab.entries[index].name.as_os_str())
            .collect();
        assert_eq!(selected, [OsStr::new(".hidden file"), OsStr::new("wanted")]);
        assert_eq!(tab.cursor.selected(), tab.selected.first().copied());
    }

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
        tab.select(0, KeyModifiers::NONE);
        tab.move_cursor(3, KeyModifiers::CONTROL);
        assert_eq!(tab.cursor.selected(), Some(3));
        assert_eq!(tab.selected, BTreeSet::from([0]));
        tab.select(3, KeyModifiers::CONTROL);
        assert_eq!(tab.selected, BTreeSet::from([0, 3]));
        tab.select(3, KeyModifiers::CONTROL);
        assert_eq!(tab.selected, BTreeSet::from([0]));
        assert_eq!(tab.cursor.selected(), Some(3));
    }

    #[test]
    fn navigation_commits_only_the_latest_successful_load() {
        let root = tempfile::tempdir().unwrap();
        let one = root.path().join("one");
        let two = root.path().join("two");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        fs::write(two.join("file"), "").unwrap();
        let mut browser = Browser::new(root.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);
        let original = browser.tabs[0].directory.clone();

        browser.navigate(one).unwrap();
        browser.navigate(two.clone()).unwrap();
        assert_eq!(browser.tabs[0].directory, original);
        assert!(browser.tabs[0].back.is_empty());
        wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].directory, two.canonicalize().unwrap());
        assert_eq!(browser.tabs[0].entries[0].name, "file");
        assert!(browser.tabs[0].back == [Location::Local(original.clone())]);

        browser.navigate(root.path().join("missing")).unwrap();
        wait_for_listing(&mut browser);
        assert!(
            browser
                .status
                .as_deref()
                .unwrap()
                .contains("Could not open")
        );
        assert_eq!(browser.tabs[0].directory, two.canonicalize().unwrap());

        browser.history(true).unwrap();
        wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].directory, original);
    }

    pub(crate) fn wait_for_listing(browser: &mut Browser) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.tabs.iter().any(|tab| tab.listing.is_some()) {
            assert!(Instant::now() < deadline, "listing worker timed out");
            browser.poll_directories();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn test_tab() -> Tab {
        let entries = (0..5)
            .map(|index| Entry {
                name: index.to_string().into(),
                directory: false,
                metadata: None,
                trashed: None,
                remote_uri: None,
            })
            .collect();
        Tab::new(PathBuf::from("/"), entries, false)
    }
}
