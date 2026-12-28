#!/bin/bash
# Boot the managed thread diagnostic with the C SDK test in its private rootfs.
set -euo pipefail
dir=build/pthreads
mkdir -p "$dir"/{build,iso/boot/grub,root}
bash tools/potom-clang -std=c17 -O2 -fno-builtin -pthread tests/pthreads.c -lm -o "$dir/thread-test"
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
for cpus in 1 4; do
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
    grep -q 'math: PASS' "$log"
    grep -q 'pthreads: PASS' "$log"
    grep -q 'thread-test userspace exited with status 0' "$log"
done
