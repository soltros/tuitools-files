use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use crate::Entry;

pub(crate) struct Search {
    pub query: String,
    job: Option<Job>,
}

struct Job {
    results: Receiver<Update>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

const MAX_SEARCH_RESULTS: usize = 50_000;
const MAX_SEARCH_DEPTH: usize = 64;

pub(crate) enum Update {
    Matches(Vec<Entry>),
    Finished(io::Result<(usize, bool)>),
}

impl Search {
    pub(crate) fn start(root: PathBuf, query: String, show_hidden: bool) -> io::Result<Self> {
        let (sender, results) = mpsc::sync_channel(4);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let needle = query.to_lowercase();
        thread::Builder::new()
            .name("file-search".into())
            .spawn(move || {
                let result = find(&root, &needle, show_hidden, &worker_cancel, |entries| {
                    sender.send(Update::Matches(entries)).is_ok()
                });
                let _ = sender.send(Update::Finished(result));
            })?;
        Ok(Self {
            query,
            job: Some(Job { results, cancel }),
        })
    }

    pub(crate) fn cancel(&mut self) {
        self.job = None;
    }

    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn poll(&mut self) -> Option<Update> {
        let result = match self.job.as_ref()?.results.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Update::Finished(Err(io::Error::other("Search ended unexpectedly")))
            }
        };
        if matches!(result, Update::Finished(_)) {
            self.job = None;
        }
        Some(result)
    }
}

fn find(
    root: &Path,
    needle: &str,
    show_hidden: bool,
    cancel: &AtomicBool,
    mut send: impl FnMut(Vec<Entry>) -> bool,
) -> io::Result<(usize, bool)> {
    let mut entries = Vec::new();
    let mut first = true;
    let mut last_batch = Instant::now();
    let mut directories = vec![fs::read_dir(root)?];
    let mut skipped = 0;
    let mut total_matches = 0;
    let mut truncated = false;
    while let Some(directory) = directories.last_mut() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !entries.is_empty()
            && (first || entries.len() >= 128 || last_batch.elapsed() >= Duration::from_millis(75))
        {
            if !send(std::mem::take(&mut entries)) {
                return Ok((skipped, truncated));
            }
            first = false;
            last_batch = Instant::now();
        }
        let item = match directory.next() {
            Some(Ok(item)) => item,
            Some(Err(_)) => {
                skipped += 1;
                continue;
            }
            None => {
                directories.pop();
                continue;
            }
        };
        let name = item.file_name();
        if !show_hidden && name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let path = item.path();
        if name.to_string_lossy().to_lowercase().contains(needle) {
            if total_matches >= MAX_SEARCH_RESULTS {
                truncated = true;
                break;
            }
            let relative = path.strip_prefix(root).map_err(io::Error::other)?;
            entries.push(Entry::from_path(relative.as_os_str().to_owned(), &path));
            total_matches += 1;
        }
        match item.file_type() {
            Ok(kind) if kind.is_dir() => {
                if directories.len() >= MAX_SEARCH_DEPTH {
                    skipped += 1;
                } else {
                    match fs::read_dir(path) {
                        Ok(children) => directories.push(children),
                        Err(_) => skipped += 1,
                    }
                }
            }
            Ok(_) => {}
            Err(_) => skipped += 1,
        }
    }
    if !entries.is_empty() && !cancel.load(Ordering::Relaxed) {
        send(entries);
    }
    Ok((skipped, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn finds_nested_names_without_following_symlinks_or_hidden_directories() {
        let root = tempfile::tempdir().unwrap();
        let visible = root.path().join("visible");
        let hidden = root.path().join(".hidden");
        fs::create_dir(&visible).unwrap();
        fs::create_dir(&hidden).unwrap();
        fs::write(visible.join("Some Report.txt"), "").unwrap();
        fs::write(hidden.join("Other Report.txt"), "").unwrap();
        symlink(root.path(), visible.join("loop")).unwrap();

        let cancel = AtomicBool::new(false);
        let mut matches = Vec::new();
        find(root.path(), "report", false, &cancel, |entries| {
            matches.extend(entries);
            true
        })
        .unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "visible/Some Report.txt");
        find(root.path(), "report", true, &cancel, |entries| {
            matches.extend(entries);
            true
        })
        .unwrap();
        assert_eq!(matches.len(), 3);
    }
}
