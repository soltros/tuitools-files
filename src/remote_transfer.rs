use std::io;

use gio::{
    Cancellable, File, FileCopyFlags, FileQueryInfoFlags, FileType, IOErrorEnum, prelude::*,
};

use crate::{listing::Location, transfer::Mode};

fn file(location: &Location) -> File {
    match location {
        Location::Local(path) => File::for_path(path),
        Location::Remote(uri) => File::for_uri(uri),
    }
}

pub(crate) fn transfer(
    mode: Mode,
    source: &Location,
    destination: &Location,
    cancel: &Cancellable,
) -> io::Result<()> {
    let source = file(source);
    let destination = file(destination);
    let name = source
        .basename()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid source name"))?;
    let target = destination.child(name);
    if source.equal(&target) || destination.equal(&source) || destination.has_prefix(&source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cannot transfer an item into itself",
        ));
    }
    let query = FileQueryInfoFlags::NOFOLLOW_SYMLINKS;
    match target.query_info("standard::type,standard::size", query, Some(cancel)) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Destination already exists",
            ));
        }
        Err(error) if error.matches(IOErrorEnum::NotFound) => {}
        Err(error) => return Err(io::Error::other(error)),
    }
    if mode == Mode::Move {
        return source
            .move_(&target, FileCopyFlags::NOFOLLOW_SYMLINKS, Some(cancel), None)
            .map_err(io::Error::other);
    }

    let staging_name = format!(".tuitools-copy-{}", gio::glib::uuid_string_random());
    let staging = destination.child(&staging_name);
    staging
        .make_directory(Some(cancel))
        .map_err(io::Error::other)?;
    let staged = staging.child("item");
    let result = copy_tree(&source, &staged, &staging_name, cancel).and_then(|()| {
        staged.move_(
            &target,
            FileCopyFlags::NO_FALLBACK_FOR_MOVE,
            Some(cancel),
            None,
        )
    });
    // Cleanup staging directory even if cancelled so partial copies are not left behind.
    let cleanup = delete_tree(&staging, true, Cancellable::NONE);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(io::Error::other(error)),
        (Ok(()), Err(error)) => Err(io::Error::other(format!(
            "Copied, but could not remove {staging_name}: {error}"
        ))),
        (Err(error), Err(cleanup)) => Err(io::Error::other(format!(
            "{error}; could not remove {staging_name}: {cleanup}"
        ))),
    }
}

fn copy_tree(
    source: &File,
    target: &File,
    staging_name: &str,
    cancel: &Cancellable,
) -> Result<(), gio::glib::Error> {
    let query = FileQueryInfoFlags::NOFOLLOW_SYMLINKS;
    let root_type = source
        .query_info("standard::type,standard::size", query, Some(cancel))?
        .file_type();
    let mut stack = vec![(source.clone(), target.clone(), root_type)];
    while let Some((source, target, kind)) = stack.pop() {
        if kind == FileType::Directory {
            target.make_directory(Some(cancel))?;
            let children = source.enumerate_children(
                "standard::name,standard::type,standard::size",
                query,
                Some(cancel),
            )?;
            while let Some(info) = children.next_file(Some(cancel))? {
                let name = info.name();
                if name.as_os_str() == staging_name {
                    return Err(gio::glib::Error::new(
                        IOErrorEnum::InvalidArgument,
                        "Cannot copy a folder into itself",
                    ));
                }
                stack.push((children.child(&info), target.child(name), info.file_type()));
            }
        } else if matches!(kind, FileType::Regular | FileType::SymbolicLink) {
            source.copy(&target, FileCopyFlags::NOFOLLOW_SYMLINKS, Some(cancel), None)?;
        } else {
            return Err(gio::glib::Error::new(
                IOErrorEnum::NotSupported,
                "Only regular files, symbolic links and folders can be copied between locations",
            ));
        }
    }
    Ok(())
}

pub(crate) fn delete(location: &Location, cancel: &Cancellable) -> io::Result<()> {
    let target = file(location);
    let directory = target
        .query_file_type(FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(cancel))
        == FileType::Directory;
    delete_tree(&target, directory, Some(cancel)).map_err(io::Error::other)
}

fn delete_tree(
    root: &File,
    directory: bool,
    cancel: Option<&Cancellable>,
) -> Result<(), gio::glib::Error> {
    let mut stack = vec![(root.clone(), directory, false)];
    while let Some((file, directory, visited)) = stack.pop() {
        if directory && !visited {
            let children = file.enumerate_children(
                "standard::name,standard::type,standard::size",
                FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                cancel,
            )?;
            stack.push((file, true, true));
            while let Some(info) = children.next_file(cancel)? {
                stack.push((
                    children.child(&info),
                    info.file_type() == FileType::Directory,
                    false,
                ));
            }
        } else {
            file.delete(cancel)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;

    #[test]
    fn recursively_copies_a_tree_through_gio_without_merging_or_following_links() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(source.join("nested/report"), "report").unwrap();
        symlink("nested/report", source.join("link")).unwrap();

        let source_location = Location::Local(source.clone());
        let destination_location = Location::Remote(File::for_path(&destination).uri().to_string());
        let cancel = Cancellable::new();
        transfer(Mode::Copy, &source_location, &destination_location, &cancel).unwrap();
        let copied = destination.join("source");
        assert_eq!(
            fs::read_to_string(copied.join("nested/report")).unwrap(),
            "report"
        );
        assert_eq!(
            fs::read_link(copied.join("link")).unwrap(),
            std::path::Path::new("nested/report")
        );

        fs::write(source.join("new"), "new file").unwrap();
        let error =
            transfer(Mode::Copy, &source_location, &destination_location, &cancel).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!copied.join("new").exists());
        assert_eq!(fs::read_dir(destination).unwrap().count(), 1);
    }

    #[test]
    fn moves_a_file_through_gio_and_keeps_the_source_on_conflict() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("report");
        let destination = temp.path().join("destination");
        fs::create_dir(&destination).unwrap();
        fs::write(&source, "incoming").unwrap();
        fs::write(destination.join("report"), "existing").unwrap();
        let source_location = Location::Remote(File::for_path(&source).uri().to_string());
        let destination_location = Location::Local(destination.clone());
        let cancel = Cancellable::new();
        assert!(transfer(Mode::Move, &source_location, &destination_location, &cancel).is_err());
        assert_eq!(fs::read_to_string(&source).unwrap(), "incoming");
        assert_eq!(
            fs::read_to_string(destination.join("report")).unwrap(),
            "existing"
        );
        fs::rename(destination.join("report"), destination.join("old")).unwrap();
        transfer(Mode::Move, &source_location, &destination_location, &cancel).unwrap();
        assert!(!source.exists());
        assert_eq!(
            fs::read_to_string(destination.join("report")).unwrap(),
            "incoming"
        );
    }
}
