use std::{
    collections::HashMap,
    env,
    ffi::{CStr, CString, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent};

use crate::sort::TextBuffer;

const MAX_UNDO_HISTORY: usize = 32;
const MAX_ID_CACHE: usize = 128;

/// Pure-Rust Unicode-aware glob matcher supporting `*` and `?` (case-sensitive).
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Case-insensitive filter check (supports `*`/`?` wildcards or plain substring).
pub(crate) fn filter_matches(query: &str, name: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    let lower_q = q.to_lowercase();
    let lower_name = name.to_lowercase();
    if lower_q.contains('*') || lower_q.contains('?') {
        glob_match(&lower_q, &lower_name)
    } else {
        lower_name.contains(&lower_q)
    }
}

/// Expand leading `~` or `~/` to the user's home directory.
pub(crate) fn expand_tilde(input: &str) -> PathBuf {
    if input == "~"
        && let Some(home) = env::home_dir()
    {
        return home;
    }
    if let Some(rest) = input.strip_prefix("~/")
        && let Some(home) = env::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(input)
}

/// Tab-complete a local directory path for the Location bar.
pub(crate) fn complete_path(input: &str, base_dir: &Path) -> Option<String> {
    if input.contains("://") {
        return None;
    }
    let tilde_prefix = input == "~" || input.starts_with("~/");
    let home = env::home_dir();
    let expanded = if tilde_prefix {
        expand_tilde(input)
    } else if input.starts_with('/') {
        PathBuf::from(input)
    } else {
        base_dir.join(input)
    };
    let (search_dir, prefix) = if input.ends_with('/') {
        (expanded, String::new())
    } else {
        let dir = expanded.parent()?.to_path_buf();
        let pref = expanded
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        (dir, pref)
    };
    let mut matches: Vec<(String, bool)> = fs::read_dir(&search_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !prefix.starts_with('.') && name.starts_with('.') {
                return None;
            }
            if !name.starts_with(&prefix) {
                return None;
            }
            let is_dir = entry
                .file_type()
                .is_ok_and(|ft| ft.is_dir() || (ft.is_symlink() && entry.path().is_dir()));
            Some((name, is_dir))
        })
        .collect();
    if matches.is_empty() {
        return None;
    }
    matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let completed_name = if matches.len() == 1 {
        let (name, is_dir) = &matches[0];
        if *is_dir {
            format!("{name}/")
        } else {
            name.clone()
        }
    } else {
        let first = &matches[0].0;
        let mut common_len = first.len();
        for (candidate, _) in &matches[1..] {
            let shared = first
                .char_indices()
                .zip(candidate.chars())
                .take_while(|((_, a), b)| a == b)
                .map(|((i, a), _)| i + a.len_utf8())
                .last()
                .unwrap_or(0);
            common_len = common_len.min(shared);
        }
        if common_len <= prefix.len() {
            // Cycle to the first directory match if no further common prefix.
            let (name, is_dir) = &matches[0];
            if *is_dir {
                format!("{name}/")
            } else {
                name.clone()
            }
        } else {
            first[..common_len].to_owned()
        }
    };
    let full = search_dir.join(&completed_name);
    let mut formatted = full.to_string_lossy().into_owned();
    if completed_name.ends_with('/') && !formatted.ends_with('/') {
        formatted.push('/');
    }
    if tilde_prefix
        && let Some(home) = home
        && let Ok(rel) = Path::new(&formatted).strip_prefix(&home)
    {
        let mut s = format!("~/{}", rel.to_string_lossy());
        if completed_name.ends_with('/') && !s.ends_with('/') {
            s.push('/');
        }
        return Some(s);
    }
    Some(formatted)
}

/// Copy text to the system clipboard using wl-copy / xclip / xsel, falling back to OSC 52.
pub(crate) fn copy_to_system_clipboard(text: &str) -> io::Result<&'static str> {
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    for &(program, args) in candidates {
        if let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                use io::Write;
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|status| status.success()) {
                return Ok(program);
            }
        }
    }
    // OSC 52 fallback for terminals that support it (Ghostty, Kitty, Foot, etc.)
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use io::Write;
    let encoded = STANDARD.encode(text.as_bytes());
    let mut out = io::stdout().lock();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()?;
    Ok("terminal clipboard")
}

struct CachedDiskSpace {
    path: PathBuf,
    at: Instant,
    space: Option<(u64, u64)>,
}

/// Cached disk space lookup via `statvfs`.
#[derive(Default)]
pub(crate) struct DiskSpaceCache {
    cached: Option<CachedDiskSpace>,
}

impl DiskSpaceCache {
    pub(crate) fn free_and_total(&mut self, path: &Path) -> Option<(u64, u64)> {
        if let Some(entry) = &self.cached
            && entry.path == path
            && entry.at.elapsed() < Duration::from_secs(5)
        {
            return entry.space;
        }
        let space = statvfs_space(path);
        self.cached = Some(CachedDiskSpace {
            path: path.to_path_buf(),
            at: Instant::now(),
            space,
        });
        space
    }

    pub(crate) fn invalidate(&mut self) {
        self.cached = None;
    }
}

fn statvfs_space(path: &Path) -> Option<(u64, u64)> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // `c_path` is valid NUL-terminated and `stat` is valid writable memory.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let frag = stat.f_frsize as u64;
    let available = (stat.f_bavail as u64).saturating_mul(frag);
    let total = (stat.f_blocks as u64).saturating_mul(frag);
    Some((available, total))
}

/// Cached UID/GID name resolution (bounded to avoid unbounded memory growth).
#[derive(Default)]
pub(crate) struct OwnerCache {
    users: HashMap<u32, String>,
    groups: HashMap<u32, String>,
}

impl OwnerCache {
    pub(crate) fn format(&mut self, uid: u32, gid: u32) -> String {
        let user = self.user_name(uid).to_owned();
        let group = self.group_name(gid).to_owned();
        format!("{user}:{group}")
    }

    fn user_name(&mut self, uid: u32) -> &str {
        if self.users.len() >= MAX_ID_CACHE && !self.users.contains_key(&uid) {
            self.users.clear();
        }
        self.users.entry(uid).or_insert_with(|| {
            // `getpwuid` is called only on the main UI thread.
            let pw = unsafe { libc::getpwuid(uid) };
            if pw.is_null() {
                uid.to_string()
            } else {
                let name = unsafe { CStr::from_ptr((*pw).pw_name) };
                name.to_string_lossy().into_owned()
            }
        })
    }

    fn group_name(&mut self, gid: u32) -> &str {
        if self.groups.len() >= MAX_ID_CACHE && !self.groups.contains_key(&gid) {
            self.groups.clear();
        }
        self.groups.entry(gid).or_insert_with(|| {
            // `getgrgid` is called only on the main UI thread.
            let gr = unsafe { libc::getgrgid(gid) };
            if gr.is_null() {
                gid.to_string()
            } else {
                let name = unsafe { CStr::from_ptr((*gr).gr_name) };
                name.to_string_lossy().into_owned()
            }
        })
    }
}

/// Reversible local file operations for Ctrl+Z Undo.
#[derive(Clone, Debug)]
pub(crate) enum UndoAction {
    Rename { from: PathBuf, to: PathBuf },
    BulkRename(Vec<(PathBuf, PathBuf)>),
    CreateFile(PathBuf),
    CreateFolder(PathBuf),
    CreateSymlink(PathBuf),
}

#[derive(Default)]
pub(crate) struct UndoStack {
    actions: Vec<UndoAction>,
}

impl UndoStack {
    pub(crate) fn push(&mut self, action: UndoAction) {
        if self.actions.len() >= MAX_UNDO_HISTORY {
            self.actions.remove(0);
        }
        self.actions.push(action);
    }

    pub(crate) fn undo(&mut self) -> io::Result<Option<String>> {
        let Some(action) = self.actions.pop() else {
            return Ok(None);
        };
        let message = match action {
            UndoAction::Rename { from, to } => {
                crate::transfer::rename(&to, &from)?;
                format!(
                    "Undid rename → {}",
                    from.file_name()
                        .unwrap_or(from.as_os_str())
                        .to_string_lossy()
                )
            }
            UndoAction::BulkRename(pairs) => {
                let mut undone = 0usize;
                for (from, to) in pairs.into_iter().rev() {
                    if fs::symlink_metadata(&to).is_ok() && fs::symlink_metadata(&from).is_err() {
                        crate::transfer::rename(&to, &from)?;
                        undone += 1;
                    }
                }
                format!("Undid bulk rename ({undone} items)")
            }
            UndoAction::CreateFile(path) => {
                let meta = fs::symlink_metadata(&path)?;
                if meta.is_file() && meta.len() == 0 {
                    fs::remove_file(&path)?;
                    format!(
                        "Removed empty file {}",
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                    )
                } else {
                    return Err(io::Error::other(
                        "Cannot undo: file was modified after creation",
                    ));
                }
            }
            UndoAction::CreateFolder(path) => {
                fs::remove_dir(&path)?;
                format!(
                    "Removed empty folder {}",
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                )
            }
            UndoAction::CreateSymlink(path) => {
                if fs::symlink_metadata(&path)?.is_symlink() {
                    fs::remove_file(&path)?;
                    format!(
                        "Removed symlink {}",
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy()
                    )
                } else {
                    return Err(io::Error::other("Cannot undo: target is no longer a link"));
                }
            }
        };
        Ok(Some(message))
    }
}

/// Interactive Bulk Rename modal state (Find/Replace + Prefix + Suffix).
pub(crate) struct BulkRename {
    pub directory: PathBuf,
    pub originals: Vec<OsString>,
    pub find: TextBuffer,
    pub replace: TextBuffer,
    pub prefix: TextBuffer,
    pub suffix: TextBuffer,
    /// Active field: 0=Find, 1=Replace, 2=Prefix, 3=Suffix
    pub active_field: usize,
    pub scroll: usize,
}

impl BulkRename {
    pub(crate) fn new(directory: PathBuf, originals: Vec<OsString>) -> Self {
        Self {
            directory,
            originals,
            find: TextBuffer::new(String::new()),
            replace: TextBuffer::new(String::new()),
            prefix: TextBuffer::new(String::new()),
            suffix: TextBuffer::new(String::new()),
            active_field: 0,
            scroll: 0,
        }
    }

    pub(crate) fn active_buffer_mut(&mut self) -> &mut TextBuffer {
        match self.active_field {
            0 => &mut self.find,
            1 => &mut self.replace,
            2 => &mut self.prefix,
            _ => &mut self.suffix,
        }
    }

    pub(crate) fn preview(&self) -> Vec<(String, String, bool)> {
        let find = &self.find.text;
        let replace = &self.replace.text;
        let prefix = &self.prefix.text;
        let suffix = &self.suffix.text;
        self.originals
            .iter()
            .enumerate()
            .map(|(index, orig)| {
                let original = orig.to_string_lossy().into_owned();
                let mut renamed = if find.is_empty() {
                    original.clone()
                } else {
                    original.replace(find.as_str(), replace.as_str())
                };
                if !prefix.is_empty() || !suffix.is_empty() {
                    let num = (index + 1).to_string();
                    let p = prefix.replace("{n}", &num);
                    let s = suffix.replace("{n}", &num);
                    if let Some((stem, ext)) = renamed.rsplit_once('.')
                        && !stem.is_empty()
                    {
                        renamed = format!("{p}{stem}{s}.{ext}");
                    } else {
                        renamed = format!("{p}{renamed}{s}");
                    }
                }
                let valid = !renamed.is_empty()
                    && !matches!(renamed.as_str(), "." | "..")
                    && !renamed.contains('/');
                (original, renamed, valid)
            })
            .collect()
    }

    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> BulkRenameAction {
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => BulkRenameAction::Cancel,
            (KeyCode::Enter, _) => BulkRenameAction::Apply,
            (KeyCode::Tab | KeyCode::Down, _) => {
                self.active_field = (self.active_field + 1) % 4;
                BulkRenameAction::Continue
            }
            (KeyCode::BackTab | KeyCode::Up, _) => {
                self.active_field = (self.active_field + 3) % 4;
                BulkRenameAction::Continue
            }
            (KeyCode::PageDown, _) => {
                self.scroll = (self.scroll + 5).min(self.originals.len().saturating_sub(1));
                BulkRenameAction::Continue
            }
            (KeyCode::PageUp, _) => {
                self.scroll = self.scroll.saturating_sub(5);
                BulkRenameAction::Continue
            }
            _ => {
                self.active_buffer_mut().handle_key(key);
                BulkRenameAction::Continue
            }
        }
    }

    pub(crate) fn execute(&self) -> io::Result<(usize, Vec<(PathBuf, PathBuf)>)> {
        let plan = self.preview();
        let mut pairs = Vec::new();
        let mut targets = std::collections::HashSet::new();
        for (orig, new_name, valid) in &plan {
            if !valid {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Invalid target filename: {new_name}"),
                ));
            }
            if orig == new_name {
                continue;
            }
            if !targets.insert(new_name.clone()) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Duplicate target name: {new_name}"),
                ));
            }
            let from = self.directory.join(orig);
            let to = self.directory.join(new_name);
            if fs::symlink_metadata(&to).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Already exists: {new_name}"),
                ));
            }
            pairs.push((from, to));
        }
        let mut completed = Vec::with_capacity(pairs.len());
        for (from, to) in pairs {
            crate::transfer::rename(&from, &to)?;
            completed.push((from, to));
        }
        Ok((completed.len(), completed))
    }
}

pub(crate) enum BulkRenameAction {
    Continue,
    Apply,
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_match_handles_wildcards_and_unicode() {
        assert!(glob_match("*.pdf", "report.pdf"));
        assert!(!glob_match("*.pdf", "report.PDF"));
        assert!(glob_match("?.pdf", "猫.pdf"));
        assert!(glob_match("?.pdf", "貝.pdf"));
        assert!(!glob_match("?.pdf", "two.pdf"));
        assert!(glob_match("a*b?c", "axxxbyc"));
        assert!(glob_match("***", "anything"));
    }

    #[test]
    fn bulk_rename_previews_and_applies_safely() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("img_1.jpg"), "1").unwrap();
        fs::write(dir.path().join("img_2.jpg"), "2").unwrap();
        let mut bulk = BulkRename::new(
            dir.path().to_path_buf(),
            vec!["img_1.jpg".into(), "img_2.jpg".into()],
        );
        bulk.find.set("img_".into());
        bulk.replace.set("photo_".into());
        bulk.suffix.set("_v{n}".into());
        let preview = bulk.preview();
        assert_eq!(preview[0].1, "photo_1_v1.jpg");
        assert_eq!(preview[1].1, "photo_2_v2.jpg");
        let (count, pairs) = bulk.execute().unwrap();
        assert_eq!(count, 2);
        assert!(dir.path().join("photo_1_v1.jpg").is_file());
        assert!(dir.path().join("photo_2_v2.jpg").is_file());

        let mut undo = UndoStack::default();
        undo.push(UndoAction::BulkRename(pairs));
        undo.undo().unwrap();
        assert!(dir.path().join("img_1.jpg").is_file());
        assert!(dir.path().join("img_2.jpg").is_file());
    }

    #[test]
    fn path_completion_expands_common_prefix_and_dirs() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Documents")).unwrap();
        let input = format!("{}/Doc", dir.path().display());
        let completed = complete_path(&input, dir.path()).unwrap();
        assert_eq!(completed, format!("{}/Documents/", dir.path().display()));
    }
}
