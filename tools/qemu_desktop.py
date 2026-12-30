"""Drive the graphical desktop through QEMU's monitor and serial log."""
from contextlib import contextmanager
from pathlib import Path
import subprocess
import tempfile
import time


class Desktop:
    def __init__(self, vm, log):
        self.vm = vm
        self.log = log

    def wait_for(self, marker, *, count=1, timeout=60):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            output = self.log.read_bytes() if self.log.exists() else b""
            if self.vm.poll() is not None or b"[PANIC]" in output or b"faulted" in output:
                raise RuntimeError(output[-1000:])
            if output.count(marker) >= count:
                return output
            time.sleep(.1)
        raise RuntimeError(f"missing {marker!r} (expected {count}): {output[-1000:]!r}")

    def send(self, command, delay=.2):
        self.vm.stdin.write((command + "\n").encode())
        self.vm.stdin.flush()
        time.sleep(delay)

    def type_line(self, line):
        keys = {".": "dot", "/": "slash", "-": "minus", "+": "shift-equal",
                " ": "spc", "=": "equal"}
        for ch in line:
            self.send("sendkey " + keys.get(ch, ch), .17)
        self.send("sendkey ret", .55)


@contextmanager
def boot_desktop(iso, disk, ram="256M", audio=None, cpu=None):
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "serial"
        sound = (["-audiodev", f"wav,id=audio,out.frequency=48000,path={audio}",
                  "-device", "AC97,audiodev=audio"] if audio else [])
        with subprocess.Popen([
            "qemu-system-x86_64", "-m", ram, "-smp", "4", "-cdrom", iso,
            "-boot", "order=d", "-drive", f"file={disk},format=raw,if=ide,index=0",
            *sound, *(["-cpu", cpu] if cpu else []),
            "-display", "none", "-serial", f"file:{log}", "-monitor", "stdio", "-no-reboot",
        ], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as vm:
            try:
                desktop = Desktop(vm, log)
                desktop.wait_for(b"desktop: ready")
                desktop.wait_for(b"[INFO] ELF userspace exited with status 0")
                yield desktop
            finally:
                vm.terminate()
