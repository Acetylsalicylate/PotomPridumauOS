#!/usr/bin/env python3
"""Exercise the desktop manager under QEMU using a disposable FAT32 volume."""
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def exercise(vm, log):
    def wait_for(marker):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            output = log.read_bytes() if log.exists() else b""
            if vm.poll() is not None or b"[PANIC]" in output or b"faulted" in output:
                raise RuntimeError(output[-1000:])
            if marker in output:
                return
            time.sleep(.1)
        raise RuntimeError(f"missing {marker!r}: {output[-1000:]!r}")

    def send(command, delay=.2):
        vm.stdin.write((command + "\n").encode())
        vm.stdin.flush()
        time.sleep(delay)

    def click(dx, dy):
        if dx or dy:
            send(f"mouse_move {dx} {dy}")
        send("mouse_button 1")
        send("mouse_button 0")

    wait_for(b"desktop: ready")
    wait_for(b"[INFO] ELF userspace exited with status 0")
    send("sendkey f4")
    wait_for(b"ctm: ready")
    # GRUB sets 800x600. Start a C++ child from the centered manager.
    click(-210, 145)
    for key in ["c", "x", "x", "minus", "c", "h", "e", "c", "k", "ret"]:
        send("sendkey " + key)
    wait_for(b"CXX OK")
    wait_for(b"CXX fini")
    # Open Counter, refocus the manager, select Counter and confirm End task.
    click(-140, -260)
    send("sendkey f4", 1.5)
    click(100, 75)
    click(490, 185)
    click(0, 0)
    wait_for(b"desktop: COUNTER Exited(143)")
    click(64, -373)
    wait_for(b"desktop: TASKS Exited(0)")
    print("Desktop C++ smoke test passed")


def main(iso):
    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / "test.img"
        log = Path(tmp) / "serial"
        with disk.open("wb") as f:
            f.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        with subprocess.Popen([
            "qemu-system-x86_64", "-m", "256M", "-smp", "4", "-cdrom", iso,
            "-boot", "order=d", "-drive", f"file={disk},format=raw,if=ide,index=0",
            "-display", "none", "-serial", f"file:{log}", "-monitor", "stdio", "-no-reboot",
        ], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as vm:
            try:
                exercise(vm, log)
            finally:
                vm.terminate()


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "build/PotomPridumauOS.iso")
