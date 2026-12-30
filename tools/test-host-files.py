#!/usr/bin/env python3
"""Round-trip an isolated data volume and verify exclusive QEMU access."""
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory


def main():
    with TemporaryDirectory() as raw:
        folder = Path(raw)
        disk = folder / "sample.img"
        dest = folder / "out"
        src = folder / "Мои файлы"
        src.mkdir()
        contents = "# Привет\n".encode()
        name = "two words.md"
        (src / name).write_bytes(contents)
        (src / "nested").mkdir()
        (src / "nested" / "file.txt").write_text("text")
        guest = "/data/Inbox/" + src.name
        subprocess.run(["make", "disk", f"DATA_IMG={disk}", "DATA_SIZE=64M"], check=True)

        def run(*args, fails=False):
            cmd = [sys.executable, "tools/host-files.py", "--image", disk, *args]
            result = subprocess.run(cmd, text=True, capture_output=True, timeout=20)
            if bool(result.returncode) != fails:
                raise RuntimeError((cmd, result.stdout, result.stderr))
            return result.stderr if fails else result.stdout

        subprocess.run(["make", "import", f"FILE={src}", f"DATA_IMG={disk}"], check=True)
        assert disk.stat().st_size == 64 << 20
        assert "already exists" in run("put", src, fails=True)
        assert name in run("ls", guest)
        run("get", guest, "--to", dest)
        assert (dest / src.name / name).read_bytes() == contents
        assert (dest / src.name / "nested" / "file.txt").read_text() == "text"
        subprocess.run(["make", "export", f"FILE={guest}/{name}", f"OUT={dest}", f"DATA_IMG={disk}"], check=True)
        assert (dest / name).read_bytes() == contents
        assert "already exists" in run("get", guest + "/" + name, "--to", dest, fails=True)
        run("put", src / name, "--to", "/data/../bin", fails=True)
        run("get", "/data/*", fails=True)
        (src / "link").symlink_to(src / name)
        run("put", src, "--to", "/data/Other", fails=True)
        with subprocess.Popen(["qemu-system-x86_64", "-m", "64M", "-S", "-display", "none",
                               "-qmp", "stdio", "-drive", f"file={disk},format=raw,if=ide,index=0"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
            try:
                # Avoid racing the VM for the initial lock on slower host mounts.
                if b"QMP" not in vm.stdout.readline():
                    raise RuntimeError("QEMU failed to open the volume")
                assert "busy" in run("put", src / name, fails=True)
            finally:
                vm.terminate()
        assert name in run("ls", guest)
    print("Host files round trip and locking passed")


if __name__ == "__main__":
    main()
