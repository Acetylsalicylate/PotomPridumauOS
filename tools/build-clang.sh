#!/bin/bash
# TableGen executes on the host. Every library linked into the compiler is
# built separately for the guest by configure-llvm.sh.
set -euo pipefail
archive=build/llvm-project-19.1.7.tar.gz
src=build/llvm-src
host=build/llvm-config
top=llvm-project-llvmorg-19.1.7
for tool in cmake ninja "${POTOM_CLANG:-clang-19}" "${POTOM_CLANGXX:-clang++-19}" \
            ld.lld-19 llvm-strip-19; do
    command -v "$tool" >/dev/null || { echo "missing build tool: $tool" >&2; exit 1; }
done
runtime=$("${POTOM_CLANGXX:-clang++-19}" --rtlib=compiler-rt -print-libgcc-file-name)
[[ -f $runtime ]] || { echo "missing compiler-rt builtins: $runtime" >&2; exit 1; }
if [[ ! -f $archive ]]; then
    curl -fL --retry 3 https://codeload.github.com/llvm/llvm-project/tar.gz/refs/tags/llvmorg-19.1.7 -o "$archive.tmp"
    mv "$archive.tmp" "$archive"
fi
echo "59abea1c22e64933fad4de1671a61cdb934098793c7a31b333ff58dc41bff36c  $archive" | sha256sum -c -
if [[ ! -f $src/.extracted || ! -f $src/lld/CMakeLists.txt || ! -f $src/compiler-rt/LICENSE.TXT ]]; then
    mkdir -p "$src"
    tar -xzf "$archive" -C "$src" --strip-components=1 \
        "$top"/{llvm,cmake,clang,lld,third-party,compiler-rt/LICENSE.TXT}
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
cmake --build "$host" --target llvm-min-tblgen llvm-tblgen clang-tblgen -j "${CLANG_JOBS:-3}"
bash tools/configure-llvm.sh
