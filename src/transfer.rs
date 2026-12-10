use std::{
    ffi::OsStr,
    fs, io,
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};

use gio::prelude::CancellableExt;

use crate::{listing::Location, remote_transfer};

fn argument(location: &Location) -> &OsStr {
    match location {
        Location::Local(path) => path.as_os_str(),
        Location::Remote(uri) => OsStr::new(uri),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Copy,
    Move,
    Duplicate,
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    CreateFile,
    CreateFolder,
    Rename,
    Compress,
    Extract,
}

impl Mode {
    fn verb(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Duplicate => "Duplicate",
            Self::Trash => "Trash",
            Self::Delete => "Delete permanently",
            Self::Restore => "Restore",
            Self::EmptyTrash => "Empty Trash",
            Self::CreateFile => "Create file",
            Self::CreateFolder => "Create folder",
            Self::Rename => "Rename",
            Self::Compress => "Compress",
            Self::Extract => "Extract",
        }
    }
}

pub(crate) struct Clipboard {
    pub mode: Mode,
    pub paths: Vec<Location>,
}

enum Update {
    Item(Location, io::Result<Option<Location>>),
    Finished,
}

pub(crate) struct Transfer {
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    gio_cancel: gio::Cancellable,
    mode: Mode,
    total: usize,
    succeeded: usize,
    failed: usize,
    first_error: Option<String>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Transfer {
    pub(crate) fn paste(clipboard: &Clipboard, destination: Location) -> io::Result<Self> {
        let mode = clipboard.mode;
        Self::start_cancellable(mode, clipboard.paths.clone(), move |source, cancel| {
            if let (Location::Local(source), Location::Local(destination)) = (source, &destination)
            {
                transfer_item(mode, source, destination)
            } else {
                remote_transfer::transfer(mode, source, &destination, cancel)
            }
        })
    }

    pub(crate) fn duplicate(paths: Vec<Location>) -> io::Result<Self> {
        Self::start_with_destination(Mode::Duplicate, paths, |source, _cancel| match source {
            Location::Local(path) => duplicate_local(path).map(|dest| Some(Location::Local(dest))),
            Location::Remote(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Duplicate is currently supported for local items",
            )),
        })
    }

    pub(crate) fn compress(
        sources: Vec<std::path::PathBuf>,
        archive_path: std::path::PathBuf,
    ) -> io::Result<Self> {
        let directory = archive_path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid archive path"))?
            .to_path_buf();
        let names: Vec<std::ffi::OsString> = sources
            .iter()
            .filter_map(|p| p.file_name().map(std::ffi::OsStr::to_os_string))
            .collect();
        if names.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "No items to compress",
            ));
        }
        Self::start(
            Mode::Compress,
            vec![Location::Local(archive_path.clone())],
            move |_| {
                if fs::symlink_metadata(&archive_path).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "Archive already exists",
                    ));
                }
                let ext = archive_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ext.ends_with(".zip") {
                    check_output(
                        Command::new("zip")
                            .current_dir(&directory)
                            .arg("-r")
                            .arg(&archive_path)
                            .arg("--")
                            .args(&names),
                    )
                } else {
                    check_output(
                        Command::new("tar")
                            .current_dir(&directory)
                            .args(["-czf"])
                            .arg(&archive_path)
                            .arg("--")
                            .args(&names),
                    )
                }
            },
        )
    }

    pub(crate) fn extract(archive_path: std::path::PathBuf) -> io::Result<Self> {
        let parent = archive_path
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid archive path"))?
            .to_path_buf();
        Self::start(
            Mode::Extract,
            vec![Location::Local(archive_path.clone())],
            move |_| {
                let name = archive_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("extracted");
                let lower = name.to_ascii_lowercase();
                let stem = [
                    ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".txz", ".zip", ".tar",
                    ".7z",
                ]
                .iter()
                .find_map(|suffix| lower.strip_suffix(suffix).map(|s| &name[..s.len()]))
                .filter(|s| !s.is_empty())
                .unwrap_or("extracted");
                let target_dir = unique_destination(&parent, stem);
                fs::create_dir(&target_dir)?;
                let result = if lower.ends_with(".zip") {
                    check_output(
                        Command::new("unzip")
                            .arg("-q")
                            .arg(&archive_path)
                            .arg("-d")
                            .arg(&target_dir),
                    )
                } else if lower.ends_with(".7z") {
                    let mut out_arg = std::ffi::OsString::from("-o");
                    out_arg.push(&target_dir);
                    check_output(
                        Command::new("7z")
                            .arg("x")
                            .arg("-y")
                            .arg(out_arg)
                            .arg(&archive_path),
                    )
                } else {
                    check_output(
                        Command::new("tar")
                            .args(["-xf"])
                            .arg(&archive_path)
                            .arg("-C")
                            .arg(&target_dir),
                    )
                };
                if result.is_err() {
                    let _ = fs::remove_dir(&target_dir);
                }
                result
            },
        )
    }

    pub(crate) fn trash(paths: Vec<Location>) -> io::Result<Self> {
        Self::start(Mode::Trash, paths, |source| {
            check_output(
                Command::new("gio")
                    .args(["trash", "--"])
                    .arg(argument(source)),
            )
        })
    }

    pub(crate) fn delete(paths: Vec<Location>) -> io::Result<Self> {
        let targets: std::collections::BTreeSet<_> = paths.into_iter().collect();
        let paths = targets
            .iter()
            .filter(|target| {
                if let Location::Local(path) = target {
                    return !path
                        .ancestors()
                        .skip(1)
                        .any(|parent| targets.contains(&Location::Local(parent.to_path_buf())));
                }
                true
            })
            .cloned()
            .collect();
        Self::start_cancellable(Mode::Delete, paths, |source, cancel| match source {
            Location::Local(path) if fs::symlink_metadata(path)?.is_dir() => {
                fs::remove_dir_all(path)
            }
            Location::Local(path) => fs::remove_file(path),
            Location::Remote(_) => remote_transfer::delete(source, cancel),
        })
    }

    pub(crate) fn restore(paths: Vec<Location>) -> io::Result<Self> {
        Self::start(Mode::Restore, paths, |source| {
            check_output(
                Command::new("gio")
                    .args(["trash", "--restore", "--"])
                    .arg(argument(source)),
            )
        })
    }

    pub(crate) fn create_file(directory: &str, name: &str) -> io::Result<Self> {
        use gio::prelude::*;

        let uri = gio::File::for_uri(directory).child(name).uri().to_string();
        Self::start_cancellable(
            Mode::CreateFile,
            vec![Location::Remote(uri)],
            |target, cancel| {
                let stream =
                    gio::File::for_uri(target.argument().to_str().expect("remote URI is UTF-8"))
                        .create(gio::FileCreateFlags::NONE, Some(cancel))
                        .map_err(io::Error::other)?;
                stream.close(Some(cancel)).map_err(io::Error::other)
            },
        )
    }

    pub(crate) fn create_folder(directory: &str, name: &str) -> io::Result<Self> {
        use gio::prelude::*;

        let uri = gio::File::for_uri(directory).child(name).uri().to_string();
        Self::start_cancellable(
            Mode::CreateFolder,
            vec![Location::Remote(uri.clone())],
            move |_, cancel| {
                gio::File::for_uri(&uri)
                    .make_directory(Some(cancel))
                    .map_err(io::Error::other)
            },
        )
    }

    pub(crate) fn empty_trash() -> io::Result<Self> {
        Self::start(
            Mode::EmptyTrash,
            vec![Location::Remote("trash:///".into())],
            |_| check_output(Command::new("gio").args(["trash", "--empty"])),
        )
    }

    pub(crate) fn rename_remote(uri: String, name: String) -> io::Result<Self> {
        use gio::prelude::*;

        Self::start_with_destination(
            Mode::Rename,
            vec![Location::Remote(uri.clone())],
            move |_, cancel| {
                gio::File::for_uri(&uri)
                    .set_display_name(&name, Some(cancel))
                    .map(|file| Some(Location::Remote(file.uri().to_string())))
                    .map_err(io::Error::other)
            },
        )
    }

    fn start(
        mode: Mode,
        paths: Vec<Location>,
        operation: impl Fn(&Location) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_with_destination(mode, paths, move |source, _| {
            operation(source).map(|()| None)
        })
    }

    fn start_cancellable(
        mode: Mode,
        paths: Vec<Location>,
        operation: impl Fn(&Location, &gio::Cancellable) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_with_destination(mode, paths, move |source, cancel| {
            operation(source, cancel).map(|()| None)
        })
    }

    fn start_with_destination(
        mode: Mode,
        paths: Vec<Location>,
        operation: impl Fn(&Location, &gio::Cancellable) -> io::Result<Option<Location>>
            + Send
            + 'static,
    ) -> io::Result<Self> {
        let total = paths.len();
        let (send, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&cancel);
        let gio_cancel = gio::Cancellable::new();
        let worker_gio_cancel = gio_cancel.clone();
        thread::Builder::new()
            .name("file-transfer".into())
            .spawn(move || {
                for source in paths {
                    if cancellation.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = operation(&source, &worker_gio_cancel);
                    if send.send(Update::Item(source, result)).is_err() {
                        return;
                    }
                }
                let _ = send.send(Update::Finished);
            })?;

        Ok(Self {
            updates,
            cancel,
            gio_cancel,
            mode,
            total,
            succeeded: 0,
            failed: 0,
            first_error: None,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.gio_cancel.cancel();
    }

    pub(crate) fn processed(&self) -> usize {
        self.succeeded + self.failed
    }

    pub(crate) fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.processed() as f64 / self.total as f64).clamp(0.0, 1.0)
        }
    }

    pub(crate) fn progress(&self) -> String {
        if self.mode == Mode::EmptyTrash {
            return "Emptying Trash…".into();
        }
        let state = if self.cancel.load(Ordering::Relaxed) {
            " · Stopping after current item"
        } else {
            " · Esc to stop after current item"
        };
        format!(
            "{} · {}/{} processed{state}",
            self.mode.verb(),
            self.processed(),
            self.total
        )
    }

    pub(crate) fn poll(&mut self, clipboard: &mut Option<Clipboard>) -> Option<String> {
        loop {
            match self.updates.try_recv() {
                Ok(Update::Item(source, Ok(destination))) => {
                    self.succeeded += 1;
                    if let Some(clipboard) = clipboard {
                        if let (Location::Remote(source), Some(Location::Remote(destination))) =
                            (&source, destination)
                        {
                            use gio::prelude::*;

                            let source = gio::File::for_uri(source);
                            let destination = gio::File::for_uri(&destination);
                            for path in &mut clipboard.paths {
                                if let Location::Remote(uri) = path {
                                    let queued = gio::File::for_uri(uri);
                                    if source.equal(&queued) {
                                        *uri = destination.uri().to_string();
                                    } else if let Some(relative) = source.relative_path(&queued) {
                                        *uri = destination
                                            .resolve_relative_path(relative)
                                            .uri()
                                            .to_string();
                                    }
                                }
                            }
                        } else if matches!(self.mode, Mode::Move | Mode::Trash | Mode::Delete) {
                            clipboard.paths.retain(|path| path != &source);
                        }
                    }
                }
                Ok(Update::Item(source, Err(error))) => {
                    self.failed += 1;
                    self.first_error.get_or_insert_with(|| {
                        let label = match &source {
                            Location::Local(path) => path
                                .file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy()
                                .replace(char::is_control, "�"),
                            Location::Remote(_) => source.label(),
                        };
                        format!("{label}: {error}").replace(char::is_control, "�")
                    });
                }
                Ok(Update::Finished) => {
                    if self.mode == Mode::EmptyTrash && self.succeeded == 1 {
                        return Some("Trash emptied".into());
                    }
                    let remaining = self.total - self.succeeded - self.failed;
                    let mut result = format!("{} · {} completed", self.mode.verb(), self.succeeded);
                    if self.failed > 0 {
                        result.push_str(&format!(" · {} failed", self.failed));
                    }
                    if remaining > 0 {
                        result.push_str(&format!(" · {remaining} stopped"));
                    }
                    if let Some(error) = &self.first_error {
                        result.push_str(" · ");
                        result.push_str(error);
                    }
                    return Some(result);
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Some("Transfer ended unexpectedly".into());
                }
            }
        }
    }
}

fn unique_destination(directory: &Path, stem: &str) -> std::path::PathBuf {
    let first = directory.join(stem);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for index in 2..10_000 {
        let candidate = directory.join(format!("{stem} ({index})"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    directory.join(format!("{stem}-{}", gio::glib::uuid_string_random()))
}

pub(crate) fn duplicate_local(source: &Path) -> io::Result<std::path::PathBuf> {
    let parent = source
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Item has no parent folder"))?;
    let name = source
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid item name"))?;
    let is_dir = fs::symlink_metadata(source)?.is_dir();
    let (stem, ext) = if is_dir {
        (name, "")
    } else if let Some((s, e)) = name.rsplit_once('.')
        && !s.is_empty()
    {
        (s, e)
    } else {
        (name, "")
    };
    let make_name = |suffix: &str| {
        if ext.is_empty() {
            format!("{stem} ({suffix})")
        } else {
            format!("{stem} ({suffix}).{ext}")
        }
    };
    let mut target = parent.join(make_name("copy"));
    if fs::symlink_metadata(&target).is_ok() {
        for index in 2..10_000 {
            let candidate = parent.join(make_name(&format!("copy {index}")));
            if fs::symlink_metadata(&candidate).is_err() {
                target = candidate;
                break;
            }
        }
    }
    let staging = tempfile::Builder::new()
        .prefix(".tuitools-copy-")
        .tempdir_in(parent)?;
    let staged_file = staging.path().join("item");
    run_command("cp", &["--archive"], source, &staged_file)?;
    run_command(
        "mv",
        &["--no-copy", "--update=none-fail"],
        &staged_file,
        &target,
    )?;
    Ok(target)
}

pub(crate) fn is_archive(name: &OsStr) -> bool {
    let lower = name.to_string_lossy().to_ascii_lowercase();
    [
        ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst", ".7z",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn transfer_item(mode: Mode, source: &Path, destination: &Path) -> io::Result<()> {
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid source name"))?;
    let target = destination.join(name);
    if fs::symlink_metadata(source)?.is_dir()
        && destination
            .canonicalize()?
            .starts_with(source.canonicalize()?)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cannot transfer a folder into itself",
        ));
    }
    match fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Destination already exists",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if mode == Mode::Copy {
        let staging = tempfile::Builder::new()
            .prefix(".tuitools-copy-")
            .tempdir_in(destination)?;
        let staged_file = staging.path().join("item");
        run_command("cp", &["--archive"], source, &staged_file)?;
        run_command(
            "mv",
            &["--no-copy", "--update=none-fail"],
            &staged_file,
            &target,
        )
    } else {
        run_command("mv", &["--update=none-fail"], source, &target)
    }
}

pub(crate) fn rename(source: &Path, target: &Path) -> io::Result<()> {
    if source == target {
        return Ok(());
    }
    run_command("mv", &["--no-copy", "--update=none-fail"], source, target)
}

fn run_command(program: &str, options: &[&str], source: &Path, target: &Path) -> io::Result<()> {
    check_output(
        Command::new(program)
            .args(options)
            .args(["--no-target-directory", "--"])
            .arg(source)
            .arg(target),
    )
}

fn check_output(command: &mut Command) -> io::Result<()> {
    let output = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.lines().next().unwrap_or("Transfer command failed");
    Err(io::Error::other(message.replace(char::is_control, "�")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_copy_preserves_an_existing_destination_folder() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        let target = destination.join("source");
        fs::create_dir(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join("incoming"), "source content").unwrap();
        fs::write(target.join("existing"), "destination content").unwrap();

        let error = transfer_item(Mode::Copy, &source, &destination).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!target.join("incoming").exists());
        assert_eq!(
            fs::read_to_string(target.join("existing")).unwrap(),
            "destination content"
        );
    }
}
