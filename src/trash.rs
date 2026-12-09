use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

use gio::{File, FileQueryInfoFlags, FileType, prelude::*};

use crate::Entry;

pub(crate) struct Item {
    pub uri: String,
    pub original: Option<String>,
}

pub(crate) fn list(cancel: &AtomicBool) -> io::Result<Vec<Entry>> {
    let root = File::for_uri("trash:///");
    let cancellable = gio::Cancellable::NONE;
    let items = root
        .enumerate_children(
            "standard::name,standard::display-name,standard::type,trash::orig-path",
            FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            cancellable,
        )
        .map_err(io::Error::other)?;
    let mut entries = Vec::new();
    while !cancel.load(Ordering::Relaxed) {
        let Some(info) = items.next_file(cancellable).map_err(io::Error::other)? else {
            break;
        };
        let uri = items.child(&info).uri().to_string();
        let original = info
            .attribute_as_string("trash::orig-path")
            .map(|path| path.to_string());
        entries.push(Entry {
            name: info.display_name().as_str().into(),
            directory: info.file_type() == FileType::Directory,
            metadata: None,
            trashed: Some(Item { uri, original }),
            remote_uri: None,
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
