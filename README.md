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
| Enter | Open the focused item |
| Shift+click or Shift+arrow | Extend the selection |
| Ctrl+click or Ctrl+Space | Toggle an item in the selection |
| Ctrl+A | Select everything in the listing |
| Alt+Up or Backspace | Open the parent folder |
| Alt+Left, Alt+Right | Go back or forward |
| Ctrl+L or click the location bar | Edit the location |
| Ctrl+U while editing the location | Clear the path |
| Ctrl+T | Open a tab in the current folder |
| Ctrl+W | Close the current tab |
| Ctrl+Page Up, Ctrl+Page Down | Switch tabs |
| Click a tab or scroll over the tab bar | Switch tabs with the mouse |
| Ctrl+H | Show or hide dotfiles |
| F3 or click Split | Toggle an optional second file pane |
| Tab or click a pane | Switch focus between split panes |
| F5 | Refresh the listing |
| Q or Esc | Quit |

The browser opens with one file pane. F3 shows a second pane when the terminal is wide enough. Wider windows show size, UTC modification date, and Unix permissions, plus an Info sidebar with a short preview for UTF-8 text files. See the [Thunar parity checklist](PARITY.md) for remaining work and desktop acceptance tests.
