#!/bin/sh
# SPDX-License-Identifier: MIT
set -eu

root=$1
src=$(cd "$(dirname "$0")" && pwd)
out=$root/build/ruxnmft
mingw=$root/.tools/llvm-mingw/bin
mkdir -p "$out"

cflags="-O2 -Wall -Wextra -Werror -I$src"
libs="-lmfplat -lmfuuid -lole32 -ladvapi32 -luuid"

"$mingw/aarch64-w64-mingw32-clang" $cflags -shared "$src/ruxnmft.c" "$src/ruxnmft_vdec.c" "$src/ruxnmft.def" \
    -o "$out/ruxnmft.dll" $libs
"$mingw/x86_64-w64-mingw32-clang" $cflags -shared "$src/ruxnmft.c" "$src/ruxnmft_vdec.c" "$src/ruxnmft.def" \
    -o "$out/ruxnmft-x64.dll" $libs
"$mingw/i686-w64-mingw32-clang" $cflags -shared -Wl,--kill-at "$src/ruxnmft.c" "$src/ruxnmft_vdec.c" "$src/ruxnmft.def" \
    -o "$out/ruxnmft32.dll" $libs
"$mingw/aarch64-w64-mingw32-clang++" -O2 -Wall -Wextra -Werror -mconsole "$src/vtprobe.cpp" \
    -o "$out/vtprobe.exe" -ld3d11 -ldxguid -lmfplat -lmfuuid -lole32 -luuid

echo "built $out/ruxnmft*.dll and vtprobe.exe"
