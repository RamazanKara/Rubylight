#!/usr/bin/env bash
# Ephemeral systemd container integration test for rubylight-seats (Slices 1–2).
# Runs strictly inside a throw-away archlinux:latest container (--cgroupns=private,
# no --privileged, no /dev/dri, no host mounts other than read-only binaries).
# NEVER creates accounts, units, mounts, BPF rules, or udev rules on the host PC.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$REPO_ROOT/target/debug/rubylight-seats"
PROBE="$REPO_ROOT/target/debug/examples/seat_probe"
PKG="$REPO_ROOT/packaging"
NAME="rl-seats-smoke-$$"

cleanup() {
    docker rm -fv "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT

[[ -x "$BIN" && -x "$PROBE" ]] || { echo "Build rubylight-seats and seat_probe first." >&2; exit 1; }

echo "=== Starting throw-away systemd container ($NAME, private cgroupns, no GPU) ==="
docker run -d --name "$NAME" \
    --pull=never \
    --cgroupns=private \
    --stop-signal=SIGRTMIN+3 \
    -e container=docker \
    --tmpfs /run --tmpfs /run/lock --tmpfs /tmp \
    -v /games \
    -v "$BIN:/mnt/bin/rubylight-seats:ro" \
    -v "$PROBE:/mnt/bin/seat_probe:ro" \
    -v "$PKG:/mnt/pkg:ro" \
    --cap-add=SYS_ADMIN --cap-add=BPF --cap-add=NET_ADMIN --cap-add=SYS_PTRACE \
    --security-opt seccomp=unconfined \
    archlinux:latest sh -c 'mount -o remount,rw /sys/fs/cgroup; exec /usr/lib/systemd/systemd' >/dev/null

# Wait for container systemd's slice/service manager to accept systemctl requests.
for _ in $(seq 1 60); do
    st="$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)"
    if [[ "$st" == "active" ]]; then
        echo "Container systemd ready (slices.target=active)"
        break
    fi
    sleep 0.5
done
st="$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)"
if [[ "$st" != "active" ]]; then
    echo "systemd failed to boot (slices.target=$st)" >&2
    docker logs "$NAME" 2>&1 | tail -n 30 >&2 || true
    exit 1
fi

docker exec -i "$NAME" bash -euo pipefail <<'INNER'
trap 'rc=$?; echo "--- FAILURE DUMP (rc=$rc) ---"; systemctl status --no-pager -l rubylight-seat@rl-seat-1.service || true; journalctl --no-pager -u rubylight-seat@rl-seat-1.service -n 40 || true; exit $rc' ERR
install -Dm755 /mnt/bin/rubylight-seats /usr/libexec/rubylight/rubylight-seats
install -Dm755 /mnt/bin/seat_probe /usr/libexec/rubylight/seat_probe
install -Dm755 /mnt/pkg/seat-session /usr/libexec/rubylight/seat-session
install -Dm644 /mnt/pkg/rubylight-seat@.service /etc/systemd/system/rubylight-seat@.service
install -Dm644 /mnt/pkg/50-rubylight-seats.rules /usr/share/polkit-1/rules.d/50-rubylight-seats.rules
install -Dm644 /mnt/pkg/65-rubylight-seats.rules /etc/udev/rules.d/65-rubylight-seats.rules

# Add a test-only drop-in so seat-session holds alive with sleep (no compositor/GPU in container).
mkdir -p /etc/systemd/system/rubylight-seat@.service.d
printf '[Service]\nEnvironment=RUBYLIGHT_SEAT_TEST_EXEC=/usr/bin/sleep\n' \
    >/etc/systemd/system/rubylight-seat@.service.d/99-container-test.conf
# Override ExecStart in test drop-in to pass sleep infinity via seat-session wrapper.
cat >/usr/libexec/rubylight/test-hold <<'EOF'
#!/usr/bin/env bash
exec /usr/bin/sleep infinity
EOF
chmod 755 /usr/libexec/rubylight/test-hold
printf '[Service]\nEnvironment=RUBYLIGHT_SEAT_TEST_EXEC=/usr/libexec/rubylight/test-hold\n' \
    >/etc/systemd/system/rubylight-seat@.service.d/99-container-test.conf
systemctl daemon-reload

# 1. Create mock Owner account (uid 1000) with 0700 home, secret, and Steam library on /games.
useradd -m -u 1000 owner
chmod 700 /home/owner
echo "owner-top-secret" >/home/owner/secret.txt
chown owner:owner /home/owner/secret.txt
echo "owner-tmp-secret" >/tmp/owner-tmp-secret
echo "owner-shm-secret" >/dev/shm/owner-shm-secret

mkdir -p /games/steam/steamapps/{common/Demo,compatdata,shadercache,downloading,temp} /home/owner/.local/share/Steam/config
echo "game-binary-ok" >/games/steam/steamapps/common/Demo/game.bin
cat >/home/owner/.local/share/Steam/config/libraryfolders.vdf <<'VDF'
"libraryfolders"
{
    "0"
    {
        "path" "/games/steam"
    }
}
VDF
chown -R owner:owner /games/steam /home/owner/.local

# Start mock Owner services on 127.0.0.1:47989, 127.0.0.1:57343, and [::1]:57343.
/usr/libexec/rubylight/seat_probe listen 127.0.0.1:47989 OWNER_HOST &
/usr/libexec/rubylight/seat_probe listen 127.0.0.1:57343 OWNER_STEAM &
/usr/libexec/rubylight/seat_probe listen [::1]:57343 OWNER_STEAM_V6 &
sleep 0.3

echo "=== Step 1: enable & create two managed seats ==="
/usr/libexec/rubylight/rubylight-seats enable --owner owner >/dev/null
S1_JSON=$(/usr/libexec/rubylight/rubylight-seats create "Player One")
S2_JSON=$(/usr/libexec/rubylight/rubylight-seats create "Player Two")
S1_ID=$(printf '%s\n' "$S1_JSON" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S2_ID=$(printf '%s\n' "$S2_JSON" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S1_UID=$(id -u rl-seat-1)
S2_UID=$(id -u rl-seat-2)
echo "Created seats: rl-seat-1 (id=$S1_ID uid=$S1_UID), rl-seat-2 (id=$S2_ID uid=$S2_UID)"

# Verify seat groups never include input/video/audio/wheel.
for u in rl-seat-1 rl-seat-2; do
    grps="$(id -Gn "$u")"
    echo "Groups($u): $grps"
    for bad in input video audio wheel sudo; do
        if [[ " $grps " == *" $bad "* ]]; then
            echo "FAIL: $u is in forbidden group $bad" >&2
            exit 1
        fi
    done
done

echo "=== Step 2: start both seats (fail-closed ExecStartPre=+ BPF + RO mounts) ==="
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
/usr/libexec/rubylight/rubylight-seats start "$S2_ID"

PID1=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-1.service)
PID2=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-2.service)
echo "Running PIDs: seat1=$PID1 seat2=$PID2"
[[ "$PID1" -gt 1 && "$PID2" -gt 1 ]]

echo "=== Step 3 (D2): verify user-<uid>.slice limits & no user@.service escape ==="
CG1=$(cat "/proc/$PID1/cgroup")
echo "Seat 1 cgroup: $CG1"
[[ "$CG1" == *"/user-${S1_UID}.slice/"* ]]
MEM_MAX=$(systemctl show -p MemoryMax --value "user-${S1_UID}.slice")
TASKS_MAX=$(systemctl show -p TasksMax --value "user-${S1_UID}.slice")
echo "user-${S1_UID}.slice MemoryMax=$MEM_MAX TasksMax=$TASKS_MAX"
[[ "$MEM_MAX" == "17179869184" && "$TASKS_MAX" == "4096" ]]
if systemctl is-active --quiet "user@${S1_UID}.service"; then
    echo "FAIL: user@${S1_UID}.service should not be running (D2)" >&2
    exit 1
fi
echo "PASS D2: slice limits active on user-${S1_UID}.slice, no user@.service"

# Helper to run a command inside Seat N's exact live cgroup + mount/IPC namespace as Seat N's UID.
in_seat() {
    local pid="$1" uid="$2" unit="$3"; shift 3
    bash -c '
        uid="$1"; pid="$2"; unit="$3"; shift 3
        echo $$ >"/sys/fs/cgroup/user.slice/user-${uid}.slice/${unit}/cgroup.procs"
        exec nsenter -t "$pid" -m -i -- setpriv --reuid="$uid" --regid="$uid" --clear-groups "$@"
    ' _ "$uid" "$pid" "$unit" "$@"
}

echo "=== Step 4 (D1): verify shared Steam library is strictly RO, nosuid, nodev ==="
LIB_DIR=$(in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service sh -c 'ls -d /run/media/rubylight/lib-*/steamapps')
echo "Seat 1 mounted Steam library: $LIB_DIR"
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "$LIB_DIR/common/Demo/game.bin" "$LIB_DIR/common/Demo/trojan.sh"
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service grep "$LIB_DIR" /proc/self/mountinfo | grep -q 'ro,nosuid,nodev'
# Private compatdata IS writable in Seat 1 and invisible to Seat 2.
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service sh -c "echo s1-save > '$LIB_DIR/compatdata/save.dat'"
if in_seat "$PID2" "$S2_UID" rubylight-seat@rl-seat-2.service test -e "$LIB_DIR/compatdata/save.dat"; then
    echo "FAIL: Seat 2 saw Seat 1 compatdata save" >&2
    exit 1
fi
echo "PASS D1: RO shared library verified (EROFS + ro,nosuid,nodev), compatdata isolated"

echo "=== Step 5 (D2 + D4): verify /home, /tmp, /dev/shm isolation ==="
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden /home/owner/secret.txt
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden /tmp/owner-tmp-secret
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden /dev/shm/owner-shm-secret
in_seat "$PID2" "$S2_UID" rubylight-seat@rl-seat-2.service sh -c 'echo s2-tmp >/tmp/seat2-only && echo s2-shm >/dev/shm/seat2-shm'
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden /tmp/seat2-only
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden /dev/shm/seat2-shm
echo "PASS D2+D4: owner & cross-seat /home, /tmp, /dev/shm completely isolated"

echo "=== Step 6 (D3): verify live kernel cgroup v2 eBPF isolation on user-<uid>.slice ==="
S1_IP="127.$((128 | ((S1_UID >> 16) & 127))).$(((S1_UID >> 8) & 255)).$((S1_UID & 255))"
S2_IP="127.$((128 | ((S2_UID >> 16) & 127))).$(((S2_UID >> 8) & 255)).$((S2_UID & 255))"
echo "Expected seat IPs: seat1=$S1_IP seat2=$S2_IP"

# Start Seat 1 & Seat 2 Steam listeners on 0.0.0.0:57343 -> kernel BPF rewrites to S1_IP / S2_IP!
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT1_STEAM &
in_seat "$PID2" "$S2_UID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT2_STEAM &
sleep 0.3

# Seat 1 connecting to 127.0.0.1:57343 reaches SEAT1_STEAM, NEVER OWNER_STEAM!
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT1_STEAM
# Seat 2 connecting to 127.0.0.1:57343 reaches SEAT2_STEAM!
in_seat "$PID2" "$S2_UID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT2_STEAM
# Owner on host still reaches OWNER_STEAM untouched!
/usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:OWNER_STEAM
# Seat 1 CANNOT reach Owner's :47989, Seat 2's S2_IP:57343, [::1]:57343, or [::ffff:127.0.0.1]:57343!
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:47989 deny
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${S2_IP}:57343" deny
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[::1]:57343" deny
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[::ffff:127.0.0.1]:57343" deny
# Seat 1 CANNOT bind Owner's :47989 or Seat 2's :48200, CAN bind own :48100!
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-bind 0.0.0.0:47989 deny
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-bind 0.0.0.0:48200 deny
in_seat "$PID1" "$S1_UID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-bind 0.0.0.0:48100 allow
echo "PASS D3: live kernel eBPF isolated Steam :57343, Owner :47989, Seat 2, and IPv6!"

echo "=== Step 7 (D5): verify stop, crash cleanup, and uninstall leave zero residue ==="
/usr/libexec/rubylight/rubylight-seats stop "$S1_ID"
! systemctl is-active --quiet rubylight-seat@rl-seat-1.service
[[ ! -e /run/rubylight/seats/rl-seat-1.env ]]
[[ ! -e "/run/systemd/system/user-${S1_UID}.slice.d/50-rubylight-seat.conf" ]]

# Simulate crash residue and clean it.
mkdir -p /run/rubylight/pads/vouched
touch /run/rubylight/pads.sock /run/rubylight/pads/vouched/stale
/usr/libexec/rubylight/rubylight-seats stop "$S2_ID"
/usr/libexec/rubylight/rubylight-seats cleanup
[[ ! -e /run/rubylight/pads.sock && ! -e /run/rubylight/pads/vouched ]]

# Uninstall removes rl-seat-1 & rl-seat-2 (verified GECOS) and preserves owner.
/usr/libexec/rubylight/rubylight-seats uninstall
! id rl-seat-1 >/dev/null 2>&1
! id rl-seat-2 >/dev/null 2>&1
id owner >/dev/null 2>&1
echo "PASS D5: stop, crash cleanup, and uninstall clean; owner untouched"
echo "=== ALL CONTAINER SYSTEMD SECURITY CHECKS PASSED ==="
INNER
