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
# The musl headers declare termios, but the guest has no select/tcsetattr.
sed -i 's/^check_headers termios.h$/disable termios_h/' configure
cc=${FFMPEG_CC:-$root/tools/potom-clang}
# Keep the cross build isolated from the host SDL installation.
export PKG_CONFIG_LIBDIR="$work"
unset PKG_CONFIG_PATH
cat >sdl2.pc <<EOF
Name: sdl2
Description: Potom SDL2
Version: $(cat "$root/build/sdl2/version")
Cflags: -I$root/build/sdl2/include/SDL2
Libs: $root/build/sdl2/lib/libSDL2.a
EOF
# Userspace starts at 0x8000000000. Inline x86 assembly needs PIC to avoid
# absolute 32-bit relocations in libswscale.
./configure --prefix="$out" --enable-cross-compile --arch=x86_64 --target-os=none \
    --cc="$cc" --ld="$cc" --disable-autodetect --disable-everything \
    --pkg-config=pkg-config --enable-sdl2 --enable-ffmpeg --enable-ffprobe --enable-ffplay --disable-doc --disable-network --disable-avdevice \
    --enable-avfilter --enable-pic --enable-asm --enable-x86asm --enable-runtime-cpudetect --enable-pthreads \
    --disable-debug --enable-protocol=file --enable-demuxer=wav,rawvideo,mov,matroska,mp3,flac,ogg,yuv4mpegpipe \
    --enable-muxer=wav,rawvideo,flac,null,yuv4mpegpipe --enable-encoder=pcm_s16le,rawvideo,flac,wrapped_avframe \
    --enable-parser=h264,mpegaudio,aac,flac,vorbis --enable-filter=scale,aresample,volume \
    --enable-decoder=pcm_s16le,rawvideo,h264,aac,mp3float,flac,vorbis,vp8,vp9 || { cp ffbuild/config.log "$out/"; tail -60 ffbuild/config.log; exit 1; }
for program in FFMPEG FFPROBE FFPLAY; do
    grep -qx "CONFIG_${program}=yes" ffbuild/config.mak || { echo "$program unavailable"; exit 1; }
done
make -j"${FFMPEG_JOBS:-6}" install-libs install-headers install-progs
cp COPYING.LGPLv2.1 ffbuild/config.log "$out/"
