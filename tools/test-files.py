#!/usr/bin/env python3
"""Check Files on a disposable FAT volume in the default 800x600 desktop."""
from pathlib import Path
import subprocess
import sys
import tempfile

from qemu_desktop import boot_desktop


def main(iso):
    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / "test.img"
        with disk.open("wb") as f:
            f.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        with boot_desktop(iso, disk) as desktop:
            def click(dx, dy):
                desktop.send(f"mouse_move {dx} {dy}")
                desktop.send("mouse_button 1")
                desktop.send("mouse_button 0")

            def key(name):
                desktop.send(f"sendkey {name}", .35)

            def check_pixel(x, y, expected):
                # Wait for the last frame. QEMU may take a snapshot mid-blit.
                for attempt in range(8):
                    path = Path(tmp) / f"screen-{x}-{y}-{attempt}.ppm"
                    desktop.send(f"screendump {path}", .16)
                    if not path.exists():
                        continue
                    data = path.read_bytes()
                    header = b"P6\n800 600\n255\n"
                    if not data.startswith(header):
                        raise RuntimeError("unexpected desktop resolution or image format")
                    start = len(header) + (800 * y + x) * 3
                    if data[start:start + 3] == bytes.fromhex(expected):
                        return
                raise RuntimeError(f"expected #{expected} at ({x}, {y})")

            # Click Files and verify that F5 reuses the window.
            click(-315, 206)
            log = desktop.wait_for(b"files: ready")
            if b"missing or invalid /icons/" in log:
                raise RuntimeError("desktop icon loading failed")
            key("f5")
            check_pixel(706, 108, "60ebc3")  # selected grid button
            key("ret")       # /bin
            key("v")
            check_pixel(752, 106, "60ebc3")  # selected list button
            key("pgdn")
            key("home")
            click(102, -390)  # Back to root
            click(42, 0)      # Forward to /bin
            key("v")
            click(495, -44)   # minimize
            check_pixel(240, 35, "1b2b40")
            click(-457, -52)  # restore from the task bar
            check_pixel(706, 108, "60ebc3")
            click(-52, 274)  # Examples
            key("p")         # preview hello.txt
            key("esc")
            click(0, -69)    # Data
            key("n")
            desktop.type_line("sample")
            key("r")
            desktop.type_line("dir")
            key("delete")
            key("esc")       # cancel
            key("n")
            desktop.type_line("discard")
            key("delete")
            key("ret")       # delete only discard
            click(566, -154)
            log = desktop.wait_for(b"desktop: FILES Exited(0)")
            if log.count(b"files: ready") != 1:
                raise RuntimeError("Files was started twice")

        names = subprocess.check_output(["mdir", "-i", disk, "-b", "::/"], text=True)
        if names.strip().lower().rstrip("/") != "::/sampledir":
            raise RuntimeError(f"unexpected FAT contents: {names!r}")
        print("Files desktop smoke test passed")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "build/PotomPridumauOS.iso")
