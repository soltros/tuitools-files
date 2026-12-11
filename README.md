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
| Alt+I or View → Show icons | Toggle Nerd Font icons on/off globally across views, sidebar, toolbar, and status bar |
| Alt+S / Alt+R or click column headers | Cycle sort field (Name, Size, Modified, Type) or reverse sort order |
| `/` or View → Filter current folder | Live-filter the current folder incrementally (`Esc` clears) |
| Ctrl+F or click Search | Search the current folder and its subfolders by filename, with results appearing as they are found |
| Esc in search results | Return to the folder |
| Right-click a file, folder, or empty space | Open a context menu for that part of the file pane |
| Shift+F10 | Open the context menu for the focused item |
| Click the menu chevron to show/hide menu labels; press F10 for File | Menus start hidden. When shown, hover across labels to switch menus; use arrows and Enter or click an item |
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
| Alt+Up or Backspace | Open the parent folder |
| Alt+Left, Alt+Right | Go back or forward |
| Click a parent segment in the location bar | Open that folder |
| Ctrl+L or click the current folder name in the location bar | Edit the location (`Tab` completes paths, `~` expands home, full cursor movement) |
| Ctrl+U while editing the location | Clear the path |
| Ctrl+D | Bookmark the current local folder or network location |
| Alt+D | Remove the current location’s bookmark |
| Ctrl+T | Open a tab in the current folder |
| Ctrl+W | Close the current tab |
| Ctrl+Page Up, Ctrl+Page Down | Switch tabs |
| Click a tab or scroll over the tab bar | Switch tabs with the mouse |
| Ctrl+H | Show or hide dotfiles |
| F3 or View → Toggle Split | Toggle an optional second file pane |
| Tab or click a pane | Switch focus between split panes |
| F4 or View → Toggle Terminal | Show or hide the current tab’s embedded terminal |
| F6 or click a pane | Switch focus between the file browser and a visible terminal |
| Scroll in the terminal | Browse shell scrollback |
| F5 | Refresh the listing in the background |
| Esc while a folder is loading | Cancel the load |
| Q or Esc | Quit |

The View menu contains the display and panel controls. The browser opens with one file pane in the saved default view (Icons on first launch), with blue Nerd Font folder glyphs and filenames underneath. Use View → Default view and Default visibility to change saved preferences in `~/.config/tuitools/tf_files.json`; the menu-label visibility preference is stored there too. F3 shows a second pane when the terminal is wide enough. Details view shows size, UTC modification date, and Unix permissions when there is room. Toggle Info for file metadata and a short UTF-8 text preview. Configure a Nerd Font in your terminal for the file, folder, sidebar, and toolbar glyphs. Icons view renders Nerd Font glyphs at pixel resolution in Ghostty and Kitty using the Kitty graphics protocol, and in Foot using Sixel when terminal dimensions are available. Other terminals use larger character-cell tiles drawn from the same font. On Linux, Fontconfig locates the font. If the font is unavailable, tiles use normal-sized terminal glyphs. Labels keep their usual size.

The embedded shell starts in the current folder and stays running when hidden. Each tab has its own session and shell directory. Local transfers use GNU coreutils and skip destination name conflicts. Trash, Devices, and network browsing use GVfs on the desktop D-Bus session. Removable-drive discovery on Arch typically uses the UDisks2 volume monitor. Files imports GTK bookmarks on first use and saves changes in its own XDG configuration directory. Install the GVfs backend for the protocol you use. When a share needs mounting, Files asks GVfs to connect and displays username, domain, password, or server-choice prompts in the app. Passwords are masked and Files asks GVfs not to save them. Copy supports files and folders on accessible shares. Cut uses the backend’s move support. Some backends cannot move folders across filesystems. The file clipboard is shared by tabs and panes in the same process. See the [Thunar parity checklist](PARITY.md) for remaining work and desktop acceptance tests.

## Plugins

Plugins are standalone executables grouped by directory. Install each plugin under
`~/.local/share/tuitools/tf/plugins/<plugin-id>/` with a `plugin.toml` manifest
and an executable command file. Plugins appear in the Plugins menu and in file
context menus. Choose **Plugins → Reload plugins** to discover additions without
restarting Files.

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
stdout is shown in the status bar, while a nonzero exit displays stderr. See
[`examples/plugins/hello`](examples/plugins/hello) for a minimal plugin.

## Desktop integration

With Ghostty on your desktop session’s PATH, install Files and register it for
folder opens and FileManager1 requests. The example assumes Cargo's
default installation directory.

```sh
cargo install --path . --locked
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$data_dir/applications" "$data_dir/dbus-1/services"
cat > "$data_dir/applications/io.github.soltros.TuitoolsFiles.desktop" <<EOF_DESKTOP
[Desktop Entry]
Type=Application
Name=Tuitools Files
Icon=system-file-manager
Exec="$HOME/.cargo/bin/tuitools-files" --ghostty-window %u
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
