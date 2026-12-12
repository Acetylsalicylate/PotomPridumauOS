#!/usr/bin/env python3
"""Build a local FAT32 package volume. Never open the user's data disk."""
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


def build(source, output, doom):
    build_dir = output.parent
    with tempfile.TemporaryDirectory(dir=build_dir) as tmp:
        work = Path(tmp)
        image = work / "packages.img"
        with image.open("wb") as disk:
            disk.truncate(128 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMPKGS", image], check=True)
        for folder in sorted(source.iterdir()):
            if not folder.is_dir():
                continue
            name = folder.name
            if not re.fullmatch("[a-z][a-z0-9-]{0,30}", name):
                raise ValueError(f"invalid package name {name}")
            target = work / name
            shutil.copytree(folder, target)
            binary = target / "program"
            assets = target / "share"
            if name == "doom":
                if not doom:
                    print("Skipping Doom. Prepare local assets with make doom-source doom-data")
                    continue
                shutil.copyfile(build_dir / "bin/doom", binary)
                shutil.copytree(build_dir / "doom-data", assets)
                shutil.copyfile(Path(doom) / "LICENSE.TXT", assets / "doom-license.txt")
            elif name == "kilo":
                shutil.copyfile(build_dir / "bin/kilo", binary)
                assets.mkdir()
                shutil.copyfile("userspace/vendor/kilo/LICENSE", assets / "license.txt")
            elif not binary.exists() and (target / "main.c").is_file():
                subprocess.run([sys.executable, "tools/build-c-apps.py", binary, target / "main.c"], check=True)
            if not (target / "info").is_file() or not binary.is_file():
                raise ValueError(f"{name} needs info and program or main.c")
            if assets.exists() and any(not f.is_file() for f in assets.iterdir()):
                raise ValueError(f"{name}/share must contain regular files only")
            subprocess.run(["mcopy", "-i", image, "-s", target, "::/"], check=True)
        image.replace(output)


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
