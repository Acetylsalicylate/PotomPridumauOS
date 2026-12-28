#!/bin/bash
set -euo pipefail
root=$PWD
version=2.32.10
archive=SDL2-$version.tar.gz
out=$root/build/sdl2
port=$root/userspace/sdl2
mkdir -p "$out"/{include/SDL2,lib}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
if [[ ! -f build/$archive ]]; then
    curl -fsSL --retry 2 "https://www.libsdl.org/release/$archive" -o "$work/$archive"
    mv "$work/$archive" build/
fi
echo "5f5993c530f084535c65a6879e9b26ad441169b3e25d789d83287040a9ca5165  build/$archive" | sha256sum -c -
tar xf build/"$archive" -C "$work" --strip-components=1
cd "$work"
cp "$port/SDL_config.h" include/
# Register native drivers, disable unsupported POSIX facilities and dynapi,
# and match SDL's LP64 scan types without aliasing long and long long.
patch -s -p1 < "$port/port.patch"
sources=(src/*.c src/{atomic,audio,cpuinfo,events,file,libm,stdlib,render,render/software,video,video/yuv2rgb,timer,thread}/*.c
    src/{joystick,joystick/dummy,haptic,haptic/dummy,sensor,sensor/dummy,locale,locale/dummy,misc,misc/dummy,loadso/dummy,power}/*.c
    src/thread/pthread/SDL_sys{cond,mutex,thread,tls}.c src/thread/generic/SDL_syssem.c
    "$port"/*.c)
printf '%s\0' "${sources[@]}" | xargs -0 -P "${SDL_JOBS:-8}" -n1 \
    "$root/tools/potom-clang" -O2 -pthread -std=gnu11 -D_exit=potom_exit -Iinclude -Isrc -I"$root/userspace/libcxx/include" -c
ar rcs libSDL2.a ./*.o
cp include/*.h "$out/include/SDL2/"
cp LICENSE.txt "$out/"
echo "$version" > "$out/version"
cp libSDL2.a "$out/lib/"
