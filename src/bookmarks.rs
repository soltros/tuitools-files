use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use gio::{File, prelude::FileExt};

use crate::listing::Location;

#[derive(Clone)]
pub(crate) struct Bookmark {
    pub location: Location,
    pub title: String,
}

pub(crate) fn load() -> io::Result<Vec<Bookmark>> {
    let config = config_dir()?;
    read(
        &config.join("tuitools-files/bookmarks"),
        &config.join("gtk-3.0/bookmarks"),
    )
}

pub(crate) fn add(location: Location, title: String) -> io::Result<(Vec<Bookmark>, bool)> {
    edit(|bookmarks| {
        if bookmarks
            .iter()
            .any(|bookmark| bookmark.location == location)
        {
            return false;
        }
        bookmarks.push(Bookmark { location, title });
        true
    })
}

pub(crate) fn remove(location: &Location) -> io::Result<(Vec<Bookmark>, bool)> {
    edit(|bookmarks| {
        let before = bookmarks.len();
        bookmarks.retain(|bookmark| &bookmark.location != location);
        before != bookmarks.len()
    })
}

fn edit(change: impl FnOnce(&mut Vec<Bookmark>) -> bool) -> io::Result<(Vec<Bookmark>, bool)> {
    let config = config_dir()?;
    let directory = config.join("tuitools-files");
    fs::create_dir_all(&directory)?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("bookmarks.lock"))?;
    lock.try_lock().map_err(io::Error::other)?;
    let path = directory.join("bookmarks");
    let mut bookmarks = read(&path, &config.join("gtk-3.0/bookmarks"))?;
    let changed = change(&mut bookmarks);
    if changed {
        write(&path, &bookmarks)?;
    }
    Ok((bookmarks, changed))
}

fn config_dir() -> io::Result<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".config")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No configuration directory"))
}

fn read(path: &Path, fallback: &Path) -> io::Result<Vec<Bookmark>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::read_to_string(fallback)
        {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        },
        Err(error) => return Err(error),
    };
    let mut bookmarks: Vec<Bookmark> = Vec::new();
    for line in text.lines() {
        let (uri, title) = line
            .split_once(' ')
            .map_or((line, ""), |(uri, title)| (uri, title.trim()));
        if !is_safe_location_uri(uri) {
            continue;
        }
        let location = if uri.starts_with("file://") {
            let Some(path) = File::for_uri(uri).path() else {
                continue;
            };
            Location::Local(path)
        } else {
            Location::Remote(uri.to_owned())
        };
        if bookmarks
            .iter()
            .any(|bookmark| bookmark.location == location)
        {
            continue;
        }
        let title = if title.is_empty() {
            File::for_uri(uri).basename().map_or_else(
                || uri.to_owned(),
                |name| name.to_string_lossy().into_owned(),
            )
        } else {
            title.to_owned()
        };
        bookmarks.push(Bookmark { location, title });
    }
    Ok(bookmarks)
}

fn write(path: &Path, bookmarks: &[Bookmark]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Bookmark directory is missing"))?;
    fs::create_dir_all(parent)?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    for bookmark in bookmarks {
        let uri = match &bookmark.location {
            Location::Local(path) => File::for_path(path).uri().to_string(),
            Location::Remote(uri) => uri.clone(),
        };
        if !is_safe_location_uri(&uri) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cannot save this URI as a bookmark. Use an escaped URI without an embedded password.",
            ));
        }
        let title = bookmark.title.replace(char::is_control, "�");
        writeln!(output, "{uri} {title}")?;
    }
    output.as_file().sync_all()?;
    output.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn is_safe_location_uri(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !scheme.is_empty()
        && !uri.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        && !authority
            .rsplit_once('@')
            .is_some_and(|(userinfo, _)| userinfo.contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_gtk_bookmarks_and_persists_local_and_remote_places() {
        let temp = tempfile::tempdir().unwrap();
        let own = temp.path().join("tuitools-files/bookmarks");
        let gtk = temp.path().join("gtk-3.0-bookmarks");
        fs::write(
            &gtk,
            "file:///tmp/Two%20Words Project Docs\nsftp://server.home/share Share\n",
        )
        .unwrap();
        let items = read(&own, &gtk).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Project Docs");
        assert!(items[0].location == Location::Local("/tmp/Two Words".into()));
        assert!(items[1].location == Location::Remote("sftp://server.home/share".into()));
        write(&own, &items[1..]).unwrap();
        assert_eq!(read(&own, &gtk).unwrap().len(), 1);
        assert!(fs::read_to_string(gtk).unwrap().contains("Project Docs"));
    }

    #[test]
    fn rejects_passwords_and_unescaped_line_breaks() {
        assert!(is_safe_location_uri("sftp://username@server/path"));
        assert!(!is_safe_location_uri(
            "sftp://username:password@server/path"
        ));
        assert!(!is_safe_location_uri("sftp://server/path\nfile:///tmp"));
    }
}
