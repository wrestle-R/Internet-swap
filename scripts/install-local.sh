#!/bin/sh
# Install a reviewed local package, without root or embedded credentials.
set -eu
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ] || [ ! -f "$1" ] || { [ "$#" = 2 ] && [ ! -f "$2" ]; }; then
    echo 'Usage: install-local.sh APPIMAGE [HEADLESS_BINARY]' >&2
    exit 2
fi
install -d "$HOME/.local/bin" "$HOME/.local/share/applications" "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
install_binary() {
    dest="$HOME/.local/bin/$2"
    if [ -f "$dest" ] && [ "$1" -ef "$dest" ]; then
        return
    fi
    temp=$(mktemp "$HOME/.local/bin/.$2.XXXXXX")
    trap 'rm -f "$temp"' EXIT
    install -m 755 "$1" "$temp"
    mv -f "$temp" "$dest"
    trap - EXIT
}

install_binary "$1" internet-swap.AppImage
daemon=internet-swap.AppImage
if [ "$#" = 2 ]; then
    daemon=internet-swap-daemon
    install_binary "$2" "$daemon"
fi
cat > "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/internet-swap.service" <<UNIT
[Unit]
Description=Internet Swap Wi-Fi companion
After=graphical-session-pre.target

[Service]
ExecStart=%h/.local/bin/$daemon --daemon
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
UNIT
cat > "$HOME/.local/share/applications/internet-swap.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Internet Swap
Comment=A small Wi-Fi companion for Linux
Exec="$HOME/.local/bin/internet-swap.AppImage"
Icon=network-wireless
Categories=Network;Utility;
Terminal=false
DESKTOP
systemctl --user daemon-reload
systemctl --user start internet-swap.service
