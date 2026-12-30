#!/usr/bin/env python3
"""Run with Python, Pillow and resvg-py installed."""
from pathlib import Path
import runpy
import tempfile
import unittest

from PIL import Image

load_icons = runpy.run_path(str(Path(__file__).with_name("pack-rootfs.py")))["load_icons"]


class Icons(unittest.TestCase):
    def test_formats(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp)
            Image.new("RGBA", (52, 52), (96, 235, 195, 127)).save(src / "terminal.png")
            for ext in ["jpg", "jpeg"]:
                Image.new("RGB", (20, 10), "red").save(src / f"photo-{ext}.{ext}")
            (src / "files.svg").write_text(
                '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10">'
                '<path d="M0 0H20V10H0Z" fill="#60ebc3"/></svg>', encoding="utf-8")
            icons = load_icons(src)
            self.assertEqual(len(icons[b"small"]), 4)
            self.assertEqual(len(icons[b"small"][b"files.rgba"]), 13 * 13 * 4)
            self.assertEqual(len(icons[b"medium"][b"files.rgba"]), 40 * 40 * 4)
            self.assertEqual(icons[b"terminal.rgba"], bytes((96, 235, 195, 127)) * 52**2)
            for name in (b"photo-jpg", b"photo-jpeg", b"files"):
                image = Image.frombytes("RGBA", (52, 52), icons[name + b".rgba"])
                self.assertEqual(image.getbbox(), (0, 13, 52, 39), name)
                self.assertEqual(image.getpixel((26, 26))[3], 255)

    def test_duplicate_stem(self):
        with tempfile.TemporaryDirectory() as tmp:
            for ext in ["png", "jpg"]:
                Image.new("RGB", (1, 1)).save(Path(tmp) / f"clock.{ext}")
            with self.assertRaisesRegex(ValueError, "duplicate icon name"):
                load_icons(Path(tmp))


if __name__ == "__main__":
    unittest.main()
