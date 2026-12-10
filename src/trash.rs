use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

use gio::{Cancellable, File, FileQueryInfoFlags, FileType, prelude::*};

use crate::Entry;

pub(crate) struct Item {
    pub uri: String,
    pub original: Option<String>,
    pub deletion_date: Option<String>,
}

pub(crate) fn list(cancel: &AtomicBool, gio_cancel: &Cancellable) -> io::Result<Vec<Entry>> {
    let root = File::for_uri("trash:///");
    let items = root
        .enumerate_children(
            "standard::name,standard::display-name,standard::type,standard::size,trash::orig-path,trash::deletion-date",
            FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            Some(gio_cancel),
        )
        .map_err(io::Error::other)?;
    let mut entries = Vec::new();
    while !cancel.load(Ordering::Relaxed) {
        let Some(info) = items
            .next_file(Some(gio_cancel))
            .map_err(io::Error::other)?
        else {
            break;
        };
        let uri = items.child(&info).uri().to_string();
        let original = info
            .attribute_as_string("trash::orig-path")
            .map(|path| path.to_string());
        let deletion_date = info
            .attribute_as_string("trash::deletion-date")
            .map(|date| date.to_string());
        let remote_size = (!matches!(info.file_type(), FileType::Directory))
            .then(|| info.size())
            .and_then(|size| u64::try_from(size).ok());
        entries.push(Entry {
            name: info.display_name().as_str().into(),
            directory: info.file_type() == FileType::Directory,
            metadata: None,
            remote_size,
            trashed: Some(Item {
                uri,
                original,
                deletion_date,
            }),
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
