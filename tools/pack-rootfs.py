#!/usr/bin/env python3
"""Pack the boot filesystem from a directory of ordinary files."""

import argparse
import filecmp
import os
from pathlib import Path
import shutil
import stat
import struct
import sys
import tempfile


DIRECTORY = 0xFFFFFFFF


def pack_tree(output, children, parent=0, path_length=0):
    for name, child in sorted(children.items()):
        length = path_length + 1 + len(name)
        if len(name) > 255 or length > 4096:
            raise ValueError(f"path is too long: {name!r}")
        offset = output.tell()
        if isinstance(child, dict):
            size = DIRECTORY
        else:
            info = child.lstat()
            if not stat.S_ISREG(info.st_mode) or info.st_size >= DIRECTORY:
                raise ValueError(f"expected a regular file smaller than 4 GiB: {child}")
            size = info.st_size
        output.write(struct.pack("<III", parent, size, len(name)))
        output.write(name)
        if size == DIRECTORY:
            pack_tree(output, child, offset, length)
        else:
            with child.open("rb") as data:
                shutil.copyfileobj(data, output)
            if output.tell() != offset + 12 + len(name) + size:
                raise ValueError(f"file size changed while packing: {child}")


def read_tree(directory):
    return {
        os.fsencode(child.name): read_tree(child) if stat.S_ISDIR(child.lstat().st_mode) else child
        for child in directory.iterdir()
    }


def main(directory, image, utilities, video, doom_data, sdk):
    tree = read_tree(directory)
    if sdk:
        for name, files in read_tree(sdk).items():
            if name in tree:
                raise ValueError(f"SDK directory conflicts with rootfs entry {name!r}")
            tree[name] = files
    if utilities:
        binaries = tree.setdefault(b"bin", {})
        if not isinstance(binaries, dict):
            raise ValueError("/bin must be a directory to install built utilities")
        for utility in utilities:
            name = os.fsencode(utility.name)
            if name in binaries:
                raise ValueError(f"built utility conflicts with an entry in {directory / 'bin' / utility.name}")
            binaries[name] = utility
    if video:
        videos = tree.setdefault(b"video", {})
        if not isinstance(videos, dict) or b"bad-apple.pav" in videos:
            raise ValueError("cannot install the generated /video/bad-apple.pav")
        videos[b"bad-apple.pav"] = video
    if doom_data:
        doom = tree.setdefault(b"doom", {})
        if not isinstance(doom, dict):
            raise ValueError("/doom must be a directory to install the Freedoom files")
        for source in sorted(doom_data.iterdir()):
            doom.setdefault(os.fsencode(source.name), source)
    # Publish only complete images and leave the timestamp alone on identical builds.
    with tempfile.NamedTemporaryFile(dir=image.parent, delete=False) as output:
        temporary = Path(output.name)
        try:
            output.write(b"PFS1")
            pack_tree(output, tree)
            output.close()
            if not image.exists() or not filecmp.cmp(temporary, image, shallow=False):
                temporary.replace(image)
        finally:
            temporary.unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("image", type=Path)
    parser.add_argument("utilities", type=Path, nargs="*")
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--video", type=Path)
    parser.add_argument("--doom-data", type=Path)
    args = parser.parse_args()
    try:
        main(args.directory, args.image, args.utilities, args.video, args.doom_data, args.sdk)
    except (OSError, ValueError, struct.error, RecursionError) as error:
        raise SystemExit(f"rootfs: {error}")
