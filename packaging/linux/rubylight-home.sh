#!/bin/sh
# Rubylight in the home folder, for a system that takes no packages (SteamOS). It is part of the
# release package, and install.sh and the updates in the console run it.
#
#   rubylight-home update FILE  install the release package FILE; the version before stays
#   rubylight-home back         return to the version before
#   rubylight-home controllers  let PlayStation and Nintendo controllers be themselves; asks for your password
#   rubylight-home remove       remove Rubylight; settings and pairings stay
set -eu

home=$(cd "$HOME" && pwd -P)
base=$home/.local/lib/rubylight
app=$base/app
data=${XDG_DATA_HOME:-$home/.local/share}

stop() {
	printf '%s\n' "$1" >&2
	exit 1
}

# What the desktop, systemd and games look for in fixed places, with the paths of this copy.
register() {
	mkdir -p "$home/.local/bin" "$data/systemd/user" "$data/applications" \
		"$data/icons/hicolor/scalable/apps" "$data/vulkan/implicit_layer.d"
	for name in rubylight rubylight-start rubylight-mcp; do
		ln -sfn "$app/bin/$name" "$home/.local/bin/$name"
	done
	ln -sfn "$app/lib/rubylight/rubylight-home" "$home/.local/bin/rubylight-home"
	paths="s|/usr/lib/rubylight|$app/lib/rubylight|; s|/usr/bin/|$app/bin/|"
	sed "$paths" "$app/lib/systemd/user/rubylight.service" >"$data/systemd/user/rubylight.service"
	for name in rubylight rubylight-host; do
		sed "$paths" "$app/share/applications/$name.desktop" >"$data/applications/$name.desktop"
	done
	cp "$app/share/icons/hicolor/scalable/apps/rubylight.svg" "$data/icons/hicolor/scalable/apps/"
	sed "s|\"librubylight|\"$app/lib/librubylight|" \
		"$app/share/vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json" \
		>"$data/vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json"
	systemctl --user daemon-reload || true
}

# Points $base/$1 at the copy $2 in one step, so that whatever interrupts it, one complete version
# is in use.
point() {
	ln -sfn "$2" "$base/$1.next"
	mv -T "$base/$1.next" "$base/$1"
}

# Takes the copy $1 into use and keeps the one before for `back`. That one waits as previous.next
# until the switch is made: a run that is interrupted on the way loses neither.
use() {
	ln -sfn "$(readlink "$app")" "$base/previous.next"
	point app "$1"
	settle
}

# Finishes or forgets the switch that previous.next was made for.
settle() {
	[ -L "$base/previous.next" ] || return 0
	if [ "$(readlink "$base/previous.next")" = "$(readlink "$app")" ]; then
		rm "$base/previous.next"
	else
		mv -T "$base/previous.next" "$base/previous"
	fi
}

update() {
	new=$(mktemp -d "$base/copy.XXXXXX")
	next=$new/lib/rubylight/rubylight-home
	if ! bsdtar -xf "$1" -C "$new" --strip-components 1 usr || [ ! -x "$next" ]; then
		# On a full disk every further try would take more of it.
		rm -rf "$new"
		stop 'Rubylight could not be unpacked. Check the free space in your home folder and try again.'
	fi
	# The new version knows best what belongs to it.
	exec "$next" switch
}

# Takes the copy this file belongs to into use.
switch() {
	new=$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd -P)
	version=$(sed 's/^[^ ]* //' "$new/lib/rubylight/package")
	printf 'home %s\n' "$version" >"$new/lib/rubylight/package"
	settle
	# A PC that loses its power right after this starts from complete files.
	sync -f "$new"
	# The same version once more doesn't push out the one before.
	if [ -e "$app" ] && ! grep -qx "home $version" "$app/lib/rubylight/package"; then
		use "${new##*/}"
	else
		point app "${new##*/}"
	fi
	register
	for copy in "$base"/copy.*; do
		case ${copy##*/} in
		"$(readlink "$app")" | "$(readlink "$base/previous")") ;;
		*) rm -rf "$copy" ;;
		esac
	done
}

back() {
	settle
	# An update of an earlier version that was interrupted can have left both on the same copy.
	if [ ! -e "$base/previous" ] || [ "$(readlink "$base/previous")" = "$(readlink "$app")" ]; then
		stop 'There is no version before this one.'
	fi
	use "$(readlink "$base/previous")"
	register
	# After a version that kept failing, systemd wouldn't start any.
	systemctl --user reset-failed rubylight.service || true
	# One that doesn't start with the desktop may run all the same.
	if systemctl --user --quiet is-enabled rubylight.service ||
		systemctl --user --quiet is-active rubylight.service; then
		systemctl --user restart rubylight.service
	fi
	printf 'This is Rubylight %s again.\n' "$(sed 's/^home //' "$app/lib/rubylight/package")"
}

controllers() {
	cat <<'TEXT'
Without this step, every controller of your devices is an Xbox controller on this PC. With it, a
PlayStation or Nintendo controller keeps its motion sensors, its touchpad and its own buttons.

It gives the user at this PC access to /dev/uhid and adds these files, so sudo asks for your password:
  /etc/udev/rules.d/60-rubylight-input.rules
  /etc/modules-load.d/rubylight.conf
  /etc/atomic-update.conf.d/rubylight.conf (keeps the other two when SteamOS updates itself)
TEXT
	case "$(passwd -S 2>/dev/null)" in
	*' NP '*) stop 'Your user has no password yet. Set one with passwd, then run this again.' ;;
	esac
	sudo sh -eu -c '
		cp "$1/lib/udev/rules.d/60-rubylight-input.rules" /etc/udev/rules.d/
		cp "$1/lib/modules-load.d/rubylight.conf" /etc/modules-load.d/
		if [ -d /etc/atomic-update.conf.d ]; then
			printf "%s\n" /etc/udev/rules.d/60-rubylight-input.rules /etc/modules-load.d/rubylight.conf \
				>/etc/atomic-update.conf.d/rubylight.conf
		fi
		modprobe -a uinput uhid || true
		udevadm control --reload
		udevadm trigger --action=add --name-match=uhid' sh "$app"
	echo 'Done. It counts from the next stream on.'
}

remove() {
	systemctl --user disable --now rubylight.service || true
	for name in rubylight rubylight-start rubylight-mcp rubylight-home; do
		rm -f "$home/.local/bin/$name"
	done
	rm -f "$data/systemd/user/rubylight.service" "$data/applications/rubylight.desktop" \
		"$data/applications/rubylight-host.desktop" "$data/icons/hicolor/scalable/apps/rubylight.svg" \
		"$data/vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json"
	rm -rf "$base"
	systemctl --user daemon-reload || true
	echo 'Rubylight is removed. Your settings and pairings stay in ~/.config/rubylight and ~/.local/share/rubylight.'
	if [ -e /etc/udev/rules.d/60-rubylight-input.rules ]; then
		echo 'The files for controllers are still in /etc. To remove them too:'
		echo '  sudo rm /etc/udev/rules.d/60-rubylight-input.rules /etc/modules-load.d/rubylight.conf /etc/atomic-update.conf.d/rubylight.conf'
	fi
}

# Everything is read by now: the commands move or remove this file.
main() {
	[ "$(id -u)" != 0 ] || stop 'Run this without sudo, as the user whose desktop you want to stream.'
	case $home in
	*[!A-Za-z0-9/._-]*) stop "Rubylight can't be installed in a home folder with this name: $home" ;;
	esac
	case "${1:-}" in
	update | back | remove)
		# One at a time. The new version's own script runs under the lock of the one that called it.
		if [ -z "${RUBYLIGHT_HOME_LOCK:-}" ]; then
			mkdir -p "$base"
			exec 9>"$base/lock"
			flock -w 600 9 || stop 'Another update of Rubylight is still running.'
			export RUBYLIGHT_HOME_LOCK=1
		fi
		;;
	esac
	case "${1:-}" in
	update) update "${2:?the release package}" ;;
	switch | back | controllers | remove) "$1" ;;
	*) stop 'usage: rubylight-home update FILE | back | controllers | remove' ;;
	esac
	exit
}
main "$@"
