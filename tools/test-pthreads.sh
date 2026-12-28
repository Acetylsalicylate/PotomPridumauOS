#!/bin/bash
# Boot the managed thread diagnostic with the C SDK test in its private rootfs.
set -euo pipefail
dir=build/pthreads
cpus_to_test=(1 4)
if [[ ${1:-} == ffmpeg ]]; then
    dir=build/ffmpeg
    # The SMP thread diagnostic requires parallel execution within one process.
    cpus_to_test=(1)
fi
mkdir -p "$dir"/{build,iso/boot/grub,root}
if [[ $dir == build/ffmpeg ]]; then
    tools/potom-clang -O2 tests/ffmpeg.c -I"$dir/include" -L"$dir/lib" \
        -lavformat -lavcodec -lswscale -lswresample -lavutil -lm -o "$dir/thread-test"
    python3 - "$dir/root/sample.wav" <<'PY'
import sys, wave
with wave.open(sys.argv[1], 'wb') as wav:
    wav.setparams((1, 2, 8000, 0, 'NONE', 'NONE'))
    wav.writeframes(bytes.fromhex('004000c0') * 128)
PY
else
    bash tools/potom-clang -std=c17 -O2 -fno-builtin -pthread tests/pthreads.c -lm -o "$dir/thread-test"
fi
python3 tools/pack-rootfs.py "$dir/root" "$dir/build/rootfs.img" "$dir/thread-test"
cp build/{hello,std-demo}.elf "$dir/build/"
(cd "$dir" && nasm -f elf64 ../../boot.asm -o boot.o)
ld -m elf_x86_64 -T linker.ld -nostdlib --build-id=none -z max-page-size=4096 \
    -z noexecstack --gc-sections "$dir/boot.o" target/x86_64-unknown-none/release/libPotomPridumauOS.a \
    -o "$dir/iso/boot/kernel.elf"
cat > "$dir/iso/boot/grub/grub.cfg" <<'EOF'
set timeout=0
menuentry test {
    multiboot2 /boot/kernel.elf -- --thread-test
    boot
}
EOF
grub-mkrescue -o "$dir/test.iso" "$dir/iso" >"$dir/grub.log" 2>&1
for cpus in "${cpus_to_test[@]}"; do
    log="$dir/cpu$cpus.log"
    : > "$log"
    qemu-system-x86_64 -cpu "${QEMU_CPU:-max}" -smp "$cpus" -m 1G -display none \
        -serial "file:$log" -monitor none -no-reboot -cdrom "$dir/test.iso" &
    vm=$!
    trap 'kill "$vm" 2>/dev/null || true' EXIT
    for ((i=0; i<600; i++)); do
        if grep -Eq 'thread-test userspace exited|FAIL|PANIC' "$log" || ! kill -0 "$vm" 2>/dev/null; then break; fi
        sleep 0.1
    done
    kill "$vm" 2>/dev/null || true
    wait "$vm" || true
    trap - EXIT
    tail -n 10 "$log"
    if [[ $dir == build/ffmpeg ]]; then
        grep -q 'ffmpeg: PASS' "$log"
    else
        grep -q 'math: PASS' "$log"
        grep -q 'pthreads: PASS' "$log"
    fi
    grep -q 'thread-test userspace exited with status 0' "$log"
done
