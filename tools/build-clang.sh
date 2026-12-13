#!/bin/bash
# Host TableGen generates headers. Only potom-clang++ compiles guest objects.
set -euo pipefail
archive=build/llvm-project-19.1.7.tar.gz
src=build/llvm-src
host=build/llvm-config
out=build/clang-port
port=userspace/clang
if [[ ! -f $archive ]]; then
    curl -fL https://codeload.github.com/llvm/llvm-project/tar.gz/refs/tags/llvmorg-19.1.7 -o "$archive.tmp"
    mv "$archive.tmp" "$archive"
fi
echo "59abea1c22e64933fad4de1671a61cdb934098793c7a31b333ff58dc41bff36c  $archive" | sha256sum -c -
if [[ ! -f $src/.extracted ]]; then
    mkdir -p "$src"
    tar -xzf "$archive" -C "$src" --strip-components=1 --wildcards \
        '*/llvm/*' '*/cmake/*' '*/clang/*' '*/third-party/*'
    touch "$src/.extracted"
fi
cmake -S "$src/llvm" -B "$host" -DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_ENABLE_PROJECTS=clang \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS_RELEASE="-O0 -DNDEBUG" \
    -DLLVM_ENABLE_THREADS=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF \
    -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF \
    -DLLVM_ENABLE_RTTI=OFF -DLLVM_ENABLE_EH=OFF -DLLVM_ENABLE_LIBEDIT=OFF \
    -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_FFI=OFF -DLLVM_ENABLE_BACKTRACES=OFF \
    -DLLVM_ENABLE_CRASH_OVERRIDES=OFF -DLLVM_ENABLE_ASSERTIONS=OFF \
    -DLLVM_ENABLE_UNWIND_TABLES=OFF -DLLVM_ENABLE_Z3_SOLVER=OFF
cmake --build "$host" --target clang-tablegen-targets -j "${CLANG_JOBS:-3}"
mkdir -p "$out/include/llvm/Config"
sed -E 's/^(#define LLVM_(HOST|DEFAULT_TARGET)_TRIPLE) .*/\1 "x86_64-unknown-none-elf"/' \
    "$host/include/llvm/Config/llvm-config.h" > "$out/include/llvm/Config/llvm-config.h"
compile() {
    tools/potom-clang++ -DNDEBUG -std=c++17 -include endian.h \
        -I"$port/include" -I"$out/include" -I"$host/include" -I"$host/tools/clang/include" \
        -I"$src/llvm/include" -I"$src/clang/include" "$1" -o "$2"
}
objects=()
for unit in llvm/lib/Support/{ABIBreak,APInt,ErrorHandling,FormatVariadic,MemAlloc,MemoryBuffer,NativeFormatting,SmallVector,StringExtras,StringMap,StringRef,Twine,raw_ostream,xxhash} \
            llvm/lib/Option/{Arg,ArgList,OptTable,Option} \
            clang/lib/Basic/{CharInfo,LangStandards,OperatorPrecedence,TokenKinds} \
            clang/lib/Driver/{DriverOptions,Types}; do
    obj="$out/${unit##*/}.o"
    compile "$src/$unit.cpp" "$obj"
    objects+=("$obj")
done
ar rcs "$out/libclang-port.a" "${objects[@]}"
compile "$port/platform.cpp" "$out/platform.o"
compile "$port/probe.cpp" "$out/probe.o"
tools/link-cxx build/bin/clang-probe "$out/probe.o" "$out/platform.o" "$out/libclang-port.a"
