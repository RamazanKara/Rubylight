#!/bin/bash
# Run from the checkout with a built host and the workstation_interop test executable.
# RL_WORK_PICTURE="2160 120" sets the height and the pictures a second of Work. "0 60 2560 1600" matches a screen of that size.
# RL_WORK_CARD=/dev/dri/renderD128 lets that graphics card draw and encode Work. Without it the processor does.
# RL_WORK_TROUBLE=1 is for a card that can't: Work has to open all the same, with a warning in the console.
set -euo pipefail
[[ $# == 2 && $EUID != 0 ]] || { echo "usage: $0 HOST WORKSTATION_INTEROP" >&2; exit 2; }
PYTHONPATH=rust/release python3 -c 'import e2e_host; e2e_host.installed_idle()'
files=()
for f in /etc/{ld.so.cache,fonts,pipewire,wireplumber,xdg,dbus-1,os-release,protocols,services}; do
    [[ ! -e $f ]] || files+=(--ro-bind "$f" "$f")
done
card=()
[[ -z ${RL_WORK_CARD:-} ]] || card=(--dev-bind "$RL_WORK_CARD" "$RL_WORK_CARD" --ro-bind /sys /sys --setenv RL_WORK_CARD "$RL_WORK_CARD")
exec timeout -k 5 75 bwrap --unshare-all --new-session --die-with-parent --clearenv \
    --hostname work-smoke --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --tmpfs /work \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    "${card[@]}" "${files[@]}" --file 3 /etc/passwd --file 4 /etc/group --file 5 /etc/machine-id \
    --symlink /etc/machine-id /var/lib/dbus/machine-id --file 6 /etc/hosts \
    --ro-bind "$1" /test-host --ro-bind "$2" /test-client --ro-bind tools /src/tools \
    --ro-bind tests/linux /src/tests/linux --ro-bind rust/web/dist /src/rust/web/dist \
    --setenv USER runner --setenv HOME /work/home --setenv PATH /usr/bin --setenv LANG C.UTF-8 \
    --setenv RL_BUILD_SHA "${RL_BUILD_SHA:-$(git rev-parse --short=12 HEAD)}" \
    --setenv RL_WORK_TROUBLE "${RL_WORK_TROUBLE:-0}" --setenv RL_WORK_PICTURE "${RL_WORK_PICTURE:-1080 60}" \
    --chdir /src tests/linux/session.sh /work/session -- python3 tests/linux/work.py \
    3<<<"runner:x:$EUID:$(id -g):Runner:/work/home:/bin/bash" \
    4<<<"runner:x:$(id -g):" 5<<<"$(dbus-uuidgen)" 6<<<"127.0.0.1 localhost"
