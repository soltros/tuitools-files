use std::{
    collections::BTreeSet,
    ffi::OsString,
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use crate::{Browser, Entry, mount, remote};
use gio::prelude::CancellableExt;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Location {
    Local(PathBuf),
    Remote(String),
}

impl Location {
    pub fn argument(&self) -> &std::ffi::OsStr {
        match self {
            Self::Local(path) => path.as_os_str(),
            Self::Remote(uri) => std::ffi::OsStr::new(uri),
        }
    }

    pub fn label(&self) -> String {
        let value = match self {
            Self::Local(path) => path.to_string_lossy(),
            Self::Remote(uri) => std::borrow::Cow::Borrowed(uri.as_str()),
        };
        value.replace(char::is_control, "�")
    }
}

pub(crate) enum Action {
    Navigate,
    Back,
    Forward,
    LeaveSearch,
    Trash,
    Refresh(Option<OsString>),
    Reveal(BTreeSet<OsString>),
}

pub(crate) struct Job {
    pub target: Location,
    pub action: Action,
    pub show_hidden: bool,
    rx: Receiver<io::Result<(Location, Vec<Entry>)>>,
    cancel: Arc<AtomicBool>,
    gio_cancel: gio::Cancellable,
    prompts: Receiver<mount::Prompt>,
}

impl Job {
    pub fn start(target: Location, action: Action, show_hidden: bool) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (prompt_tx, prompts) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&cancel);
        let worker_target = target.clone();
        let gio_cancel = gio::Cancellable::new();
        let worker_gio_cancel = gio_cancel.clone();
        let is_trash = matches!(action, Action::Trash);
        thread::Builder::new()
            .name("directory-listing".into())
            .spawn(move || {
                let result = match worker_target {
                    target if is_trash => {
                        crate::trash::list(&cancellation, &worker_gio_cancel)
                            .map(|entries| (target, entries))
                    }
                    Location::Local(path) => path.canonicalize().and_then(|resolved| {
                        Browser::read(&resolved, show_hidden, &cancellation)
                            .map(|entries| (Location::Local(resolved), entries))
                    }),
                    Location::Remote(uri) => {
                        let entries = match remote::list(&uri, show_hidden, &worker_gio_cancel) {
                            Err(error)
                                if error
                                    .get_ref()
                                    .and_then(|error| error.downcast_ref::<gio::glib::Error>())
                                    .is_some_and(|error| {
                                        error.matches(gio::IOErrorEnum::NotMounted)
                                    }) =>
                            {
                                mount::connect(&uri, &worker_gio_cancel, &prompt_tx).and_then(
                                    |()| remote::list(&uri, show_hidden, &worker_gio_cancel),
                                )
                            }
                            result => result,
                        };
                        entries.map(|entries| (Location::Remote(uri), entries))
                    }
                };
                let _ = tx.send(result);
            })?;
        Ok(Self {
            target,
            action,
            show_hidden,
            rx,
            cancel,
            gio_cancel,
            prompts,
        })
    }

    pub fn prompt(&self) -> Option<mount::Prompt> {
        self.prompts.try_recv().ok()
    }

    pub fn poll(&self) -> Option<io::Result<(Location, Vec<Entry>)>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(
                "Directory listing ended unexpectedly",
            ))),
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.gio_cancel.cancel();
    }
}
