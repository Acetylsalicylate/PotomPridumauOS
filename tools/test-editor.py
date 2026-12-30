#!/usr/bin/env python3
"""Open Markdown through Files, edit UTF-8 and save twice on a disposable FAT volume."""
from pathlib import Path
import subprocess
import sys
import tempfile

from qemu_desktop import boot_desktop


def main(iso):
    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / "test.img"
        with disk.open("wb") as output:
            output.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        with boot_desktop(iso, disk, ram="512M") as desktop:
            def key(name, delay=.34):
                desktop.send("sendkey " + name, delay)

            key("f6")
            desktop.wait_for(b"editor: ready")
            key("ctrl-o", .7)
            desktop.wait_for(b"files: ready")
            desktop.send("mouse_move -185 -10")   # Examples
            desktop.send("mouse_button 1")
            desktop.send("mouse_button 0")
            key("right")
            key("ret", .7)
            desktop.wait_for(b"editor: opened /examples/notes.md")
            key("x")                              # Preview never inserts characters
            key("end")
            key("home")
            key("ctrl-p")
            key("ctrl-end")
            key("ret")
            key("alt-shift")
            desktop.type_line("ghbdtn")            # привет
            key("alt-shift")
            key("ctrl-n")                         # keep dirty buffer
            key("esc")
            key("ctrl-s")
            key("ret")
            desktop.wait_for(b"editor: saved /data/notes.md")
            key("x")
            key("ctrl-z")
            key("ctrl-y")
            key("shift-left")
            key("ctrl-c")
            key("right")
            key("ctrl-v")
            key("ctrl-s")
            desktop.wait_for(b"editor: saved /data/notes.md", count=2)
            key("f4")
            desktop.wait_for(b"ctm: ready")
            key("f2")
            desktop.wait_for(b"player: ready")
            key("f6")
            key("q")
            key("esc")
            key("d")                              # discard only the final edit
            log = desktop.wait_for(b"desktop: EDITOR Exited(0)")
            if log.count(b"editor: ready") != 1 or b"missing or invalid /icons/" in log:
                raise RuntimeError("duplicate window or missing icons")
            key("f1", .85)
            desktop.type_line("history off")
            desktop.type_line("edit /examples/notes.md")
            desktop.wait_for(b"editor: opened /examples/notes.md", count=2, timeout=10)
            key("esc")
            desktop.wait_for(b"desktop: EDITOR Exited(0)", count=2, timeout=10)

        subprocess.run([sys.executable, "tools/host-files.py", "--image", disk, "get",
                        "/data/notes.md", "--to", tmp], check=True)
        original = Path("rootfs/examples/notes.md").read_text(encoding="utf-8")
        saved = (Path(tmp) / "notes.md").read_text(encoding="utf-8")
        if saved != original + "\nпривет\nxx":
            raise RuntimeError(f"unexpected saved text {saved[-80:]!r}")
        listing = subprocess.check_output(["mdir", "-a", "-b", "-i", disk, "::/"], text=True)
        if listing.strip().lower() != "::/notes.md":
            raise RuntimeError(f"unexpected files left after save {listing!r}")
    print("Editor open, Markdown, Cyrillic, save, overwrite and discard passed")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "build/PotomPridumauOS.iso")
