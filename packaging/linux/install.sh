#!/bin/sh
# Installs Rubylight on Linux, or updates it to the newest release:
#
#   curl -fsSL https://rubylight.de/install.sh | sh
#
# It downloads the package for this distribution from GitHub, checks it and hands it to the
# package manager, which asks for your password. On SteamOS, whose system is read-only, it goes to
# your home folder and needs no password. Where the optional rubylight-gamescope is installed, its
# package of the same release comes along.
set -eu

repository=https://github.com/RamazanKara/Rubylight

stop() {
	printf '\n%s\n' "$1" >&2
	exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

# The installed version of rubylight-gamescope, or nothing.
gamescope_version() {
	case $format in
	deb) said=$(dpkg-query --show --showformat='${db:Status-Status} ${Version}' rubylight-gamescope 2>/dev/null) ;;
	rpm) said=$(rpm -q --qf 'installed %{VERSION}' rubylight-gamescope 2>/dev/null) ;;
	*) said=$(pacman -Q rubylight-gamescope 2>/dev/null) ;;
	esac || return 0
	case $said in 'installed '* | 'rubylight-gamescope '*) said=${said#* } && echo "${said%%-*}" ;; esac
}

# The names of the packages built for this system, as a pattern. The host's updates choose by the same
# rule (gamescope_asset in rust/host/stream/src/updater/package.rs).
gamescope_systems() (
	. /etc/os-release
	case "$format ${ID:-}" in
	pkg.tar.zst*) echo 'arch[0-9.]*' ;;
	*' opensuse-tumbleweed') echo 'opensuse-tumbleweed[0-9.]*' ;;
	*)
		# What builds on Ubuntu or Fedora mostly keeps their version numbers. Linux Mint doesn't.
		[ "${UBUNTU_CODENAME:-}" != noble ] || printf 'ubuntu24.04\|'
		for id in ${ID_LIKE:-}; do printf '%s\|' "$id${VERSION_ID:-}"; done
		echo "${ID:-}${VERSION_ID:-}"
		;;
	esac
)

# Downloads the package of rubylight-gamescope for this system and names it in $gamescope. Says in
# $kept why there is none.
get_gamescope() {
	kept="Rubylight Gamescope stays at $old: its package for ${tag#v} could not be downloaded yet. To get it, run this again later."
	curl -fsSL -O "$repository/releases/download/$tag/SHA256SUMS-gamescope" 2>/dev/null || return 0
	name=$(sed 's/^[^ ]* [ *]//' SHA256SUMS-gamescope |
		grep -x "rubylight-gamescope-${tag#v}-\($(gamescope_systems)\)-x86_64\.$format" | head -n1)
	if [ -z "$name" ]; then
		kept="Rubylight Gamescope stays at $old: release ${tag#v} has no package of it for this distribution. See $repository/blob/main/docs/linux.md#gamescope"
		return 0
	fi
	curl -fsSL -O "$repository/releases/download/$tag/$name" || return 0
	grep "[ *]$name\$" SHA256SUMS-gamescope | sha256sum -c --quiet - || return 0
	gamescope=$name kept=
}

# Runs the package manager's command $@ once with all packages. When they don't go in together,
# Rubylight goes in alone.
packages() {
	if [ -n "$gamescope" ]; then
		! "$@" "$folder/$package" "$folder/$gamescope" || return 0
		gamescope_refused
	fi
	"$@" "$folder/$package"
}
gamescope_refused() {
	kept="Rubylight Gamescope stays at $old: its new package could not be installed on this system."
}
# The same for image-based systems, where a package replaces the one before it by name.
image_packages() {
	before=
	! rpm -q rubylight >/dev/null 2>&1 || before=rubylight
	if [ -n "$gamescope" ]; then
		! $root rpm-ostree uninstall $before rubylight-gamescope --install "$folder/$package" --install "$folder/$gamescope" || return 0
		gamescope_refused
	fi
	if [ -n "$before" ]; then
		$root rpm-ostree uninstall rubylight --install "$folder/$package"
	else
		$root rpm-ostree install --idempotent "$folder/$package"
	fi
}

# A function, so that a download that breaks off half-way runs nothing.
main() {
	guide="See $repository/blob/main/docs/linux-install.md"
	[ "$(uname -s) $(uname -m)" = 'Linux x86_64' ] || stop "Rubylight's packages are for Linux on 64-bit Intel and AMD processors. $guide"
	has curl || stop 'Install curl first, then run this again.'
	glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed 's/^glibc //')
	[ "$(printf '%s\n' 2.39 "${glibc:-0}" | sort -V | head -n1)" = 2.39 ] ||
		stop "This distribution is too old for the package. It needs Ubuntu 24.04, Debian 13, Fedora 40 or newer. $guide"

	# By name, because apt, dnf and pacman can also be installed on the others.
	image=
	[ ! -e /run/ostree-booted ] || image=image
	case "$image $(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}") " in
	*' nixos '*) stop "On NixOS, install Rubylight with its flake instead of this script. See $repository/blob/main/docs/linux-nixos.md" ;;
	*' steamos '*) format=pkg.tar.zst manager=home ;;
	image*) format=rpm manager=rpm-ostree ;;
	*' debian '* | *' ubuntu '*) format=deb manager=apt ;;
	*' arch '*) format=pkg.tar.zst manager=pacman ;;
	*suse*) format=rpm manager=zypper ;;
	*' fedora '* | *' rhel '*) format=rpm manager=dnf ;;
	*) stop "There is no package for this distribution. $guide" ;;
	esac

	latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repository/releases/latest") || stop 'GitHub did not answer. Try again later.'
	tag=${latest##*/}
	package=rubylight-${tag#v}-linux-x86_64.$format
	folder=$(mktemp -d)
	trap 'rm -rf "$folder"' EXIT
	# The package manager reads the file as another user.
	chmod 755 "$folder"
	cd "$folder"
	echo "Downloading Rubylight ${tag#v}"
	curl -fsSL -O "$repository/releases/download/$tag/SHA256SUMS-linux" ||
		stop "Release ${tag#v} has no Linux packages. $guide"
	curl -fL --progress-bar -O "$repository/releases/download/$tag/$package" || stop 'The download broke off. Try again.'
	grep " $package\$" SHA256SUMS-linux | sha256sum -c --quiet - || stop 'The download is damaged. Try again.'

	gamescope= kept= old=
	[ $manager = home ] || old=$(gamescope_version)
	if [ -n "$old" ] && [ "$old" != "${tag#v}" ] &&
		[ "$(printf '%s\n' "$old" "${tag#v}" | sort -V | head -n1)" = "$old" ]; then
		get_gamescope
	fi

	new=true start=rubylight-start
	[ ! -e /usr/lib/rubylight/package ] || new=false
	if [ $manager = home ]; then
		[ "$(id -u)" != 0 ] || stop 'Run this without sudo, as the user whose desktop you want to stream.'
		home=$HOME/.local/lib/rubylight
		[ ! -e "$home/app" ] || new=false
		start=$HOME/.local/bin/rubylight-start
	elif [ "$(id -u)" = 0 ]; then
		root=
	elif has sudo; then
		root=sudo
	else
		stop "Run this as root, or install sudo: $manager needs it."
	fi
	case $manager in
	home)
		bsdtar -xOf "$folder/$package" usr/lib/rubylight/rubylight-home >"$folder/rubylight-home"
		sh "$folder/rubylight-home" update "$folder/$package"
		[ -e /etc/udev/rules.d/60-rubylight-input.rules ] || printf '\nPlayStation and Nintendo controllers of your devices are Xbox controllers here until you run:\n  ~/.local/bin/rubylight-home controllers\nIt explains what it changes and asks for your password. Xbox controllers need nothing.\n'
		;;
	apt)
		$root apt-get update -q || true
		packages $root apt-get install -y
		;;
	pacman)
		packages $root pacman -U --noconfirm ||
			stop "pacman did not install it. If it couldn't find some files, update the system with sudo pacman -Syu and run this again."
		;;
	dnf)
		packages $root dnf install -y
		if ! rpm -q mesa-va-drivers-freeworld >/dev/null 2>&1; then
			printf '\nNote: Fedora leaves H.264 and HEVC hardware encoding out of its default Mesa package.\nFor AMD hardware encoding, install mesa-va-drivers-freeworld from RPM Fusion: %s/blob/main/docs/linux-install.md\n' "$repository"
		fi
		;;
	zypper) packages $root zypper --non-interactive install --allow-unsigned-rpm ;;
	rpm-ostree)
		image_packages
		[ -z "$kept" ] || printf '\n%s\n' "$kept"
		printf '\nRubylight %s is installed. Restart the PC and open Rubylight from the applications menu. If Steam starts in Game Mode, switch to Desktop Mode first.\n' "${tag#v}"
		exit 0
		;;
	esac
	[ -z "$kept" ] || printf '\n%s\n' "$kept"

	# Also over a profile from before, for which the first launch leaves the start with the desktop alone.
	if $new && [ "$(id -u)" != 0 ]; then
		systemctl --user daemon-reload && systemctl --user enable --quiet rubylight.service || true
	fi
	if [ "$(id -u)" != 0 ] && systemctl --user is-active --quiet rubylight.service; then
		systemctl --user daemon-reload
		systemctl --user restart rubylight.service
		printf '\nRubylight %s is installed and running.\n' "${tag#v}"
	elif [ "$(id -u)" != 0 ] && [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ]; then
		printf '\nRubylight %s is installed. Opening the console in your browser.\n' "${tag#v}"
		$start
		if $new; then
			printf 'The browser warns once, because the page comes from your own PC: choose Advanced, then continue.\nSet a password there. The page then shows how to connect your TV, phone or handheld.\n'
		fi
	else
		printf '\nRubylight %s is installed. Open it from the applications menu.\n' "${tag#v}"
	fi
}
main
