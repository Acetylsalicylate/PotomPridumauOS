#!/usr/bin/env python3
"""Exercise the desktop manager under QEMU using a disposable FAT32 volume."""
from pathlib import Path
import subprocess
import sys
import tempfile
from qemu_desktop import boot_desktop


def exercise(desktop):
    send = desktop.send
    wait_for = desktop.wait_for

    def click(dx, dy):
        if dx or dy:
            send(f"mouse_move {dx} {dy}")
        send("mouse_button 1")
        send("mouse_button 0")

    send("sendkey f4")
    wait_for(b"ctm: ready")
    # GRUB sets 800x600. Start a C++ child from the centered manager.
    click(-210, 145)
    desktop.type_line("cxx-check")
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
        with disk.open("wb") as f:
            f.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        with boot_desktop(iso, disk) as desktop:
            exercise(desktop)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "build/PotomPridumauOS.iso")
