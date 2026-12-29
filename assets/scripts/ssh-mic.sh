#!/bin/sh
# Run this on the LINUX machine that has the microphone.
# Streams that microphone to the other machine's virtual microphone over SSH.
# The other machine only has to accept SSH; it never initiates connections.
#
#   ./ssh-mic.sh user@server            # stream the mic (first run does setup)
#   ./ssh-mic.sh --setup user@server    # only install the receiver + restricted key
#
# Security / behaviour:
#   * First run (or --setup) makes ONE normal SSH connection (your usual key or
#     password) to copy a small receiver script to ~/.cache/ssh-mic-recv.sh and
#     to add a dedicated SSH key (~/.ssh/ssh_mic_ed25519) to the server's
#     authorized_keys with:  command="~/.cache/ssh-mic-recv.sh",restrict,no-pty
#   * Streaming then uses that key with -T (no PTY) and NO remote command: the
#     server forces the receiver. That key cannot run a shell or any other
#     command, cannot open port forwards, and cannot allocate a terminal.
#   * The SSH connection is marked with DSCP EF (IPQoS=ef, "low delay") and
#     compression is off, so the audio packets get realtime-ish QoS where the
#     network honours DSCP. (SSH runs over TCP; this is marking, not a hard
#     realtime guarantee.)
#   * Raw 16 kHz mono 16-bit PCM (32 KB/s) -> a virtual microphone named
#     "sshmic" on the server, made the default source. Ctrl-C removes it.
set -eu

SETUP_ONLY=0
if [ "${1:-}" = "--setup" ]; then
  SETUP_ONLY=1
  shift
fi

SERVER=${1:-}
if [ -z "$SERVER" ]; then
  echo "usage: $0 [--setup] [user@]host" >&2
  exit 2
fi

KEY="$HOME/.ssh/ssh_mic_ed25519"

# --- local microphone -> raw 16 kHz mono s16le PCM on stdout ---
if command -v pw-record >/dev/null 2>&1; then
  stream_mic() { exec pw-record --rate 16000 --channels 1 --format s16 -; }
elif command -v parec >/dev/null 2>&1; then
  stream_mic() { exec parec --format=s16le --rate=16000 --channels=1 --raw; }
elif command -v arecord >/dev/null 2>&1; then
  stream_mic() { exec arecord -q -f S16_LE -r 16000 -c 1 -t raw -; }
else
  echo "No microphone capture tool found (need pw-record, parec or arecord)." >&2
  exit 1
fi

# --- receiver script, run on the server as the forced command ---
RECV=$(cat <<'EOF'
#!/bin/sh
# Reads raw 16 kHz mono s16le PCM on stdin (sent over SSH) and exposes it as a
# virtual microphone "sshmic" in the local PipeWire/PulseAudio session.
set -eu
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
SRC=sshmic
FIFO="${TMPDIR:-/tmp}/sshmic-$(id -u).raw"

# Remove a leftover virtual source from an interrupted run.
pactl list short modules 2>/dev/null | awk -v n="$SRC" '$0 ~ ("source_name=" n) {print $1}' | while read -r m; do
  [ -n "$m" ] && pactl unload-module "$m" 2>/dev/null || true
done

PREV_DEFAULT=$(pactl get-default-source 2>/dev/null || true)
rm -f "$FIFO"
mkfifo "$FIFO"

MOD=$(pactl load-module module-pipe-source source_name="$SRC" file="$FIFO" rate=16000 channels=1 format=s16le)
# Keeps the pipe source RUNNING so the FIFO stays open and browsers get live audio.
pw-record --target "$SRC" --rate 16000 --channels 1 --format s16 - >/dev/null 2>&1 &
KEEP=$!
sleep 0.2
pactl set-default-source "$SRC" >/dev/null 2>&1 || true
echo "server: virtual microphone '$SRC' is now the default source" >&2

cleanup() {
  trap - EXIT INT TERM HUP
  kill -TERM "$KEEP" 2>/dev/null || true
  pactl unload-module "$MOD" 2>/dev/null || true
  if [ -n "${PREV_DEFAULT:-}" ]; then
    pactl set-default-source "$PREV_DEFAULT" 2>/dev/null || true
  fi
  rm -f "$FIFO"
  echo "server: virtual microphone removed" >&2
}
trap cleanup EXIT INT TERM HUP

# Audio arrives on stdin from SSH; when the sender stops, this ends and cleanup runs.
cat > "$FIFO"
EOF
)

setup() {
  mkdir -p "$HOME/.ssh"
  if [ ! -f "$KEY" ]; then
    ssh-keygen -q -t ed25519 -N '' -f "$KEY" -C "ssh-mic" >/dev/null
  fi
  PUB=$(cat "$KEY.pub")
  # Literal $HOME in authorized_keys: sshd runs the forced command through a
  # shell, which expands it per connection.
  ENTRY="command=\"\$HOME/.cache/ssh-mic-recv.sh\",restrict,no-pty $PUB"

  # One normal SSH call: upload the receiver + authorize the restricted key.
  printf '%s\n' "$RECV" | ssh "$SERVER" "
    set -e
    mkdir -p \"\$HOME/.cache\" \"\$HOME/.ssh\"
    cat > \"\$HOME/.cache/ssh-mic-recv.sh\"
    chmod 700 \"\$HOME/.cache/ssh-mic-recv.sh\"
    touch \"\$HOME/.ssh/authorized_keys\"
    chmod 600 \"\$HOME/.ssh/authorized_keys\"
    grep -qF 'ssh-mic-recv.sh' \"\$HOME/.ssh/authorized_keys\" || printf '%s\n' '$ENTRY' >> \"\$HOME/.ssh/authorized_keys\"
  "
  echo "setup complete: receiver installed, restricted key authorized on $SERVER"
}

if [ "$SETUP_ONLY" = 1 ]; then
  setup
  exit 0
fi

if [ ! -f "$KEY" ]; then
  echo "first run: setting up receiver and restricted SSH key on $SERVER ..."
  setup
fi

# No remote command: the server's authorized_keys forces the receiver.
# -T: no PTY, IPQoS=ef: DSCP Expedited Forwarding (low delay), Compression=no.
stream_mic | ssh -T \
  -i "$KEY" -o IdentitiesOnly=yes -o BatchMode=yes \
  -o IPQoS=ef -o Compression=no \
  -o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3 \
  "$SERVER"
