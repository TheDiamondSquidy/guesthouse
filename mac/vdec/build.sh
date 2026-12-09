#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here/../../target/mac-helpers}
mkdir -p "$out"

xcrun clang -arch arm64 -O2 -Wall -Wextra -Werror -fobjc-arc \
    "$here/guesthouse_vdec.m" \
    -framework Foundation -framework CoreFoundation -framework CoreMedia \
    -framework CoreVideo -framework VideoToolbox \
    -o "$out/guesthouse-vdec"

codesign --force --options runtime --sign - "$out/guesthouse-vdec"
echo "built $out/guesthouse-vdec"
