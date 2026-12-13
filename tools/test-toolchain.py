#!/usr/bin/env python3
"""Exercise the guest C toolchain on a disposable FAT32 volume."""
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time


def expect(vm, marker, *, page_fault=False):
    end = time.monotonic() + 60
    data = bytearray()
    while marker not in data:
        if not select.select([vm.stdout], [], [], max(0, end - time.monotonic()))[0]:
            raise RuntimeError(f"timeout waiting for {marker!r}")
        chunk = os.read(vm.stdout.fileno(), 4096)
        if not chunk:
            raise RuntimeError("VM exited unexpectedly")
        data.extend(chunk.replace(b"\r", b""))
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        if b"[PANIC]" in data or (not page_fault and b"[EXCEPTION]" in data):
            raise RuntimeError("guest fault")
    return bytes(data)


def test(vm, suite):
    expect(vm, b"/> ")

    def command(line, expected=b"", *, page_fault=False):
        vm.stdin.write(line.encode() + b"\n")
        vm.stdin.flush()
        result = expect(vm, b"/data> ", page_fault=page_fault).split(b"\n", 1)[-1]
        if expected not in result or (b"exited with status" in result and not expected):
            raise RuntimeError(f"{line}: unexpected output {result!r}")
        return result

    command("cd /data")
    result = command("cxx-check", b"CXX OK")
    if b"MMAP OK" not in result:
        raise RuntimeError("anonymous mapping checks did not pass")
    if b"CXX fini" not in result:
        raise RuntimeError("C++ destructor did not run")
    suite(command)
    vm.stdin.write(b"exit\n")
    vm.stdin.flush()
    expect(vm, b"kernel resumed after userspace examples")


def clang(command):
    command("write sample.cpp 'int main() {}'")
    command("clang-probe -std=c++23 sample.cpp", b"Clang 19.1.7 driver: c++ c++23, 14 bytes")
    command("clang-probe -std=c17 sample.cpp", b"invalid language standard")
    command("clang-probe --unsupported-potom-option sample.cpp", b"invalid option")
    command("clang-probe absent.c", b"cannot open source")
    command("write sample.c 'int x;'")
    command("clang-probe sample.c", b"driver: c gnu17, 7 bytes")


def toolchain(command):
    command("as --version", b"GNU Binutils")
    command("write map.c '#include <sys/mman.h>'")
    command("append map.c 'int main(void) { char *p = mmap(0, 4096, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANON, -1, 0); if (p == MAP_FAILED) return 1; *p = 42; return munmap(p, 4096); }'")
    command("slimcc map.c -o map")
    command("./map")
    command("write protect.c '#include <sys/mman.h>'")
    command("append protect.c 'int main(int n, char **v) {'")
    command("append protect.c 'volatile char *p = mmap(0, 4096, n == 3 ? PROT_NONE : PROT_READ, MAP_PRIVATE|MAP_ANON, -1, 0);'")
    command("append protect.c 'if (p == MAP_FAILED || *p) return 1;'")
    command("append protect.c 'if (n == 2) { if (munmap((void *)p, 4096)) return 2; return *p; } *p = 1; return 3; }'")
    command("slimcc protect.c -o protect")
    for args, fault in [("", b"present=true write=true"), (" unmap", b"present=false write=false"),
                        (" no access", b"present=false write=false")]:
        log = command("./protect" + args, b"terminated by a fault", page_fault=True)
        if log.count(b"vector=14 ") != 1 or fault + b" user=true" not in log:
            raise RuntimeError(f"unexpected protection fault: {log!r}")
    command("write hello.c '#include <stdio.h>'")
    command(r'''append hello.c 'int main(void) { printf("Hello %d!\n", 6*7); return 0; }' ''')
    command("slimcc -S hello.c -o hello.s")
    command("as hello.s -o hello.o")
    command("ld /lib/start.o hello.o /lib/libc.o -o manual")
    command("./manual", b"Hello 42!")
    command("slimcc hello.c -o hello")
    command("./hello", b"Hello 42!")
    command("write main.c 'extern int x; int other(void); int main(void) { return x + other(); }'")
    command("write other.c 'int x=7, bss; int *p=&x; int other(void) { return *p * 10 + bss; }'")
    command("slimcc -fPIC -fno-plt main.c other.c -o multi")
    command("./multi", b"exited with status 77")
    command("slimcc -c other.c -o other.o")
    command("ld other.o other.o -o fail", b"duplicate symbol")
    command("ld hello.o -o fail", b"undefined symbol")
    command("ld hello.c -o fail", b"expected x86-64")
    command("write invalid.s 'badinstruction'")
    command("as invalid.s -o fail", b"no such instruction")
    command("write bad.c 'int main(;'")
    command("slimcc bad.c -o fail", b"exited with status 1")
    if b".tmp" in command("ls").lower():
        raise RuntimeError("temporary file leaked")


def install(command):
    command("postman list", b"calc")
    command("postman info kilo", b"Source: no")
    command("postman -i kilo", b"Installed kilo")
    command("postman -i -c kilo", b"binary-only")
    command("postman -i calc", b"Installed calc")
    command("calc 6 * 7", b"42")
    command("postman -i calc", b"already exists")
    command("postman -r calc", b"Removed calc")
    command("postman -i -c calc", b"Installed calc")
    command("postman -i -c hexdump", b"Installed hexdump")
    command("write sample abc")
    command("hexdump sample", b"61 62 63")
    command("write /packages/calc/info test", b"os error 30")
    command("postman -i ../sample", b"exited with status 1")


def offline(command):
    command("postman installed", b"calc")
    command("calc 12 + 5", b"17")
    command("write share/kilo/custom keep")
    for name in ["calc", "hexdump", "kilo"]:
        command(f"postman -r {name}", f"Removed {name}".encode())
    command("cat share/kilo/custom", b"keep")
    if b"calc" in command("ls bin"):
        raise RuntimeError("executable left after removal")


def boot(iso, disk, suite, packages=None):
    extra = ["-drive", f"file={packages},format=raw,if=ide,index=1"] if packages else []
    with subprocess.Popen([
        "qemu-system-x86_64", "-m", "1G" if suite == clang else "256M", "-smp", "4", "-cdrom", iso,
        "-boot", "order=d", "-drive", f"file={disk},format=raw,if=ide,index=0",
        *extra, "-display", "none", "-serial", "stdio", "-monitor", "none", "-no-reboot",
    ], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
        try:
            test(vm, suite)
        finally:
            vm.terminate()


def main(iso, packages=None):
    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / "test.img"
        with disk.open("wb") as f:
            f.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        if packages == "--clang":
            boot(iso, disk, clang)
        elif packages:
            boot(iso, disk, install, packages)
            boot(iso, disk, offline)
        else:
            boot(iso, disk, toolchain)


if __name__ == "__main__":
    main(*sys.argv[1:])
