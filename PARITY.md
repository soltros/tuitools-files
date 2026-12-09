# Thunar parity on Arch Linux and Hyprland

Use the installed Arch release of Thunar as the comparison point. Test the same workflows in both apps, including the optional Thunar integrations listed below. The terminal UI starts with one file pane. A persistent F4 shell per tab is an additional requirement.

## Workflows

- [ ] Browsing. Local and remote locations, clickable breadcrumbs, location completion, bookmarks, tab and window management, optional split view, icon/grid, compact and details views, sorting, filters and recursive search.
- [ ] Mouse and keyboard. Single, range, discontiguous and pattern selection, configurable shortcuts, context menus, drag-and-drop within Files and with other applications.
- [ ] File operations. New files and folders, templates, duplicate, copy/cut/paste, links, rename and bulk rename, Trash and restore, permanent deletion, and undo/redo where supported. Long operations show progress and offer cancellation and conflict resolution.
- [ ] Properties and previews. File and filesystem metadata, permissions, MIME types, desktop thumbnails, and configurable icons, colors and listing columns.
- [ ] Devices and networking. Mount, unmount and eject volumes; discover, authenticate and browse GVfs shares; bookmark remote locations and transfer files between them and local storage.
- [ ] Desktop entry points. Default directory handler, MIME associations and Open With, FileManager1 D-Bus activation, file reveal and properties, and clipboard exchange.
- [ ] Actions and extensions. Send To, Thunar custom action import, archive workflows, media tags, Samba shares, removable-media automation, and Git/SVN actions.
- [ ] Embedded shell. Toggle the F4 panel, keep a PTY session alive per tab, open in the current local folder, follow navigation when idle, and support SSH where a remote shell is available.

## Thunar uninstall acceptance check

Run on Hyprland with Files set as the default handler and with Thunar removed. Reveal a browser download, open that exact file in its default app, copy a group of files to a bookmarked network share, safely eject removable media, and run a migrated Thunar custom action. Verify clipboard and drag-and-drop in both directions with the normal desktop apps. Verify Open and Save As still work through the configured file chooser.

[Thunar documentation](https://docs.xfce.org/xfce/thunar/start)
