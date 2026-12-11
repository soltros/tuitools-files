use std::{
    collections::HashSet,
    io,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use gio::{AppInfo, Cancellable, File, FileQueryInfoFlags, prelude::*};

use crate::listing::Location;

pub(crate) enum Update {
    Apps(Vec<String>),
    Finished(io::Result<String>),
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open,
    SetDefault,
}

pub(crate) struct Picker {
    pub title: String,
    pub names: Vec<String>,
    pub selection: usize,
    pub launching: bool,
    last_click: Option<(usize, Instant)>,
    choice: Sender<(usize, Action)>,
    updates: Receiver<Update>,
    cancel: Cancellable,
}

impl Picker {
    pub(crate) fn start(location: Location, title: String) -> io::Result<Self> {
        let (send, updates) = mpsc::channel();
        let (choice, selected) = mpsc::channel();
        let cancel = Cancellable::new();
        let worker_cancel = cancel.clone();
        thread::Builder::new()
            .name("open-with".into())
            .spawn(move || {
                if let Some(result) = choose(&location, &send, selected, &worker_cancel) {
                    let _ = send.send(Update::Finished(result));
                }
            })?;
        Ok(Self {
            title,
            names: Vec::new(),
            selection: 0,
            launching: false,
            last_click: None,
            choice,
            updates,
            cancel,
        })
    }

    pub(crate) fn poll(&self) -> Option<Update> {
        match self.updates.try_recv() {
            Ok(update) => Some(update),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Update::Finished(Err(io::Error::other(
                "App picker ended unexpectedly",
            )))),
        }
    }

    pub(crate) fn move_selection(&mut self, delta: isize) {
        self.selection = self
            .selection
            .saturating_add_signed(delta)
            .min(self.names.len().saturating_sub(1));
    }

    pub(crate) fn choose(&mut self, action: Action) -> io::Result<()> {
        if !self.launching && self.selection < self.names.len() {
            self.choice
                .send((self.selection, action))
                .map_err(io::Error::other)?;
            self.launching = true;
        }
        Ok(())
    }

    pub(crate) fn click_item(&mut self, index: usize) -> io::Result<()> {
        if self.launching || index >= self.names.len() {
            return Ok(());
        }
        let now = Instant::now();
        let double_click = self.last_click.is_some_and(|(previous, at)| {
            previous == index && now.duration_since(at) <= Duration::from_millis(500)
        });
        self.selection = index;
        self.last_click = Some((index, now));
        if double_click {
            self.choose(Action::Open)?;
        }
        Ok(())
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn choose(
    location: &Location,
    updates: &Sender<Update>,
    selection: Receiver<(usize, Action)>,
    cancel: &Cancellable,
) -> Option<io::Result<String>> {
    let file = match location {
        Location::Local(path) => File::for_path(path),
        Location::Remote(uri) => File::for_uri(uri),
    };
    let info = match file.query_info(
        "standard::content-type",
        FileQueryInfoFlags::NONE,
        Some(cancel),
    ) {
        Ok(info) => info,
        Err(error) => return Some(Err(io::Error::other(error))),
    };
    let Some(mime) = info.content_type() else {
        return Some(Err(io::Error::other(
            "The file has no detected content type",
        )));
    };
    let needs_uri = file.path().is_none();
    let supported = |app: &AppInfo| {
        if needs_uri {
            app.supports_uris()
        } else {
            app.supports_files() || app.supports_uris()
        }
    };
    let default = AppInfo::default_for_type(&mime, needs_uri).filter(supported);
    let mut apps = Vec::<AppInfo>::new();
    let mut ids = HashSet::new();
    let mut append = |app: AppInfo| {
        let distinct = match app.id() {
            Some(id) => ids.insert(id),
            None => !apps.iter().any(|other| other.equal(&app)),
        };
        if distinct {
            apps.push(app);
        }
    };
    if let Some(app) = default.clone() {
        append(app);
    }
    for app in AppInfo::all_for_type(&mime) {
        if cancel.is_cancelled() {
            return None;
        }
        if app.should_show() && supported(&app) {
            append(app);
        }
    }
    let mut others = AppInfo::all();
    others.retain(|app| app.should_show() && supported(app));
    others.sort_by_cached_key(|app| app.display_name().to_lowercase());
    for app in others {
        if cancel.is_cancelled() {
            return None;
        }
        append(app);
    }
    if apps.is_empty() {
        return Some(Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("No desktop app registered for {mime}"),
        )));
    }
    let names = apps
        .iter()
        .map(|app| {
            let label = app.display_name().replace(char::is_control, "�");
            if default.as_ref().is_some_and(|default| default.equal(app)) {
                format!("{label} (default)")
            } else {
                label
            }
        })
        .collect();
    updates.send(Update::Apps(names)).ok()?;
    let (index, action) = selection.recv().ok()?;
    let app = apps.get(index)?;
    let message = match action {
        Action::Open => launch_app(app, location)
            .map(|()| format!("Opened with {}", app.display_name())),
        Action::SetDefault => app
            .set_as_default_for_type(&mime)
            .map_err(io::Error::other)
            .map(|()| format!("Default for {mime}: {}", app.display_name())),
    };
    Some(
        message
            .map(|text| text.replace(char::is_control, "�"))
            .map_err(io::Error::other),
    )
}

fn launch_app(app: &AppInfo, location: &Location) -> io::Result<()> {
    let id = app
        .id()
        .ok_or_else(|| io::Error::other("Selected application has no desktop file ID"))?;
    let status = Command::new("gio")
        .arg("launch")
        .arg(id.as_str())
        .arg(location.argument())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("gio launch failed ({status})")))
    }
}
