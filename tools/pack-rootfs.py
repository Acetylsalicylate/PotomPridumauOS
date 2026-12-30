#!/usr/bin/env python3
"""Pack the boot filesystem from a directory of ordinary files."""

import argparse
import filecmp
import io
import os
from pathlib import Path
import shutil
import stat
import struct
import sys
import tempfile


DIRECTORY = 0xFFFFFFFF
ICON_SIZE = 52


def load_icons(directory):
    try:
        from PIL import Image, ImageOps
    except ImportError:
        raise ValueError("install icon dependencies: python3 -m pip install -r tools/icons-requirements.txt") from None

    result = {b"small": {}, b"medium": {}}
    for path in sorted(directory.iterdir()):
        if not path.is_file() or path.name.startswith("."):
            continue
        name = os.fsencode(path.stem + ".rgba")
        if name in result:
            raise ValueError(f"duplicate icon name: {path.stem}")
        source = path
        if path.suffix.lower() == ".svg":
            try:
                from resvg_py import svg_to_bytes
            except ImportError:
                raise ValueError("install resvg-py to pack SVG icons") from None
            source = io.BytesIO(svg_to_bytes(
                svg_string=path.read_text("utf-8"), width=ICON_SIZE,
                height=ICON_SIZE, skip_system_fonts=True,
            ))
        with Image.open(source) as image:
            rgba = ImageOps.exif_transpose(image).convert("RGBA")
            icon = ImageOps.pad(rgba, (ICON_SIZE, ICON_SIZE), method=Image.Resampling.LANCZOS)
            result[name] = icon.tobytes()
            result[b"medium"][name] = icon.resize((40, 40), Image.Resampling.LANCZOS).tobytes()
            result[b"small"][name] = icon.resize((13, 13), Image.Resampling.BOX).tobytes()
    return result


def pack_tree(output, children, parent=0, path_length=0):
    for name, child in sorted(children.items()):
        length = path_length + 1 + len(name)
        if len(name) > 255 or length > 4096:
            raise ValueError(f"path is too long: {name!r}")
        offset = output.tell()
        if isinstance(child, dict):
            size = DIRECTORY
        elif isinstance(child, bytes):
            size = len(child)
        else:
            info = child.lstat()
            if not stat.S_ISREG(info.st_mode) or info.st_size >= DIRECTORY:
                raise ValueError(f"expected a regular file smaller than 4 GiB: {child}")
            size = info.st_size
        output.write(struct.pack("<III", parent, size, len(name)))
        output.write(name)
        if size == DIRECTORY:
            pack_tree(output, child, offset, length)
        elif isinstance(child, bytes):
            output.write(child)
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


def main(directory, image, utilities, video, sdk, icons=None):
    tree = read_tree(directory)
    if icons:
        if b"icons" in tree:
            raise ValueError("/icons already exists in rootfs")
        tree[b"icons"] = load_icons(icons)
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
    parser.add_argument("--icons", type=Path)
    args = parser.parse_args()
    try:
        main(args.directory, args.image, args.utilities, args.video, args.sdk, args.icons)
    except (OSError, ValueError, struct.error, RecursionError) as error:
        raise SystemExit(f"rootfs: {error}")
