#!/bin/sh
# Draws Nightjar's own screens for the README's pictures:
#
#   docs/media/capture_apps.sh <captures>
#
# The apps' tests paint them, in a checkout of this commit that is gone again afterwards. apps/android.txt and
# apps/desktop.txt name the scenes, and apps/scenes.patch teaches the tests what those need: the PCs' names, a phone's
# system bars, another device that plays, and something for the scanner to see. Needs the Android SDK and Rust.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
mkdir -p "$1/app" "$1/desktop"
captures=$(cd "$1" && pwd)
checkout=$captures/checkout
git -C "$repo" worktree add --quiet --detach "$checkout" HEAD
trap 'git -C "$repo" worktree remove --force "$checkout"' EXIT
git -C "$checkout" apply "$here/apps/scenes.patch"
cp "$here/apps/android.txt" "$captures/app/scenes.txt"
cp "$here/apps/desktop.txt" "$captures/desktop/scenes.txt"
(cd "$checkout/client" && NIGHTJAR_PREVIEW_OUTPUT=$captures/app ./gradlew --no-daemon :app:testDebugUnitTest --tests '*.demo.DesignShotsTest')
(cd "$checkout" && NIGHTJAR_SHOTS=$captures/desktop python3 tools/dev.py cargo --client -- test --locked -p nightjar-desktop-ui --lib scene_screenshots -- --ignored)
