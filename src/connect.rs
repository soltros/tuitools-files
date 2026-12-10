use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::{bookmarks, sort::TextBuffer};

const MAX_RECENT_SERVERS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Protocol {
    Smb,
    Sftp,
    Davs,
    Dav,
    Ftp,
    Nfs,
}

impl Protocol {
    pub(crate) const ALL: [Self; 6] = [
        Self::Smb,
        Self::Sftp,
        Self::Davs,
        Self::Dav,
        Self::Ftp,
        Self::Nfs,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Smb => "SMB",
            Self::Sftp => "SFTP",
            Self::Davs => "WebDAVS",
            Self::Dav => "WebDAV",
            Self::Ftp => "FTP",
            Self::Nfs => "NFS",
        }
    }

    pub(crate) fn scheme(self) -> &'static str {
        match self {
            Self::Smb => "smb",
            Self::Sftp => "sftp",
            Self::Davs => "davs",
            Self::Dav => "dav",
            Self::Ftp => "ftp",
            Self::Nfs => "nfs",
        }
    }

    pub(crate) fn default_port(self) -> &'static str {
        match self {
            Self::Smb => "445",
            Self::Sftp => "22",
            Self::Davs => "443",
            Self::Dav => "80",
            Self::Ftp => "21",
            Self::Nfs => "2049",
        }
    }

    pub(crate) fn path_label(self) -> &'static str {
        match self {
            Self::Smb => "Share / Path",
            _ => "Folder / Path",
        }
    }

    pub(crate) fn from_scheme(scheme: &str) -> Option<Self> {
        match scheme.to_ascii_lowercase().as_str() {
            "smb" => Some(Self::Smb),
            "sftp" | "ssh" => Some(Self::Sftp),
            "davs" | "https" => Some(Self::Davs),
            "dav" | "http" => Some(Self::Dav),
            "ftp" | "ftps" => Some(Self::Ftp),
            "nfs" => Some(Self::Nfs),
            _ => None,
        }
    }
}

/// Active focus inside the Connect to Server dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Focus {
    Protocol,
    Host,
    Port,
    Path,
    Username,
    Bookmark,
    Recent,
}

impl Focus {
    const ORDER: [Self; 7] = [
        Self::Protocol,
        Self::Host,
        Self::Port,
        Self::Path,
        Self::Username,
        Self::Bookmark,
        Self::Recent,
    ];

    fn step(self, delta: isize, has_recent: bool) -> Self {
        let len = if has_recent {
            Self::ORDER.len()
        } else {
            Self::ORDER.len() - 1
        };
        let pos = Self::ORDER
            .iter()
            .position(|&f| f == self)
            .unwrap_or(1)
            .min(len - 1);
        let next = (pos as isize + delta).rem_euclid(len as isize) as usize;
        Self::ORDER[next]
    }
}

pub(crate) enum Action {
    Continue,
    Cancel,
    Connect { uri: String, bookmark: bool },
    DeleteRecent(String),
}

pub(crate) struct Dialog {
    pub protocol: Protocol,
    pub host: TextBuffer,
    pub port: TextBuffer,
    pub path: TextBuffer,
    pub username: TextBuffer,
    pub bookmark: bool,
    pub focus: Focus,
    pub recent: Vec<String>,
    pub recent_selection: usize,
    pub error: Option<String>,
}

impl Dialog {
    pub(crate) fn new(recent: Vec<String>) -> Self {
        Self {
            protocol: Protocol::Smb,
            host: TextBuffer::new(String::new()),
            port: TextBuffer::new(String::new()),
            path: TextBuffer::new(String::new()),
            username: TextBuffer::new(String::new()),
            bookmark: false,
            focus: Focus::Host,
            recent,
            recent_selection: 0,
            error: None,
        }
    }

    pub(crate) fn active_buffer_mut(&mut self) -> Option<&mut TextBuffer> {
        match self.focus {
            Focus::Host => Some(&mut self.host),
            Focus::Port => Some(&mut self.port),
            Focus::Path => Some(&mut self.path),
            Focus::Username => Some(&mut self.username),
            Focus::Protocol | Focus::Bookmark | Focus::Recent => None,
        }
    }

    /// Populate fields if the user pastes or selects a full URI (e.g. `sftp://user@host:2222/srv`).
    pub(crate) fn load_uri(&mut self, raw: &str) -> bool {
        let trimmed = raw.trim();
        let Some((scheme, rest)) = trimmed.split_once("://") else {
            return false;
        };
        let Some(protocol) = Protocol::from_scheme(scheme) else {
            return false;
        };
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        let (user, hostport) = match authority.rsplit_once('@') {
            Some((u, hp)) => {
                // Strip any accidental password component cleanly.
                let clean_user = u.split(':').next().unwrap_or("");
                (clean_user, hp)
            }
            None => ("", authority),
        };
        let (host, port) = if let Some(bracket_end) = hostport.strip_prefix('[').and_then(|s| s.find(']')) {
            let h = &hostport[1..=bracket_end];
            let p = hostport[bracket_end + 2..]
                .strip_prefix(':')
                .unwrap_or("");
            (h, p)
        } else if let Some((h, p)) = hostport.rsplit_once(':')
            && p.chars().all(|c| c.is_ascii_digit())
        {
            (h, p)
        } else {
            (hostport, "")
        };
        self.protocol = protocol;
        self.host.set(host.to_owned());
        self.port.set(port.to_owned());
        self.path.set(percent_decode_simple(path));
        self.username.set(percent_decode_simple(user));
        self.error = None;
        true
    }

    pub(crate) fn paste(&mut self, text: &str) {
        let trimmed = text.trim();
        if self.focus == Focus::Host && trimmed.contains("://") && self.load_uri(trimmed) {
            return;
        }
        if let Some(buf) = self.active_buffer_mut() {
            buf.insert_str(text);
            self.error = None;
        }
    }

    /// Build a validated, safe GVfs URI from the current dialog fields.
    pub(crate) fn build_uri(&self) -> Result<String, &'static str> {
        let host_raw = self.host.text.trim();
        if host_raw.is_empty() {
            return Err("Enter a server hostname or IP address");
        }
        // Allow typing a full custom URI directly in the Host field.
        if host_raw.contains("://") {
            if !bookmarks::is_safe_location_uri(host_raw) {
                return Err("Use a valid URI without whitespace or an embedded password");
            }
            if matches!(host_raw, "trash:///" | "network:///") {
                return Err("Enter a remote server address");
            }
            return Ok(host_raw.to_owned());
        }
        if host_raw.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '@') {
            return Err("Hostname contains invalid characters");
        }
        let port = self.port.text.trim();
        if !port.is_empty() {
            let Ok(num) = port.parse::<u16>() else {
                return Err("Port must be a number between 1 and 65535");
            };
            if num == 0 {
                return Err("Port must be a number between 1 and 65535");
            }
        }
        let user = self.username.text.trim();
        if user.contains(':') {
            return Err("Do not put a password in the username field (you will be prompted securely)");
        }
        if user.chars().any(char::is_control) {
            return Err("Username contains invalid characters");
        }

        let mut uri = String::from(self.protocol.scheme());
        uri.push_str("://");
        if !user.is_empty() {
            uri.push_str(&percent_encode_component(user));
            uri.push('@');
        }
        // Bracket bare IPv6 literals.
        if host_raw.contains(':') && !host_raw.starts_with('[') {
            uri.push('[');
            uri.push_str(host_raw);
            uri.push(']');
        } else {
            uri.push_str(host_raw);
        }
        if !port.is_empty() {
            uri.push(':');
            uri.push_str(port);
        }

        let path = self.path.text.trim();
        if path.is_empty() {
            uri.push('/');
        } else {
            let trimmed = path.trim_start_matches('/');
            uri.push('/');
            for (idx, segment) in trimmed.split('/').enumerate() {
                if idx > 0 {
                    uri.push('/');
                }
                uri.push_str(&percent_encode_path_segment(segment));
            }
        }

        if !bookmarks::is_safe_location_uri(&uri) {
            return Err("Generated server URI is invalid");
        }
        Ok(uri)
    }

    pub(crate) fn preview_uri(&self) -> String {
        match self.build_uri() {
            Ok(uri) => uri,
            Err(_) => format!("{}://<server>/", self.protocol.scheme()),
        }
    }

    pub(crate) fn try_submit(&mut self) -> Action {
        if self.focus == Focus::Recent
            && let Some(uri) = self.recent.get(self.recent_selection).cloned()
        {
            return Action::Connect {
                uri,
                bookmark: self.bookmark,
            };
        }
        match self.build_uri() {
            Ok(uri) => {
                self.error = None;
                Action::Connect {
                    uri,
                    bookmark: self.bookmark,
                }
            }
            Err(message) => {
                self.error = Some(message.to_owned());
                Action::Continue
            }
        }
    }

    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> Action {
        let has_recent = !self.recent.is_empty();
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => return Action::Cancel,
            (KeyCode::Tab, _) => {
                self.focus = self.focus.step(1, has_recent);
                return Action::Continue;
            }
            (KeyCode::BackTab, _) => {
                self.focus = self.focus.step(-1, has_recent);
                return Action::Continue;
            }
            (KeyCode::Enter, _) => {
                if self.focus == Focus::Bookmark {
                    self.bookmark = !self.bookmark;
                    return Action::Continue;
                }
                return self.try_submit();
            }
            _ => {}
        }

        match self.focus {
            Focus::Protocol => match key.code {
                KeyCode::Left => {
                    let idx = Protocol::ALL
                        .iter()
                        .position(|&p| p == self.protocol)
                        .unwrap_or(0);
                    self.protocol =
                        Protocol::ALL[(idx + Protocol::ALL.len() - 1) % Protocol::ALL.len()];
                }
                KeyCode::Right | KeyCode::Char(' ') => {
                    let idx = Protocol::ALL
                        .iter()
                        .position(|&p| p == self.protocol)
                        .unwrap_or(0);
                    self.protocol = Protocol::ALL[(idx + 1) % Protocol::ALL.len()];
                }
                KeyCode::Down => self.focus = self.focus.step(1, has_recent),
                KeyCode::Up => self.focus = self.focus.step(-1, has_recent),
                _ => {}
            },
            Focus::Bookmark => match key.code {
                KeyCode::Char(' ') => self.bookmark = !self.bookmark,
                KeyCode::Down => self.focus = self.focus.step(1, has_recent),
                KeyCode::Up => self.focus = self.focus.step(-1, has_recent),
                _ => {}
            },
            Focus::Recent => match key.code {
                KeyCode::Up => {
                    if self.recent_selection == 0 {
                        self.focus = Focus::Bookmark;
                    } else {
                        self.recent_selection -= 1;
                    }
                }
                KeyCode::Down => {
                    if self.recent_selection + 1 < self.recent.len() {
                        self.recent_selection += 1;
                    }
                }
                KeyCode::Char(' ') => {
                    if let Some(uri) = self.recent.get(self.recent_selection).cloned() {
                        self.load_uri(&uri);
                        self.focus = Focus::Host;
                    }
                }
                KeyCode::Delete | KeyCode::Backspace => {
                    if let Some(uri) = self.recent.get(self.recent_selection).cloned() {
                        self.recent.remove(self.recent_selection);
                        if self.recent.is_empty() {
                            self.recent_selection = 0;
                            self.focus = Focus::Host;
                        } else {
                            self.recent_selection =
                                self.recent_selection.min(self.recent.len() - 1);
                        }
                        return Action::DeleteRecent(uri);
                    }
                }
                _ => {}
            },
            Focus::Host | Focus::Port | Focus::Path | Focus::Username => match (key.code, key.modifiers) {
                (KeyCode::Down, KeyModifiers::NONE) => {
                    self.focus = self.focus.step(1, has_recent);
                }
                (KeyCode::Up, KeyModifiers::NONE) => {
                    self.focus = self.focus.step(-1, has_recent);
                }
                _ => {
                    if self.focus == Focus::Port
                        && let KeyCode::Char(ch) = key.code
                        && key.modifiers.is_empty()
                        && !ch.is_ascii_digit()
                    {
                        return Action::Continue;
                    }
                    if let Some(buf) = self.active_buffer_mut()
                        && buf.handle_key(key)
                    {
                        self.error = None;
                    }
                }
            },
        }
        Action::Continue
    }
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'&' | b'=' | b',')
        {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn percent_decode_simple(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn recent_path() -> io::Result<PathBuf> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".config")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No configuration directory"))?;
    Ok(config.join("tuitools-files/recent-servers"))
}

pub(crate) fn load_recent() -> Vec<String> {
    recent_path()
        .ok()
        .map(|path| read_recent(&path))
        .unwrap_or_default()
}

pub(crate) fn record_recent(uri: &str) -> io::Result<Vec<String>> {
    if !bookmarks::is_safe_location_uri(uri) {
        return Ok(load_recent());
    }
    let path = recent_path()?;
    let mut list = read_recent(&path);
    list.retain(|existing| existing != uri);
    list.insert(0, uri.to_owned());
    list.truncate(MAX_RECENT_SERVERS);
    write_recent(&path, &list)?;
    Ok(list)
}

pub(crate) fn remove_recent(uri: &str) -> io::Result<Vec<String>> {
    let path = recent_path()?;
    let mut list = read_recent(&path);
    list.retain(|existing| existing != uri);
    write_recent(&path, &list)?;
    Ok(list)
}

fn read_recent(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for line in text.lines() {
        let uri = line.trim();
        if !uri.is_empty()
            && bookmarks::is_safe_location_uri(uri)
            && !matches!(uri, "trash:///" | "network:///")
            && !uri.starts_with("file://")
            && !items.iter().any(|existing| existing == uri)
        {
            items.push(uri.to_owned());
            if items.len() >= MAX_RECENT_SERVERS {
                break;
            }
        }
    }
    items
}

fn write_recent(path: &Path, items: &[String]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Config directory is missing"))?;
    fs::create_dir_all(parent)?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    for uri in items {
        if bookmarks::is_safe_location_uri(uri) {
            writeln!(output, "{uri}")?;
        }
    }
    output.as_file().sync_all()?;
    output.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_uris_for_protocols_ports_users_and_paths() {
        let mut dlg = Dialog::new(Vec::new());
        dlg.protocol = Protocol::Smb;
        dlg.host.set("nas.local".into());
        dlg.path.set("My Share/Photos".into());
        dlg.username.set("alice".into());
        assert_eq!(
            dlg.build_uri().unwrap(),
            "smb://alice@nas.local/My%20Share/Photos"
        );

        dlg.protocol = Protocol::Sftp;
        dlg.port.set("2222".into());
        dlg.path.set("/srv/data".into());
        assert_eq!(
            dlg.build_uri().unwrap(),
            "sftp://alice@nas.local:2222/srv/data"
        );

        // IPv6 address bracketing
        dlg.host.set("fe80::1".into());
        dlg.port.set(String::new());
        dlg.username.set(String::new());
        dlg.path.set(String::new());
        assert_eq!(dlg.build_uri().unwrap(), "sftp://[fe80::1]/");
    }

    #[test]
    fn rejects_embedded_passwords_and_invalid_ports() {
        let mut dlg = Dialog::new(Vec::new());
        dlg.host.set("nas.local".into());
        dlg.username.set("alice:secret".into());
        assert!(dlg.build_uri().is_err());

        dlg.username.set("alice".into());
        dlg.port.set("99999".into());
        assert!(dlg.build_uri().is_err());

        dlg.port.set(String::new());
        dlg.host.set("smb://user:pass@nas.local/share".into());
        assert!(dlg.build_uri().is_err());
    }

    #[test]
    fn parses_pasted_uri_into_structured_fields() {
        let mut dlg = Dialog::new(Vec::new());
        dlg.paste("davs://bob@cloud.example:8443/remote.php/My%20Docs");
        assert_eq!(dlg.protocol, Protocol::Davs);
        assert_eq!(dlg.username.text, "bob");
        assert_eq!(dlg.host.text, "cloud.example");
        assert_eq!(dlg.port.text, "8443");
        assert_eq!(dlg.path.text, "/remote.php/My Docs");
    }

    #[test]
    fn recent_servers_persist_deduplicate_and_filter_unsafe_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recent-servers");
        write_recent(
            &path,
            &[
                "smb://nas.local/media".into(),
                "sftp://user:secret@bad/path".into(),
                "sftp://dev@box/home".into(),
            ],
        )
        .unwrap();
        let loaded = read_recent(&path);
        assert_eq!(
            loaded,
            vec!["smb://nas.local/media", "sftp://dev@box/home"]
        );
    }
}
