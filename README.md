# tuitools-files

A Rust and Ratatui file manager for Arch Linux and Hyprland, part of [tuitools](https://github.com/soltros/tuitools). The goal is to handle the desktop workflows that currently require Thunar.

## Run the prototype

```sh
cargo run -- ~/Downloads
```

Pass a local directory or omit it to start in the current directory. Files open in their desktop-associated applications through `xdg-open`.

| Input | Action |
| --- | --- |
| Up, Down, Home, End | Move the selection |
| Click, double-click | Select or open |
| Mouse wheel | Move through the listing |
| Enter | Open the selection |
| Alt+Up or Backspace | Open the parent folder |
| Alt+Left, Alt+Right | Go back or forward |
| Ctrl+L or click the location bar | Edit the location |
| Ctrl+U while editing the location | Clear the path |
| Ctrl+H | Show or hide dotfiles |
| F5 | Refresh the listing |
| Q or Esc | Quit |

The current build is a single-pane local browser with a Places sidebar. Upcoming work includes tabs, multi-selection and file operations, GIO/GVfs networking, an embedded F4 shell, and default file-manager integration.
