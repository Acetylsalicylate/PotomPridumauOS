#!/bin/bash
# Boot the managed thread diagnostic with the C SDK test in its private rootfs.
set -euo pipefail
dir=build/pthreads
read -r -a cpus_to_test <<< "${TEST_CPUS:-1 4}"
devices=()
utilities=()
if [[ ${1:-} == sdl2 ]]; then
    dir=build/sdl2
    devices=(-audiodev none,id=sound)
    if [[ ${USB_AUDIO:-0} == 1 ]]; then
        devices+=(-device qemu-xhci,id=xhci -device usb-audio,bus=xhci.0,audiodev=sound
                  -device usb-kbd,bus=xhci.0 -device usb-mouse,bus=xhci.0)
    else
        devices+=(-device AC97,audiodev=sound)
    fi
elif [[ ${1:-} == ffmpeg ]]; then
    dir=build/ffmpeg
    utilities=("$dir"/bin/{ffmpeg,ffprobe,ffplay})
fi
if [[ ${TIMER_FALLBACK:-0} == 1 ]]; then
    devices+=(-machine pc,hpet=off)
fi
mkdir -p "$dir"/{build,iso/boot/grub,root}
if [[ $dir == build/sdl2 ]]; then
    tools/potom-clang -pthread -O2 tests/sdl2.c -I"$dir/include/SDL2" -Iuserspace/libcxx/include \
        "$dir/lib/libSDL2.a" -o "$dir/thread-test"
elif [[ $dir == build/ffmpeg ]]; then
    tools/potom-clang -pthread -O2 tests/ffmpeg.c -I"$dir/include" -L"$dir/lib" \
        -lavformat -lavcodec -lswscale -lswresample -lavutil -lm -o "$dir/thread-test"
    python3 - "$dir/root/sample.wav" <<'PY'
import sys, wave
with wave.open(sys.argv[1], 'wb') as wav:
    wav.setparams((1, 2, 8000, 0, 'NONE', 'NONE'))
    wav.writeframes(bytes.fromhex('004000c0') * 128)
with open(sys.argv[1].replace("sample.wav", "sample.y4m"), "wb") as video:
    video.write(b"YUV4MPEG2 W32 H32 F25:1 Ip A1:1 C420jpeg\n")
    for shade in range(32, 224, 16):
        video.write(b"FRAME\n" + bytes([shade]) * 1024 + bytes([128]) * 512)
PY
else
    bash tools/potom-clang -std=c17 -O2 -fno-builtin -pthread tests/pthreads.c -lm -o "$dir/thread-test"
fi
python3 tools/pack-rootfs.py "$dir/root" "$dir/build/rootfs.img" "$dir/thread-test" "${utilities[@]}"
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
if [[ $dir == build/sdl2 ]]; then
    sed -i '/^    boot/i\    set gfxpayload=800x600x32' "$dir/iso/boot/grub/grub.cfg"
fi
grub-mkrescue -o "$dir/test.iso" "$dir/iso" >"$dir/grub.log" 2>&1
for cpus in "${cpus_to_test[@]}"; do
    log="$dir/cpu$cpus.log"
    : > "$log"
    qemu-system-x86_64 "${devices[@]}" -cpu "${QEMU_CPU:-max}" -smp "$cpus" -m 1G -display none \
        -serial "file:$log" -monitor none -no-reboot -cdrom "$dir/test.iso" &
    vm=$!
    trap 'kill "$vm" 2>/dev/null || true' EXIT
    for ((i=0; i<600; i++)); do
        if grep -Eq 'thread-test userspace exited|thread-test userspace faulted|FAIL|PANIC' "$log" || ! kill -0 "$vm" 2>/dev/null; then break; fi
        sleep 0.1
    done
    kill "$vm" 2>/dev/null || true
    wait "$vm" || true
    trap - EXIT
    tail -n 10 "$log"
    if [[ ${TIMER_FALLBACK:-0} == 1 ]]; then
        grep -q 'monotonic clock: PIT' "$log"
        grep -q 'PIT timer self-test passed' "$log"
    else
        grep -q 'monotonic clock: HPET' "$log"
        grep -q "local APIC timers verified on $cpus CPUs" "$log"
    fi
    if [[ $dir == build/sdl2 ]]; then
        grep -q 'sdl2: PASS' "$log"
        if [[ ${USB_AUDIO:-0} == 1 ]]; then
            grep -q 'USB Audio 48 kHz stereo' "$log"
            [[ $(grep -c 'HID boot interface' "$log") -ge 2 ]]
        fi
    elif [[ $dir == build/ffmpeg ]]; then
        grep -q 'ffmpeg: PASS' "$log"
    else
        grep -q 'waits: PASS' "$log"
        grep -q 'math: PASS' "$log"
        grep -q 'pthreads: PASS' "$log"
    fi
    grep -q 'thread-test userspace exited with status 0' "$log"
done
