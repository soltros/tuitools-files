use std::{
    cell::RefCell,
    collections::BTreeMap,
    env,
    ffi::OsStr,
    io,
    process::Child,
    rc::Rc,
};

use gio::glib::{self, MainLoop, variant::ToVariant};

use crate::{ghostty_command, launch_item, launch_location, listing::Location};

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
    let children: Rc<RefCell<Vec<Child>>> = Rc::new(RefCell::new(Vec::new()));
    let launch_children = Rc::clone(&children);
    let _registration = connection
        .register_object(PATH, &interface)
        .method_call(move |_, _, _, _, method, parameters, invocation| {
            let result = parameters
                .get::<(Vec<String>, String)>()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Expected URIs and startup ID")
                })
                .and_then(|(uris, startup_id)| {
                    launch(method, uris, &startup_id, &mut launch_children.borrow_mut())
                });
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

    let reap_children = Rc::clone(&children);
    glib::timeout_add_seconds_local(5, move || {
        reap_children
            .borrow_mut()
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
        glib::ControlFlow::Continue
    });

    MainLoop::new(None, false).run();
    Ok(())
}

fn launch(
    method: &str,
    uris: Vec<String>,
    startup_id: &str,
    children: &mut Vec<Child>,
) -> io::Result<()> {
    children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    let mut windows = BTreeMap::<Location, Vec<Location>>::new();
    for uri in uris {
        if !uri.contains("://") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a URI",
            ));
        }
        let location = launch_location(OsStr::new(&uri))?;
        if method == "ShowFolders" {
            windows.entry(location).or_default();
        } else {
            let (parent, _, _) = launch_item(&location)?;
            windows.entry(parent).or_default().push(location);
        }
    }

    let executable = env::current_exe()?;
    for (index, (folder, items)) in windows.into_iter().enumerate() {
        let mut command = ghostty_command(&executable);
        if index == 0 && !startup_id.is_empty() {
            command.env("DESKTOP_STARTUP_ID", startup_id);
        }
        match method {
            "ShowFolders" => command.arg(folder.argument()),
            "ShowItemProperties" => command
                .arg("--properties")
                .args(items.iter().map(Location::argument)),
            _ => command
                .arg("--select")
                .args(items.iter().map(Location::argument)),
        };
        let child = command.spawn()?;
        children.push(child);
    }
    Ok(())
}
