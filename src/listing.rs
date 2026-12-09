use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use crate::{Browser, Entry};

pub(crate) enum Action {
    Navigate,
    Back,
    Forward,
    LeaveSearch,
    Trash,
    Refresh(Option<std::ffi::OsString>),
}

pub(crate) struct Job {
    pub path: PathBuf,
    pub action: Action,
    pub show_hidden: bool,
    rx: Receiver<io::Result<(PathBuf, Vec<Entry>)>>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn start(path: PathBuf, action: Action, show_hidden: bool) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&cancel);
        let target = path.clone();
        let is_trash = matches!(action, Action::Trash);
        thread::Builder::new()
            .name("directory-listing".into())
            .spawn(move || {
                let result = if is_trash {
                    crate::trash::list(&cancellation).map(|entries| (target, entries))
                } else {
                    target.canonicalize().and_then(|resolved| {
                        Browser::read(&resolved, show_hidden, &cancellation)
                            .map(|entries| (resolved, entries))
                    })
                };
                let _ = tx.send(result);
            })?;
        Ok(Self {
            path,
            action,
            show_hidden,
            rx,
            cancel,
        })
    }

    pub fn poll(&self) -> Option<io::Result<(PathBuf, Vec<Entry>)>> {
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
    }
}
