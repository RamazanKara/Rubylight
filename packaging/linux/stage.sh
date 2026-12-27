#!/usr/bin/env bash
# Stage a Linux package under an empty root. The package manager owns removal.
set -euo pipefail
umask 022
build=$(realpath -e "${1:?expected a build directory}")
dest=$(realpath -e "${2:?expected an empty staging directory}")
cd "$(dirname "$0")/../.."
version=${3:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)}
if [[ $dest == / || -e $dest/usr || -L $dest/usr ]]; then
  echo "Use a fresh staging directory." >&2
  exit 1
fi

sdk=$build/pyrowave
web=$build/web
info=$sdk/share/pyrowave-shared/build-info.txt
# Catch stale binaries, missing web entry points and incomplete SDK installations
# before packaging anything, including when using makepkg --repackage.
[[ $("$build/bin/butterpollo" --version) == "butterpollo $version" &&
   $("$build/bin/rubylight-mcp" --version) == "rubylight-mcp $version" ]] ||
  { echo "Rebuild the Rubylight $version binaries before packaging." >&2; exit 1; }
[[ -f $web/dist/.rubylight-target && $(<"$web/dist/.rubylight-target") == linux ]] ||
  { echo "Rebuild the console with RUBYLIGHT_TARGET=linux before packaging." >&2; exit 1; }
for entry in "$web/dist/"{,guest/,play/,work/}index.html; do
  [[ -s $entry ]] || { echo "Missing console page $entry" >&2; exit 1; }
done
commit=$(sed -n 's/^PINNED_COMMIT=//p' rust/tools/build_pyrowave.sh)
patches=$(cat rust/codec-patches/pyrowave/*.patch | git -C "$build" hash-object --stdin)
if ! grep -qxF "pyrowave_commit=$commit" "$info" ||
   ! grep -qxF 'platform=linux' "$info" ||
   ! grep -qxF "patch_sha256=$patches" "$info" ||
   ! readelf -d "$sdk/lib/libpyrowave-shared.so.1" | grep -E '\(SONAME\).*\[libpyrowave-shared\.so\.1\]' >/dev/null; then
  echo "Rebuild the pinned Linux PyroWave SDK before packaging." >&2
  exit 1
fi

prefix=$dest/usr
runtime=$prefix/lib/rubylight
licenses=$prefix/share/licenses/rubylight
assets=$prefix/share/rubylight/assets
install -Dm755 -t "$runtime" "$build/bin/"{butterpollo,butterpollo-start} "$sdk/lib/libpyrowave-shared.so.1"
install -Dm755 -t "$prefix/bin" "$build/bin/rubylight-mcp"
ln -s ../lib/rubylight/butterpollo "$prefix/bin/rubylight"
ln -s ../lib/rubylight/butterpollo-start "$prefix/bin/rubylight-start"

install -Dm755 -t "$prefix/lib" "$build/bin/librubylight_linux_limiter.so"
install -Dm644 -t "$prefix/share/vulkan/implicit_layer.d" rust/linux/limiter/VkLayer_rubylight_limiter.json
install -Dm644 -t "$prefix/lib/systemd/user" packaging/linux/rubylight.service
install -Dm644 -t "$prefix/lib/udev/rules.d" packaging/linux/60-rubylight-input.rules
install -Dm644 packaging/linux/rubylight-modules.conf "$prefix/lib/modules-load.d/rubylight.conf"
install -Dm644 -t "$prefix/share/applications" packaging/linux/*.desktop
install -Dm644 www/public/favicon.svg "$prefix/share/icons/hicolor/scalable/apps/rubylight.svg"

# Leave the optional extension outside GNOME Shell's search path until the user opts in.
gnome=$prefix/share/rubylight/gnome
install -Dm644 -t "$gnome" packaging/linux/gnome/README.md
install -Dm644 -t "$gnome/windows@rubylight.local" packaging/linux/gnome/windows@rubylight.local/{extension.js,metadata.json}

install -d "$assets/web"
cp -r rust/assets/package/. "$assets/"
cp -r "$web/dist/." "$assets/web/"
rm -- "$assets/web/.rubylight-target"
install -Dm644 -t "$licenses" LICENSE NOTICE rust/THIRD_PARTY.md Cargo.lock "$build/rust-dependencies.json" \
  rust/core/media-policy/src/audio_dsp/LICENSE-SADIE-II.txt "$web/public/licenses/Figtree-OFL.txt" "$web/public/licenses/FSR1-MIT.txt"
install -Dm644 "$web/node_modules/svelte/LICENSE.md" "$licenses/Svelte-MIT.md"
sed '/^ \*\//q' rust/windows/abi/include/dynlink_cuda.h >"$licenses/dynlink_cuda.h.txt"
install -Dm644 -t "$licenses/pyrowave" "$sdk/share/licenses/pyrowave/"{LICENSE,LICENSE.Granite,LICENSE.volk.md} "$info"
install -Dm644 -t "$prefix/share/doc/rubylight" docs/linux*.md
