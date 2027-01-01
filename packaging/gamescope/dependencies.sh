#!/usr/bin/env bash
# Build dependencies in a disposable distribution container.
set -euo pipefail
. /etc/os-release
# A mirror that is away for a moment must not fail the build.
again() {
    for pause in 10 30 60; do
        "$@" && return
        echo "trying again in $pause seconds: ${*:1:4}" >&2
        sleep "$pause"
    done
    "$@"
}
case $ID in
    ubuntu|debian)
        export DEBIAN_FRONTEND=noninteractive
        again apt-get -o Acquire::Retries=3 -o APT::Update::Error-Mode=any update
        again apt-get install -y --no-install-recommends build-essential patchelf ca-certificates git curl \
            meson ninja-build pkg-config cmake glslang-tools libvulkan-dev wayland-protocols \
            libwayland-dev libwayland-bin libpipewire-0.3-dev libei-dev libeis-dev libinput-dev \
            libdecor-0-dev libdrm-dev libxkbcommon-dev libpixman-1-dev libseat-dev libudev-dev \
            libcap-dev libluajit-5.1-dev hwdata libx11-xcb-dev libxcomposite-dev libxdamage-dev \
            libxcursor-dev libxxf86vm-dev libxtst-dev libxres-dev libxmu-dev libxi-dev xwayland \
            libxcb-composite0-dev libxcb-ewmh-dev libxcb-icccm4-dev libxcb-res0-dev \
            libxcb-xfixes0-dev libxcb-render0-dev libffi-dev libexpat1-dev bison libxml2-dev \
            libsdl2-dev libavif-dev python3-mako python3-jinja2 zstd
        ;;
    arch)
        again pacman -Syu --noconfirm --needed base-devel patchelf git curl meson ninja cmake glslang \
            vulkan-headers vulkan-icd-loader wayland wayland-protocols pipewire libei libinput \
            libdecor libdrm libxkbcommon pixman seatd systemd libcap luajit hwdata libx11 \
            libxcomposite libxdamage libxcursor libxxf86vm libxtst libxres libxmu libxi \
            xorg-xwayland xcb-util-wm libxcb sdl2-compat libavif zstd
        ;;
    fedora|opensuse-tumbleweed)
        deps=(patchelf findutils git gcc-c++ meson ninja-build cmake tar gzip zstd bison hwdata
            'pkgconfig(vulkan)' 'pkgconfig(wayland-protocols)' 'pkgconfig(wayland-scanner)'
            'pkgconfig(wayland-client)' 'pkgconfig(libpipewire-0.3)' 'pkgconfig(libeis-1.0)'
            'pkgconfig(libinput)' 'pkgconfig(libdecor-0)' 'pkgconfig(libdrm)' 'pkgconfig(xkbcommon)'
            'pkgconfig(pixman-1)' 'pkgconfig(libseat)' 'pkgconfig(libudev)' 'pkgconfig(libcap)'
            'pkgconfig(luajit)' 'pkgconfig(x11-xcb)' 'pkgconfig(xcomposite)' 'pkgconfig(xdamage)'
            'pkgconfig(xcursor)' 'pkgconfig(xxf86vm)' 'pkgconfig(xtst)' 'pkgconfig(xres)'
            'pkgconfig(xmu)' 'pkgconfig(xi)' 'pkgconfig(xwayland)' 'pkgconfig(xcb-ewmh)'
            'pkgconfig(xcb-icccm)' 'pkgconfig(xcb-res)' 'pkgconfig(xcb-composite)'
            'pkgconfig(xcb-xfixes)' 'pkgconfig(libffi)' 'pkgconfig(expat)' 'pkgconfig(libxml-2.0)'
            'pkgconfig(sdl2)' 'pkgconfig(libavif)')
        if [[ $ID == fedora ]]; then
            again dnf -y install "${deps[@]}" glslang vulkan-headers python3-mako python3-jinja2
        else
            # Nothing comes from these two, and zypper fails when one of them is away.
            zypper --non-interactive modifyrepo --disable repo-non-oss repo-openh264
            again zypper --non-interactive --gpg-auto-import-keys refresh
            again zypper --non-interactive install --no-recommends \
                "${deps[@]/ninja-build/ninja}" glslang-devel vulkan-headers curl python3-Mako python3-Jinja2
        fi
        ;;
    *) echo "Unsupported builder $ID" >&2; exit 1 ;;
esac
