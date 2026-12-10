use std::{collections::BTreeMap, env, ffi::OsStr, io, path::PathBuf, thread};

use gio::glib::{MainLoop, variant::ToVariant};

use crate::{ghostty_command, local_launch_path};

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";
const INTERFACE: &str = "
<node>
  <interface name='org.freedesktop.FileManager1'>
    <method name='ShowFolders'>
      <arg type='as' direction='in'/>
      <arg type='s' direction='in'/>
    </method>
    <method name='ShowItems'>
      <arg type='as' direction='in'/>
      <arg type='s' direction='in'/>
    </method>
    <method name='ShowItemProperties'>
      <arg type='as' direction='in'/>
      <arg type='s' direction='in'/>
    </method>
  </interface>
</node>";

pub(crate) fn serve() -> io::Result<()> {
    let connection = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(io::Error::other)?;
    let interface = gio::DBusNodeInfo::for_xml(INTERFACE)
        .map_err(io::Error::other)?
        .lookup_interface(NAME)
        .expect("FileManager1 introspection defines its interface");
    let _registration = connection
        .register_object(PATH, &interface)
        .method_call(|_, _, _, _, method, parameters, invocation| {
            let result = parameters
                .get::<(Vec<String>, String)>()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Expected URIs and startup ID")
                })
                .and_then(|(uris, startup_id)| launch(method, uris, &startup_id));
            match result {
                Ok(()) => invocation.return_value(None),
                Err(error) => invocation.return_dbus_error(
                    if error.kind() == io::ErrorKind::InvalidInput {
                        "org.freedesktop.DBus.Error.InvalidArgs"
                    } else {
                        "org.freedesktop.DBus.Error.Failed"
                    },
                    &error.to_string(),
                ),
            }
        })
        .build()
        .map_err(io::Error::other)?;

    // RequestName with DO_NOT_QUEUE so an existing file manager keeps ownership.
    let reply = connection
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(NAME, 4_u32).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
        )
        .map_err(io::Error::other)?;
    if reply.get::<(u32,)>() != Some((1,)) {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "Another file manager owns FileManager1",
        ));
    }

    MainLoop::new(None, false).run();
    Ok(())
}

fn launch(method: &str, uris: Vec<String>, startup_id: &str) -> io::Result<()> {
    let mut windows = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for uri in uris {
        if !uri.starts_with("file://") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a local file URI",
            ));
        }
        let path = local_launch_path(OsStr::new(&uri))?;
        if method == "ShowFolders" {
            windows.entry(path).or_default();
        } else {
            let parent = path
                .parent()
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Requested item has no parent folder",
                    )
                })?
                .canonicalize()?;
            let path = parent.join(path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Requested item has no name")
            })?);
            windows.entry(parent).or_default().push(path);
        }
    }

    let executable = env::current_exe()?;
    for (index, (folder, items)) in windows.into_iter().enumerate() {
        let mut command = ghostty_command(&executable);
        if index == 0 && !startup_id.is_empty() {
            command.env("DESKTOP_STARTUP_ID", startup_id);
        }
        match method {
            "ShowFolders" => command.arg(folder),
            "ShowItemProperties" => command.arg("--properties").args(items),
            _ => command.arg("--select").args(items),
        };
        let mut child = command.spawn()?;
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}
