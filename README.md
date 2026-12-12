# tuitools-files

A Rust and Ratatui file manager for Arch Linux and Hyprland, part of [tuitools](https://github.com/soltros/tuitools). The goal is to handle the desktop workflows that currently require Thunar.

## Run the prototype

```sh
cargo run -- ~/Downloads
```

For a dedicated Ghostty window with no terminal padding or decorations:

```sh
cargo run -- --ghostty-window ~/Downloads
```

Run `./install.sh` from a checkout to pull the latest fast-forwardable commit,
build the release binary, replace `/usr/bin/tf`, and create a desktop launcher
that runs `tf` through `xdg-terminal-exec`, which selects the user's configured
terminal emulator. The installer uses `sudo` for the system
binary and writes the launcher under `~/.local/share/applications` (or
`$XDG_DATA_HOME/applications`).

Pass a local directory or GVfs URI, or omit it to start in the current directory. Files open in their desktop-associated applications through `xdg-open`. Use `--select ITEM [ITEM ...]` in place of the directory to open the parent folder and select specific items. The items must share a parent. Local paths, `file://` URIs, and GVfs URIs are accepted.

| Input | Action |
| --- | --- |
| Up, Down, PageUp, PageDown, Home, End | Move the selection |
| File → Open With, or right-click a file → Open With | Choose a desktop app for the focused file. Double-click an app or click Open / press Enter to open it. Click Set Default or press D to save the desktop-wide default for that file type |
| Click a file or folder | Select the item |
| Click blank space in the file pane | Clear the selection |
| Double-click a file or folder | Open it |
| Alt+1 or View → Icons | Show the Nerd Font icon grid |
| Alt+2 or View → Details | Show the sortable file list and columns (click headers to sort) |
| Alt+3 or View → Compact | Show the multi-column compact file list |
| Alt+4 or View → Plain (icon-less) | Show the pure-text icon-less file list (`[DIR]`, `[LNK]`, `[EXE]`) |
| Alt+5 or View → Columns (Miller) | Show 3-pane Miller columns (parent, current, live preview) |
| Alt+6 or View → List | Show a single-column file list without metadata columns |
| Alt+7 or View → Gallery | Show larger, roomier icon tiles |
| Ctrl++ / Ctrl+- / Ctrl+0 in Icons view | Zoom icon tiles in, out, or reset to 100% |
| Alt+I or View → Show icons | Toggle Nerd Font icons on/off globally across views, sidebar, toolbar, and status bar |
| Alt+S / Alt+R or click column headers | Cycle sort field (Name, Size, Modified, Type) or reverse sort order |
| `/` or View → Filter current folder | Live-filter the current folder incrementally (`Esc` clears) |
| Ctrl+F | Search the current folder and its subfolders by filename, with results appearing as they are found |
| Esc in search results | Return to the folder |
| Right-click a file, folder, or empty space | Open a context menu for that part of the file pane |
| Shift+F10 | Open the context menu for the focused item |
| Ctrl+Shift+M | Show or hide the menu row |
| F10 | Open the File menu; hover across menu labels to switch menus |
| F9 or Space or View → Toggle Info | Toggle the Info & Quick Preview sidebar (MIME type, owner, permissions, text or folder preview) |
| F2 | Rename the focused item, or open the interactive Bulk Rename dialog when multiple local items are selected |
| Ctrl+Z or Edit → Undo | Undo the last local rename, bulk rename, new file/folder, or symlink |
| Ctrl+Shift+D or Edit → Duplicate | Duplicate selected local item(s) in place |
| Ctrl+Shift+C or Edit → Copy path | Copy selected path(s) or current folder path to the system clipboard (`wl-copy`, `xclip`, `xsel`, or OSC 52) |
| Edit → Create symlink… | Create a symbolic link to the selected or copied local item |
| File → Compress / Extract | Create `.tar.gz`/`.zip` archives or extract `.zip`, `.tar.*`, and `.7z` archives in the background |
| F7 or Ctrl+Shift+N | Create a folder locally or on a writable GVfs share |
| File → New empty file, or right-click empty space in a folder | Create an empty file |
| Delete | Move the selection to the desktop Trash using `gio` |
| Shift+Delete | Permanently delete the selection after confirmation |
| Click a device under Devices | Open a mounted volume or mount an available one |
| Click the eject icon or press Alt+E in the mounted folder | Eject or unmount the device |
| Click Browse Network or enter a GVfs URI | Open available network locations and shares |
| Ctrl+K, Go → Connect to Server, or Connect to Server… in sidebar / Browse Network | Open the Connect to Server dialog with protocol presets (SMB, SFTP, WebDAV/S, FTP, NFS), port/path/username fields, optional bookmarking, and recent servers |
| Click Trash or enter `trash:///` | Browse the desktop Trash in a tab |
| R or click Restore in Trash | Restore the selection to its original location |
| E or click Empty Trash in Trash | Permanently delete all trashed items after confirmation |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, and paste across tabs or panes, including accessible GVfs shares |
| Esc during a transfer | Stop after the current item finishes |
| Mouse wheel | Smoothly scroll the viewport without losing selection |
| Enter | Open the focused item |
| Shift+click or Shift+arrow | Extend the selection |
| Ctrl+click or Ctrl+Space | Toggle an item in the selection |
| Ctrl+A / Ctrl+Shift+I | Select all / Invert selection |
| Ctrl+S or Edit → Select by Pattern | Select visible items by a case-sensitive filename pattern such as `*.pdf` or `photo?.jpg` |
| Click ↑ Up or press Alt+Up / Backspace | Open the parent folder |
| Alt+Left, Alt+Right | Go back or forward |
| Click a panel path or press Ctrl+L | Edit the active pane’s location (`Tab` completes paths, `~` expands home, full cursor movement) |
| Ctrl+U while editing the location | Clear the path |
| Ctrl+D | Bookmark the current local folder or network location |
| Alt+D | Remove the current location’s bookmark |
| Ctrl+T | Open a tab in the current folder |
| Ctrl+W | Close the current tab |
| Ctrl+Page Up, Ctrl+Page Down | Switch tabs |
| Click a tab or scroll over the tab bar | Switch tabs with the mouse |
| Ctrl+H | Show or hide dotfiles |
| F3 or View → Maximize / restore active panel | Hide the other pane and expand the active one, then restore the two-pane layout |
| Tab or click a pane | Switch the active pane; Tab also selects the hidden pane while maximized |
| F4 or View → Toggle Terminal | Show or hide the current tab’s embedded terminal |
| Click a visible terminal | Focus the embedded terminal |
| Scroll in the terminal | Browse shell scrollback |
| F5 / F6 | Copy / move selected items to the other pane |
| Ctrl+R | Refresh the listing in the background |
| Esc while a folder is loading | Cancel the load |
| Q or Esc | Quit |

The View menu contains display and panel controls. The browser opens with two file panes in Details view by default, with Nerd Font icons retained in the name column. Choosing a view saves it as the startup view in `~/.config/tuitools/tf_files.json`; View → Default view can also set it. Icon tile zoom is saved in that settings file. F3 maximizes the active panel and restores both panels; Tab switches panels, including while one is hidden. The top menus show shortcuts for their actions. Details view shows size, UTC modification date, and Unix permissions when there is room. Toggle Info for file metadata and a short UTF-8 text preview. Configure a Nerd Font in your terminal for file and toolbar glyphs. Icon and Gallery views render Nerd Font glyphs at pixel resolution in Ghostty and Kitty using the Kitty graphics protocol, and in Foot using Sixel when terminal dimensions are available. Other terminals use character-cell tiles drawn from the same font. On Linux, Fontconfig locates the font. Places, bookmarks, devices, and network links remain available from the top menus.

The embedded shell starts in the current folder and stays running when hidden. Each tab has its own session and shell directory. Local transfers use GNU coreutils and skip destination name conflicts. Trash, Devices, and network browsing use GVfs on the desktop D-Bus session. Removable-drive discovery on Arch typically uses the UDisks2 volume monitor. Files imports GTK bookmarks on first use and saves changes in its own XDG configuration directory. Install the GVfs backend for the protocol you use. When a share needs mounting, Files asks GVfs to connect and displays username, domain, password, or server-choice prompts in the app. Passwords are masked and Files asks GVfs not to save them. Copy supports files and folders on accessible shares. Cut uses the backend’s move support. Some backends cannot move folders across filesystems. The file clipboard is shared by tabs and panes in the same process. See the [Thunar parity checklist](PARITY.md) for remaining work and desktop acceptance tests.

## Plugins

Plugins are standalone executables grouped by directory. Install each plugin under
`~/.local/share/tuitools/tf/plugins/<plugin-id>/` with a `plugin.toml` manifest
and an executable command file. Enabled plugins appear in the Plugins menu and
in file context menus. Choose **Plugins → Manage plugins…** to enable or disable
discovered plugins; those choices are saved in `~/.config/tuitools/tf_files.json`.
Choose **Plugins → Reload plugins** to discover additions without restarting
Files. `./install.sh` also installs the bundled plugins system-wide.

```toml
api = 1
id = "example"
name = "Example action"
command = "run"
```

TF executes the command directly, without a shell. It passes selected paths as
arguments after `--`; if nothing is selected, it passes the current location.
The process receives `TF_PLUGIN_API=1`, `TF_PLUGIN_ID`, and
`TF_CURRENT_LOCATION`; local folders also set `TF_CURRENT_DIR`. Successful
output streams into a live task strip below the status bar; nonzero exits show
stderr after completion. See
[`examples/plugins/hello`](examples/plugins/hello) for a minimal plugin.

The bundled **Rsync selected items…** plugin prompts for a local or remote rsync
destination and copies the selected paths. It needs `rsync` and `zenity`. The
**Download to Downloads…** plugin is available from a remote location's context
menu and copies selected files or folders into `~/Downloads` through GIO/GVfs.
The **Upload to remote location…** plugin prompts for an SMB, SFTP, WebDAV, FTP,
or NFS destination, offers the ten most recently used locations, and sends
selected local files or folders there. It needs `gio`, Python 3, and `zenity`;
recent locations are stored under `~/.local/state/tuitools/`. Both transfer
plugins use the current GVfs session for authentication. The
**SCP selected items…** plugin sends selected local files and folders to a local
or SSH destination, preserving timestamps and permissions. It needs `scp` from
OpenSSH and `zenity`. The
**Connect to network drive…** plugin prompts for an SMB, SFTP, WebDAV, FTP, or
NFS URI and opens it in a new TF window using the system's default terminal.
GVfs handles mounting and any credentials inside Files. It needs `zenity`,
`xdg-terminal-exec`, and the relevant GVfs backend.

## Desktop integration

`./install.sh` installs `/usr/bin/tf` and creates a Tuitools Files application
shortcut that launches it in the desktop session's default terminal through
`xdg-terminal-exec`. To register Files for folder opens and FileManager1
requests, install the binary and add the following per-user integration. The
example assumes Cargo's default installation directory.

```sh
cargo install --path . --locked
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$data_dir/applications" "$data_dir/dbus-1/services"
cat > "$data_dir/applications/io.github.soltros.TuitoolsFiles.desktop" <<EOF_DESKTOP
[Desktop Entry]
Type=Application
Name=Tuitools Files
Icon=system-file-manager
Exec=xdg-terminal-exec tf %u
MimeType=inode/directory;
Categories=System;FileManager;
EOF_DESKTOP
cat > "$data_dir/dbus-1/services/org.freedesktop.FileManager1.service" <<EOF_SERVICE
[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec="$HOME/.cargo/bin/tuitools-files" --file-manager-service
EOF_SERVICE
xdg-mime default io.github.soltros.TuitoolsFiles.desktop inode/directory
```

FileManager1 opens folders, reveals items grouped by parent, and opens the Info
sidebar for item properties. It accepts local and GVfs URIs. An existing file manager that
owns the FileManager1 name continues to receive requests until it releases the
name. The directory MIME default and D-Bus activation are configured separately.
