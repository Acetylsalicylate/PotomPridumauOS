#!/usr/bin/env python3
"""Round-trip a disposable FAT32 volume across IDE and USB boots."""
from pathlib import Path
import os
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import time


def shell(iso, image, usb, commands, *, sector=512, clean_exit=True):
    devices = ["-drive", f"file={image},format=raw,if=ide,index=0"]
    if usb:
        devices = [
            "-device", "qemu-xhci,id=xhci",
            "-drive", f"file={image},format=raw,if=none,id=data",
            "-device", f"usb-storage,bus=xhci.0,drive=data,logical_block_size={sector},physical_block_size={sector}",
            "-device", "usb-kbd,bus=xhci.0", "-device", "usb-mouse,bus=xhci.0",
        ]
    args = ["qemu-system-x86_64", "-cpu", os.environ.get("QEMU_CPU", "max"),
            "-m", "1G", "-smp", "4", "-display", "none", "-monitor", "none",
            "-serial", "stdio", "-no-reboot", "-boot", "order=d", "-cdrom", iso, *devices]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
        def expect(marker):
            data = bytearray()
            end = time.monotonic() + 45
            while marker not in data:
                if not select.select([vm.stdout], [], [], max(0, end - time.monotonic()))[0]:
                    raise RuntimeError(f"timeout waiting for {marker!r}: {data!r}")
                chunk = os.read(vm.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"guest stopped: {data!r}")
                data.extend(chunk.replace(b"\r", b""))
                if any(e in data for e in (b"[PANIC]", b"[EXCEPTION]", b"(os error ", b"final sync failed")):
                    raise RuntimeError(f"guest error: {data!r}")
            return bytes(data)

        try:
            boot = expect(b"/> ")
            if b"FAT32 at /data" not in boot:
                raise RuntimeError(f"mount failed: {boot!r}")
            finish = [("exit", b"")] if clean_exit else []
            for line, wanted in [("cd /data", b""), *commands, *finish]:
                vm.stdin.write(line.encode() + b"\n")
                vm.stdin.flush()
                result = expect(b"/data> " if line != "exit" else b"kernel resumed after userspace examples")
                if wanted not in result.partition(b"\n")[2]:
                    raise RuntimeError(f"{line}: {result!r}")
        finally:
            vm.terminate()


def main(ide_iso, usb_iso):
    with tempfile.TemporaryDirectory() as work:
        image = Path(work) / "data.img"
        with image.open("wb") as disk:
            disk.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", image], check=True)
        large = Path(work) / "large.txt"
        large.write_bytes(b"a" * (1 << 20) + b"\n")
        subprocess.run(["mcopy", "-i", image, large, "::large.txt"], check=True)
        shell(ide_iso, image, False, [
            ("wc -c large.txt", b"1048577"),            ("mkdir notes", b""), ('write "notes/long file.txt" first', b""),
            ("sync", b""), ('append "notes/long file.txt" second', b""),
            ('mv "notes/long file.txt" notes/test.txt', b""),
            ("cat notes/test.txt", b"first\nsecond\n"), ("sync", b""),
        ], clean_exit=False)  # Test sync itself, before any unmount.
        with image.open("rb") as disk:
            disk.seek(0x41)
            if disk.read(1)[0] & 1:
                raise RuntimeError("volume still dirty after sync")
        subprocess.run(["fsck.fat", "-n", image], check=True)
        shell(usb_iso, image, True, [
            ("cat notes/test.txt", b"first\nsecond\n"), ("truncate notes/test.txt 6", b""),
            ("append notes/test.txt third", b""), ("sync", b""),
            ("cat notes/test.txt", b"first\nthird\n"),
        ])
        subprocess.run(["fsck.fat", "-n", image], check=True)

        # Embed the same filesystem at LBA 2048. The driver must keep all
        # subsequent cursor and direct reads relative to the partition.
        mbr = bytearray(1 << 20)
        struct.pack_into("<B3xII", mbr, 446 + 4, 0x0c, 32, image.stat().st_size // 512)
        mbr[510:512] = b"\x55\xaa"
        partitioned = Path(work) / "partitioned.img"
        # An earlier candidate has a plausible BPB but no valid FSInfo.
        struct.pack_into("<B3xII", mbr, 462 + 4, 0x0c, 2048, image.stat().st_size // 512)
        with image.open("rb") as source, partitioned.open("wb") as disk:
            mbr[32 * 512:33 * 512] = source.read(512)
            source.seek(0)
            disk.write(mbr)
            shutil.copyfileobj(source, disk)
        shell(usb_iso, partitioned, True, [
            ("cat notes/test.txt", b"first\nthird\n"), ("rm notes/test.txt", b""),
            ("rmdir notes", b""), ("write result.txt persisted", b""), ("sync", b""),
        ])
        with partitioned.open("rb") as disk:
            if disk.read(len(mbr)) != mbr:
                raise RuntimeError("writes outside the partition")
            with image.open("wb") as target:
                shutil.copyfileobj(disk, target)
        subprocess.run(["fsck.fat", "-n", image], check=True)
        shell(ide_iso, image, False, [("cat result.txt", b"persisted\n")])
        with image.open("wb") as disk:
            disk.truncate(320 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-S", "4096", "-s", "1", image], check=True)
        shell(usb_iso, image, True, [
            ("write large-sector.txt hello", b""), ("sync", b""),
            ("cat large-sector.txt", b"hello\n"),
        ], sector=4096)
        subprocess.run(["fsck.fat", "-n", image], check=True)
        print("FAT32 IDE, USB, MBR and 4 KiB sectors: PASS")


if __name__ == "__main__":
    main(*sys.argv[1:])
