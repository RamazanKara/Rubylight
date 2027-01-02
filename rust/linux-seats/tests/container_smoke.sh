#!/usr/bin/env bash
# Throw-away systemd container security & lifecycle suite for rubylight-seats (F1–F7 verified live).
# Runs strictly inside an ephemeral archlinux:latest container (--cgroupns=private, no GPU,
# ip_forward=0, FORWARD policy DROP, no host writes). NEVER touches host state.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$REPO_ROOT/target/debug/rubylight-seats"
PROBE="$REPO_ROOT/target/debug/examples/seat_probe"
PKG="$REPO_ROOT/packaging"
NAME="rl-seats-smoke-$$"

cleanup() { docker rm -fv "$NAME" >/dev/null 2>&1 || true; }
trap cleanup EXIT

[[ -x "$BIN" && -x "$PROBE" ]] || { echo "Build rubylight-seats and seat_probe first." >&2; exit 1; }

echo "=== Starting throw-away systemd container ($NAME, private cgroupns, ip_forward=0, no GPU) ==="
docker run -d --name "$NAME" \
    --pull=never --cgroupns=private --stop-signal=SIGRTMIN+3 -e container=docker \
    --device /dev/net/tun \
    --sysctl net.ipv4.ip_forward=0 --sysctl net.ipv6.conf.all.forwarding=0 \
    --sysctl net.ipv6.conf.all.disable_ipv6=0 --sysctl net.ipv6.conf.default.disable_ipv6=0 \
    --tmpfs /run --tmpfs /run/lock --tmpfs /tmp -v /games \
    -v "$BIN:/mnt/bin/rubylight-seats:ro" -v "$PROBE:/mnt/bin/seat_probe:ro" -v "$PKG:/mnt/pkg:ro" \
    --cap-add=SYS_ADMIN --cap-add=NET_ADMIN --cap-add=SYS_PTRACE --security-opt seccomp=unconfined \
    archlinux:latest sh -c 'mount -o remount,rw /sys/fs/cgroup; exec /usr/lib/systemd/systemd' >/dev/null

for _ in $(seq 1 60); do
    [[ "$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)" == "active" ]] && break
    sleep 0.5
done
[[ "$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)" == "active" ]]

docker exec -i "$NAME" bash -euo pipefail <<'INNER'
trap 'rc=$?; echo "--- FAILURE DUMP (rc=$rc) ---"; systemctl status --no-pager -l rubylight-seats.service rubylight-seat-prepare@rl-seat-1.service rubylight-seat-pasta-rl-seat-1.service rubylight-seat@rl-seat-1.service || true; journalctl --no-pager -u rubylight-seats.service -u rubylight-seat-prepare@rl-seat-1.service -u rubylight-seat-pasta-rl-seat-1.service -u rubylight-seat@rl-seat-1.service -n 50 || true; exit $rc' ERR

pacman -Sy --noconfirm passt >/dev/null 2>&1
pasta --version | head -n 1

install -Dm755 /mnt/bin/rubylight-seats /usr/libexec/rubylight/rubylight-seats
install -Dm755 /mnt/bin/seat_probe /usr/libexec/rubylight/seat_probe
install -Dm755 /mnt/pkg/seat-session /usr/libexec/rubylight/seat-session
install -Dm644 /mnt/pkg/rubylight-seats.service /etc/systemd/system/rubylight-seats.service
install -Dm644 /mnt/pkg/rubylight-seat-prepare@.service /etc/systemd/system/rubylight-seat-prepare@.service
install -Dm644 /mnt/pkg/rubylight-seat@.service /etc/systemd/system/rubylight-seat@.service
install -Dm644 /mnt/pkg/00-rubylight-seats.rules /usr/share/polkit-1/rules.d/00-rubylight-seats.rules
install -Dm644 /mnt/pkg/95-rubylight-seats.rules /etc/udev/rules.d/95-rubylight-seats.rules

# Test-only ExecStart override (production seat-session has no test hook, F8).
mkdir -p /etc/systemd/system/rubylight-seat@.service.d
printf '[Service]\nExecStart=\nExecStart=/usr/bin/sleep infinity\n' \
    >/etc/systemd/system/rubylight-seat@.service.d/99-container-test.conf
# Create mock system D-Bus socket to verify InaccessiblePaths=-/run/dbus/system_bus_socket (F5).
mkdir -p /run/dbus
touch /run/dbus/system_bus_socket
systemctl daemon-reload

nft -f - <<'NFT'
table inet host_existing {
    chain forward { type filter hook forward priority 0; policy drop; }
}
NFT

HOST_IP4=$(ip -4 -o addr show dev eth0 | awk '{print $4}' | cut -d/ -f1 | head -n1)
ip netns add rl-client
ip link add rlcli-h type veth peer name eth0 netns rl-client
ip addr add 10.204.0.1/30 dev rlcli-h; ip -6 addr add fd99::1/64 dev rlcli-h nodad; ip link set rlcli-h up
ip -n rl-client link set lo up; ip -n rl-client addr add 10.204.0.2/30 dev eth0
ip -n rl-client -6 addr add fd99::2/64 dev eth0 nodad; ip -n rl-client link set eth0 up
ip -n rl-client route add default via 10.204.0.1; ip -n rl-client -6 route add default via fd99::1
HOST_IP6="fd99::1"

useradd -m -u 1000 owner; chmod 700 /home/owner
mkdir -p /games/steam/steamapps/common/Demo /games/steam/steamapps/compatdata /home/owner/.local/share/Steam/config
echo "game-binary-ok" >/games/steam/steamapps/common/Demo/game.bin
echo '"AppState" { "appid" "730" }' >/games/steam/steamapps/appmanifest_730.acf
echo '"libraryfolders" { "0" { "path" "/games/steam" } }' >/home/owner/.local/share/Steam/config/libraryfolders.vdf
chown -R owner:owner /games/steam /home/owner/.local

setpriv --reuid=1000 --regid=1000 --clear-groups /usr/libexec/rubylight/seat_probe listen 0.0.0.0:47989 OWNER_HOST_V4 &
OWNER_PID=$!
/usr/libexec/rubylight/seat_probe listen "[::]:47990" OWNER_CONSOLE_V6 &
/usr/libexec/rubylight/seat_probe listen 127.0.0.1:57343 OWNER_STEAM &
/usr/libexec/rubylight/seat_probe abstract-listen rubylight-owner-x11 &
ip netns exec rl-client /usr/libexec/rubylight/seat_probe listen 10.204.0.2:8080 LAN_ROUTER &
sleep 0.3

echo "=== Step 1: start cap-dropped rubylight-seats.service, enable, create, doctor ==="
systemctl start rubylight-seats.service
systemctl is-active --quiet rubylight-seats.service
[[ -S /run/rubylight/pads.sock ]]
/usr/libexec/rubylight/rubylight-seats enable --owner owner >/dev/null
S1_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player One" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S2_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player Two" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S1_UID=$(id -u rl-seat-1); S1_GID=$(id -g rl-seat-1)
S2_UID=$(id -u rl-seat-2); S2_GID=$(id -g rl-seat-2)
/usr/libexec/rubylight/rubylight-seats doctor

echo "=== Step 2: start both seats (systemd-supervised pasta + private 0750 ns dir + idmap RO) ==="
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
/usr/libexec/rubylight/rubylight-seats start "$S2_ID"
PID1=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-1.service)
PID2=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-2.service)
[[ "$PID1" -gt 1 && "$PID2" -gt 1 ]]
systemctl is-active --quiet rubylight-seat-pasta-rl-seat-1.service
systemctl is-active --quiet rubylight-seat-pasta-rl-seat-2.service
[[ "$(stat -c '%a' /run/rubylight-seats/ns)" == "750" ]]
[[ ! -e /run/netns/rl-seat-1 && ! -d /run/rubylight-seats/pasta ]]
[[ "$(cat /proc/sys/net/ipv4/ip_forward)" == "0" && "$(cat /proc/sys/net/ipv6/conf/all/forwarding)" == "0" ]]
grep -q '"Player One"' /run/rubylight/seats-live.json && grep -q '48100' /run/rubylight/seats-live.json
echo "PASS F4 systemd pasta unit, 0750 private ns dir, zero pidfiles, ip_forward=0, seats-live.json!"

in_seat() {
    local pid="$1" uid="$2" gid="$3" unit="$4"; shift 4
    bash -c '
        uid="$1"; gid="$2"; pid="$3"; unit="$4"; shift 4
        echo $$ >"/sys/fs/cgroup/user.slice/user-${uid}.slice/${unit}/cgroup.procs"
        exec nsenter -t "$pid" -m -i -n -- setpriv --reuid="$uid" --regid="$gid" --clear-groups "$@"
    ' _ "$uid" "$gid" "$pid" "$unit" "$@"
}

echo "=== Step 3: F1/F4/F5 + pasta/nft isolation ==="
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48100 SEAT1_HOST &
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48101 SEAT1_WEB_NEVER_FWD &
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48200 SEAT2_HOST &
sleep 0.3

# F1: stream port 48100/48200 forwarded; web port 48101 NOT forwarded by pasta!
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48100 banner:SEAT1_HOST
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48200 banner:SEAT2_HOST
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48101 deny

# F4: Seat 1 cannot open Seat 2's netns holder (EACCES on 0750 root:rl-pasta)!
if in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service test -r /run/rubylight-seats/ns/rl-seat-2.net; then
    echo "FAIL F4: Seat 1 could access Seat 2 netns!" >&2; exit 1
fi
# F5: System D-Bus socket is inaccessible inside Seat 1!
if in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service test -r /run/dbus/system_bus_socket; then
    echo "FAIL F5: System D-Bus socket readable from Seat 1!" >&2; exit 1
fi
# F3 / pads.sock: Owner (uid 1000) and non-MainPID child inside Seat 1 are rejected immediately!
setpriv --reuid=1000 --regid=1000 --clear-groups /usr/libexec/rubylight/seat_probe pads-reject-check /run/rubylight/pads.sock
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe pads-reject-check /run/rubylight/pads.sock

# Blocked: PC local IPv4/IPv6, gateway, LAN router, Seat 2, and abstract Unix socket!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${HOST_IP4}:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[${HOST_IP6}]:47990" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.204.0.2:8080" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.203.2.2:48200" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe abstract-connect rubylight-owner-x11
echo "PASS F1/F4/F5 + pasta/nft isolation!"

echo "=== Step 4: S2+S4+S5+S6 checks ==="
! grep -qE 'TOKEN|SECRET' /run/rubylight/seats/rl-seat-1.env
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$OWNER_PID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$PID2"
mkdir -p /home/owner/trust-src && echo '{"clients":["d1"]}' >/home/owner/trust-src/assigned-clients.json && chown -R owner:owner /home/owner/trust-src
/usr/libexec/rubylight/rubylight-seats copy-trust --src /home/owner/trust-src --dst "/var/lib/rubylight-seats/trust/$S1_ID" --file assigned-clients.json --owner-uid 1000 --seat-gid "$S1_GID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json"
if in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service cat "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" 2>/dev/null; then
    echo "FAIL S6: Seat 2 read Seat 1 trust file!" >&2; exit 1
fi
LIB_DIR=$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service sh -c 'ls -d /run/media/rubylight/lib-*/steamapps')
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro "$LIB_DIR/common/Demo/game.bin" "$LIB_DIR/common/Demo/trojan.sh"
echo "late-secret" >/games/steam/steamapps/compatdata/late-secret.txt
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "$LIB_DIR/compatdata/late-secret.txt"
echo "PASS S2+S4+S5+S6!"

echo "=== Step 5: daemon restart, crash reap, delete, and F7 ledger-less uninstall ==="
systemctl restart rubylight-seats.service
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
kill -9 "$PID1"
sleep 2
! systemctl is-active --quiet rubylight-seat-prepare@rl-seat-1.service
! systemctl is-active --quiet rubylight-seat-pasta-rl-seat-1.service
[[ ! -e /run/rubylight-seats/ns/rl-seat-1.net && ! -e /run/rubylight/seats/rl-seat-1.env ]]
grep -A5 "\"id\": \"$S1_ID\"" /var/lib/rubylight-seats/ledger.json | grep -q '"state": "stopped"'
/usr/libexec/rubylight/rubylight-seats delete "$S1_ID"
! id rl-seat-1 >/dev/null 2>&1
systemctl is-active --quiet rubylight-seat@rl-seat-2.service

# F7: Delete ledger.json BEFORE uninstall -> uninstall MUST still remove rl-seat-2, rl-pasta, nft, and files!
rm -f /var/lib/rubylight-seats/ledger.json
/usr/libexec/rubylight/rubylight-seats uninstall
! systemctl is-active --quiet rubylight-seats.service
! id rl-seat-2 >/dev/null 2>&1
! id rl-pasta >/dev/null 2>&1
[[ ! -e /run/rubylight-seats && ! -e /var/lib/rubylight-seats && ! -e /run/rubylight/seats-live.json && ! -e /run/rubylight/pads.sock ]]
! nft list table inet rubylight_seats >/dev/null 2>&1
nft list table inet host_existing >/dev/null
id owner >/dev/null 2>&1
echo "PASS F7 ledger-less uninstall left zero residue and kept host_existing & owner!"
echo "=== ALL REVIEW-SEATS-2 CONTAINER SECURITY CHECKS PASSED ==="
INNER
