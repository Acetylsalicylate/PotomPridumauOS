#!/bin/bash
set -eu
dir=build/cxx
mkdir -p "$dir" build/bin
zig=build/llvm/ziglang
if [[ ! -x $zig/zig ]]; then
    archive=build/llvm.whl
    if [[ ! -f $archive ]]; then
        curl -fL https://files.pythonhosted.org/packages/9d/ef/494f128ea7ec3345850bbd75d2cb7b987006fb5601c37543e8fa83e5e3d4/ziglang-0.14.1-py3-none-manylinux_2_12_x86_64.manylinux2010_x86_64.musllinux_1_1_x86_64.whl -o "$archive.tmp"
        mv "$archive.tmp" "$archive"
    fi
    echo "6eb9d4d759b292c83810dbee2e9e8e3fbfbf01d864e6e9811bae711fd74e1c2f  $archive" | sha256sum -c -
    python3 -m zipfile -e "$archive" build/llvm
    chmod +x "$zig/zig"
fi
for unit in start libc sdk/threads sdk/sync sdk/system; do
    "${CC:-cc}" -std=gnu11 -O2 -ffreestanding -fno-pie -fno-stack-protector -mno-red-zone -mcmodel=large \
      -ffunction-sections -fdata-sections -DPOTOM_CXX -Iuserspace/runtime -c userspace/libc/$unit.c -o "$dir/${unit##*/}.o"
done
ar rcs "$dir/libpthread.a" "$dir"/{threads,sync,system}.o
python3 tools/build-devtools.py --math "$dir"
cp "$dir/libmath.a" "$dir/libm.a"
rust=(rustc --edition=2024 --target=x86_64-unknown-none -C panic=abort -C opt-level=2 -C relocation-model=static -C code-model=large -C no-redzone=yes)
"${rust[@]}" --crate-type=lib --emit=obj userspace/runtime/bridge.rs -o "$dir/bridge.o"
for unit in algorithm hash string charconv filesystem/path error_category system_error ryu/d2fixed ryu/d2s ryu/f2s; do
    tools/potom-clang++ -I"$zig/lib/libcxx/src" "$zig/lib/libcxx/src/$unit.cpp" -o "$dir/${unit##*/}.o"
done
tools/potom-clang++ userspace/libcxx/filesystem.cpp -o "$dir/filesystem.o"
tools/potom-clang++ userspace/libcxx/runtime.cpp -o "$dir/runtime.o"
ar rcs "$dir/libc++.a" "$dir"/{algorithm,hash,string,charconv,path,error_category,system_error,filesystem,d2fixed,d2s,f2s,runtime}.o
"${rust[@]}" --crate-name potom_gui_toolkit --crate-type=rlib userspace/gui-toolkit/src/lib.rs -o "$dir/libpotom_gui_toolkit.rlib"
"${rust[@]}" --crate-type=rlib userspace/runtime/gui_panic.rs -o "$dir/libgui_panic.rlib"
"${rust[@]}" --crate-type=staticlib userspace/runtime/gui.rs --extern gui_panic="$dir/libgui_panic.rlib" \
    --extern potom_gui_toolkit="$dir/libpotom_gui_toolkit.rlib" -o "$dir/libgui.a"
