#!/bin/bash
set -euo pipefail
root=$PWD
out=$root/build/ffmpeg
archive=ffmpeg-9.1.tar.xz
sha=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
if [[ ! -f build/$archive ]]; then
    curl -fsSL --retry 2 "https://deb.debian.org/debian/pool/main/f/ffmpeg/ffmpeg_9.1.orig.tar.xz" -o "$work/$archive" ||
        curl -fsSL --retry 2 "https://ffmpeg.org/releases/$archive" -o "$work/$archive"
    echo "$sha  $work/$archive" | sha256sum -c -
    mv "$work/$archive" build/
fi
echo "$sha  build/$archive" | sha256sum -c -
tar -xf "build/$archive" -C "$work" --strip-components=1
cd "$work"
cc=${FFMPEG_CC:-$root/tools/potom-clang}
./configure --prefix="$out" --enable-cross-compile --arch=x86_64 --target-os=none \
    --cc="$cc" --ld="$cc" --disable-autodetect --disable-everything \
    --disable-programs --disable-doc --disable-network --disable-avdevice \
    --disable-avfilter --disable-asm --disable-pthreads \
    --disable-debug --enable-protocol=file --enable-demuxer=wav \
    --enable-decoder=pcm_s16le,rawvideo || { tail -60 ffbuild/config.log; exit 1; }
make -j"${FFMPEG_JOBS:-6}" install-libs install-headers
cp COPYING.LGPLv2.1 ffbuild/config.log "$out/"
