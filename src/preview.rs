use std::{
    ffi::OsStr,
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::SystemTime,
};

type Key = (PathBuf, Option<SystemTime>, u64);

struct Worker {
    requests: SyncSender<PathBuf>,
    results: Receiver<Option<String>>,
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (requests, paths) = mpsc::sync_channel::<PathBuf>(1);
        let (results, replies) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("text-preview".into())
            .spawn(move || {
                while let Ok(path) = paths.recv() {
                    if results.send(read_preview(&path)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            requests,
            results: replies,
        })
    }
}

#[derive(Default)]
pub(crate) struct Preview {
    worker: Option<Worker>,
    completed: Option<(Key, Option<String>)>,
    pending: Option<Key>,
}

impl Preview {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let Some(key) = self.pending.take() else {
            return false;
        };
        let text = match worker.results.try_recv() {
            Ok(text) => text,
            Err(TryRecvError::Empty) => {
                self.pending = Some(key);
                return false;
            }
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                None
            }
        };
        self.completed = Some((key, text));
        true
    }

    pub(crate) fn text(
        &mut self,
        directory: &Path,
        name: &OsStr,
        metadata: &fs::Metadata,
    ) -> Option<&str> {
        let key = (
            directory.join(name),
            metadata.modified().ok(),
            metadata.len(),
        );
        if self
            .completed
            .as_ref()
            .is_some_and(|(previous, _)| *previous == key)
        {
            return self
                .completed
                .as_ref()
                .and_then(|(_, text)| text.as_deref());
        }
        if self.pending.is_none() {
            if self.worker.is_none() {
                self.worker = Worker::start().ok();
            }
            if let Some(worker) = &self.worker {
                if worker.requests.try_send(key.0.clone()).is_ok() {
                    self.pending = Some(key);
                } else {
                    self.worker = None;
                }
            }
        }
        None
    }
}

fn read_preview(path: &std::path::Path) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(2048).read_to_end(&mut bytes).ok()?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    if text.is_empty()
        || text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(text.replace('\t', "    "))
}
