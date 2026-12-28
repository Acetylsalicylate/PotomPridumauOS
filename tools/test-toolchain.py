#!/usr/bin/env python3
"""Exercise the guest C toolchain on a disposable FAT32 volume."""
import filecmp
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time
from qemu_desktop import boot_desktop


CLANG_TESTS = Path(__file__).resolve().parent.parent / "userspace/clang/tests"


def expect(vm, marker, *, page_fault=False, timeout=60):
    end = time.monotonic() + timeout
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


def test(vm, suite, timeout):
    expect(vm, b"/> ")

    def command(line, expected=b"", *, page_fault=False, seconds=timeout):
        vm.stdin.write(line.encode() + b"\n")
        vm.stdin.flush()
        result = expect(vm, b"/data> ", page_fault=page_fault, timeout=seconds).split(b"\n", 1)[-1]
        failed = b"exited with status" in result or b"(os error " in result
        require_success = not expected or (line.startswith("./") and b"status" not in expected)
        if expected not in result or (failed and require_success):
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


def clang_full_disk(command):
    command("write sentinel keep")
    result = command("postman -i clang", b"exited with status 1")
    if b"disk is full" not in result and b"incomplete package file" not in result:
        raise RuntimeError(f"unexpected installation error: {result!r}")
    for directory in ("bin", "postman", "share"):
        if command(f"ls {directory}").strip() != b"/data>":
            raise RuntimeError(f"failed installation left files in /data/{directory}")
    command("cat sentinel", b"keep")
    command("sync")


def clang(command):
    command("postman info clang", b"Commands: clang, clang++, ld.lld, llvm-ar, llvm-ranlib")
    command("postman -i -c clang", b"binary-only")
    command("mkdir bin")
    command("write bin/ld.lld existing")
    command("postman -i clang", b"already exists")
    command("cat bin/ld.lld", b"existing")
    if b"clang" in command("ls bin").lower():
        raise RuntimeError("command conflict left a partial installation")
    command("rm bin/ld.lld")
    command("postman -i clang", b"Installed clang", seconds=900)
    command("clang --version", b"clang version 19.1.7")
    command("ld.lld --version", b"LLD 19.1.7")
    command("postman -i -c calc", b"Installed calc")
    command("calc 6 * 7", b"42")
    command("postman -r calc", b"Removed calc")
    command("sync")


def clang_offline(command):
    def diagnostic(line, expected):
        if b"exited with status 1" not in command(line, expected):
            raise RuntimeError(f"{line}: diagnostic without failure status")

    command("postman installed", b"clang")
    command("write answer.h 'int answer(void);'")
    command("write answer.c 'int answer(void) { return VALUE; }'")
    command("write main.c '#include <stdio.h>'")
    command('append main.c \'#include "answer.h"\'')
    command(r'''append main.c 'int main(void) { printf("Native C %d!\n", answer()); return 0; }' ''')
    command("clang -E -P -DVALUE=42 answer.c", b"return 42;")
    command("write flags.rsp '-std=c17 -O2 -DVALUE=42 main.c answer.c -o linked'")
    command("clang @flags.rsp")
    command("./linked", b"Native C 42!")
    diagnostic("clang main.c -o linked", b"undefined symbol: answer")
    command("./linked", b"Native C 42!")
    command("clang -std=c17 -S -MMD -MF main.d main.c -o main.s")
    command("cat main.d", b"answer.h")
    command("clang -c main.s -o main.o")
    command("write bad.s 'invalid_instruction'")
    diagnostic("clang -c bad.s -o main.o", b"bad.s:1:1: error:")
    command("clang -c -DVALUE=42 answer.c -o answer.o")
    command("write bad.c 'int main(;'")
    diagnostic("clang -c bad.c -o answer.o", b"bad.c:1:10: error:")
    command("llvm-ar rcS libanswer.a answer.o")
    command("llvm-ranlib libanswer.a")
    command("llvm-ar t libanswer.a", b"answer.o")
    command("clang main.o -L. -lanswer -o from-archive")
    command("./from-archive", b"Native C 42!")
    command("ld.lld -r main.o answer.o -o both.o")
    command("clang -fuse-ld=lld both.o -o linked")
    command("./linked", b"Native C 42!")
    command("clang -c -emit-llvm -DVALUE=42 answer.c -o answer.bc")
    command("clang -O1 -flto main.c answer.bc -o optimized")
    command("./optimized", b"Native C 42!")
    command("clang -std=c17 -O2 sdk.c -o sdk-test")
    command("./sdk-test", b"C SDK OK")
    command("write pt.c '#include <pthread.h>'")
    command("append pt.c 'int main(void) {return !pthread_equal(pthread_self(), pthread_self());}'")
    command("clang -pthread pt.c -o pt")
    command("./pt")
    diagnostic("clang++ -fexceptions app.cpp", b"no exceptions or RTTI")
    diagnostic("clang++ -frtti app.cpp", b"no exceptions or RTTI")
    command("mv share/clang/headers.pfs headers.pfs")
    diagnostic("clang -c main.c -o main.o", b"cannot read /data/share/clang/headers.pfs")
    command("write share/clang/headers.pfs PFS1broken")
    diagnostic("clang -c main.c -o main.o", b"invalid SDK header archive")
    command("rm share/clang/headers.pfs")
    command("mv headers.pfs share/clang/headers.pfs")
    command("write tls.c '_Thread_local volatile int x = 7; int main(void) { return x; }'")
    diagnostic("clang -std=c17 tls.c -o linked", b"TLS is unsupported")
    command("./linked", b"Native C 42!")
    listing = command("ls").lower()
    if b".tmp" in listing or b"main-" in listing or b"answer-" in listing:
        raise RuntimeError("compiler left temporary files")
    command("clang++ -std=c++23 app.cpp -o cxx")
    command("./cxx", b"Native C++ 42")
    command("write share/clang/custom keep")
    command("mv postman/clang saved")
    command("write postman/clang bin/../linked")
    command("postman -r clang", b"invalid receipt")
    command("rm postman/clang")
    command("mv saved postman/clang")
    command("postman -r clang", b"Removed clang")
    command("cat share/clang/custom", b"keep")
    commands = command("ls bin").lower()
    if any(name in commands for name in (b"clang", b"ld.lld", b"llvm-")) or \
            b"headers.pfs" in command("ls share/clang").lower():
        raise RuntimeError("compiler or SDK left after removal")
    # Both outputs must be standalone ELF executables.
    command("./linked", b"Native C 42!")
    command("./cxx", b"Native C++ 42")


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
    extra = ["-drive", f"file={packages},format=raw,if=ide,index=1,snapshot=on"] if packages else []
    native = suite in (clang, clang_full_disk, clang_offline)
    with subprocess.Popen([
        "qemu-system-x86_64", "-m", "1G" if native else "256M", "-smp", "4", "-cdrom", iso,
        "-boot", "order=d", "-drive", f"file={disk},format=raw,if=ide,index=0",
        *extra, "-display", "none", "-serial", "stdio", "-monitor", "none", "-no-reboot",
    ], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
        try:
            test(vm, suite, 360 if native else 60)
        finally:
            vm.terminate()


def check_rollback(iso, packages, work):
    # Leave enough space for the launchers and only part of the compiler.
    # Never fill the user's volume or copy a filler into the normal test.
    disk = work / "almost-full.img"
    filler = work / "existing"
    with disk.open("wb") as f:
        f.truncate(64 << 20)
    with filler.open("wb") as f:
        f.truncate(62 << 20)
    subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
    subprocess.run(["mcopy", "-i", disk, filler, "::/"], check=True)
    boot(iso, disk, clang_full_disk, packages)
    subprocess.run(["fsck.fat", "-n", disk], check=True)


def check_installation(packages, disk, work):
    # The first VM is stopped. Check the entire payload on the data disk
    # before booting it again without access to the package repository.
    source = work / "source"
    installed = work / "installed"
    source.mkdir()
    installed.mkdir()
    subprocess.run(["mcopy", "-s", "-i", packages, "::/clang", source], check=True)
    subprocess.run(["mcopy", "-s", "-i", disk, "::/bin", "::/share", installed], check=True)
    # VFAT permits short names to be reported in either case by mtools.
    def inventory(root):
        return {p.relative_to(root).as_posix().lower(): p for p in root.rglob("*") if p.is_file()}

    package = inventory(source)
    files = inventory(installed)
    expected = {"bin/clang": package["clang/program"]}
    for name, path in package.items():
        if name.startswith("clang/bin/"):
            expected[name.removeprefix("clang/")] = path
        if name.startswith("clang/share/"):
            expected["share/clang/" + name.removeprefix("clang/share/")] = path
    if expected.keys() != files.keys():
        raise RuntimeError(f"installed files differ: {expected.keys() ^ files.keys()}")
    for name, path in expected.items():
        if not filecmp.cmp(path, files[name], shallow=False):
            raise RuntimeError(f"incorrect contents on /data/{name}")


def clang_desktop(iso, disk):
    subprocess.run(["mcopy", "-i", disk, CLANG_TESTS / "demo.cpp", "::/"], check=True)
    with boot_desktop(iso, disk, "1G") as desktop:
        desktop.send("sendkey f1", 1.2)
        desktop.type_line("cd /data")
        desktop.type_line("clang++ -std=c++23 demo.cpp -o demo")
        # Both the compiler and the clang++ launcher must return before ./demo.
        desktop.wait_for(b"[INFO] user task ", count=2, timeout=360)
        desktop.type_line("./demo")
        desktop.type_line("6")
        desktop.wait_for(b"[INFO] user task ", count=3)
        desktop.type_line("exit")
        output = desktop.wait_for(b"desktop: TERMINAL Exited(0)")
        statuses = [line for line in output.splitlines() if b"[INFO] user task " in line]
        if any(not line.endswith(b"exited with status 0") for line in statuses):
            raise RuntimeError(f"desktop task failed: {statuses!r}")
    if subprocess.check_output(["mtype", "-i", disk, "::/gui-ok"]) != b"Desktop C++ 42":
        raise RuntimeError("incorrect C++ result in graphical terminal")
    print("Clang++ in graphical terminal passed", flush=True)


def main(iso, packages=None, clang_disk=None, desktop_iso=None):
    native = packages == "--clang"
    if native != bool(clang_disk):
        raise SystemExit("usage: test-toolchain.py ISO [PACKAGES | --clang CLANG_PACKAGES [DESKTOP_ISO]]")
    with tempfile.TemporaryDirectory() as tmp:
        disk = Path(tmp) / "test.img"
        with disk.open("wb") as f:
            f.truncate((256 if native else 64) << 20)
        cluster = ["-s", "4"] if native else []
        subprocess.run(["mkfs.fat", "-F", "32", *cluster, "-n", "POTOMDATA", disk], check=True)
        if native:
            check_rollback(iso, clang_disk, Path(tmp))
            subprocess.run(["mcopy", "-i", disk, CLANG_TESTS / "sdk.c", CLANG_TESTS / "app.cpp", "::/"], check=True)
            boot(iso, disk, clang, clang_disk)
            check_installation(clang_disk, disk, Path(tmp))
            if desktop_iso:
                clang_desktop(desktop_iso, disk)
            boot(iso, disk, clang_offline)
        elif packages:
            boot(iso, disk, install, packages)
            boot(iso, disk, offline)
        else:
            boot(iso, disk, toolchain)


if __name__ == "__main__":
    main(*sys.argv[1:])
