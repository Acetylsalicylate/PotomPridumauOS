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


def pack_tree(output, directory, parent=0, path_length=0):
    for child in sorted(directory.iterdir(), key=lambda entry: os.fsencode(entry.name)):
        name = os.fsencode(child.name)
        length = path_length + 1 + len(name)
        if len(name) > 255 or length > 4096:
            raise ValueError(f"path is too long: {child}")
        info = child.lstat()
        offset = output.tell()
        if stat.S_ISDIR(info.st_mode):
            size = DIRECTORY
        elif stat.S_ISREG(info.st_mode) and info.st_size < DIRECTORY:
            size = info.st_size
        else:
            raise ValueError(f"expected a directory or regular file smaller than 4 GiB: {child}")
        output.write(struct.pack("<III", parent, size, len(name)))
        output.write(name)
        if size == DIRECTORY:
            pack_tree(output, child, offset, length)
        else:
            with child.open("rb") as data:
                shutil.copyfileobj(data, output)
            if output.tell() != offset + 12 + len(name) + size:
                raise ValueError(f"file size changed while packing: {child}")


def main(directory, image):
    # Publish only complete images and leave the timestamp alone on identical builds.
    with tempfile.NamedTemporaryFile(dir=image.parent, delete=False) as output:
        temporary = Path(output.name)
        try:
            output.write(b"PFS1")
            pack_tree(output, directory)
            output.close()
            if not image.exists() or not filecmp.cmp(temporary, image, shallow=False):
                temporary.replace(image)
        finally:
            temporary.unlink(missing_ok=True)


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]), Path(sys.argv[2]))
    except (OSError, ValueError, struct.error, RecursionError) as error:
        raise SystemExit(f"rootfs: {error}")
