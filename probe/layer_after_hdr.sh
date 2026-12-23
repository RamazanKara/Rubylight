#!/usr/bin/env bash
# Test only, never merged (#315): does Nightjar's SDR picture get its layer back after an HDR one, with the
# SDL it ships? Usage: layer_after_hdr.sh <commit> [broken]. "broken" takes the call of leave_hdr out.
#
# The rule, written before the first run:
#   commit as it is   "layer" must pass, and "picture" must say SAME AFTER HDR.
#   broken            "layer" must fail. "picture" should say OTHER COLORS AFTER HDR. If it doesn't, this Mac's
#                     screenshots can't show the fault, and only "layer" counts for the commit.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 2
commit=$1; how=${2:-as it is}; media=client/protocol/desktop-media
git checkout -q "$commit" -- client || exit 2
mkdir -p $media/examples && cp probe/layer_after_hdr.rs $media/examples/ || exit 2
HOW=$how python3 - $media/src <<'P' || exit 2
import os, pathlib, sys
src = pathlib.Path(sys.argv[1])
def change(name, old, new):
    text = (src / name).read_text()
    assert text.count(old) == 1, (name, old, text.count(old))
    (src / name).write_text(text.replace(old, new))
change('stream/macos_video_check.rs', '\nfn check_layer_after_hdr(', '\npub fn check_layer_after_hdr(')
change('stream/mod.rs', 'pub use present::macos_video_check::run as check_metal;',
       'pub use present::macos_video_check::{check_layer_after_hdr, run as check_metal};')
if os.environ['HOW'] == 'broken':
    change('sdl/renderer.rs', '&& crate::mac_layer::leave_hdr(layer)', '&& layer.as_ptr().is_null()')
P
echo "@@ $commit, $how"; git diff --stat "$commit" -- client | cat
[ "${PREPARE_ONLY:-0}" = 1 ] && exit 0
cd client/protocol || exit 2
prefix=$(desktop-media/macos-deps.sh "$PWD/target/macos-native") || exit 2
export NIGHTJAR_FFMPEG_DIR="$prefix" PKG_CONFIG_PATH="$prefix/lib/pkgconfig" PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
# With the desktop crate, for the objc2 features the app has.
cargo build --locked -p nightjar-desktop -p nightjar-desktop-media --features nightjar-desktop/demo-library --example layer_after_hdr || exit 2
run=target/debug/examples/layer_after_hdr
$run layer 2>&1; layer=$?; echo "@@ layer exit $layer"
$run picture 2>&1 | tee "$RUNNER_TEMP/picture.txt"; echo "@@ picture exit ${PIPESTATUS[0]}"
if [ "$how" = broken ]; then
  grep -q "OTHER COLORS AFTER HDR" "$RUNNER_TEMP/picture.txt" || echo "@@ screenshots don't show the fault here: only the layer check counts"
  [ $layer != 0 ] && echo "@@ RESULT $commit $how: fails, as it must" && exit 0
  echo "@@ RESULT $commit $how: PASSES, SO THE CHECK SHOWS NOTHING"; exit 1
fi
[ $layer = 0 ] && grep -q "SAME AFTER HDR" "$RUNNER_TEMP/picture.txt" && echo "@@ RESULT $commit $how: passes" && exit 0
echo "@@ RESULT $commit $how: DOES NOT PASS"; exit 1
