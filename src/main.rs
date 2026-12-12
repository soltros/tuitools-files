use std::{
    collections::{BTreeSet, HashMap},
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Position, Rect},
    widgets::ListState,
};

const MAX_HISTORY: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StatusTone {
    #[default]
    Info,
    Success,
    Error,
}

struct Entry {
    name: OsString,
    directory: bool,
    metadata: Option<fs::Metadata>,
    remote_size: Option<u64>,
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

    fn byte_len(&self) -> u64 {
        if self.directory {
            return 0;
        }
        self.metadata
            .as_ref()
            .map(fs::Metadata::len)
            .or(self.remote_size)
            .unwrap_or(0)
    }

    fn is_symlink(&self) -> bool {
        self.metadata.as_ref().is_some_and(fs::Metadata::is_symlink)
    }

    fn is_executable(&self) -> bool {
        !self.directory
            && !self.is_symlink()
            && self
                .metadata
                .as_ref()
                .is_some_and(|meta| meta.permissions().mode() & 0o111 != 0)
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
            remote_size: None,
            trashed: None,
            remote_uri: None,
        }
    }
}

struct Tab {
    directory: PathBuf,
    entries: Vec<Entry>,
    filtered_out: Vec<Entry>,
    folder_count: usize,
    listed_bytes: u64,
    cursor: ListState,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    view_mode: sort::ViewMode,
    sort: sort::SortConfig,
    filter: Option<sort::TextBuffer>,
    filter_editing: bool,
    tile_columns: usize,
    tile_offset: usize,
    compact_rows: usize,
    compact_columns: usize,
    compact_offset: usize,
    page_rows: usize,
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
    fn new(directory: PathBuf, mut entries: Vec<Entry>, show_hidden: bool) -> Self {
        let sort = sort::SortConfig::default();
        sort::sort_entries(&mut entries, sort);
        let (folder_count, listed_bytes) = Self::summarize(&entries);
        Self {
            directory,
            entries,
            filtered_out: Vec::new(),
            folder_count,
            listed_bytes,
            cursor: ListState::default(),
            selected: BTreeSet::new(),
            anchor: None,
            view_mode: sort::ViewMode::Icons,
            sort,
            filter: None,
            filter_editing: false,
            tile_columns: 1,
            tile_offset: 0,
            compact_rows: 1,
            compact_columns: 1,
            compact_offset: 0,
            page_rows: 10,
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

    fn summarize(entries: &[Entry]) -> (usize, u64) {
        let mut folders = 0usize;
        let mut bytes = 0u64;
        for entry in entries {
            if entry.directory {
                folders += 1;
            } else {
                bytes = bytes.saturating_add(entry.byte_len());
            }
        }
        (folders, bytes)
    }

    fn update_summary(&mut self) {
        let (folders, bytes) = Self::summarize(&self.entries);
        self.folder_count = folders;
        self.listed_bytes = bytes;
    }

    fn total_entries(&self) -> usize {
        self.entries.len() + self.filtered_out.len()
    }

    fn selected_bytes(&self) -> u64 {
        self.selected
            .iter()
            .filter_map(|&index| self.entries.get(index))
            .map(Entry::byte_len)
            .fold(0, u64::saturating_add)
    }

    fn push_history(stack: &mut Vec<Location>, location: Location) {
        if stack.len() >= MAX_HISTORY {
            stack.remove(0);
        }
        stack.push(location);
    }

    fn apply_sort_and_filter(&mut self, preserve_selection: bool) {
        let prev_cursor_id = preserve_selection
            .then(|| {
                self.cursor
                    .selected()
                    .and_then(|i| self.entries.get(i))
                    .map(|e| e.identity().to_os_string())
            })
            .flatten();
        let prev_selected_ids: BTreeSet<OsString> = if preserve_selection {
            self.selected
                .iter()
                .filter_map(|&i| self.entries.get(i))
                .map(|e| e.identity().to_os_string())
                .collect()
        } else {
            BTreeSet::new()
        };

        // Recombine all entries, sort, then re-split by active filter.
        self.entries.append(&mut self.filtered_out);
        if self.search.is_none() {
            sort::sort_entries(&mut self.entries, self.sort);
        }
        if let Some(query) = self
            .filter
            .as_ref()
            .map(|buf| buf.text.as_str())
            .filter(|q| !q.trim().is_empty())
        {
            let mut matching = Vec::with_capacity(self.entries.len());
            let mut hidden = Vec::new();
            for entry in self.entries.drain(..) {
                let name = entry.name.to_string_lossy();
                if ops::filter_matches(query, &name) {
                    matching.push(entry);
                } else {
                    hidden.push(entry);
                }
            }
            self.entries = matching;
            self.filtered_out = hidden;
        }
        self.update_summary();

        if preserve_selection {
            let mut selected = BTreeSet::new();
            let mut cursor = None;
            for (index, entry) in self.entries.iter().enumerate() {
                let id = entry.identity();
                if prev_selected_ids.contains(id) {
                    selected.insert(index);
                }
                if prev_cursor_id.as_deref() == Some(id) {
                    cursor = Some(index);
                }
            }
            let cursor = cursor.or_else(|| selected.first().copied());
            self.selected = selected;
            self.cursor.select(cursor);
            self.anchor = cursor;
        } else {
            let first = (!self.entries.is_empty()).then_some(0);
            self.cursor = ListState::default().with_selected(first);
            self.selected = first.into_iter().collect();
            self.anchor = first;
            self.tile_offset = 0;
            self.compact_offset = 0;
        }
    }

    fn clear_filter(&mut self) {
        self.filter = None;
        self.filter_editing = false;
        if !self.filtered_out.is_empty() {
            self.apply_sort_and_filter(true);
        }
    }

    fn select(&mut self, index: usize, modifiers: KeyModifiers) {
        if index >= self.entries.len() {
            return;
        }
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

    fn scroll_viewport(&mut self, delta: isize) {
        if self.entries.is_empty() {
            return;
        }
        match self.view_mode {
            sort::ViewMode::Icons | sort::ViewMode::Gallery => {
                let cols = self.tile_columns.max(1);
                let total_rows = self.entries.len().div_ceil(cols);
                let visible_rows = self.page_rows.max(1);
                let max_offset = total_rows.saturating_sub(visible_rows);
                self.tile_offset = self
                    .tile_offset
                    .saturating_add_signed(delta)
                    .min(max_offset);
            }
            sort::ViewMode::Compact => {
                let rows = self.compact_rows.max(1);
                let total_cols = self.entries.len().div_ceil(rows);
                let visible_cols = self.compact_columns.max(1);
                let max_offset = total_cols.saturating_sub(visible_cols);
                self.compact_offset = self
                    .compact_offset
                    .saturating_add_signed(delta)
                    .min(max_offset);
            }
            sort::ViewMode::Details
            | sort::ViewMode::Plain
            | sort::ViewMode::Columns
            | sort::ViewMode::List => {
                let visible = self.page_rows.max(1);
                let max_offset = self.entries.len().saturating_sub(visible);
                let next = self
                    .cursor
                    .offset()
                    .saturating_add_signed(delta)
                    .min(max_offset);
                *self.cursor.offset_mut() = next;
                // Keep cursor inside viewport only if a cursor exists and we scrolled past it?
                // Like modern GUI file managers, scrolling moves the viewport without altering selection!
            }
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
                    .replace(char::is_control, "")
            };
        }
        self.directory
            .file_name()
            .unwrap_or(self.directory.as_os_str())
            .to_string_lossy()
            .replace(char::is_control, "")
    }
}

#[derive(Clone, Copy)]
struct Split {
    other: usize,
    active_left: bool,
}

enum InputAction {
    Location,
    NewFolder,
    NewFile,
    Search,
    SelectPattern,
    Rename(Location),
    CreateSymlink(PathBuf),
    Compress(Vec<PathBuf>),
}

struct Input {
    buffer: sort::TextBuffer,
    action: InputAction,
}

impl Input {
    fn label(&self) -> &'static str {
        match self.action {
            InputAction::Location => "Location",
            InputAction::NewFolder => "New folder",
            InputAction::NewFile => "New file",
            InputAction::Search => "Search filenames",
            InputAction::SelectPattern => "Select by pattern",
            InputAction::Rename(_) => "Rename",
            InputAction::CreateSymlink(_) => "Symbolic link name",
            InputAction::Compress(_) => "Archive name",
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
    maximize_panel: bool,
    show_info: bool,
    show_icons: bool,
    settings: settings::Settings,
    menu: Option<menu::Open>,
    open_with: Option<open_with::Picker>,
    terminal_reset: bool,
    plugins: Vec<plugins::Plugin>,
    plugin_tasks: Vec<plugins::Running>,
    bulk_rename: Option<ops::BulkRename>,
    connect_dialog: Option<connect::Dialog>,
    shell_focused: bool,
    preview: preview::Preview,
    disk_space: ops::DiskSpaceCache,
    owners: ops::OwnerCache,
    undo: ops::UndoStack,
    clipboard: Option<Clipboard>,
    transfer: Option<Transfer>,
    delete_confirmation: Option<DeleteConfirmation>,
    places: Vec<(&'static str, PathBuf)>,
    bookmarks: Vec<bookmarks::Bookmark>,
    device_monitor: Option<devices::Monitor>,
    devices: Vec<devices::Device>,
    device_busy: bool,
    releasing: Option<Location>,
    input: Option<Input>,
    status: Option<String>,
    status_tone: StatusTone,
    children: Vec<(Child, Instant)>,
    last_click: Option<(usize, Instant)>,
    /// Tracks whether viewport was manually scrolled via mouse wheel so render doesn't snap back.
    manual_scroll: bool,
}

impl Browser {
    #[cfg(test)]
    fn new(directory: PathBuf) -> io::Result<Self> {
        let mut browser = Self::start(Location::Local(directory), BTreeSet::new(), false)?;
        browser.split = None;
        browser.maximize_panel = false;
        browser.tabs.truncate(1);
        browser.tabs[0].view_mode = sort::ViewMode::Icons;
        Ok(browser)
    }

    fn start(target: Location, reveal: BTreeSet<OsString>, show_hidden: bool) -> io::Result<Self> {
        let settings = settings::Settings::load();
        let (mut plugins, plugin_errors) = plugins::load_all();
        for plugin in &mut plugins {
            plugin.enabled = !settings.disabled_plugins.contains(&plugin.id);
        }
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
        tab.view_mode = settings.default_view;
        tab.listing = Some(listing::Job::start(target, action, show_hidden)?);
        let (bookmarks, mut status, mut status_tone) = match bookmarks::load() {
            Ok(bookmarks) => (bookmarks, None, StatusTone::Info),
            Err(error) => (
                Vec::new(),
                Some(format!("Could not load bookmarks: {error}")),
                StatusTone::Error,
            ),
        };
        if status.is_none()
            && let Some(error) = plugin_errors.first()
        {
            status = Some(format!("Plugin load skipped: {error}"));
            status_tone = StatusTone::Error;
        }
        let mut browser = Self {
            tabs: vec![tab],
            active: 0,
            split: None,
            maximize_panel: false,
            show_info: settings.show_info,
            show_icons: settings.show_icons,
            settings,
            menu: None,
            open_with: None,
            terminal_reset: false,
            plugins,
            plugin_tasks: Vec::new(),
            bulk_rename: None,
            connect_dialog: None,
            shell_focused: false,
            preview: preview::Preview::default(),
            disk_space: ops::DiskSpaceCache::default(),
            owners: ops::OwnerCache::default(),
            undo: ops::UndoStack::default(),
            clipboard: None,
            transfer: None,
            delete_confirmation: None,
            places,
            bookmarks,
            device_monitor: None,
            devices: Vec::new(),
            device_busy: false,
            releasing: None,
            input: None,
            status,
            status_tone,
            children: Vec::new(),
            last_click: None,
            manual_scroll: false,
        };
        browser.toggle_split()?;
        Ok(browser)
    }

    fn set_status(&mut self, tone: StatusTone, message: impl Into<String>) {
        self.status_tone = tone;
        self.status = Some(message.into());
    }

    fn clear_status(&mut self) {
        self.status = None;
        self.status_tone = StatusTone::Info;
    }

    pub(crate) fn has_recent_launch(&self) -> bool {
        self.children
            .iter()
            .any(|(_, started)| started.elapsed() < Duration::from_secs(2))
    }

    fn duplicate_location(tab: &Tab) -> io::Result<Tab> {
        let target = tab
            .listing
            .as_ref()
            .map_or_else(|| tab.location(), |job| job.target.clone());
        let mut new_tab = Tab::new(tab.directory.clone(), Vec::new(), tab.show_hidden);
        new_tab.view_mode = tab.view_mode;
        new_tab.sort = tab.sort;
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

    fn close_tab(&mut self, index: usize) -> bool {
        if self.tabs.len() == 1 {
            return self.transfer.is_none();
        }
        if index >= self.tabs.len() {
            return false;
        }
        if index == self.active {
            let next = self
                .split
                .take()
                .map_or(self.active.min(self.tabs.len() - 2), |split| {
                    split.other - usize::from(split.other > self.active)
                });
            self.maximize_panel = false;
            self.tabs.remove(index);
            self.switch_tab(next);
        } else {
            if let Some(split) = &mut self.split {
                if split.other == index {
                    self.split = None;
                    self.maximize_panel = false;
                } else if split.other > index {
                    split.other -= 1;
                }
            }
            self.tabs.remove(index);
            if self.active > index {
                self.active -= 1;
            }
        }
        false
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
        tab.view_mode = self.tabs[self.active].view_mode;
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
                self.set_status(StatusTone::Info, "Trash is already empty");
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
        self.clear_status();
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
                .filter_map(|&index| tab.entries.get(index)?.trashed.as_ref())
                .map(|item| Location::Remote(item.uri.clone()))
                .collect()
        } else {
            self.selected_paths()
        };
        if paths.is_empty() {
            self.set_status(StatusTone::Info, "Select at least one item first");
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
            .filter_map(|&index| tab.entries.get(index)?.trashed.as_ref())
            .map(|item| Location::Remote(item.uri.clone()))
            .collect();
        if paths.is_empty() {
            self.set_status(StatusTone::Info, "Select at least one item to restore");
        } else {
            self.transfer = Some(Transfer::restore(paths)?);
            self.clear_status();
        }
        Ok(())
    }

    fn toggle_split(&mut self) -> io::Result<()> {
        if self.split.is_some() {
            self.maximize_panel = !self.maximize_panel;
        } else {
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
            self.maximize_panel = false;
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
        self.clear_status();
        self.last_click = None;
        self.manual_scroll = false;
        self.preview.invalidate_parent();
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
        sort::sort_entries(&mut entries, sort::SortConfig::default());
        Ok(entries)
    }

    fn set_listing(tab: &mut Tab, mut entries: Vec<Entry>, preferred: Option<&OsString>) {
        if tab.search.is_none() {
            sort::sort_entries(&mut entries, tab.sort);
        }
        tab.filtered_out.clear();
        tab.filter = None;
        tab.filter_editing = false;
        let cursor =
            preferred.and_then(|name| entries.iter().position(|entry| &entry.name == name));
        tab.entries = entries;
        tab.update_summary();
        tab.cursor = ListState::default().with_selected(cursor);
        tab.selected = cursor.into_iter().collect();
        tab.anchor = cursor;
        tab.tile_offset = 0;
        tab.compact_offset = 0;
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
        mut entries: Vec<Entry>,
        show_hidden: bool,
        preferred: Option<&OsString>,
    ) {
        if let Some(preferred) = preferred {
            Self::set_listing(tab, entries, Some(preferred));
            tab.show_hidden = show_hidden;
            return;
        }
        if tab.search.is_none() {
            sort::sort_entries(&mut entries, tab.sort);
        }
        let prev_selected: BTreeSet<OsString> = tab
            .selected
            .iter()
            .filter_map(|&index| tab.entries.get(index))
            .map(|entry| entry.identity().to_os_string())
            .collect();
        let prev_cursor = tab
            .cursor
            .selected()
            .and_then(|index| tab.entries.get(index))
            .map(|entry| entry.identity().to_os_string());
        let prev_anchor = tab
            .anchor
            .and_then(|index| tab.entries.get(index))
            .map(|entry| entry.identity().to_os_string());

        tab.filtered_out.clear();
        tab.entries = entries;
        if let Some(query) = tab
            .filter
            .as_ref()
            .map(|b| b.text.as_str())
            .filter(|q| !q.trim().is_empty())
        {
            let mut matching = Vec::with_capacity(tab.entries.len());
            let mut hidden = Vec::new();
            for entry in tab.entries.drain(..) {
                if ops::filter_matches(query, &entry.name.to_string_lossy()) {
                    matching.push(entry);
                } else {
                    hidden.push(entry);
                }
            }
            tab.entries = matching;
            tab.filtered_out = hidden;
        }

        let lookup: HashMap<&OsStr, usize> = tab
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.identity(), index))
            .collect();
        let selected: BTreeSet<_> = prev_selected
            .iter()
            .filter_map(|id| lookup.get(id.as_os_str()).copied())
            .collect();
        let cursor = prev_cursor
            .as_deref()
            .and_then(|id| lookup.get(id).copied())
            .or_else(|| selected.first().copied());
        let anchor = prev_anchor
            .as_deref()
            .and_then(|id| lookup.get(id).copied())
            .or(cursor);
        tab.update_summary();
        tab.cursor.select(cursor);
        tab.selected = selected;
        tab.anchor = anchor;
        tab.show_hidden = show_hidden;
    }

    fn refresh_listing(&mut self, show_hidden: bool) -> io::Result<()> {
        self.disk_space.invalidate();
        self.preview.invalidate_parent();
        Self::refresh_tab(&mut self.tabs[self.active], show_hidden)?;
        self.last_click = None;
        self.clear_status();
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
        self.clear_status();
        self.last_click = None;
        self.manual_scroll = false;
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
                        self.status_tone = StatusTone::Error;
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
                        self.status_tone = StatusTone::Info;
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
                            Tab::push_history(&mut tab.back, previous);
                            tab.forward.clear();
                        }
                        listing::Action::Back => {
                            tab.back.pop();
                            Tab::push_history(&mut tab.forward, previous);
                        }
                        listing::Action::Forward => {
                            tab.forward.pop();
                            Tab::push_history(&mut tab.back, previous);
                        }
                        _ => {}
                    }
                }
            }
            if index == self.active {
                self.last_click = None;
                self.manual_scroll = false;
                self.preview.invalidate_parent();
                self.disk_space.invalidate();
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
                    search::Update::Matches(entries) => {
                        tab.entries.extend(entries);
                        tab.update_summary();
                    }
                    search::Update::Finished(Ok((skipped, truncated)))
                        if index == self.active && (skipped > 0 || truncated) =>
                    {
                        self.status_tone = StatusTone::Info;
                        let mut msg = format!("{} matches", tab.entries.len());
                        if truncated {
                            msg.push_str(" (limit reached)");
                        }
                        if skipped > 0 {
                            msg.push_str(&format!(" · {skipped} entries could not be read"));
                        }
                        self.status = Some(msg);
                    }
                    search::Update::Finished(Err(error)) if index == self.active => {
                        self.status_tone = StatusTone::Error;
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
            self.set_status(
                StatusTone::Info,
                "Press R to restore the selection to its original location",
            );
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
        self.children.push((child, Instant::now()));
        Ok(())
    }

    fn poll_launches(&mut self) -> bool {
        let mut changed = false;
        self.children
            .retain_mut(|(child, _)| match child.try_wait() {
                Ok(None) => true,
                Ok(Some(exit)) if exit.success() => false,
                Ok(Some(exit)) => {
                    changed = true;
                    self.status_tone = StatusTone::Error;
                    self.status = Some(format!("Open failed ({exit})"));
                    false
                }
                Err(error) => {
                    changed = true;
                    self.status_tone = StatusTone::Error;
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
        self.input = Some(Input {
            buffer: sort::TextBuffer::new(text),
            action,
        });
        self.clear_status();
    }

    fn start_input_with_cursor(&mut self, action: InputAction, text: String, cursor: usize) {
        self.input = Some(Input {
            buffer: sort::TextBuffer::with_cursor(text, cursor),
            action,
        });
        self.clear_status();
    }

    fn select_pattern(&mut self, pattern: &str) -> io::Result<()> {
        if pattern.is_empty() {
            return Ok(());
        }
        let tab = &mut self.tabs[self.active];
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
                ops::glob_match(pattern, &name.to_string_lossy()).then_some(index)
            })
            .collect();
        let matched = tab.selected.len();
        if let Some(first) = tab.selected.first().copied() {
            tab.cursor.select(Some(first));
            tab.anchor = Some(first);
            self.set_status(
                StatusTone::Success,
                format!("Selected {matched} items matching \"{pattern}\""),
            );
        } else {
            self.set_status(StatusTone::Info, "No items matched the pattern");
        }
        Ok(())
    }

    fn start_rename(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.selected.len() > 1 && tab.remote_uri.is_none() && !tab.trash && tab.search.is_none()
        {
            self.start_bulk_rename();
            return;
        }
        if tab.selected.len() != 1 {
            self.set_status(StatusTone::Info, "Select one item to rename");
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
            // Place cursor right before the file extension for non-directories (like Thunar/Finder).
            let cursor = if !entry.directory
                && let Some(dot) = text.rfind('.')
                && dot > 0
            {
                dot
            } else {
                text.len()
            };
            let source = entry.remote_uri.as_ref().map_or_else(
                || Location::Local(tab.directory.join(&entry.name)),
                |uri| Location::Remote(uri.clone()),
            );
            self.start_input_with_cursor(InputAction::Rename(source), text, cursor);
        }
    }

    fn start_bulk_rename(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() || tab.search.is_some() {
            self.set_status(
                StatusTone::Info,
                "Bulk rename requires a local folder listing",
            );
            return;
        }
        let originals: Vec<OsString> = tab
            .selected
            .iter()
            .filter_map(|&index| tab.entries.get(index))
            .map(|entry| entry.name.clone())
            .collect();
        if originals.is_empty() {
            self.set_status(StatusTone::Info, "Select items to bulk rename");
            return;
        }
        self.bulk_rename = Some(ops::BulkRename::new(tab.directory.clone(), originals));
        self.shell_focused = false;
        self.clear_status();
    }

    fn duplicate_selection(&mut self) -> io::Result<()> {
        if self.transfer.is_some() || self.device_busy {
            return Ok(());
        }
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() {
            self.set_status(StatusTone::Info, "Duplicate requires local items");
            return Ok(());
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.set_status(StatusTone::Info, "Select at least one item to duplicate");
            return Ok(());
        }
        self.transfer = Some(Transfer::duplicate(paths)?);
        self.clear_status();
        Ok(())
    }

    fn copy_path_to_clipboard(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        let paths = self.selected_paths();
        let text = if paths.is_empty() {
            tab.location().label()
        } else {
            paths
                .iter()
                .map(Location::label)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let via = ops::copy_to_system_clipboard(&text)?;
        let count = paths.len().max(1);
        self.set_status(
            StatusTone::Success,
            format!(
                "Copied {} {} via {via}",
                count,
                if count == 1 { "path" } else { "paths" }
            ),
        );
        Ok(())
    }

    fn start_symlink(&mut self) {
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() || tab.listing.is_some() {
            self.set_status(
                StatusTone::Info,
                "Symbolic links can only be created in local folders",
            );
            return;
        }
        let target = tab
            .cursor
            .selected()
            .and_then(|i| tab.entries.get(i))
            .map(|e| tab.directory.join(&e.name))
            .or_else(|| {
                self.clipboard.as_ref().and_then(|cb| {
                    cb.paths.first().and_then(|loc| match loc {
                        Location::Local(p) => Some(p.clone()),
                        Location::Remote(_) => None,
                    })
                })
            });
        let Some(target) = target else {
            self.set_status(
                StatusTone::Info,
                "Select an item or copy a local path first",
            );
            return;
        };
        let suggested = target
            .file_name()
            .and_then(OsStr::to_str)
            .map(|name| format!("Link to {name}"))
            .unwrap_or_else(|| "link".into());
        self.start_input(InputAction::CreateSymlink(target), suggested);
    }

    fn toggle_executable(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() {
            self.set_status(StatusTone::Info, "Permissions require a local file");
            return Ok(());
        }
        let Some(entry) = tab.cursor.selected().and_then(|i| tab.entries.get(i)) else {
            self.set_status(StatusTone::Info, "Select a file first");
            return Ok(());
        };
        if entry.directory || entry.is_symlink() {
            self.set_status(StatusTone::Info, "Select a regular file to toggle +x");
            return Ok(());
        }
        let path = tab.directory.join(&entry.name);
        let meta = fs::metadata(&path)?;
        let mut perms = meta.permissions();
        let mode = perms.mode();
        let make_exec = mode & 0o111 == 0;
        let new_mode = if make_exec {
            mode | 0o111
        } else {
            mode & !0o111
        };
        perms.set_mode(new_mode);
        fs::set_permissions(&path, perms)?;
        self.refresh_tabs();
        self.set_status(
            StatusTone::Success,
            if make_exec {
                "Marked file as executable (+x)"
            } else {
                "Removed executable permission (-x)"
            },
        );
        Ok(())
    }

    fn start_compress(&mut self) {
        if self.transfer.is_some() {
            return;
        }
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() || tab.search.is_some() {
            self.set_status(StatusTone::Info, "Compress requires local items");
            return;
        }
        let sources: Vec<PathBuf> = self
            .selected_paths()
            .into_iter()
            .filter_map(|loc| match loc {
                Location::Local(p) => Some(p),
                Location::Remote(_) => None,
            })
            .collect();
        if sources.is_empty() {
            self.set_status(StatusTone::Info, "Select items to compress");
            return;
        }
        let default_name = if sources.len() == 1 {
            let stem = sources[0]
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("archive");
            format!("{stem}.tar.gz")
        } else {
            format!("{}.tar.gz", tab.title())
        };
        let cursor = default_name.find('.').unwrap_or(default_name.len());
        self.start_input_with_cursor(InputAction::Compress(sources), default_name, cursor);
    }

    fn extract_selected(&mut self) -> io::Result<()> {
        if self.transfer.is_some() {
            return Ok(());
        }
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() {
            self.set_status(StatusTone::Info, "Extract requires a local archive");
            return Ok(());
        }
        let Some(entry) = tab.cursor.selected().and_then(|i| tab.entries.get(i)) else {
            self.set_status(StatusTone::Info, "Select an archive to extract");
            return Ok(());
        };
        if entry.directory || !transfer::is_archive(&entry.name) {
            self.set_status(
                StatusTone::Info,
                "Select a .zip, .tar.*, or .7z archive to extract",
            );
            return Ok(());
        }
        let path = tab.directory.join(&entry.name);
        self.transfer = Some(Transfer::extract(path)?);
        self.clear_status();
        Ok(())
    }

    fn open_terminal_here(&mut self) -> io::Result<()> {
        let tab = &self.tabs[self.active];
        if tab.trash || tab.remote_uri.is_some() || tab.listing.is_some() {
            self.set_status(StatusTone::Info, "Open a local folder first");
            return Ok(());
        }
        let target_dir = tab
            .cursor
            .selected()
            .and_then(|i| tab.entries.get(i))
            .filter(|e| e.directory)
            .map(|e| tab.directory.join(&e.name))
            .unwrap_or_else(|| tab.directory.clone());

        let tab = &mut self.tabs[self.active];
        if tab.shell.as_ref().is_none_or(shell::Shell::ended) {
            tab.shell = Some(shell::Shell::start(&target_dir, 10, 80)?);
        } else if let Some(shell) = &tab.shell {
            let escaped = target_dir.to_string_lossy().replace('\'', "'\\''");
            let cmd = format!("cd '{escaped}'\r");
            let _ = shell.paste(&cmd);
        }
        tab.shell_visible = true;
        self.shell_focused = true;
        self.clear_status();
        Ok(())
    }

    fn transfer_to_other_pane(&mut self, mode: Mode) -> io::Result<()> {
        let Some(split) = self.split else {
            self.set_status(StatusTone::Info, "Enable split view (F3) first");
            return Ok(());
        };
        if self.transfer.is_some() || self.device_busy {
            return Ok(());
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.set_status(StatusTone::Info, "Select at least one item first");
            return Ok(());
        }
        let dest = self.tabs[split.other].location();
        let cb = Clipboard { mode, paths };
        self.transfer = Some(Transfer::paste(&cb, dest)?);
        self.clear_status();
        Ok(())
    }

    fn undo_last(&mut self) -> io::Result<()> {
        if self.transfer.is_some() {
            return Ok(());
        }
        match self.undo.undo()? {
            Some(msg) => {
                self.refresh_tabs();
                self.set_status(StatusTone::Success, msg);
            }
            None => self.set_status(StatusTone::Info, "Nothing to undo"),
        }
        Ok(())
    }

    fn invert_selection(&mut self) {
        let tab = &mut self.tabs[self.active];
        if tab.entries.is_empty() {
            return;
        }
        let all: BTreeSet<usize> = (0..tab.entries.len()).collect();
        tab.selected = all.difference(&tab.selected).copied().collect();
        if let Some(first) = tab.selected.first().copied() {
            if tab.cursor.selected().is_none() {
                tab.cursor.select(Some(first));
            }
            tab.anchor = Some(first);
        }
    }

    fn start_filter(&mut self) {
        let tab = &mut self.tabs[self.active];
        if tab.listing.is_some() {
            return;
        }
        if tab.filter.is_none() {
            tab.filter = Some(sort::TextBuffer::new(String::new()));
        }
        tab.filter_editing = true;
        self.shell_focused = false;
        self.clear_status();
    }

    fn set_view_mode(&mut self, mode: sort::ViewMode) {
        self.tabs[self.active].view_mode = mode;
        self.settings.default_view = mode;
        if let Err(error) = self.settings.save() {
            self.set_status(StatusTone::Error, format!("Could not save view: {error}"));
            return;
        }
        self.manual_scroll = false;
        self.set_status(StatusTone::Success, format!("View saved: {}", mode.label()));
    }

    fn adjust_icon_zoom(&mut self, adjustment: i16) {
        if self.tabs[self.active].view_mode != sort::ViewMode::Icons {
            self.set_status(StatusTone::Info, "Icon zoom is available in Icons view");
            return;
        }
        let zoom = i16::from(self.settings.icon_zoom);
        self.settings.icon_zoom = (zoom + adjustment).clamp(50, 200) as u8;
        self.save_settings();
        self.set_status(
            StatusTone::Info,
            format!("Icon zoom: {}%", self.settings.icon_zoom),
        );
    }

    fn reset_icon_zoom(&mut self) {
        if self.tabs[self.active].view_mode != sort::ViewMode::Icons {
            self.set_status(StatusTone::Info, "Icon zoom is available in Icons view");
            return;
        }
        self.settings.icon_zoom = 100;
        self.save_settings();
        self.set_status(StatusTone::Info, "Icon zoom: 100%");
    }

    fn save_settings(&mut self) {
        self.settings.show_icons = self.show_icons;
        self.settings.show_info = self.show_info;
        if let Err(error) = self.settings.save() {
            self.set_status(
                StatusTone::Error,
                format!("Could not save settings: {error}"),
            );
        }
    }

    fn set_default_view(&mut self, mode: sort::ViewMode) {
        self.settings.default_view = mode;
        match self.settings.save() {
            Ok(()) => self.set_status(
                StatusTone::Success,
                format!("Default view: {}", self.settings.default_view.label()),
            ),
            Err(error) => {
                self.set_status(
                    StatusTone::Error,
                    format!("Could not save settings: {error}"),
                );
            }
        }
    }

    fn sort_by(&mut self, key: sort::SortKey) {
        let tab = &mut self.tabs[self.active];
        tab.sort.select_column(key);
        tab.apply_sort_and_filter(true);
        let badge = tab.sort.badge();
        self.set_status(StatusTone::Info, format!("Sorted by {badge}"));
    }

    fn toggle_sort_order(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.sort.order = tab.sort.order.flip();
        tab.apply_sort_and_filter(true);
        let badge = tab.sort.badge();
        self.set_status(StatusTone::Info, format!("Sorted by {badge}"));
    }

    fn toggle_dirs_first(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.sort.directories_first = !tab.sort.directories_first;
        tab.apply_sort_and_filter(true);
        let state = if tab.sort.directories_first {
            "Folders first: on"
        } else {
            "Folders first: off"
        };
        self.set_status(StatusTone::Info, state);
    }

    fn open_connect_dialog(&mut self) {
        let recent = connect::load_recent();
        self.connect_dialog = Some(connect::Dialog::new(recent));
        self.menu = None;
        self.shell_focused = false;
        self.clear_status();
    }

    fn connect_to_server(&mut self, raw_uri: String, save_bookmark: bool) -> io::Result<()> {
        let uri = raw_uri.trim();
        let Location::Remote(uri) = launch_location(OsStr::new(uri))? else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a remote server URL such as smb://server/share or sftp://host/path",
            ));
        };
        if matches!(uri.as_str(), "trash:///" | "network:///") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a remote server address",
            ));
        }
        let _ = connect::record_recent(&uri);
        if save_bookmark {
            let title = uri
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty() && !s.contains("://"))
                .unwrap_or(&uri)
                .to_owned();
            if let Ok((bookmarks, _)) = bookmarks::add(Location::Remote(uri.clone()), title) {
                self.bookmarks = bookmarks;
            }
        }
        self.request_directory(Location::Remote(uri), listing::Action::Navigate)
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
        let text = &input.buffer.text;
        if matches!(input.action, InputAction::Location) {
            let trimmed = text.trim();
            if trimmed == "trash:///" {
                return self.open_trash();
            }
            if trimmed.starts_with("file://") {
                let path =
                    gio::prelude::FileExt::path(&gio::File::for_uri(trimmed)).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Invalid file URI")
                    })?;
                return self.navigate(path);
            }
            if trimmed.contains("://") {
                return self.request_directory(
                    Location::Remote(trimmed.to_owned()),
                    listing::Action::Navigate,
                );
            }
            if let Some(uri) = &tab.remote_uri
                && !trimmed.starts_with('/')
                && !trimmed.starts_with('~')
            {
                let parent = gio::File::for_uri(uri);
                let child = gio::prelude::FileExt::resolve_relative_path(&parent, trimmed);
                return self.request_directory(
                    Location::Remote(gio::prelude::FileExt::uri(&child).to_string()),
                    listing::Action::Navigate,
                );
            }
            let expanded = ops::expand_tilde(trimmed);
            let path = if expanded.is_absolute() {
                expanded
            } else {
                tab.directory.join(expanded)
            };
            return self.navigate(path);
        }
        if matches!(input.action, InputAction::Search) {
            let query = text.trim();
            if query.is_empty() {
                self.exit_search()?;
            } else {
                let tab = &mut self.tabs[self.active];
                Self::start_search(tab, query.to_owned(), tab.show_hidden)?;
            }
            return Ok(());
        }
        if matches!(input.action, InputAction::SelectPattern) {
            return self.select_pattern(text);
        }
        let name = text;
        if name.is_empty() || matches!(name.as_str(), "." | "..") || name.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a single file or folder name",
            ));
        }
        match &input.action {
            InputAction::Location | InputAction::Search | InputAction::SelectPattern => {
                unreachable!()
            }
            InputAction::NewFolder => {
                if let Some(uri) = &tab.remote_uri {
                    self.transfer = Some(Transfer::create_folder(uri, name)?);
                    return Ok(());
                }
                let created = tab.directory.join(name);
                fs::create_dir(&created)?;
                self.undo.push(ops::UndoAction::CreateFolder(created));
            }
            InputAction::NewFile => {
                if let Some(uri) = &tab.remote_uri {
                    self.transfer = Some(Transfer::create_file(uri, name)?);
                    return Ok(());
                }
                let created = tab.directory.join(name);
                fs::File::create_new(&created)?;
                self.undo.push(ops::UndoAction::CreateFile(created));
            }
            InputAction::CreateSymlink(target) => {
                let link_path = tab.directory.join(name);
                std::os::unix::fs::symlink(target, &link_path)?;
                self.undo.push(ops::UndoAction::CreateSymlink(link_path));
                self.set_status(StatusTone::Success, format!("Created symlink {name}"));
            }
            InputAction::Compress(sources) => {
                let archive_path = tab.directory.join(name);
                self.transfer = Some(Transfer::compress(sources.clone(), archive_path)?);
                self.clear_status();
                return Ok(());
            }
            InputAction::Rename(Location::Remote(uri)) => {
                self.transfer = Some(Transfer::rename_remote(uri.clone(), name.clone())?);
                return Ok(());
            }
            InputAction::Rename(Location::Local(source)) => {
                let path = source.with_file_name(name);
                transfer::rename(source, &path)?;
                if source != &path {
                    self.undo.push(ops::UndoAction::Rename {
                        from: source.clone(),
                        to: path.clone(),
                    });
                }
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
            .filter_map(|&index| tab.entries.get(index))
            .map(|entry| {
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
            self.set_status(StatusTone::Info, "Select at least one item first");
            return;
        }
        let verb = if mode == Mode::Move { "cut" } else { "copied" };
        self.set_status(
            StatusTone::Info,
            format!("{} {verb} to clipboard · Ctrl+V to paste", paths.len()),
        );
        self.clipboard = Some(Clipboard { paths, mode });
    }

    fn paste(&mut self) -> io::Result<()> {
        if self.device_busy {
            self.set_status(StatusTone::Info, "Wait for the device operation to finish");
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
            self.clear_status();
        } else {
            self.set_status(StatusTone::Info, "The file clipboard is empty");
        }
        Ok(())
    }

    fn trash_selection(&mut self) -> io::Result<()> {
        if self.device_busy {
            self.set_status(StatusTone::Info, "Wait for the device operation to finish");
            return Ok(());
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.set_status(StatusTone::Info, "Select at least one item first");
        } else if self.transfer.is_none() {
            self.transfer = Some(Transfer::trash(paths)?);
            self.clear_status();
        }
        Ok(())
    }

    fn refresh_tabs(&mut self) {
        self.disk_space.invalidate();
        self.preview.invalidate_parent();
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
            let tone = if status.contains("failed") || status.contains("unexpectedly") {
                StatusTone::Error
            } else {
                StatusTone::Success
            };
            self.set_status(tone, status);
        }
        before != self.transfer.as_ref().map(Transfer::processed)
    }

    fn toggle_shell(&mut self) -> io::Result<()> {
        let tab = &mut self.tabs[self.active];
        if tab.shell_visible {
            tab.shell_visible = false;
            self.shell_focused = false;
        } else if tab.trash || tab.remote_uri.is_some() || tab.listing.is_some() {
            self.set_status(
                StatusTone::Info,
                "Open a local folder before starting a shell",
            );
        } else {
            if tab.shell.as_ref().is_none_or(shell::Shell::ended) {
                tab.shell = Some(shell::Shell::start(&tab.directory, 10, 80)?);
            }
            tab.shell_visible = true;
            self.shell_focused = true;
            self.clear_status();
        }
        Ok(())
    }

    fn paste_text(&mut self, text: &str) -> io::Result<()> {
        if let Some(dialog) = &mut self.connect_dialog {
            dialog.paste(text);
        } else if let Some(bulk) = &mut self.bulk_rename {
            bulk.active_buffer_mut().insert_str(text);
        } else if let Some(input) = &mut self.input {
            input.buffer.insert_str(text);
        } else if self.tabs[self.active].filter_editing
            && let Some(filter) = &mut self.tabs[self.active].filter
        {
            filter.insert_str(text);
            self.tabs[self.active].apply_sort_and_filter(false);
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
            self.set_status(
                StatusTone::Info,
                "Open a folder before changing its bookmark",
            );
            return Ok(());
        }
        let (bookmarks, changed) = if remove {
            bookmarks::remove(&tab.location())?
        } else {
            bookmarks::add(tab.location(), tab.title())?
        };
        self.bookmarks = bookmarks;
        let (tone, message) = match (remove, changed) {
            (true, true) => (StatusTone::Success, "Bookmark removed"),
            (true, false) => (StatusTone::Info, "This folder has no bookmark"),
            (false, true) => (StatusTone::Success, "Bookmark added to Places"),
            (false, false) => (StatusTone::Info, "This folder is already bookmarked"),
        };
        self.set_status(tone, message);
        Ok(())
    }

    fn visit_place(&mut self, target: &Location) -> io::Result<()> {
        match target {
            Location::Local(path) => self.navigate(path.clone()),
            Location::Remote(uri) => {
                self.request_directory(Location::Remote(uri.clone()), listing::Action::Navigate)
            }
        }
    }

    fn device_request(&mut self, request: devices::Request) -> io::Result<()> {
        if self.device_busy || self.transfer.is_some() {
            self.set_status(StatusTone::Info, "Wait for the current operation to finish");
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
        self.set_status(StatusTone::Info, "Working on device…");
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
            self.set_status(StatusTone::Info, "This folder is not on a removable mount");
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
                    let (tone, message) = match result {
                        Ok(message) => (StatusTone::Success, message),
                        Err(error) => (
                            StatusTone::Error,
                            format!("Device operation failed: {error}"),
                        ),
                    };
                    self.set_status(tone, message.replace(char::is_control, ""));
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
                    self.bulk_rename = None;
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

    fn item_at(tab: &Tab, rows: Rect, point: Position, icon_zoom: u8) -> Option<usize> {
        if !rows.contains(point) {
            return None;
        }
        let row = usize::from(point.y - rows.y);
        let index = match tab.view_mode {
            sort::ViewMode::Icons | sort::ViewMode::Gallery => {
                let x = usize::from(point.x - rows.x);
                let tile_width = view::tile_width(rows, tab.view_mode, icon_zoom);
                let tile_height = view::tile_height(tab.view_mode, icon_zoom);
                if (tile_width > 1 && x % tile_width == tile_width - 1)
                    || row % tile_height == tile_height - 1
                {
                    return None;
                }
                let column = x / tile_width;
                let row = row / tile_height;
                if column >= tab.tile_columns
                    || row >= view::tile_rows(rows, tab.view_mode, icon_zoom)
                {
                    return None;
                }
                (tab.tile_offset + row) * tab.tile_columns + column
            }
            sort::ViewMode::Compact => {
                let x = usize::from(point.x - rows.x);
                let col_width = view::compact_column_width(rows);
                let column = x / col_width;
                let rows_per_col = tab.compact_rows.max(1);
                if column >= tab.compact_columns || row >= rows_per_col {
                    return None;
                }
                (tab.compact_offset + column) * rows_per_col + row
            }
            sort::ViewMode::Details
            | sort::ViewMode::Plain
            | sort::ViewMode::Columns
            | sort::ViewMode::List => tab.cursor.offset() + row,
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
        let mut open = menu::Open::new(menu::Menu::Context(context), &self.plugins);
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
            self.set_status(StatusTone::Info, "Focus a file to choose an application");
            return Ok(());
        }
        let location = entry.remote_uri.as_ref().map_or_else(
            || Location::Local(tab.directory.join(&entry.name)),
            |uri| Location::Remote(uri.clone()),
        );
        let title = entry.name.to_string_lossy().replace(char::is_control, "");
        self.open_with = Some(open_with::Picker::start(location, title)?);
        self.shell_focused = false;
        self.clear_status();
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
                self.terminal_reset = true;
                let (tone, message) = match result {
                    Ok(message) => (StatusTone::Success, message),
                    Err(error) => (
                        StatusTone::Error,
                        format!("Open With: {error}").replace(char::is_control, ""),
                    ),
                };
                self.set_status(tone, message);
                true
            }
            None => false,
        }
    }

    pub(crate) fn take_terminal_reset(&mut self) -> bool {
        std::mem::take(&mut self.terminal_reset)
    }

    fn menu_command(&mut self, command: menu::Command) -> io::Result<bool> {
        if matches!(command, menu::Command::Text | menu::Command::Separator) {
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
            menu::Command::Network => self.visit_place(&Location::Remote("network:///".into()))?,
            menu::Command::Trash => self.open_trash()?,
            menu::Command::TrashSelection => self.trash_selection()?,
            menu::Command::OpenBookmark(index) => {
                if let Some(location) = self
                    .bookmarks
                    .get(index)
                    .map(|bookmark| bookmark.location.clone())
                {
                    self.visit_place(&location)?;
                }
            }
            menu::Command::GoToPlace(index) => {
                if let Some((_, path)) = self.places.get(index).cloned() {
                    self.visit_place(&Location::Local(path))?;
                }
            }
            menu::Command::Shortcuts => {
                self.menu = Some(menu::Open::new(menu::Menu::Shortcuts, &self.plugins))
            }
            menu::Command::ShowInfo => {
                self.show_info = true;
                self.save_settings();
            }
            menu::Command::OpenWith => self.choose_application()?,
            menu::Command::ConnectServer => self.open_connect_dialog(),
            menu::Command::NewFile => {
                let tab = &self.tabs[self.active];
                if !tab.trash
                    && tab.listing.is_none()
                    && tab.search.is_none()
                    && self.transfer.is_none()
                {
                    self.start_input(InputAction::NewFile, String::new());
                } else {
                    self.set_status(StatusTone::Info, "Open a folder to create a file");
                }
            }
            menu::Command::Duplicate => self.duplicate_selection()?,
            menu::Command::CopyPath => self.copy_path_to_clipboard()?,
            menu::Command::CreateSymlink => self.start_symlink(),
            menu::Command::ToggleExecutable => self.toggle_executable()?,
            menu::Command::Compress => self.start_compress(),
            menu::Command::Extract => self.extract_selected()?,
            menu::Command::OpenTerminalHere => self.open_terminal_here()?,
            menu::Command::BulkRename => self.start_bulk_rename(),
            menu::Command::Undo => self.undo_last()?,
            menu::Command::InvertSelection => self.invert_selection(),
            menu::Command::CopyToOtherPane => self.transfer_to_other_pane(Mode::Copy)?,
            menu::Command::MoveToOtherPane => self.transfer_to_other_pane(Mode::Move)?,
            menu::Command::SetView(mode) => self.set_view_mode(mode),
            menu::Command::IconZoomIn => self.adjust_icon_zoom(25),
            menu::Command::IconZoomOut => self.adjust_icon_zoom(-25),
            menu::Command::IconZoomReset => self.reset_icon_zoom(),
            menu::Command::SetDefaultView(mode) => self.set_default_view(mode),
            menu::Command::ToggleDefaultIcons => {
                self.show_icons = !self.show_icons;
                self.save_settings();
            }
            menu::Command::ToggleDefaultInfo => {
                self.show_info = !self.show_info;
                self.save_settings();
                if !self.show_info && self.tabs[self.active].view_mode != sort::ViewMode::Columns {
                    self.preview.clear();
                }
            }
            menu::Command::ToggleMenuBar => {
                self.settings.show_menu_bar = !self.settings.show_menu_bar;
                if !self.settings.show_menu_bar {
                    self.menu = None;
                }
                self.save_settings();
            }
            menu::Command::ToggleIcons => {
                self.show_icons = !self.show_icons;
                self.save_settings();
                self.set_status(
                    StatusTone::Info,
                    if self.show_icons {
                        "Icons enabled"
                    } else {
                        "Icon-less mode enabled"
                    },
                );
            }
            menu::Command::SortBy(key) => self.sort_by(key),
            menu::Command::ToggleSortOrder => self.toggle_sort_order(),
            menu::Command::ToggleDirsFirst => self.toggle_dirs_first(),
            menu::Command::StartFilter => self.start_filter(),
            menu::Command::Plugin(index) => self.run_plugin(index)?,
            menu::Command::ReloadPlugins => self.reload_plugins(),
            menu::Command::ManagePlugins => {
                self.menu = Some(menu::Open::plugin_manager(&self.plugins));
            }
            menu::Command::TogglePlugin(index) => self.toggle_plugin(index),
            menu::Command::Text | menu::Command::Separator => {}
        }
        Ok(false)
    }

    fn toggle_menu(&mut self, selection: menu::Menu) {
        let same = self
            .menu
            .as_ref()
            .is_some_and(|open| open.menu == selection);
        self.menu = (!same).then(|| self.open_menu(selection));
        self.shell_focused = false;
    }

    fn open_menu(&self, selection: menu::Menu) -> menu::Open {
        menu::Open::with_locations(selection, &self.plugins, &self.bookmarks, &self.places)
    }

    fn run_plugin(&mut self, index: usize) -> io::Result<()> {
        let Some(plugin) = self.plugins.get(index) else {
            self.set_status(StatusTone::Error, "Plugin is no longer available");
            return Ok(());
        };
        let plugin = plugin.clone();
        let current = self.tabs[self.active].location();
        let mut selected = self.selected_paths();
        if selected.is_empty() {
            selected.push(current.clone());
        }
        let task = plugin.start(current, selected)?;
        self.set_status(StatusTone::Info, format!("Running {}…", task.name));
        self.plugin_tasks.push(task);
        Ok(())
    }

    fn reload_plugins(&mut self) {
        let (mut plugins, errors) = plugins::load_all();
        for plugin in &mut plugins {
            plugin.enabled = !self.settings.disabled_plugins.contains(&plugin.id);
        }
        let count = plugins.len();
        self.plugins = plugins;
        self.menu = Some(menu::Open::new(menu::Menu::Plugins, &self.plugins));
        if let Some(error) = errors.first() {
            self.set_status(StatusTone::Error, format!("Plugin load skipped: {error}"));
        } else {
            self.set_status(StatusTone::Success, format!("Loaded {count} plugins"));
        }
    }

    fn toggle_plugin(&mut self, index: usize) {
        let Some(plugin) = self.plugins.get_mut(index) else {
            self.set_status(StatusTone::Error, "Plugin is no longer available");
            return;
        };
        plugin.enabled = !plugin.enabled;
        if plugin.enabled {
            self.settings.disabled_plugins.retain(|id| id != &plugin.id);
        } else if !self.settings.disabled_plugins.contains(&plugin.id) {
            self.settings.disabled_plugins.push(plugin.id.clone());
            self.settings.disabled_plugins.sort();
        }
        let label = plugin.name.clone();
        let enabled = plugin.enabled;
        self.menu = Some(menu::Open::plugin_manager(&self.plugins));
        match self.settings.save() {
            Ok(()) => self.set_status(
                StatusTone::Success,
                format!("{} {}", label, if enabled { "enabled" } else { "disabled" }),
            ),
            Err(error) => self.set_status(
                StatusTone::Error,
                format!("Could not save plugin setting: {error}"),
            ),
        }
    }

    fn poll_plugins(&mut self) -> bool {
        let mut finished = Vec::new();
        let mut progressed = false;
        self.plugin_tasks.retain_mut(|task| match task.poll() {
            Some(plugins::Update::Progress) => {
                progressed = true;
                true
            }
            Some(plugins::Update::Finished(result)) => {
                finished.push((task.name.clone(), result));
                false
            }
            None => true,
        });
        let changed = progressed || !finished.is_empty();
        let mut completion_notice = None;
        for (name, result) in &finished {
            match result {
                Ok(message) => {
                    self.refresh_tabs();
                    if self.plugin_tasks.is_empty() {
                        self.set_status(StatusTone::Success, message.clone());
                    } else {
                        completion_notice = Some(message.clone());
                    }
                }
                Err(error) => {
                    if self.plugin_tasks.is_empty() {
                        self.set_status(StatusTone::Error, format!("{name}: {error}"));
                    } else {
                        completion_notice = Some(format!("{name} failed: {error}"));
                    }
                }
            }
        }
        if !self.plugin_tasks.is_empty() {
            let count = self.plugin_tasks.len();
            self.set_status(
                StatusTone::Info,
                completion_notice.map_or_else(
                    || {
                        format!(
                            "{count} background operation{} active",
                            if count == 1 { "" } else { "s" }
                        )
                    },
                    |notice| format!("{count} active · {notice}"),
                ),
            );
        }
        changed
    }

    fn key(&mut self, key: KeyEvent) -> io::Result<bool> {
        self.manual_scroll = false;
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
        if let Some(dialog) = &mut self.connect_dialog {
            match dialog.handle_key(key) {
                connect::Action::Continue => {}
                connect::Action::Cancel => {
                    self.connect_dialog = None;
                    self.clear_status();
                }
                connect::Action::DeleteRecent(uri) => {
                    let _ = connect::remove_recent(&uri);
                }
                connect::Action::Connect { uri, bookmark } => {
                    match self.connect_to_server(uri, bookmark) {
                        Ok(()) => self.connect_dialog = None,
                        Err(error) => {
                            if let Some(dialog) = &mut self.connect_dialog {
                                dialog.error = Some(error.to_string());
                            }
                        }
                    }
                }
            }
            return Ok(false);
        }
        if let Some(bulk) = &mut self.bulk_rename {
            match bulk.handle_key(key) {
                ops::BulkRenameAction::Continue => {}
                ops::BulkRenameAction::Cancel => {
                    self.bulk_rename = None;
                    self.clear_status();
                }
                ops::BulkRenameAction::Apply => match bulk.execute() {
                    Ok((count, pairs)) => {
                        self.bulk_rename = None;
                        if !pairs.is_empty() {
                            self.undo.push(ops::UndoAction::BulkRename(pairs));
                        }
                        self.refresh_tabs();
                        self.set_status(StatusTone::Success, format!("Renamed {count} items"));
                    }
                    Err(error) => {
                        self.set_status(StatusTone::Error, error.to_string());
                    }
                },
            }
            return Ok(false);
        }
        if let Some(input) = &mut self.input {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => {
                    self.input = None;
                    self.clear_status();
                }
                (KeyCode::Enter, _) => {
                    self.clear_status();
                    self.submit_input()?;
                }
                (KeyCode::Tab, _) if matches!(input.action, InputAction::Location) => {
                    let base = self.tabs[self.active].directory.clone();
                    if let Some(completed) = ops::complete_path(&input.buffer.text, &base) {
                        input.buffer.set(completed);
                    }
                }
                _ => {
                    input.buffer.handle_key(key);
                }
            }
            return Ok(false);
        }

        if self.tabs[self.active].filter_editing {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => {
                    self.tabs[self.active].clear_filter();
                }
                (KeyCode::Enter, _) => {
                    let tab = &mut self.tabs[self.active];
                    tab.filter_editing = false;
                    if tab
                        .filter
                        .as_ref()
                        .is_some_and(|b| b.text.trim().is_empty())
                    {
                        tab.clear_filter();
                    }
                }
                (KeyCode::Up | KeyCode::Down, _) => {
                    let tab = &mut self.tabs[self.active];
                    tab.filter_editing = false;
                    let delta = if key.code == KeyCode::Up { -1 } else { 1 };
                    tab.move_cursor(delta, KeyModifiers::NONE);
                }
                _ => {
                    let tab = &mut self.tabs[self.active];
                    if let Some(buf) = &mut tab.filter
                        && buf.handle_key(key)
                    {
                        tab.apply_sort_and_filter(false);
                    }
                }
            }
            return Ok(false);
        }

        if let Some(prompt) = &mut self.tabs[self.active].mount_prompt {
            if key.code == KeyCode::Esc {
                self.tabs[self.active].mount_prompt = None;
                self.tabs[self.active].listing = None;
                self.set_status(StatusTone::Info, "Connection cancelled");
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
        if key.code == KeyCode::Char('m')
            && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        {
            self.settings.show_menu_bar = !self.settings.show_menu_bar;
            if !self.settings.show_menu_bar {
                self.menu = None;
            }
            self.save_settings();
            return Ok(false);
        }
        if key.modifiers.is_empty() {
            match key.code {
                KeyCode::F(1) => {
                    self.menu = Some(menu::Open::new(menu::Menu::Shortcuts, &self.plugins));
                    return Ok(false);
                }
                KeyCode::F(3) => {
                    self.toggle_split()?;
                    return Ok(false);
                }
                KeyCode::F(5) if self.split.is_some() => {
                    self.transfer_to_other_pane(Mode::Copy)?;
                    return Ok(false);
                }
                KeyCode::F(6) if self.split.is_some() => {
                    self.transfer_to_other_pane(Mode::Move)?;
                    return Ok(false);
                }
                KeyCode::F(8) => {
                    self.trash_selection()?;
                    return Ok(false);
                }
                _ => {}
            }
        }
        if !self.shell_focused {
            if key.code == KeyCode::F(10) && key.modifiers == KeyModifiers::SHIFT {
                let index = self.tabs[self.active].cursor.selected();
                self.open_context(index, None);
                return Ok(false);
            }
            let requested = match (key.code, key.modifiers) {
                (KeyCode::F(10), KeyModifiers::NONE) => Some(menu::Menu::File),
                (KeyCode::Char(ch), KeyModifiers::ALT)
                    if !matches!(ch, 'e' | 'i' | 's' | 'r' | 'd') =>
                {
                    menu::Menu::from_letter(ch)
                }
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
            self.set_status(
                StatusTone::Info,
                "This action currently needs a local folder",
            );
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
                self.set_status(StatusTone::Info, "Directory load cancelled");
            }
            (KeyCode::Esc, KeyModifiers::NONE) if self.tabs[self.active].filter.is_some() => {
                self.tabs[self.active].clear_filter();
            }
            (KeyCode::Esc, KeyModifiers::NONE) if self.tabs[self.active].search.is_some() => {
                self.exit_search()?;
            }
            (KeyCode::Char('q') | KeyCode::Esc, KeyModifiers::NONE) => {
                return Ok(self.transfer.is_none());
            }
            (KeyCode::Char('c' | 'C'), modifiers)
                if modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
            {
                self.copy_path_to_clipboard()?;
            }
            (KeyCode::Char('d' | 'D'), modifiers)
                if modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
            {
                self.duplicate_selection()?;
            }
            (KeyCode::Char('i' | 'I'), modifiers)
                if modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT =>
            {
                self.invert_selection();
            }
            (KeyCode::Char('z'), KeyModifiers::CONTROL) => self.undo_last()?,
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Copy),
            (KeyCode::Char('x'), KeyModifiers::CONTROL) => self.queue_selection(Mode::Move),
            (KeyCode::Char('v'), KeyModifiers::CONTROL) => self.paste()?,
            (KeyCode::Char('1'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Icons),
            (KeyCode::Char('2'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Details),
            (KeyCode::Char('3'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Compact),
            (KeyCode::Char('4'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Plain),
            (KeyCode::Char('5'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Columns),
            (KeyCode::Char('6'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::List),
            (KeyCode::Char('7'), KeyModifiers::ALT) => self.set_view_mode(sort::ViewMode::Gallery),
            (KeyCode::Char('+' | '='), KeyModifiers::CONTROL) => self.adjust_icon_zoom(25),
            (KeyCode::Char('-'), KeyModifiers::CONTROL) => self.adjust_icon_zoom(-25),
            (KeyCode::Char('0'), KeyModifiers::CONTROL) => self.reset_icon_zoom(),
            (KeyCode::Char('i' | 'I'), KeyModifiers::ALT) => {
                self.show_icons = !self.show_icons;
                self.save_settings();
                self.set_status(
                    StatusTone::Info,
                    if self.show_icons {
                        "Icons enabled"
                    } else {
                        "Icon-less mode enabled"
                    },
                );
            }
            (KeyCode::Char('s' | 'S'), KeyModifiers::ALT) => {
                let next = self.tabs[self.active].sort.key.next();
                self.sort_by(next);
            }
            (KeyCode::Char('r' | 'R'), KeyModifiers::ALT) => self.toggle_sort_order(),
            (KeyCode::Char('/'), KeyModifiers::NONE) => self.start_filter(),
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
            (KeyCode::F(9), _) | (KeyCode::Char(' '), KeyModifiers::NONE) => {
                self.show_info = !self.show_info;
                self.save_settings();
                if !self.show_info && self.tabs[self.active].view_mode != sort::ViewMode::Columns {
                    self.preview.clear();
                }
            }
            (KeyCode::Tab, KeyModifiers::NONE) if self.split.is_some() => {
                if let Some(split) = &self.split {
                    self.switch_tab(split.other);
                }
            }
            (KeyCode::Char('t'), KeyModifiers::CONTROL) => self.new_tab()?,
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                return Ok(self.close_tab(self.active));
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
            (KeyCode::Char('k'), KeyModifiers::CONTROL) => self.open_connect_dialog(),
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
            (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                self.refresh_listing(self.tabs[self.active].show_hidden)?
            }
            (KeyCode::Left, KeyModifiers::ALT) => self.history(true)?,
            (KeyCode::Right, KeyModifiers::ALT) => self.history(false)?,
            (KeyCode::Up, KeyModifiers::ALT) | (KeyCode::Backspace, _) => self.parent()?,
            (KeyCode::PageUp | KeyCode::PageDown, modifiers) => {
                let tab = &mut self.tabs[self.active];
                let step = match tab.view_mode {
                    sort::ViewMode::Icons | sort::ViewMode::Gallery => {
                        (tab.tile_columns * tab.page_rows.max(1)) as isize
                    }
                    sort::ViewMode::Compact => {
                        (tab.compact_rows * tab.compact_columns.max(1)) as isize
                    }
                    _ => tab.page_rows.max(1) as isize,
                };
                tab.move_cursor(
                    if key.code == KeyCode::PageUp {
                        -step
                    } else {
                        step
                    },
                    modifiers,
                );
            }
            (KeyCode::Up | KeyCode::Down, modifiers) => {
                let tab = &mut self.tabs[self.active];
                let step = if matches!(
                    tab.view_mode,
                    sort::ViewMode::Icons | sort::ViewMode::Gallery
                ) {
                    tab.tile_columns as isize
                } else {
                    1
                };
                tab.move_cursor(
                    if key.code == KeyCode::Up { -step } else { step },
                    modifiers,
                );
            }
            (KeyCode::Left | KeyCode::Right, modifiers) => match self.tabs[self.active].view_mode {
                sort::ViewMode::Icons | sort::ViewMode::Gallery => {
                    self.tabs[self.active]
                        .move_cursor(if key.code == KeyCode::Left { -1 } else { 1 }, modifiers);
                }
                sort::ViewMode::Compact => {
                    let tab = &mut self.tabs[self.active];
                    let step = tab.compact_rows.max(1) as isize;
                    tab.move_cursor(
                        if key.code == KeyCode::Left {
                            -step
                        } else {
                            step
                        },
                        modifiers,
                    );
                }
                sort::ViewMode::Columns if modifiers.is_empty() => {
                    if key.code == KeyCode::Left {
                        self.parent()?;
                    } else if self.tabs[self.active]
                        .cursor
                        .selected()
                        .and_then(|i| self.tabs[self.active].entries.get(i))
                        .is_some_and(|e| e.directory)
                    {
                        self.open()?;
                    }
                }
                _ => {}
            },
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
        if self.connect_dialog.is_some() {
            let point = Position::new(mouse.column, mouse.row);
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                if !areas.connect.dialog.contains(point) {
                    self.connect_dialog = None;
                    return Ok(false);
                }
                if areas.connect.cancel_button.contains(point) {
                    self.connect_dialog = None;
                    return Ok(false);
                }
                if areas.connect.connect_button.contains(point) {
                    let action = self
                        .connect_dialog
                        .as_mut()
                        .map(connect::Dialog::try_submit);
                    if let Some(connect::Action::Connect { uri, bookmark }) = action {
                        match self.connect_to_server(uri, bookmark) {
                            Ok(()) => self.connect_dialog = None,
                            Err(error) => {
                                if let Some(dialog) = &mut self.connect_dialog {
                                    dialog.error = Some(error.to_string());
                                }
                            }
                        }
                    }
                    return Ok(false);
                }
                if let Some(dialog) = &mut self.connect_dialog {
                    if let Some((_, proto)) = areas
                        .connect
                        .protocols
                        .iter()
                        .find(|(rect, _)| rect.contains(point))
                    {
                        dialog.protocol = *proto;
                        dialog.focus = connect::Focus::Protocol;
                        dialog.error = None;
                    } else if let Some((_, focus)) = areas
                        .connect
                        .fields
                        .iter()
                        .find(|(rect, _)| rect.contains(point))
                    {
                        dialog.focus = *focus;
                    } else if areas.connect.bookmark.contains(point) {
                        dialog.bookmark = !dialog.bookmark;
                        dialog.focus = connect::Focus::Bookmark;
                    } else if areas.connect.recent_list.contains(point) {
                        let idx = areas.connect.recent_first
                            + usize::from(point.y - areas.connect.recent_list.y);
                        if let Some(uri) = dialog.recent.get(idx).cloned() {
                            let same = dialog.focus == connect::Focus::Recent
                                && dialog.recent_selection == idx;
                            dialog.recent_selection = idx;
                            dialog.focus = connect::Focus::Recent;
                            if same {
                                let bookmark = dialog.bookmark;
                                match self.connect_to_server(uri, bookmark) {
                                    Ok(()) => self.connect_dialog = None,
                                    Err(error) => {
                                        if let Some(dialog) = &mut self.connect_dialog {
                                            dialog.error = Some(error.to_string());
                                        }
                                    }
                                }
                            } else {
                                dialog.load_uri(&uri);
                                dialog.focus = connect::Focus::Recent;
                            }
                        }
                    }
                }
            }
            return Ok(false);
        }
        if self.input.is_some()
            || self.bulk_rename.is_some()
            || self.tabs[self.active].mount_prompt.is_some()
        {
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
                MouseEventKind::Moved if areas.app_items.contains(point) => {
                    let index = areas.app_first + usize::from(point.y - areas.app_items.y);
                    if !picker.launching && index < picker.names.len() {
                        picker.selection = index;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) if areas.app_items.contains(point) => {
                    let index = areas.app_first + usize::from(point.y - areas.app_items.y);
                    picker.click_item(index)?;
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
        if let Some(open) = &mut self.menu {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    for _ in 0..3 {
                        let _ = open.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
                    }
                    return Ok(false);
                }
                MouseEventKind::ScrollDown => {
                    for _ in 0..3 {
                        let _ = open.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
                    }
                    return Ok(false);
                }
                _ => {}
            }
        }
        if mouse.kind == MouseEventKind::Moved {
            if self.menu.is_some() {
                if !self
                    .menu
                    .as_ref()
                    .is_some_and(|open| matches!(open.menu, menu::Menu::Context(_)))
                    && let Some((menu, _)) = areas
                        .menu_buttons
                        .iter()
                        .find(|(_, area)| area.contains(point))
                    && self.menu.as_ref().is_some_and(|open| open.menu != *menu)
                {
                    self.menu = Some(self.open_menu(*menu));
                    return Ok(false);
                }
                if areas.menu_items.contains(point) {
                    let row = areas.menu_first + usize::from(point.y - areas.menu_items.y);
                    let command = self
                        .menu
                        .as_ref()
                        .and_then(|open| open.items.get(row))
                        .map(|item| item.command);
                    if let Some(command) = command {
                        if !matches!(command, menu::Command::Separator | menu::Command::Text)
                            && let Some(open) = &mut self.menu
                        {
                            open.selection = row;
                        }
                    }
                }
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
                    if let Some(item) = open.items.get(row) {
                        return self.menu_command(item.command);
                    }
                } else {
                    self.menu = None;
                }
                return Ok(false);
            }
            if areas.status_view_button.contains(point) {
                let next = self.tabs[self.active].view_mode.next();
                self.set_view_mode(next);
                return Ok(false);
            }
            if areas.status_sort_button.contains(point) {
                let next = self.tabs[self.active].sort.key.next();
                self.sort_by(next);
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
            self.tabs[self.active].filter_editing = false;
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
            MouseEventKind::Down(MouseButton::Left) if areas.new_tab_button.contains(point) => {
                self.new_tab()?;
            }
            MouseEventKind::Down(MouseButton::Middle) if areas.tabs.contains(point) => {
                let index = areas.first_tab + usize::from((point.x - areas.tabs.x) / TAB_WIDTH);
                if index < self.tabs.len() && index < areas.first_tab + visible_tabs(areas.tabs) {
                    return Ok(self.close_tab(index));
                }
            }
            MouseEventKind::Down(MouseButton::Left) if areas.tabs.contains(point) => {
                let slot_offset = usize::from(point.x - areas.tabs.x);
                let index = areas.first_tab + slot_offset / usize::from(TAB_WIDTH);
                let within = slot_offset % usize::from(TAB_WIDTH);
                if index < self.tabs.len() && index < areas.first_tab + visible_tabs(areas.tabs) {
                    if self.tabs.len() > 1 && within >= usize::from(TAB_WIDTH) - 2 {
                        return Ok(self.close_tab(index));
                    }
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
                self.open_connect_dialog();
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
            MouseEventKind::Down(MouseButton::Left)
                if areas
                    .sort_headers
                    .iter()
                    .any(|(rect, _)| rect.contains(point)) =>
            {
                if let Some((_, key)) = areas
                    .sort_headers
                    .iter()
                    .find(|(rect, _)| rect.contains(point))
                {
                    self.sort_by(*key);
                }
            }
            MouseEventKind::Down(MouseButton::Left)
                if pane.is_some_and(|pane| point.y == pane.outer.y) =>
            {
                self.edit_location();
            }
            MouseEventKind::Down(MouseButton::Right)
                if pane.is_some_and(|pane| pane.outer.contains(point)) =>
            {
                let index = files
                    .contains(point)
                    .then(|| {
                        Self::item_at(
                            &self.tabs[self.active],
                            files,
                            point,
                            self.settings.icon_zoom,
                        )
                    })
                    .flatten();
                self.open_context(index, Some(point));
            }
            MouseEventKind::Down(MouseButton::Left)
                if pane.is_some() && self.tabs[self.active].listing.is_none() =>
            {
                self.manual_scroll = false;
                if let Some(index) = Self::item_at(
                    &self.tabs[self.active],
                    files,
                    point,
                    self.settings.icon_zoom,
                ) {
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
                self.manual_scroll = true;
                let tab = &mut self.tabs[self.active];
                let step = match tab.view_mode {
                    sort::ViewMode::Icons | sort::ViewMode::Gallery | sort::ViewMode::Compact => 1,
                    _ => 3,
                };
                tab.scroll_viewport(if mouse.kind == MouseEventKind::ScrollUp {
                    -step
                } else {
                    step
                });
            }
            _ => {}
        }
        Ok(false)
    }
}

mod bookmarks;
mod connect;
mod desktop;
mod devices;
mod icon_font;
mod kitty_graphics;
mod listing;
mod menu;
mod mount;
mod open_with;
mod ops;
mod plugins;
mod preview;
mod remote;
mod remote_transfer;
mod runtime;
mod search;
mod settings;
mod shell;
mod sixel;
mod sort;
mod transfer;
mod trash;
use listing::Location;
use search::Search;
mod view;
use transfer::{Clipboard, Mode, Transfer};
use view::{Areas, TAB_WIDTH, visible_tabs};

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
    runtime::start(&mut browser)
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
        browser
            .input
            .as_mut()
            .unwrap()
            .buffer
            .set("existing".into());
        assert_eq!(
            browser.submit_input().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(existing).unwrap(), "keep");

        browser
            .input
            .as_mut()
            .unwrap()
            .buffer
            .set("new file".into());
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

    #[test]
    fn live_filter_narrows_entries_and_esc_restores_them() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["alpha.rs", "beta.txt", "gamma.rs"] {
            fs::write(dir.path().join(name), "hello").unwrap();
        }
        let mut browser = Browser::new(dir.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);
        assert_eq!(browser.tabs[0].entries.len(), 3);

        browser
            .key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
            .unwrap();
        for ch in ".rs".chars() {
            browser
                .key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
                .unwrap();
        }
        assert_eq!(browser.tabs[0].entries.len(), 2);
        assert_eq!(browser.tabs[0].total_entries(), 3);

        // Enter keeps the filter and returns focus to the listing.
        browser
            .key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert!(!browser.tabs[0].filter_editing);
        assert_eq!(browser.tabs[0].entries.len(), 2);

        // Esc clears the filter and restores all entries.
        browser
            .key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert_eq!(browser.tabs[0].entries.len(), 3);
        assert!(browser.tabs[0].filter.is_none());
    }

    #[test]
    fn sorting_and_undo_rename_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("small.txt"), "a").unwrap();
        fs::write(dir.path().join("large.txt"), "0123456789").unwrap();
        let mut browser = Browser::new(dir.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);

        browser.sort_by(sort::SortKey::Size);
        assert_eq!(browser.tabs[0].entries[0].name, "large.txt");
        assert_eq!(browser.tabs[0].entries[1].name, "small.txt");

        // Select large.txt and rename it, then Ctrl+Z to undo.
        browser.tabs[0].select(0, KeyModifiers::NONE);
        browser
            .key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE))
            .unwrap();
        // Cursor should be placed right before ".txt" (index 5).
        assert_eq!(browser.input.as_ref().unwrap().buffer.cursor, 5);
        browser
            .input
            .as_mut()
            .unwrap()
            .buffer
            .set("renamed.txt".into());
        browser.submit_input().unwrap();
        wait_for_listing(&mut browser);
        assert!(dir.path().join("renamed.txt").is_file());

        browser
            .key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL))
            .unwrap();
        wait_for_listing(&mut browser);
        assert!(dir.path().join("large.txt").is_file());
        assert!(!dir.path().join("renamed.txt").exists());
    }

    #[test]
    fn duplicate_creates_copy_in_place() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.md"), "content").unwrap();
        let mut browser = Browser::new(dir.path().to_path_buf()).unwrap();
        wait_for_listing(&mut browser);
        browser.tabs[0].select(0, KeyModifiers::NONE);
        browser.duplicate_selection().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while browser.transfer.is_some() {
            assert!(Instant::now() < deadline);
            browser.poll_transfer();
            std::thread::sleep(Duration::from_millis(1));
        }
        wait_for_listing(&mut browser);
        assert_eq!(
            fs::read_to_string(dir.path().join("notes (copy).md")).unwrap(),
            "content"
        );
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
                remote_size: None,
                trashed: None,
                remote_uri: None,
            })
            .collect();
        Tab::new(PathBuf::from("/"), entries, false)
    }
}
