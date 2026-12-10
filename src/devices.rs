use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

use gio::{
    MountMountFlags, MountOperation, MountUnmountFlags, Volume, VolumeMonitor, glib, prelude::*,
};

use crate::listing::Location;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Device {
    pub name: String,
    pub key: Key,
    pub location: Option<Location>,
    pub removable: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Mount(String),
    Volume(String),
}

pub(crate) enum Request {
    Mount(Key),
    Release(Key),
}

pub(crate) enum Update {
    List(Vec<Device>),
    Finished(io::Result<String>),
}

pub(crate) struct Monitor {
    requests: SyncSender<Request>,
    pub updates: Receiver<Update>,
}

impl Monitor {
    pub fn start() -> io::Result<Self> {
        let (requests, rx) = mpsc::sync_channel(1);
        let (updates, output) = mpsc::channel();
        thread::Builder::new()
            .name("device-monitor".into())
            .spawn(move || {
                let context = glib::MainContext::default();
                let result = context.with_thread_default(|| {
                    let monitor = VolumeMonitor::get();
                    let dirty = Arc::new(AtomicBool::new(true));
                    let handlers = watch_changes(&monitor, &dirty);
                    let mut previous = None;
                    loop {
                        while context.pending() {
                            context.iteration(false);
                        }
                        if dirty.swap(false, Ordering::AcqRel) {
                            let devices = list(&monitor);
                            if previous.as_ref() != Some(&devices) {
                                if updates.send(Update::List(devices.clone())).is_err() {
                                    break;
                                }
                                previous = Some(devices);
                            }
                        }
                        match rx.recv_timeout(Duration::from_millis(300)) {
                            Ok(request) => {
                                let result = operate(&context, &monitor, request);
                                dirty.store(true, Ordering::Release);
                                if updates.send(Update::Finished(result)).is_err() {
                                    break;
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    for handler in handlers {
                        monitor.disconnect(handler);
                    }
                });
                if let Err(error) = result {
                    let _ = updates.send(Update::Finished(Err(io::Error::other(error))));
                }
            })?;
        Ok(Self {
            requests,
            updates: output,
        })
    }

    pub fn request(&self, request: Request) -> io::Result<()> {
        self.requests
            .try_send(request)
            .map_err(|error| match error {
                TrySendError::Full(_) => io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "A device operation is already pending",
                ),
                TrySendError::Disconnected(_) => io::Error::other("Device monitor is unavailable"),
            })
    }
}

fn watch_changes(monitor: &VolumeMonitor, dirty: &Arc<AtomicBool>) -> [glib::SignalHandlerId; 6] {
    let mount_event = {
        let dirty = Arc::clone(dirty);
        move |_: &VolumeMonitor, _: &gio::Mount| dirty.store(true, Ordering::Release)
    };
    let volume_event = {
        let dirty = Arc::clone(dirty);
        move |_: &VolumeMonitor, _: &Volume| dirty.store(true, Ordering::Release)
    };
    [
        monitor.connect_mount_added(mount_event.clone()),
        monitor.connect_mount_changed(mount_event.clone()),
        monitor.connect_mount_removed(mount_event),
        monitor.connect_volume_added(volume_event.clone()),
        monitor.connect_volume_changed(volume_event.clone()),
        monitor.connect_volume_removed(volume_event),
    ]
}

fn volume_id(volume: &Volume) -> Option<String> {
    if let Some(id) = volume.uuid() {
        Some(format!("uuid:{id}"))
    } else if let Some(id) = volume.identifier("unix-device") {
        Some(format!("device:{id}"))
    } else {
        volume.activation_root().map(|root| root.uri().to_string())
    }
}

fn list(monitor: &VolumeMonitor) -> Vec<Device> {
    let mut devices = Vec::new();
    for mount in monitor.mounts() {
        if mount.is_shadowed() || !(mount.can_unmount() || mount.can_eject()) {
            continue;
        }
        let root = mount.root();
        if root.path().as_deref() == Some(std::path::Path::new("/")) {
            continue;
        }
        let uri = root.uri().to_string();
        let location = if uri.starts_with("file:") {
            root.path()
                .map_or_else(|| Location::Remote(uri.clone()), Location::Local)
        } else {
            Location::Remote(uri.clone())
        };
        devices.push(Device {
            name: mount.name().to_string(),
            key: Key::Mount(uri),
            location: Some(location),
            removable: true,
        });
    }
    for volume in monitor.volumes() {
        if volume.get_mount().is_some() || !volume.can_mount() {
            continue;
        }
        if let Some(id) = volume_id(&volume) {
            devices.push(Device {
                name: volume.name().to_string(),
                key: Key::Volume(id),
                location: None,
                removable: false,
            });
        }
    }
    devices.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.location.is_none().cmp(&right.location.is_none()))
    });
    devices.dedup_by(|left, right| left.key == right.key);
    devices
}

fn operate(
    context: &glib::MainContext,
    monitor: &VolumeMonitor,
    request: Request,
) -> io::Result<String> {
    match request {
        Request::Mount(Key::Volume(id)) => {
            let volume = monitor
                .volumes()
                .into_iter()
                .find(|volume| volume_id(volume).as_deref() == Some(&id))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Device is no longer available")
                })?;
            if volume.get_mount().is_none() {
                context
                    .block_on(
                        volume.mount_future(MountMountFlags::NONE, Some(&MountOperation::new())),
                    )
                    .map_err(io::Error::other)?;
            }
            Ok(format!("Mounted {} · click it to open", volume.name()))
        }
        Request::Release(Key::Mount(uri)) => {
            let mount = monitor
                .mounts()
                .into_iter()
                .find(|mount| mount.root().uri().as_str() == uri)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Mount is no longer available")
                })?;
            let options = MountUnmountFlags::NONE;
            let operation = MountOperation::new();
            if mount.can_eject() {
                context
                    .block_on(mount.eject_with_operation_future(options, Some(&operation)))
                    .map_err(io::Error::other)?;
                Ok(format!("Ejected {}", mount.name()))
            } else if mount.can_unmount() {
                context
                    .block_on(mount.unmount_with_operation_future(options, Some(&operation)))
                    .map_err(io::Error::other)?;
                Ok(format!("Unmounted {}", mount.name()))
            } else {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "This mount cannot be released",
                ))
            }
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "This device action is unavailable",
        )),
    }
}

pub(crate) fn contains(root: &Location, location: &Location) -> bool {
    match (root, location) {
        (Location::Local(root), Location::Local(path)) => path.starts_with(root),
        (Location::Remote(root), Location::Remote(uri)) => {
            let root = root.trim_end_matches('/');
            uri.trim_end_matches('/') == root
                || uri
                    .strip_prefix(root)
                    .is_some_and(|relative| relative.starts_with('/'))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_a_mounted_tree_from_same_prefix_sibling() {
        let root = Location::Remote("smb://host/share/".into());
        assert!(contains(
            &root,
            &Location::Remote("smb://host/share".into())
        ));
        assert!(contains(
            &root,
            &Location::Remote("smb://host/share/subfolder".into())
        ));
        assert!(!contains(
            &root,
            &Location::Remote("smb://host/shared".into())
        ));
        let root = Location::Local("/run/media/user/USB".into());
        assert!(contains(
            &root,
            &Location::Local("/run/media/user/USB/foo".into())
        ));
        assert!(!contains(
            &root,
            &Location::Local("/run/media/user/USB-backup".into())
        ));
    }
}
