#!/usr/bin/env python3
"""Build the static libraries used by the native compiler and its output."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


BUILD = Path("build")
C_ONLY = sys.argv[1:] == ["--c-only"]
WORK = BUILD / ("c-runtime" if C_ONLY else "clang-sdk")
SHARE = WORK / "share"
LIB = BUILD / "llvm/ziglang/lib"
CPP = LIB / "libcxx"
PORT = Path("userspace/clang/native")
CC = os.environ.get("CC", "cc")
CXX = os.environ.get("POTOM_CLANGXX", "clang++-19")
COMMON = ["-ffunction-sections", "-fdata-sections", "-fno-stack-protector", "-mno-red-zone"]
CFLAGS = ["-std=gnu11", "-ffreestanding", "-fno-pie", "-mcmodel=large", "-O2",
          "-Iuserspace/runtime", *COMMON]
CXXFLAGS = [
    "--target=x86_64-unknown-none-elf", "-std=c++23", "-Oz", "-fPIC",
    "-fno-exceptions", "-fno-rtti", "-fvisibility=hidden", "-fvisibility-inlines-hidden",
    "-fno-unwind-tables", "-fno-asynchronous-unwind-tables", "-D_GNU_SOURCE", "-D__potom__",
    "-DNDEBUG", "-D_LIBCPP_PSTL_BACKEND_SERIAL", *COMMON, "-nostdinc", "-include", "__config_site",
    "-isystem", PORT / "include", "-isystem", "userspace/runtime",
    "-isystem", CPP / "include", "-isystem", LIB / "include",
    "-isystem", LIB / "libc/include/x86_64-linux-musl",
    "-isystem", LIB / "libc/include/generic-musl",
]


def run(*args):
    subprocess.run(args, check=True)


def compile_unit(source):
    obj = WORK / (source.name + ".o")
    if source.suffix == ".cpp":
        flags = [CXX, *CXXFLAGS]
        if source.is_relative_to(CPP):
            flags.extend(["-I", CPP / "src", "-D_LIBCPP_BUILDING_LIBRARY"])
            # Select libc++'s implementation for targets without openat,
            # fdopendir and unlinkat. Neither guest volume has symlinks.
            if source == CPP / "src/filesystem/operations.cpp":
                flags.append("-DREMOVE_ALL_USE_DIRECTORY_ITERATOR")
    else:
        flags = [CC, *CFLAGS]
    run(*flags, "-c", source, "-o", obj)
    return obj


def archive(name, objects):
    path = SHARE / name
    tmp = WORK / (name + ".new")
    tmp.unlink(missing_ok=True)
    run("ar", "rcs", tmp, *objects)
    tmp.replace(path)


def headers():
    # Preserve case-sensitive file names and nested include paths on FAT.
    # PFS1 is also used for the kernel's read-only boot filesystem.
    with tempfile.TemporaryDirectory(dir=WORK) as tmp:
        root = Path(tmp)
        system = root / "include"
        shutil.copytree(LIB / "libc/include/generic-musl", system)
        shutil.copytree(LIB / "libc/include/x86_64-linux-musl", system, dirs_exist_ok=True)
        shutil.copyfile("userspace/runtime/platform.h", system / "platform.h")
        shutil.copytree(LIB / "include", root / "resource/include")
        cxx = system / "c++/v1"
        shutil.copytree(CPP / "include", cxx)
        # The Zig distribution supplies this header from its command line.
        # Restore automatic inclusion only in the copy for guest applications.
        config = cxx / "__config"
        config.write_text('#include <__config_site>\n' + config.read_text())
        (cxx / "__config_site").write_text(
            (PORT / "include/__config_site").read_text() + "\n#define _LIBCPP_PSTL_BACKEND_SERIAL\n")
        image = SHARE / "headers.pfs"
        run(sys.executable, "tools/pack-rootfs.py", root, image)
        # pack-rootfs preserves the old timestamp when contents match. The
        # SDK is one grouped Make target, so all outputs must be up to date.
        image.touch()
    shutil.copyfile(CPP / "LICENSE.TXT", SHARE / "libcxx-license.txt")
    shutil.copyfile(LIB / "libc/musl/COPYRIGHT", SHARE / "headers-license.txt")
    for project in ("clang", "lld", "llvm", "compiler-rt"):
        shutil.copyfile(BUILD / "llvm-src" / project / "LICENSE.TXT", SHARE / f"{project}-license.txt")
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    builtins = sysroot / "lib/rustlib/src/rust/library/compiler-builtins"
    shutil.copyfile(builtins / "libm/LICENSE.txt", SHARE / "libm-license.txt")
    shutil.copyfile(builtins / "LICENSE.txt", SHARE / "rust-builtins-license.txt")


def main():
    SHARE.mkdir(parents=True, exist_ok=True)
    c = [Path("userspace/devtools") / src for src in ("compat.c", "gas-compat.c", "jump.S")]
    c.extend(sorted(Path("userspace/libc").glob("sdk/*.c")))
    sources = """algorithm any bind call_once charconv condition_variable
        condition_variable_destructor error_category expected
        filesystem/directory_entry filesystem/directory_iterator
        filesystem/filesystem_clock filesystem/filesystem_error
        filesystem/int128_builtins filesystem/operations filesystem/path
        fstream functional future hash ios ios.instantiations iostream locale
        memory memory_resource mutex mutex_destructor new_handler optional
        ostream print random_shuffle regex ryu/d2fixed ryu/d2s ryu/f2s
        shared_mutex stdexcept string strstream system_error thread valarray
        variant vector"""
    cxx = [CPP / "src" / (unit + ".cpp") for unit in sources.split()]
    cxx.append(Path("userspace/libcxx/runtime.cpp"))
    with ThreadPoolExecutor(max_workers=int(os.getenv("CLANG_JOBS", "3"))) as pool:
        objects = list(pool.map(compile_unit, c))
        archive("libc.a", [BUILD / "cxx/libc.o", BUILD / "cxx/bridge.o", *objects])
        if C_ONLY:
            # The no_std libm archive already carries compiler-builtins.
            for name in ("start.o", "libm.a"):
                shutil.copyfile(BUILD / "cxx" / name, SHARE / name)
            return
        archive("libc++.a", list(pool.map(compile_unit, cxx)))
    run("llvm-strip-19", "--strip-debug", BUILD / "cxx/libm.a", "-o", SHARE / "libm.a")
    builtins = subprocess.check_output(
        [CXX, "--rtlib=compiler-rt", "-print-libgcc-file-name"], text=True).strip()
    shutil.copyfile(builtins, SHARE / "libbuiltins.a")
    shutil.copyfile(BUILD / "cxx/start.o", SHARE / "start.o")
    shutil.copyfile("userspace/linker.ld", SHARE / "linker.ld")
    headers()


if __name__ == "__main__":
    main()
