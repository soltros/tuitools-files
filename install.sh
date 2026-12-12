#!/usr/bin/env bash
set -euo pipefail

project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$project_dir"

git pull --ff-only
cargo build --release --locked

sudo rm -f /usr/bin/tf
sudo install -D -m 0755 target/release/tuitools-files /usr/bin/tf

plugins_dir="/usr/local/share/tuitools/tf/plugins"
sudo install -d -m 0755 "$plugins_dir"
for plugin_dir in "$project_dir"/examples/plugins/*; do
    [ -d "$plugin_dir" ] || continue
    plugin_id="${plugin_dir##*/}"
    sudo install -d -m 0755 "$plugins_dir/$plugin_id"
    sudo cp -a "$plugin_dir/." "$plugins_dir/$plugin_id/"
    sudo chmod -R a+rX "$plugins_dir/$plugin_id"
done

applications_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$applications_dir"
cat > "$applications_dir/tuitools-files.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Tuitools Files
Comment=Terminal file manager
Icon=system-file-manager
Exec=xdg-terminal-exec tf
Terminal=false
Categories=System;FileManager;
EOF

chmod 0644 "$applications_dir/tuitools-files.desktop"
printf 'Installed /usr/bin/tf, plugins in %s, and %s/tuitools-files.desktop\n' \
    "$plugins_dir" "$applications_dir"
