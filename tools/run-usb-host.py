#!/usr/bin/env python3
"""Start the USB shell with a specific Linux USB disk passed through whole."""

import json
import os
from pathlib import Path
import stat
import subprocess
import sys


def block_tree(disk):
    result = subprocess.run(
        ["lsblk", "--json", "--tree", "--paths", "--output", "PATH,TYPE,MOUNTPOINTS", "--", str(disk)],
        check=True,
        capture_output=True,
        text=True,
    )
    (root,) = json.loads(result.stdout)["blockdevices"]
    children = root.get("children", [])
    if root["type"] != "disk" or any(
        child["type"] != "part" or child.get("children") for child in children
    ):
        raise ValueError(f"{disk} must be a whole disk with no active stacked block devices")
    return [*children, root]


def usb_node(disk):
    device = disk.stat()
    if not stat.S_ISBLK(device.st_mode):
        raise ValueError(f"{disk} is not a block device")
    number = f"{os.major(device.st_rdev)}:{os.minor(device.st_rdev)}"
    node = Path("/sys/dev/block", number).resolve(strict=True)
    if (node / "partition").exists():
        raise ValueError(f"select the whole USB disk, not the partition {disk}")
    for parent in node.parents:
        if (parent / "busnum").is_file() and (parent / "devnum").is_file():
            bus = int((parent / "busnum").read_text())
            address = int((parent / "devnum").read_text())
            return Path(f"/dev/bus/usb/{bus:03}/{address:03}")
    raise ValueError(f"{disk} is not connected over USB")


def mountpoints(device):
    return [point for point in (device["mountpoints"] or []) if point]


def main(disk_path, iso):
    if not disk_path:
        raise ValueError("set USB_DISK to the whole USB disk, for example /dev/sdc")
    disk = Path(disk_path).resolve(strict=True)
    usb = usb_node(disk)
    if not usb.is_char_device() or not os.access(usb, os.R_OK | os.W_OK):
        raise ValueError(f"QEMU needs read/write access to {usb} to pass through {disk}")
    devices = block_tree(disk)
    if any("[SWAP]" in mountpoints(device) for device in devices):
        raise ValueError(f"{disk} has active swap")
    for device in devices:
        if mountpoints(device):
            subprocess.run(
                ["udisksctl", "unmount", "--block-device", device["path"], "--no-user-interaction"],
                check=True,
            )
    if any(mountpoints(device) for device in block_tree(disk)):
        raise ValueError(f"{disk} still has mounted filesystems")
    if usb_node(disk) != usb:
        raise ValueError(f"{disk} changed while preparing USB passthrough")

    os.execvp(
        "qemu-system-x86_64",
        [
            "qemu-system-x86_64", "-m", "256M", "-smp", "4",
            "-cdrom", iso, "-boot", "order=d",
            "-device", "qemu-xhci,id=xhci",
            "-device", f"usb-host,bus=xhci.0,hostdevice={usb}",
            "-display", "none", "-serial", "stdio", "-monitor", "none",
        ],
    )


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"USB passthrough: {error}")
