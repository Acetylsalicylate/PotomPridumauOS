#!/usr/bin/env python3
"""Install the pinned Freedoom Phase 2 IWAD and its license under build/."""

import hashlib
from pathlib import Path
import shutil
import sys
from zipfile import ZipFile

ARCHIVE_SHA256 = "3f9b264f3e3ce503b4fb7f6bdcb1f419d93c7b546f4df3e874dd878db9688f59"
FILES = {
    "COPYING.txt": "COPYING.txt",
    "CREDITS.txt": "CREDITS.txt",
    "CREDITS-MUSIC.txt": "CREDITS-MUSIC.txt",
    "freedoom2.wad": "doom2.wad",
}


def extract(archive, target):
    with archive.open("rb") as data:
        if hashlib.file_digest(data, "sha256").hexdigest() != ARCHIVE_SHA256:
            raise SystemExit("Freedoom archive SHA-256 does not match the pinned release")
    target.mkdir(parents=True, exist_ok=True)
    with ZipFile(archive) as files:
        for old, new in FILES.items():
            temporary = target / (new + ".tmp")
            try:
                with files.open(f"freedoom-0.13.0/{old}") as source, temporary.open("wb") as output:
                    shutil.copyfileobj(source, output)
                temporary.replace(target / new)
            finally:
                temporary.unlink(missing_ok=True)


if __name__ == "__main__":
    extract(Path(sys.argv[1]), Path(sys.argv[2]))
