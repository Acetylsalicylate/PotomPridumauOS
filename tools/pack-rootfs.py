#!/usr/bin/env python3
"""Pack the boot filesystem from a directory of ordinary files."""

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


def main(directory, image, utilities):
    tree = read_tree(directory)
    if utilities:
        binaries = tree.setdefault(b"bin", {})
        if not isinstance(binaries, dict):
            raise ValueError("/bin must be a directory to install built utilities")
        for utility in utilities:
            name = os.fsencode(utility.name)
            if name in binaries:
                raise ValueError(f"built utility conflicts with an entry in {directory / 'bin' / utility.name}")
            binaries[name] = utility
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
    try:
        main(Path(sys.argv[1]), Path(sys.argv[2]), list(map(Path, sys.argv[3:])))
    except (OSError, ValueError, struct.error, RecursionError) as error:
        raise SystemExit(f"rootfs: {error}")
