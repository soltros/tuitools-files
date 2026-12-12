use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    sync::{Arc, Mutex},
    thread,
};

use crate::listing::Location;

const API_VERSION: i64 = 1;

#[derive(Clone)]
pub(crate) struct Plugin {
    pub id: String,
    pub name: String,
    executable: PathBuf,
    pub context_menu: bool,
    pub enabled: bool,
    pub remote_only: bool,
    pub local_only: bool,
}

pub(crate) struct Running {
    pub name: String,
    pub progress: String,
    latest_progress: Arc<Mutex<String>>,
    result: Receiver<io::Result<String>>,
}

pub(crate) enum Update {
    Progress,
    Finished(io::Result<String>),
}

impl Running {
    pub(crate) fn poll(&mut self) -> Option<Update> {
        if let Ok(progress) = self.latest_progress.lock()
            && *progress != self.progress
        {
            self.progress.clone_from(&progress);
            return Some(Update::Progress);
        }
        match self.result.try_recv() {
            Ok(result) => Some(Update::Finished(result)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Update::Finished(Err(io::Error::other(
                    "Plugin worker stopped unexpectedly",
                ))))
            }
        }
    }
}

impl Plugin {
    pub(crate) fn start(&self, current: Location, selected: Vec<Location>) -> io::Result<Running> {
        let plugin = self.clone();
        let name = self.name.clone();
        let (send, result) = mpsc::channel();
        let latest_progress = Arc::new(Mutex::new("Starting…".into()));
        let worker_progress = Arc::clone(&latest_progress);
        thread::Builder::new()
            .name(format!("tf-plugin-{}", self.id))
            .spawn(move || {
                let _ = send.send(run(&plugin, &current, &selected, &worker_progress));
            })?;
        Ok(Running {
            name,
            progress: "Starting…".into(),
            latest_progress,
            result,
        })
    }
}

pub(crate) fn load_all() -> (Vec<Plugin>, Vec<String>) {
    let mut plugins = Vec::new();
    let mut errors = Vec::new();
    let mut ids = HashSet::new();
    for root in plugin_roots() {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let mut directories: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        directories.sort();
        for directory in directories {
            if !directory.is_dir() {
                continue;
            }
            match load_one(&directory) {
                Ok(plugin) if ids.insert(plugin.id.clone()) => plugins.push(plugin),
                Ok(plugin) => errors.push(format!(
                    "Duplicate plugin ID '{}' ignored ({})",
                    plugin.id,
                    directory.display()
                )),
                Err(error) => errors.push(format!("{}: {error}", directory.display())),
            }
        }
    }
    (plugins, errors)
}

fn plugin_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".local/share")));
    if let Some(home) = data_home {
        roots.push(home.join("tuitools/tf/plugins"));
    }
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .map(|dirs| env::split_paths(&dirs).collect::<Vec<_>>())
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| {
            vec![
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ]
        });
    roots.extend(
        data_dirs
            .into_iter()
            .filter(|path| path.is_absolute())
            .map(|path| path.join("tuitools/tf/plugins")),
    );
    roots
}

fn load_one(directory: &Path) -> io::Result<Plugin> {
    let manifest = fs::read_to_string(directory.join("plugin.toml"))?;
    let value: toml::Value = toml::from_str(&manifest).map_err(io::Error::other)?;
    let table = value
        .as_table()
        .ok_or_else(|| io::Error::other("manifest must be a TOML table"))?;
    let api = table
        .get("api")
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| io::Error::other("missing integer 'api'"))?;
    if api != API_VERSION {
        return Err(io::Error::other(format!(
            "unsupported plugin API {api}; this TF supports API {API_VERSION}"
        )));
    }
    let id = required_string(table, "id")?;
    if id.is_empty()
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        return Err(io::Error::other(
            "'id' may contain only letters, digits, '.', '_' and '-'",
        ));
    }
    let name = required_string(table, "name")?;
    if name.chars().any(char::is_control) {
        return Err(io::Error::other(
            "'name' must not contain control characters",
        ));
    }
    let command = PathBuf::from(required_string(table, "command")?);
    if command.is_absolute()
        || command
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::RootDir))
    {
        return Err(io::Error::other(
            "'command' must stay inside its plugin directory",
        ));
    }
    let root = directory.canonicalize()?;
    let executable = directory.join(command).canonicalize()?;
    if !executable.starts_with(&root) {
        return Err(io::Error::other(
            "plugin command resolves outside its directory",
        ));
    }
    let metadata = fs::metadata(&executable)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::other(
            "plugin command must be an executable file",
        ));
    }
    let context_menu = table
        .get("context_menu")
        .and_then(toml::Value::as_bool)
        .unwrap_or(true);
    let remote_only = table
        .get("remote_only")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let local_only = table
        .get("local_only")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    Ok(Plugin {
        id: id.to_owned(),
        name: name.to_owned(),
        executable,
        context_menu,
        enabled: true,
        remote_only,
        local_only,
    })
}

fn required_string<'a>(table: &'a toml::Table, key: &str) -> io::Result<&'a str> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| io::Error::other(format!("missing non-empty string '{key}'")))
}

fn run(
    plugin: &Plugin,
    current: &Location,
    selected: &[Location],
    progress: &Arc<Mutex<String>>,
) -> io::Result<String> {
    let mut command = Command::new(&plugin.executable);
    command
        .env("TF_PLUGIN_API", API_VERSION.to_string())
        .env("TF_PLUGIN_ID", &plugin.id)
        .env("TF_CURRENT_LOCATION", current.argument())
        .args(["--"])
        .args(selected.iter().map(Location::argument))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Location::Local(path) = current {
        command.env("TF_CURRENT_DIR", path);
    }
    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Plugin stdout was not captured"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Plugin stderr was not captured"))?;
    let stdout_progress = Arc::clone(progress);
    let stdout_reader = thread::spawn(move || capture_stream(stdout, &stdout_progress));
    let stderr_progress = Arc::clone(progress);
    let stderr_reader = thread::spawn(move || capture_stream(stderr, &stderr_progress));
    let status = child.wait()?;
    let stdout = stdout_reader
        .join()
        .map_err(|_| io::Error::other("Plugin stdout reader stopped unexpectedly"))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| io::Error::other("Plugin stderr reader stopped unexpectedly"))??;
    let stdout = clean_output(&stdout);
    let stderr = clean_output(&stderr);
    if status.success() {
        Ok(if stdout.is_empty() {
            format!("{} completed", plugin.name)
        } else {
            stdout
        })
    } else {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        Err(io::Error::other(if detail.is_empty() {
            format!("{} failed ({status})", plugin.name)
        } else {
            format!("{} failed: {detail}", plugin.name)
        }))
    }
}

fn capture_stream(mut reader: impl Read, progress: &Arc<Mutex<String>>) -> io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut pending = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        captured.extend_from_slice(&buffer[..count]);
        if captured.len() > 64 * 1024 {
            captured.drain(..captured.len() - 64 * 1024);
        }
        for byte in &buffer[..count] {
            if matches!(*byte, b'\r' | b'\n') {
                if !pending.is_empty() {
                    let message = clean_output(&pending);
                    if !message.is_empty() {
                        if let Ok(mut current) = progress.lock() {
                            *current = message;
                        }
                    }
                    pending.clear();
                }
            } else if pending.len() < 4096 {
                pending.push(*byte);
            }
        }
    }
    if !pending.is_empty() {
        let message = clean_output(&pending);
        if !message.is_empty() {
            if let Ok(mut current) = progress.lock() {
                *current = message;
            }
        }
    }
    Ok(captured)
}

fn clean_output(bytes: &[u8]) -> String {
    let clean: String = String::from_utf8_lossy(bytes)
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect();
    let clean = clean.trim();
    let start = clean.len().saturating_sub(240);
    let start = clean
        .char_indices()
        .find(|(index, _)| *index >= start)
        .map_or(0, |(index, _)| index);
    clean[start..].to_owned()
}
