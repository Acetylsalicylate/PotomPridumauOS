#!/bin/bash
# Configure only static target libraries. TableGen always runs on the host.
set -euo pipefail
src=$PWD/build/llvm-src
host=$PWD/build/llvm-config
out=$PWD/build/llvm-native
lib=$PWD/build/llvm/ziglang/lib
port=$PWD/userspace/clang/native
triple=x86_64-unknown-none-elf
cc=${POTOM_CLANG:-clang-19}
cxx=${POTOM_CLANGXX:-clang++-19}
python3 tools/llvm-overlay.py
common="-D__potom__ -D__unix__ -D_GNU_SOURCE -fno-stack-protector -mno-red-zone -ffunction-sections -fdata-sections -fvisibility=hidden -nostdinc -ivfsoverlay $out/overlay/files.json"
system="-isystem $lib/include -isystem $lib/libc/include/x86_64-linux-musl -isystem $lib/libc/include/generic-musl"
cxxflags="-fno-exceptions -fno-rtti -fvisibility-inlines-hidden -include __config_site -include endian.h -isystem $port/include -isystem $lib/libcxx/include"

# Header declarations are not a feature test for our freestanding libc.
# Avoid static try-compile reporting optional Unix services as linkable.
absent=()
for feature in LIBPTHREAD PTHREAD_H PTHREAD_GETNAME_NP PTHREAD_SETNAME_NP \
    LIBDL DLFCN_H DLOPEN DLADDR LINK_H LIBRT BUILTIN_THREAD_POINTER DECL_ARC4RANDOM \
    REGISTER_FRAME DEREGISTER_FRAME _UNWIND_BACKTRACE GETRUSAGE SETRLIMIT GETRLIMIT \
    SYS_RESOURCE_H FUTIMENS FUTIMES SIGALTSTACK POSIX_SPAWN SBRK SETENV SYS_IOCTL_H \
    TERMIOS_H FENV_H DECL_FE_ALL_EXCEPT DECL_FE_INEXACT MALLINFO MALLINFO2; do
    absent+=("-DHAVE_$feature=0")
done
cmake -G Ninja -S "$src/llvm" -B "$out" \
    -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
    -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY -DCMAKE_EXPORT_COMPILE_COMMANDS=ON \
    -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" \
    -DCMAKE_C_COMPILER_TARGET="$triple" -DCMAKE_CXX_COMPILER_TARGET="$triple" \
    -DCMAKE_C_FLAGS="$common $system" -DCMAKE_CXX_FLAGS="$common $cxxflags $system" \
    -DCMAKE_BUILD_TYPE=MinSizeRel -DCMAKE_CXX_FLAGS_MINSIZEREL="-Oz -DNDEBUG" \
    -DLLVM_NATIVE_TOOL_DIR="$host/bin" -DLLVM_HOST_TRIPLE="$triple" \
    -DLLVM_DEFAULT_TARGET_TRIPLE="$triple" -DLLVM_TARGETS_TO_BUILD=X86 \
    -DLLVM_ENABLE_PROJECTS="clang;lld" -DLLVM_ENABLE_THREADS=OFF \
    -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
    -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_FFI=OFF \
    -DLLVM_ENABLE_BACKTRACES=OFF -DLLVM_ENABLE_CRASH_OVERRIDES=OFF \
    -DLLVM_ENABLE_UNWIND_TABLES=OFF -DLLVM_ENABLE_Z3_SOLVER=OFF \
    -DLLVM_ENABLE_PLUGINS=OFF -DLLVM_ENABLE_RTTI=OFF -DLLVM_ENABLE_EH=OFF \
    -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_ENABLE_WARNINGS=OFF \
    -DCLANG_ENABLE_STATIC_ANALYZER=OFF -DCLANG_ENABLE_ARCMT=OFF -DCLANG_PLUGIN_SUPPORT=OFF \
    "${absent[@]}" -DPTHREAD_IN_LIBC=0

# Follow CMake's actual dependency graph without building the host-oriented
# executable entry points or the non-ELF linker drivers.
ninja -C "$out" -t query bin/clang-19 bin/lld bin/llvm-ar |
    awk '$2 ~ /^lib\/lib(LLVM.*|clang.*|lldELF|lldCommon)\.a$/ {print $2}
         $1 ~ /\/(cc1as_main|llvm-ar)\.cpp\.o$/ {print $1}' |
    sort -u > "$out/guest-libraries"
grep -qx lib/libclangFrontendTool.a "$out/guest-libraries"
grep -qx lib/liblldELF.a "$out/guest-libraries"
grep -q '/llvm-ar\.cpp\.o$' "$out/guest-libraries"
mapfile -t targets < "$out/guest-libraries"
ninja -C "$out" -j "${CLANG_JOBS:-3}" -k "${CLANG_KEEP_GOING:-1}" "${targets[@]}"
