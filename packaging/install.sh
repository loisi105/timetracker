#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_DIR="${HOME}/.config/systemd/user"
APP_DIR="${HOME}/.local/share/applications"
NOCTALIA_PLUGINS_DIR="${HOME}/.local/share/timetracker/noctalia-plugins"
FISH_COMP_DIR="${HOME}/.config/fish/completions"
BASH_COMP_DIR="${HOME}/.local/share/bash-completion/completions"
ZSH_COMP_DIR="${HOME}/.local/share/zsh/site-functions"

echo "Building release binaries..."
cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"

mkdir -p "${BIN_DIR}" "${SYSTEMD_DIR}" "${APP_DIR}" "${FISH_COMP_DIR}" "${BASH_COMP_DIR}" "${ZSH_COMP_DIR}"

# Mark active daemon restart as intentional using the newly built `tt` binary
# so active work or lunch breaks are preserved seamlessly across upgrades
if systemctl --user is-active --quiet timetrackerd.service 2>/dev/null; then
    "${REPO_DIR}/target/release/tt" prepare-restart >/dev/null 2>&1 || true
fi

echo "Installing binaries to ${BIN_DIR}..."
install -m 755 "${REPO_DIR}/target/release/timetrackerd" "${BIN_DIR}/timetrackerd"
install -m 755 "${REPO_DIR}/target/release/tt" "${BIN_DIR}/tt"
install -m 755 "${REPO_DIR}/target/release/timetracker-gui" "${BIN_DIR}/timetracker-gui"

echo "Installing shell completions (fish, bash, zsh)..."
"${BIN_DIR}/tt" completions fish > "${FISH_COMP_DIR}/tt.fish"
"${BIN_DIR}/tt" completions bash > "${BASH_COMP_DIR}/tt"
"${BIN_DIR}/tt" completions zsh > "${ZSH_COMP_DIR}/_tt"

echo "Installing systemd user service..."
install -m 644 "${REPO_DIR}/packaging/timetrackerd.service" "${SYSTEMD_DIR}/timetrackerd.service"

echo "Installing desktop launcher entry (with absolute Exec path)..."
sed "s|@BIN_DIR@|${BIN_DIR}|g" "${REPO_DIR}/packaging/timetracker.desktop.in" > "${APP_DIR}/timetracker.desktop"
chmod 644 "${APP_DIR}/timetracker.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
fi

systemctl --user daemon-reload
systemctl --user enable timetrackerd.service
systemctl --user restart timetrackerd.service

# Install/update Noctalia 5.x plugin if Noctalia is present on the system
if command -v noctalia >/dev/null 2>&1; then
    echo "Installing/updating Noctalia plugin in ${NOCTALIA_PLUGINS_DIR}..."
    rm -rf "${NOCTALIA_PLUGINS_DIR}/timetracker"
    mkdir -p "${NOCTALIA_PLUGINS_DIR}"
    cp -r "${REPO_DIR}/packaging/noctalia/timetracker" "${NOCTALIA_PLUGINS_DIR}/timetracker"

    if noctalia msg status >/dev/null 2>&1; then
        if ! noctalia msg plugins source list 2>/dev/null | grep -qw "timetracker"; then
            noctalia msg plugins source add timetracker path "${NOCTALIA_PLUGINS_DIR}"
        fi
        noctalia msg plugins update timetracker || true
        # Re-enable so Noctalia rebuilds existing bar widgets/services from the new files;
        # an update alone reloads the plugin but keeps already-instantiated widgets as they were.
        noctalia msg plugins disable local/timetracker >/dev/null 2>&1 || true
        noctalia msg plugins enable local/timetracker || true
    else
        echo "Note: Noctalia is not currently running; register the plugin when Noctalia is active."
    fi
fi

echo ""
echo "Installed/updated TimeTracker in ${BIN_DIR} and restarted timetrackerd.service (preserving active state)."
echo "Shell completions installed: ${FISH_COMP_DIR}/tt.fish (fish), ${BASH_COMP_DIR}/tt (bash), ${ZSH_COMP_DIR}/_tt (zsh)"
echo "Launcher entry: ${APP_DIR}/timetracker.desktop"
if command -v noctalia >/dev/null 2>&1; then
    echo "Noctalia plugin installed as 'local/timetracker' (bar widget: 'local/timetracker:bar')."
    echo "See packaging/noctalia-config-snippet.toml for bar placement & lock/shutdown hooks."
else
    echo "See packaging/waybar-snippet.jsonc and packaging/hyprland-snippet.conf for desktop integration."
fi
