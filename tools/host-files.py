#!/usr/bin/env python3
"""Transfer files to and from the guest's offline POTOMDATA FAT32 disk."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys

try:
    import fcntl
except ImportError:
    sys.exit("Run this tool in Linux or WSL with mtools installed.")


@contextmanager
def offline(image):
    # QEMU uses POSIX byte-range locks. Cover the whole file, including
    # QEMU's permission bytes. mtools runs in child processes under our lock.
    with image.open("r+b") as disk:
        try:
            fcntl.lockf(disk, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError("image is busy, shut down QEMU first") from None
        boot = disk.read(512)
        if (boot[71:82].rstrip() != b"POTOMDATA" or boot[82:90] != b"FAT32   "
                or boot[510:] != b"\x55\xaa"):
            raise ValueError("expected a POTOMDATA FAT32 image created by make disk")
        yield
        os.fsync(disk.fileno())


def valid_name(name):
    # Paths after :: are mtools patterns. Only accept literal components.
    if (not name or name in (".", "..") or name.endswith((" ", "."))
            or len(name.encode()) > 255
            or any(ord(c) < 32 or c in '\\:*?"<>|[]' for c in name)):
        raise ValueError(f"unsupported FAT name {name!r}")


def guest_path(name):
    path = PurePosixPath(name)
    if not path.is_relative_to("/data") or len(name.encode()) > 4094:
        raise ValueError(f"expected a path inside /data, got {name!r}")
    for part in path.parts[2:]:
        valid_name(part)
    return path


def dos(path):
    return "::/" + "/".join(path.parts[2:])


def mtools(program, image, *args, check=True):
    result = subprocess.run([program, "-i", image, *args], stdin=subprocess.DEVNULL,
                            capture_output=True, text=True, errors="replace")
    if check and result.returncode:
        raise ValueError(result.stderr.strip() or f"{program} failed")
    return result


def exists(image, path):
    return not mtools("mdir", image, "-a", "-b", dos(path), check=False).returncode


def check_sources(paths):
    names = set()
    for path in paths:
        valid_name(path.name)
        key = path.name.casefold()
        if key in names:
            raise ValueError(f"duplicate FAT name {path.name!r}")
        names.add(key)
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError(f"expected a regular file or folder, got {path}")
        if path.is_dir():
            check_sources(path.iterdir())


def put(image, paths, folder):
    check_sources(paths)
    parent = PurePosixPath("/data")
    for part in folder.parts[2:]:
        parent /= part
        if not exists(image, parent):
            mtools("mmd", image, dos(parent))
    for src in paths:
        dst = folder / src.name
        if exists(image, dst):
            raise ValueError(f"{dst} already exists, choose another folder with --to")
    for src in paths:
        # Copy to the directory to retain the original long filename.
        mtools("mcopy", image, "-s", "-D", "s", src.absolute(), dos(folder).rstrip("/") + "/")
        print(f"{src} -> {folder / src.name}")


def get(image, paths, folder):
    folder.mkdir(parents=True, exist_ok=True)
    for src in paths:
        if src == PurePosixPath("/data") or not exists(image, src):
            raise ValueError(f"choose an existing file or folder inside /data, got {src}")
        dst = folder / src.name
        if os.path.lexists(dst):
            raise ValueError(f"{dst} already exists")
        mtools("mcopy", image, "-s", "-D", "s", dos(src), dst.absolute())
        print(f"{src} -> {dst}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, default=Path("potom-data.img"))
    commands = parser.add_subparsers(dest="command", required=True)
    send = commands.add_parser("put", help="copy files or folders from the host")
    send.add_argument("sources", nargs="+", type=Path)
    send.add_argument("--to", type=guest_path, default="/data/Inbox", metavar="GUEST_FOLDER")
    fetch = commands.add_parser("get", help="copy guest files or folders to the host")
    fetch.add_argument("sources", nargs="+", type=guest_path)
    fetch.add_argument("--to", type=Path, default=Path("."), metavar="HOST_FOLDER")
    show = commands.add_parser("ls", help="list a guest directory")
    show.add_argument("folder", nargs="?", type=guest_path, default="/data")
    args = parser.parse_args()
    try:
        with offline(args.image):
            if args.command == "put":
                put(args.image, args.sources, args.to)
            elif args.command == "get":
                get(args.image, args.sources, args.to)
            else:
                print(mtools("mdir", args.image, "-a", dos(args.folder)).stdout, end="")
    except (OSError, ValueError) as exc:
        parser.exit(1, f"host-files: {exc}\n")


if __name__ == "__main__":
    main()
