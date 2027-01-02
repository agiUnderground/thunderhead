#!/bin/bash
# XDG base directories (XDG Base Directory spec): config, data, state, cache.
XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
XDG_STATE_HOME="${XDG_STATE_HOME:-$HOME/.local/state}"
XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}"
export XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME
ARTIFACTS_DIR="${ARTIFACTS_DIR:-$XDG_DATA_HOME/thunderhead/artifacts}"
export ARTIFACTS_DIR

# Ensure persistent storage directories exist
mkdir -p "$XDG_CONFIG_HOME/thunderhead" "$XDG_DATA_HOME/thunderhead/artifacts" "$XDG_STATE_HOME/thunderhead/logs" "$XDG_CACHE_HOME/thunderhead"

# Clean up stale Xvfb lock/socket from previous runs
rm -f /tmp/.X2-lock /tmp/.X11-unix/X2

# Start Xvfb in background
Xvfb :2 -screen 0 1920x1080x24 &
XVFB_PID=$!

# Wait for Xvfb to start
sleep 3

# A real arrow cursor: Xvfb's default is a bare cross. The theme is set as an
# X resource (for X apps) and through Xsettings (Xfce applies it everywhere).
mkdir -p "$HOME"
printf 'Xcursor.theme: DMZ-White\nXcursor.size: 24\n' > "$HOME/.Xresources"
xrdb -merge "$HOME/.Xresources" 2>/dev/null
xsetroot -cursor_name left_ptr 2>/dev/null
( sleep 6; DISPLAY=:2 xfconf-query -c xsettings -p /Gtk/CursorThemeName -n -t string -s DMZ-White 2>/dev/null
  DISPLAY=:2 xfconf-query -c xsettings -p /Gtk/CursorThemeSize -n -t int -s 24 2>/dev/null ) &

# Four workspaces (virtual desktops) rather than Xfce's one: switching them
# is part of what the engine does. The count lives in xfwm4's channel file,
# read when the window manager starts.
XFWM4_DIR="$HOME/.config/xfce4/xfconf/xfce-perchannel-xml"
XFWM4_CH="$XFWM4_DIR/xfwm4.xml"
mkdir -p "$XFWM4_DIR"
# The file is written before xfconfd starts: a running xfconfd keeps the
# channel in memory and writes it back over any edit made under it.
if [ ! -f "$XFWM4_CH" ]; then
  printf '<?xml version="1.1" encoding="UTF-8"?>\n<channel name="xfwm4" version="1.0">\n  <property name="general" type="empty">\n    <property name="workspace_count" type="int" value="4"/>\n  </property>\n</channel>\n' > "$XFWM4_CH"
elif grep -q 'name="workspace_count"' "$XFWM4_CH"; then
  sed -i 's/name="workspace_count" type="int" value="[0-9]*"/name="workspace_count" type="int" value="4"/' "$XFWM4_CH"
else
  sed -i 's|<property name="general" type="empty">|<property name="general" type="empty">\n    <property name="workspace_count" type="int" value="4"/>|' "$XFWM4_CH"
fi

# Start the desktop in background (Xfce by default, KDE Plasma when DESKTOP=kde)
if [ "${DESKTOP:-xfce}" = "kde" ]; then
  DISPLAY=:2 ARTIFACTS_DIR="$ARTIFACTS_DIR" startplasma-x11 &
else
  DISPLAY=:2 ARTIFACTS_DIR="$ARTIFACTS_DIR" startxfce4 &
fi
DESKTOP_PID=$!

# Wait for the desktop to start
sleep 5

APP_PID=""
cleanup() {
    echo "Cleaning up..."
    kill $APP_PID 2>/dev/null
    kill $XVFB_PID 2>/dev/null
    kill $DESKTOP_PID 2>/dev/null
    exit 0
}

# Set trap to cleanup on exit
trap cleanup SIGTERM SIGINT

# The live binary: a shared /app/bin/main (rebuilt on every source change by
# the dev watcher, see the live-build service in docker-compose.yml) wins over the one baked into
# the image. It may not exist yet at container start (the first build takes a
# moment): the baked one runs until it appears, and the app switches over.
LIVE=/app/bin/main

run_app() {
    local BIN="$LIVE"
    [ -x "$BIN" ] || BIN=/app/main
    "$BIN" \
      -ip=${BIND_IP:-} \
      -port=${PORT:-8080} \
      -display=${DISPLAY:-:2} \
      -provider=${PROVIDER:-} \
      -key=${API_KEY:-} \
      -model=${MODEL:-} \
      -base-url=${BASE_URL:-} &
    APP_PID=$!
    local stamp now
    stamp=$(stat -c %y "$LIVE" 2>/dev/null || echo none)
    # While the app runs, watch the live binary: a new build restarts the app only.
    while kill -0 "$APP_PID" 2>/dev/null; do
        sleep 1
        now=$(stat -c %y "$LIVE" 2>/dev/null || echo none)
        if [ "$now" != "$stamp" ]; then
            echo "backend binary changed: restarting ($BIN → $LIVE)"
            kill "$APP_PID" 2>/dev/null
            wait "$APP_PID" 2>/dev/null
            return
        fi
    done
}

# The desktop stays up for the life of the container; only the app is
# (re)started — after a crash, or after a new binary landed.
while true; do
    run_app
    wait "$APP_PID" 2>/dev/null
    echo "backend exited; restarting in 1s"
    sleep 1
done
