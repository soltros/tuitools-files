use std::io;

use gio::{Cancellable, File, FileQueryInfoFlags, FileType, prelude::*};

use crate::Entry;

pub(crate) fn list(uri: &str, show_hidden: bool, cancel: &Cancellable) -> io::Result<Vec<Entry>> {
    let root = File::for_uri(uri);
    let files = root.enumerate_children(
        "standard::name,standard::display-name,standard::type,standard::size,standard::target-uri,standard::is-hidden",
        FileQueryInfoFlags::NONE,
        Some(cancel),
    ).map_err(io::Error::other)?;
    let mut entries = Vec::new();
    while let Some(info) = files.next_file(Some(cancel)).map_err(io::Error::other)? {
        let hidden = if info.has_attribute("standard::is-hidden") {
            info.is_hidden()
        } else {
            info.name().as_os_str().as_encoded_bytes().starts_with(b".")
        };
        if !show_hidden && hidden {
            continue;
        }
        let address = info.attribute_string("standard::target-uri").map_or_else(
            || files.child(&info).uri().to_string(),
            |target| target.to_string(),
        );
        let directory = matches!(
            info.file_type(),
            FileType::Directory | FileType::Mountable | FileType::Shortcut
        );
        let remote_size = (!directory)
            .then(|| info.size())
            .and_then(|size| u64::try_from(size).ok());
        entries.push(Entry {
            name: info.display_name().as_str().into(),
            directory,
            metadata: None,
            remote_size,
            trashed: None,
            remote_uri: Some(address),
        });
    }
    entries.sort_by(|left, right| {
        right
            .directory
            .cmp(&left.directory)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(entries)
}

pub(crate) fn parent(uri: &str) -> Option<String> {
    if uri == "network:///" {
        return None;
    }
    File::for_uri(uri)
        .parent()
        .map(|parent| parent.uri().to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn gio_listing_preserves_remote_style_child_addresses() {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("Docs & Photos")).unwrap();
        fs::write(directory.path().join(".hidden"), "").unwrap();
        let address = File::for_path(directory.path()).uri();
        let cancel = Cancellable::new();

        let entries = list(&address, false, &cancel).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Docs & Photos");
        assert!(entries[0].directory);
        let child = entries[0].remote_uri.as_deref().unwrap();
        assert!(child.contains("Docs%20&%20Photos") || child.contains("Docs%20%26%20Photos"));
        assert_eq!(parent(child).as_deref(), Some(address.as_str()));
        assert_eq!(list(&address, true, &cancel).unwrap().len(), 2);
    }
}
