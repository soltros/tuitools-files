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
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    CreateFile,
    CreateFolder,
    Rename,
}

impl Mode {
    fn verb(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
            Self::Trash => "Trash",
            Self::Delete => "Delete permanently",
            Self::Restore => "Restore",
            Self::EmptyTrash => "Empty Trash",
            Self::CreateFile => "Create file",
            Self::CreateFolder => "Create folder",
            Self::Rename => "Rename",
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
    mode: Mode,
    total: usize,
    succeeded: usize,
    failed: usize,
    first_error: Option<String>,
}

impl Transfer {
    pub(crate) fn paste(clipboard: &Clipboard, destination: Location) -> io::Result<Self> {
        let mode = clipboard.mode;
        Self::start(mode, clipboard.paths.clone(), move |source| {
            if let (Location::Local(source), Location::Local(destination)) = (source, &destination)
            {
                transfer_item(mode, source, destination)
            } else {
                remote_transfer::transfer(mode, source, &destination)
            }
        })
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
        Self::start(Mode::Delete, paths, |source| match source {
            Location::Local(path) if fs::symlink_metadata(path)?.is_dir() => {
                fs::remove_dir_all(path)
            }
            Location::Local(path) => fs::remove_file(path),
            Location::Remote(_) => remote_transfer::delete(source),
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
        Self::start(Mode::CreateFile, vec![Location::Remote(uri)], |target| {
            let stream =
                gio::File::for_uri(target.argument().to_str().expect("remote URI is UTF-8"))
                    .create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE)
                    .map_err(io::Error::other)?;
            stream
                .close(gio::Cancellable::NONE)
                .map_err(io::Error::other)
        })
    }

    pub(crate) fn create_folder(directory: &str, name: &str) -> io::Result<Self> {
        use gio::prelude::*;

        let uri = gio::File::for_uri(directory).child(name).uri().to_string();
        Self::start(
            Mode::CreateFolder,
            vec![Location::Remote(uri.clone())],
            move |_| {
                gio::File::for_uri(&uri)
                    .make_directory(gio::Cancellable::NONE)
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
            move |_| {
                gio::File::for_uri(&uri)
                    .set_display_name(&name, gio::Cancellable::NONE)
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
        Self::start_with_destination(mode, paths, move |source| operation(source).map(|()| None))
    }

    fn start_with_destination(
        mode: Mode,
        paths: Vec<Location>,
        operation: impl Fn(&Location) -> io::Result<Option<Location>> + Send + 'static,
    ) -> io::Result<Self> {
        let total = paths.len();
        let (send, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&cancel);
        thread::Builder::new()
            .name("file-transfer".into())
            .spawn(move || {
                for source in paths {
                    if cancellation.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = operation(&source);
                    if send.send(Update::Item(source, result)).is_err() {
                        return;
                    }
                }
                let _ = send.send(Update::Finished);
            })?;

        Ok(Self {
            updates,
            cancel,
            mode,
            total,
            succeeded: 0,
            failed: 0,
            first_error: None,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn processed(&self) -> usize {
        self.succeeded + self.failed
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
