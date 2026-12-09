use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use crate::Entry;

pub(crate) struct Search {
    pub query: String,
    job: Option<Job>,
}

struct Job {
    results: Receiver<io::Result<Results>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct Results {
    pub entries: Vec<Entry>,
    pub skipped: usize,
}

impl Search {
    pub(crate) fn start(root: PathBuf, query: String, show_hidden: bool) -> io::Result<Self> {
        let (sender, results) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let needle = query.to_lowercase();
        thread::Builder::new()
            .name("file-search".into())
            .spawn(move || {
                let _ = sender.send(find(&root, &needle, show_hidden, &worker_cancel));
            })?;
        Ok(Self {
            query,
            job: Some(Job { results, cancel }),
        })
    }

    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn poll(&mut self) -> Option<io::Result<Results>> {
        let result = match self.job.as_ref()?.results.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::Error::other("Search ended unexpectedly")),
        };
        self.job = None;
        Some(result)
    }
}

fn find(root: &Path, needle: &str, show_hidden: bool, cancel: &AtomicBool) -> io::Result<Results> {
    let mut entries = Vec::new();
    let mut directories = vec![fs::read_dir(root)?];
    let mut skipped = 0;
    while let Some(directory) = directories.last_mut() {
        if cancel.load(Ordering::Relaxed) {
            break;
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
            let relative = path.strip_prefix(root).map_err(io::Error::other)?;
            entries.push(Entry::from_path(relative.as_os_str().to_owned(), &path));
        }
        match item.file_type() {
            Ok(kind) if kind.is_dir() => match fs::read_dir(path) {
                Ok(children) => directories.push(children),
                Err(_) => skipped += 1,
            },
            Ok(_) => {}
            Err(_) => skipped += 1,
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(Results { entries, skipped })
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
        let result = find(root.path(), "report", false, &cancel).unwrap();
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.entries[0].name, "visible/Some Report.txt");
        let all = find(root.path(), "report", true, &cancel).unwrap();
        assert_eq!(all.entries.len(), 2);
    }
}
