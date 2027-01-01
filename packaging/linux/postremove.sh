#!/bin/sh
# Removing the package takes its udev rules, but the devices keep the group they got from them until
# a restart: its members could still type into the session of whoever sits at the PC. An upgrade
# leaves everything as it is. dpkg says "remove" or "purge", rpm how many versions stay (0), and
# pacman, which asks only when removing, the version.
case "$1" in remove | purge | 0 | [0-9]*.*) ;; *) exit 0 ;; esac
PATH="${PATH:+$PATH:}/usr/sbin:/sbin"
for device in uinput uhid; do
	[ "$(stat -c %G /dev/$device 2>/dev/null)" = rubylight-input ] || continue
	chown root:root /dev/$device
	chmod 0600 /dev/$device
	# What another package's rules give is back at once.
	udevadm control --reload 2>/dev/null
	udevadm trigger --action=add --name-match=$device 2>/dev/null
	timeout 15 udevadm settle --timeout=10 2>/dev/null
done
exit 0
