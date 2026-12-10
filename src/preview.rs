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

const MAX_DIR_PREVIEW_ENTRIES: usize = 64;

#[derive(Clone, PartialEq, Eq)]
enum RequestKind {
    File,
    Directory { show_hidden: bool },
}

#[derive(Clone, PartialEq, Eq)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    kind: RequestKind,
}

#[derive(Clone)]
pub(crate) struct DirPreviewEntry {
    pub name: String,
    pub directory: bool,
}

pub(crate) enum PreviewContent {
    Text(String),
    Directory(Vec<DirPreviewEntry>),
    Empty,
}

struct Worker {
    requests: SyncSender<(PathBuf, RequestKind)>,
    results: Receiver<PreviewContent>,
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (requests, paths) = mpsc::sync_channel::<(PathBuf, RequestKind)>(1);
        let (results, replies) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("preview-worker".into())
            .spawn(move || {
                while let Ok((path, kind)) = paths.recv() {
                    let content = match kind {
                        RequestKind::File => read_preview(&path)
                            .map_or(PreviewContent::Empty, PreviewContent::Text),
                        RequestKind::Directory { show_hidden } => {
                            PreviewContent::Directory(read_dir_preview(&path, show_hidden))
                        }
                    };
                    if results.send(content).is_err() {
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
    completed: Option<(Key, PreviewContent)>,
    pending: Option<Key>,
    parent_cache: Option<(PathBuf, bool, Vec<DirPreviewEntry>)>,
}

impl Preview {
    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.completed = None;
        self.parent_cache = None;
    }

    pub(crate) fn invalidate_parent(&mut self) {
        self.parent_cache = None;
    }

    pub(crate) fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let Some(key) = self.pending.take() else {
            return false;
        };
        let content = match worker.results.try_recv() {
            Ok(content) => content,
            Err(TryRecvError::Empty) => {
                self.pending = Some(key);
                return false;
            }
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                PreviewContent::Empty
            }
        };
        self.completed = Some((key, content));
        true
    }

    pub(crate) fn text(
        &mut self,
        directory: &Path,
        name: &OsStr,
        metadata: &fs::Metadata,
    ) -> Option<&str> {
        let key = Key {
            path: directory.join(name),
            modified: metadata.modified().ok(),
            size: metadata.len(),
            kind: RequestKind::File,
        };
        match self.request(key) {
            Some(PreviewContent::Text(text)) => Some(text.as_str()),
            _ => None,
        }
    }

    pub(crate) fn directory_entries(
        &mut self,
        directory: &Path,
        name: &OsStr,
        metadata: Option<&fs::Metadata>,
        show_hidden: bool,
    ) -> Option<&[DirPreviewEntry]> {
        let key = Key {
            path: directory.join(name),
            modified: metadata.and_then(|m| m.modified().ok()),
            size: metadata.map_or(0, fs::Metadata::len),
            kind: RequestKind::Directory { show_hidden },
        };
        match self.request(key) {
            Some(PreviewContent::Directory(entries)) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Cached shallow listing of the parent directory for Miller Columns view.
    pub(crate) fn parent_entries(
        &mut self,
        parent: &Path,
        show_hidden: bool,
    ) -> &[DirPreviewEntry] {
        let needs_load = self
            .parent_cache
            .as_ref()
            .is_none_or(|(cached_path, cached_hidden, _)| {
                cached_path != parent || *cached_hidden != show_hidden
            });
        if needs_load {
            let entries = read_dir_preview(parent, show_hidden);
            self.parent_cache = Some((parent.to_path_buf(), show_hidden, entries));
        }
        self.parent_cache
            .as_ref()
            .map_or(&[], |(_, _, entries)| entries.as_slice())
    }

    fn request(&mut self, key: Key) -> Option<&PreviewContent> {
        if self
            .completed
            .as_ref()
            .is_some_and(|(previous, _)| *previous == key)
        {
            return self.completed.as_ref().map(|(_, content)| content);
        }
        if self.pending.is_none() {
            if self.worker.is_none() {
                self.worker = Worker::start().ok();
            }
            if let Some(worker) = &self.worker {
                if worker
                    .requests
                    .try_send((key.path.clone(), key.kind.clone()))
                    .is_ok()
                {
                    self.pending = Some(key);
                } else {
                    self.worker = None;
                }
            }
        }
        None
    }
}

fn read_dir_preview(path: &Path, show_hidden: bool) -> Vec<DirPreviewEntry> {
    let Ok(read_dir) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name();
        if !show_hidden && name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let directory = item.file_type().is_ok_and(|ft| {
            ft.is_dir() || (ft.is_symlink() && item.path().is_dir())
        });
        entries.push(DirPreviewEntry {
            name: name.to_string_lossy().replace(char::is_control, ""),
            directory,
        });
        if entries.len() >= MAX_DIR_PREVIEW_ENTRIES * 2 {
            break;
        }
    }
    entries.sort_by(|left, right| {
        right
            .directory
            .cmp(&left.directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    entries.truncate(MAX_DIR_PREVIEW_ENTRIES);
    entries
}

fn read_preview(path: &Path) -> Option<String> {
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
