#!/bin/sh
# Virtual keyboards, mice and controllers work at once, without a restart: load their modules and
# let udev give the signed-in user access.
PATH="${PATH:+$PATH:}/usr/sbin:/sbin"
modprobe -a uinput uhid 2>/dev/null
udevadm control --reload 2>/dev/null
# One by one: udevadm gives up at the first device a kernel doesn't have.
for device in uinput uhid; do
	udevadm trigger --action=add --name-match=$device 2>/dev/null
done
# `trigger --settle` can miss its own event and then never returns (systemd#29863), which holds the
# package manager and the update for good. This waits for the same events, but not without an end.
timeout 15 udevadm settle --timeout=10 2>/dev/null
setcap cap_sys_nice=ep /usr/lib/rubylight/rubylight-encode-worker 2>/dev/null || echo "Rubylight GPU worker unavailable. Normal GPU priority remains available."
exit 0
