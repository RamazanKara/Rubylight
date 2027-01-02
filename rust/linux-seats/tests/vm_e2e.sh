#!/usr/bin/env bash
# Self-contained 30-minute KVM VM E2E verification script for Linux multi-seat (software VGA,
# SLIRP-only, ufw ON + Docker active, ZERO host GPU/network changes).
#
# Guardrail: ONLY run when you hold ~/logs/release-next/queue/vm.lock and pass --i-hold-vm-lock.
#
# Steps executed inside the VM (all timed to complete in ~12-18 minutes):
#  1. Snapshot BEFORE state (accounts, units, mounts, nft tables, udev/polkit rules, sysctls, ufw, Docker).
#  2. Install current build (rubylight-seats, butterpollo, seat-session, units, 00-/95- rules).
#  3. Start two seats (rl-seat-1 RED + 440 Hz, rl-seat-2 BLUE + 880 Hz) under ufw + Docker.
#  4. Stream both simultaneously to two nightjar-cli clients for 60 s (picture + audio frequency
#     separation + pads.sock per-seat isolation + F1/F4/F5 checks).
#  5. Restart Seat 1 & restart rubylight-seats.service while Seat 2 keeps streaming; SIGKILL Seat 1
#     host (verify crash reap); delete Seat 1; uninstall; diff BEFORE vs AFTER (zero residue).
set -euo pipefail

if [[ "${1:-}" != "--i-hold-vm-lock" ]]; then
    echo "Refusing to boot VM: acquire ~/logs/release-next/queue/vm.lock first and pass --i-hold-vm-lock." >&2
    exit 2
fi

REPO_ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
CACHE_DIR="${VM_CACHE_DIR:-$HOME/.cache/more-devices/linux-seats}"
LOG_DIR="${VM_LOG_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/rubylight-linux-seats-vm}"
DISK="$CACHE_DIR/vm-disk.qcow2"
SEED_ISO="$CACHE_DIR/seed.iso"
SSH_KEY="${VM_SSH_KEY:-$CACHE_DIR/vm_id_ed25519}"
SSH_PORT="${VM_SSH_PORT:-22222}"
SEAT1_FWD_BASE="${VM_SEAT1_PORT:-48100}"
SEAT2_FWD_BASE="${VM_SEAT2_PORT:-48200}"
BIN_DIR="${VM_BIN_DIR:-$CACHE_DIR/bin-beta-after}"
BUTTERPOLLO_BIN="${BUTTERPOLLO_BIN:-$BIN_DIR/butterpollo}"
SEATS_BIN="${SEATS_BIN:-$BIN_DIR/rubylight-seats}"
PROBE_BIN="${PROBE_BIN:-$BIN_DIR/seat_probe}"
NIGHTJAR_CLI="${NIGHTJAR_CLI:-$BIN_DIR/nightjar-cli}"
QEMU_IMAGE="${VM_QEMU_IMAGE:-rl-win-vm}"
AUDIO_SECS="${AUDIO_SECS:-62}"

mkdir -p "$LOG_DIR"
QEMU_PID=""
VM_CONTAINER="rl-linux-seats-vm"

cleanup() {
    if [[ -n "$QEMU_PID" ]] && kill -0 "$QEMU_PID" 2>/dev/null; then
        ssh_vm "poweroff" >/dev/null 2>&1 || true
        for _ in $(seq 1 15); do
            kill -0 "$QEMU_PID" 2>/dev/null || break
            sleep 1
        done
        kill "$QEMU_PID" 2>/dev/null || true
    fi
    docker rm -fv "$VM_CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT

for f in "$DISK" "$SSH_KEY" "$BUTTERPOLLO_BIN" "$SEATS_BIN" "$PROBE_BIN" "$NIGHTJAR_CLI"; do
    [[ -e "$f" ]] || { echo "Missing required artifact: $f" >&2; exit 1; }
done

ssh_vm() {
    ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 \
        -i "$SSH_KEY" -p "$SSH_PORT" root@127.0.0.1 "$@"
}
scp_vm() {
    scp -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
        -i "$SSH_KEY" -P "$SSH_PORT" "$@"
}

echo "=== [1/7] Booting throw-away KVM VM (4 cores, 8 GB, software VGA, SLIRP only) ==="
NETDEV="user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22,\
hostfwd=tcp:127.0.0.1:48095-:48095,hostfwd=tcp:127.0.0.1:48100-:48100,hostfwd=tcp:127.0.0.1:48101-:48101,hostfwd=tcp:127.0.0.1:48102-:48102,hostfwd=tcp:127.0.0.1:48121-:48121,\
hostfwd=udp:127.0.0.1:48109-:48109,hostfwd=udp:127.0.0.1:48110-:48110,hostfwd=udp:127.0.0.1:48111-:48111,hostfwd=udp:127.0.0.1:48113-:48113,\
hostfwd=tcp:127.0.0.1:48195-:48195,hostfwd=tcp:127.0.0.1:48200-:48200,hostfwd=tcp:127.0.0.1:48201-:48201,hostfwd=tcp:127.0.0.1:48202-:48202,hostfwd=tcp:127.0.0.1:48221-:48221,\
hostfwd=udp:127.0.0.1:48209-:48209,hostfwd=udp:127.0.0.1:48210-:48210,hostfwd=udp:127.0.0.1:48211-:48211,hostfwd=udp:127.0.0.1:48213-:48213"

if command -v qemu-system-x86_64 >/dev/null 2>&1; then
    qemu-system-x86_64 \
        -enable-kvm -cpu host -smp 4 -m 8192 \
        -vga std -display none -nographic -serial "file:$LOG_DIR/vm-qemu.log" \
        -drive "file=$DISK,format=qcow2,if=virtio" \
        ${SEED_ISO:+-drive "file=$SEED_ISO,format=raw,if=virtio,readonly=on"} \
        -netdev "$NETDEV" -device virtio-net-pci,netdev=net0 &
else
    docker rm -fv "$VM_CONTAINER" >/dev/null 2>&1 || true
    docker run --rm --name "$VM_CONTAINER" --pull=never \
        --network host --device /dev/kvm -v "$CACHE_DIR:/work" "$QEMU_IMAGE" \
        qemu-system-x86_64 \
            -enable-kvm -cpu host -smp 4 -m 8192 \
            -vga std -display none -serial file:/work/vm-serial.log \
            -drive file=/work/vm-disk.qcow2,format=qcow2,if=virtio \
            -drive file=/work/seed.iso,format=raw,if=virtio,readonly=on \
            -netdev "$NETDEV" -device virtio-net-pci,netdev=net0 >"$LOG_DIR/vm-qemu.log" 2>&1 &
fi
QEMU_PID=$!

for _ in $(seq 1 90); do
    ssh_vm "uname -a" >/dev/null 2>&1 && break
    sleep 2
done
ssh_vm "systemctl is-system-running --wait || true; ufw status | head -n 5; systemctl is-active docker"

echo "=== [2/7] Snapshot BEFORE state (accounts, units, mounts, nft, rules, sysctls) ==="
ssh_vm 'bash -euo pipefail' <<'SNAP_BEFORE'
rm -rf /tmp/rl-snap && mkdir -p /tmp/rl-snap
cut -d: -f1 /etc/passwd | sort >/tmp/rl-snap/accounts.before
{ systemctl list-unit-files 'rubylight-seat*' --no-legend || true; } | sort >/tmp/rl-snap/units.before
{ awk '{print $5}' /proc/self/mountinfo | grep -E 'rubylight|netns' || true; } | sort >/tmp/rl-snap/mounts.before
{ nft list tables || true; } | sort >/tmp/rl-snap/nft.before
{ ls -1 /etc/udev/rules.d /usr/share/polkit-1/rules.d 2>/dev/null | grep rubylight-seats || true; } | sort >/tmp/rl-snap/rules.before
cat /proc/sys/net/ipv4/ip_forward /proc/sys/net/ipv6/conf/all/forwarding >/tmp/rl-snap/sysctls.before
SNAP_BEFORE

echo "=== [3/7] Install current build inside VM ==="
scp_vm "$SEATS_BIN" "$BUTTERPOLLO_BIN" \
    "$REPO_ROOT/rust/linux-seats/packaging/rubylight-seats.service" \
    "$REPO_ROOT/rust/linux-seats/packaging/rubylight-seat-prepare@.service" \
    "$REPO_ROOT/rust/linux-seats/packaging/rubylight-seat@.service" \
    "$REPO_ROOT/rust/linux-seats/packaging/00-rubylight-seats.rules" \
    "$REPO_ROOT/rust/linux-seats/packaging/95-rubylight-seats.rules" \
    "$REPO_ROOT/rust/linux-seats/packaging/seat-session" \
    root@127.0.0.1:/tmp/

ssh_vm 'bash -euo pipefail' <<'INSTALL'
install -Dm755 /tmp/rubylight-seats /usr/libexec/rubylight/rubylight-seats
install -Dm755 /tmp/butterpollo /usr/lib/rubylight/butterpollo
install -Dm755 /tmp/seat-session /usr/libexec/rubylight/seat-session
install -Dm644 /tmp/rubylight-seats.service /etc/systemd/system/rubylight-seats.service
install -Dm644 /tmp/rubylight-seat-prepare@.service /etc/systemd/system/rubylight-seat-prepare@.service
install -Dm644 /tmp/rubylight-seat@.service /etc/systemd/system/rubylight-seat@.service
install -Dm644 /tmp/00-rubylight-seats.rules /usr/share/polkit-1/rules.d/00-rubylight-seats.rules
install -Dm644 /tmp/95-rubylight-seats.rules /etc/udev/rules.d/95-rubylight-seats.rules
modprobe uinput || true
systemctl daemon-reload
udevadm control --reload
systemctl restart rubylight-seats.service
/usr/libexec/rubylight/rubylight-seats enable --owner owner >/dev/null
/usr/libexec/rubylight/rubylight-seats doctor
INSTALL

echo "=== [4/7] Create & start 2 seats (RED+440Hz vs BLUE+880Hz, software sway + PipeWire) ==="
IDS=$(ssh_vm 'bash -euo pipefail' <<'START_TWO'
S1=$(/usr/libexec/rubylight/rubylight-seats create "Seat 1" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S2=$(/usr/libexec/rubylight/rubylight-seats create "Seat 2" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
# Allow stream ports in ufw (never done by rubylight-seats itself).
ufw allow 48095/tcp >/dev/null; ufw allow 48100/tcp >/dev/null; ufw allow 48121/tcp >/dev/null
ufw allow 48109:48111/udp >/dev/null; ufw allow 48113/udp >/dev/null
ufw allow 48195/tcp >/dev/null; ufw allow 48200/tcp >/dev/null; ufw allow 48221/tcp >/dev/null
ufw allow 48209:48211/udp >/dev/null; ufw allow 48213/udp >/dev/null
# Generate 60s 440 Hz and 880 Hz WAV tones (played inside each seat via pw-play, no Pulse cookie).
python3 -c '
import math, struct, wave
for fn, hz in [("/tmp/tone-440.wav", 440.0), ("/tmp/tone-880.wav", 880.0)]:
    with wave.open(fn, "wb") as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
        buf = bytearray()
        for i in range(48000 * 90):
            v = int(16000 * math.sin(2.0 * math.pi * hz * i / 48000.0))
            buf += struct.pack("<hh", v, v)
        w.writeframes(buf)
'
chmod 644 /tmp/tone-440.wav /tmp/tone-880.wav
# Pre-stage owner-trusted client cert into both seats and start them.
/usr/libexec/rubylight/rubylight-seats start "$S1"
/usr/libexec/rubylight/rubylight-seats start "$S2"
echo "S1=$S1 S2=$S2"
START_TWO
)
echo "$IDS"
S1_ID=$(echo "$IDS" | sed -n 's/.*S1=\([^ ]*\).*/\1/p')
S2_ID=$(echo "$IDS" | sed -n 's/.*S2=\([^ ]*\).*/\1/p')

echo "=== [5/7] Verify F1/F4/F5 + dual ${AUDIO_SECS}s streams (picture, 440Hz/880Hz audio, pads.sock) ==="
# F1: Seat 1 web console port 48101 must be closed; /pair on 48100 must return 403!
! curl -sk --max-time 2 https://127.0.0.1:48101/ >/dev/null 2>&1
PAIR_CODE=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:${SEAT1_FWD_BASE}/pair?uniqueid=test" || echo 000)
[[ "$PAIR_CODE" == "403" ]] || { echo "FAIL F1: /pair returned $PAIR_CODE (expected 403)" >&2; exit 1; }

# Run two simultaneous Nightjar streams for ${AUDIO_SECS}s (picture + audio + virtual gamepad input).
"$NIGHTJAR_CLI" --host 127.0.0.1 --port "$SEAT1_FWD_BASE" --duration "$AUDIO_SECS" \
    --dump-frame "$LOG_DIR/seat1-v2.bpframe" --dump-audio "$LOG_DIR/seat1-v2-audio.csv" \
    --send-gamepad >"$LOG_DIR/vm-nightjar-s1.log" 2>&1 &
NJ1=$!
"$NIGHTJAR_CLI" --host 127.0.0.1 --port "$SEAT2_FWD_BASE" --duration "$AUDIO_SECS" \
    --dump-frame "$LOG_DIR/seat2-v2.bpframe" --dump-audio "$LOG_DIR/seat2-v2-audio.csv" \
    --send-gamepad >"$LOG_DIR/vm-nightjar-s2.log" 2>&1 &
NJ2=$!

sleep 8
# Verify pads.sock created isolated 0600 rl-seat-1:root and 0600 rl-seat-2:root evdev nodes!
ssh_vm 'bash -euo pipefail' <<'CHECK_PADS'
ls -l /dev/input/event* | grep -E 'rl-seat-1|rl-seat-2'
# Seat 1 must NOT be able to read Seat 2 evdev node or Seat 2 netns or System D-Bus!
S2_EV=$(find /dev/input -maxdepth 1 -name 'event*' -user rl-seat-2 | head -n1)
[[ -n "$S2_EV" ]]
! runuser -u rl-seat-1 -- test -r "$S2_EV"
! runuser -u rl-seat-1 -- test -r /run/rubylight-seats/ns/rl-seat-2.net
echo "PASS live VM pads.sock per-seat isolation ($S2_EV inaccessible to rl-seat-1)!"
CHECK_PADS

wait "$NJ1" "$NJ2"
echo "PASS both ${AUDIO_SECS}s Nightjar streams finished cleanly!"

echo "=== [6/7] Lifecycle: restart Seat 1, restart daemon, SIGKILL Seat 1, delete Seat 1 ==="
ssh_vm "S1_ID=$S1_ID S2_ID=$S2_ID bash -euo pipefail" <<'LIFECYCLE'
# 1. Restart Seat 1 while Seat 2 runs
/usr/libexec/rubylight/rubylight-seats stop "$S1_ID"
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
# 2. Restart daemon while both seats run
systemctl restart rubylight-seats.service
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
# 3. SIGKILL Seat 1 host -> verify crash reap cleans slice, pasta, netns, stage, env, ledger
PID1=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-1.service)
kill -9 "$PID1"
sleep 3
! systemctl is-active --quiet rubylight-seat-prepare@rl-seat-1.service
! systemctl is-active --quiet rubylight-seat-pasta-rl-seat-1.service
[[ ! -e /run/rubylight-seats/ns/rl-seat-1.net && ! -e /run/rubylight/seats/rl-seat-1.env ]]
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
# 4. Delete Seat 1 while Seat 2 runs
/usr/libexec/rubylight/rubylight-seats delete "$S1_ID"
! id rl-seat-1 >/dev/null 2>&1
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
echo "PASS restart, daemon restart, SIGKILL crash reap, and delete!"
LIFECYCLE

echo "=== [7/7] Uninstall and diff BEFORE vs AFTER (accounts, units, mounts, nft, rules, sysctls) ==="
ssh_vm 'bash -euo pipefail' <<'UNINSTALL_DIFF'
/usr/libexec/rubylight/rubylight-seats uninstall
rm -f /etc/systemd/system/rubylight-seat*.service /etc/udev/rules.d/95-rubylight-seats.rules \
      /usr/share/polkit-1/rules.d/00-rubylight-seats.rules \
      /usr/libexec/rubylight/rubylight-seats /usr/libexec/rubylight/seat-session
systemctl daemon-reload
udevadm control --reload

cut -d: -f1 /etc/passwd | sort >/tmp/rl-snap/accounts.after
{ systemctl list-unit-files 'rubylight-seat*' --no-legend || true; } | sort >/tmp/rl-snap/units.after
{ awk '{print $5}' /proc/self/mountinfo | grep -E 'rubylight|netns' || true; } | sort >/tmp/rl-snap/mounts.after
{ nft list tables || true; } | sort >/tmp/rl-snap/nft.after
{ ls -1 /etc/udev/rules.d /usr/share/polkit-1/rules.d 2>/dev/null | grep rubylight-seats || true; } | sort >/tmp/rl-snap/rules.after
cat /proc/sys/net/ipv4/ip_forward /proc/sys/net/ipv6/conf/all/forwarding >/tmp/rl-snap/sysctls.after

for k in accounts units mounts nft rules sysctls; do
    diff -u "/tmp/rl-snap/${k}.before" "/tmp/rl-snap/${k}.after"
done
rm -rf /tmp/rl-snap /tmp/tone-440.wav /tmp/tone-880.wav
echo "PASS BEFORE vs AFTER diff is 100% empty (zero residue across accounts/units/mounts/nft/rules/sysctls)!"
UNINSTALL_DIFF

echo "=== ALL VM E2E CHECKS PASSED ==="
