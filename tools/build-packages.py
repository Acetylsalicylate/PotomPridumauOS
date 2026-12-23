#!/usr/bin/env python3
"""Build a local FAT32 package volume. Never open the user's data disk."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


def build(source, output, doom, clang=False):
    build_dir = output.parent
    with tempfile.TemporaryDirectory(dir=build_dir) as tmp:
        work = Path(tmp)
        image = work / "packages.img"
        with image.open("wb") as disk:
            disk.truncate((256 if clang else 128) << 20)
        cluster = ["-s", "4"] if clang else []
        subprocess.run(["mkfs.fat", "-F", "32", *cluster, "-n", "POTOMPKGS", image], check=True)
        for folder in sorted(source.iterdir()):
            if not folder.is_dir():
                continue
            name = folder.name
            if not re.fullmatch("[a-z][a-z0-9-]{0,30}", name):
                raise ValueError(f"invalid package name {name}")
            if name == "clang" and not clang:
                continue
            target = work / name
            shutil.copytree(folder, target)
            binary = target / "program"
            assets = target / "share"
            if name == "clang":
                shutil.copyfile(build_dir / "bin/clang", binary)
                shutil.copytree(build_dir / "clang-sdk/share", assets)
                (target / "bin").mkdir()
                for command in ("clang++", "ld.lld", "llvm-ar", "llvm-ranlib"):
                    shutil.copyfile(build_dir / "clang-port/launcher", target / "bin" / command)
            elif name == "doom":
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
            if (target / "bin").exists():
                for cmd in (target / "bin").iterdir():
                    if (not cmd.is_file() or cmd.name == name or cmd.name.endswith(".")
                            or not re.fullmatch(r"[a-z][a-z0-9+._-]{0,30}", cmd.name)):
                        raise ValueError(f"invalid extra command in {name}: {cmd.name}")
            subprocess.run(["mcopy", "-i", image, "-s", target, "::/"], check=True)
        image.replace(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("doom")
    parser.add_argument("--clang", action="store_true")
    build(**vars(parser.parse_args()))
