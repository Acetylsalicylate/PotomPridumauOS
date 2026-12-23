#!/usr/bin/env python3
"""Build Lua, the minimal MicroPython port, GNU as and slimcc for the guest."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

REPO = Path(__file__).resolve().parent.parent
USER = REPO / "userspace"
PORT = USER / "devtools"
ABI = USER / "runtime"
LIBC = USER / "libc"
CC = os.environ.get("CC", "cc")
RUST = [
    "rustc", "--edition=2024", "--target=x86_64-unknown-none",
    "-C", "panic=abort", "-C", "opt-level=2", "-C", "relocation-model=static",
    "-C", "code-model=large", "-C", "no-redzone=yes",
]
CFLAGS = [
    "-O2", "-std=gnu11", "-fno-pie", "-fno-stack-protector", "-ffreestanding",
    "-ffunction-sections", "-fdata-sections", "-mno-red-zone", "-mcmodel=large",
    "-I", ABI,
]


SOURCES = {
    "lua": ("https://github.com/lua/lua.git", "312b9efaa1061c2c4cad08554dbc1351c3270eef"),
    "micropython": (
        "https://github.com/micropython/micropython.git",
        "78ff170de9e32c79db6e64d3e33d2bd60002bdcd",
    ),
    "slimcc": ("https://github.com/fuhsnn/slimcc.git", "838d9fb56fe33ab18a6a2daf40bc4050acffc039"),
    "binutils": ("https://ftp.gnu.org/gnu/binutils/binutils-2.44.tar.xz",
                 "ce2017e059d63e67ddb9240e9d4ec49c2893605035cd60e92ad53177f4377237"),
}


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def fetch(name, destination):
    url, revision = SOURCES[name]
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        if name == "binutils":
            archive = Path(tmp) / "binutils.tar.xz"
            run("curl", "-fL", url, "-o", archive)
            if hashlib.sha256(archive.read_bytes()).hexdigest() != revision:
                raise ValueError("invalid Binutils checksum")
            with tarfile.open(archive) as tar:
                tar.extractall(tmp, filter="data")
            (Path(tmp) / "binutils-2.44").rename(destination)
            return
        checkout = Path(tmp) / name
        run("git", "init", "-q", checkout)
        run("git", "-C", checkout, "fetch", "--depth", "1", url, revision)
        run("git", "-C", checkout, "checkout", "--detach", "FETCH_HEAD")
        checkout.rename(destination)


def build_math(work):
    """The same no_std libm and decimal routines serve the C and Clang SDKs."""
    work.mkdir(parents=True, exist_ok=True)
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    libm = sysroot / "lib/rustlib/src/rust/library/compiler-builtins/libm/src/lib.rs"
    archive = work / "libmath.a"
    rlib = work / "liblibm.rlib"
    rust_float = [arg.replace("x86_64-unknown-none", "x86_64-unknown-linux-gnu") for arg in RUST]
    # Keep panic locations in the static runtime independent of the checkout
    # and the host user's rustup directory.
    rust_float.extend([f"--remap-path-prefix={REPO}=.", f"--remap-path-prefix={sysroot}=rust"])
    run(*rust_float, "--crate-name", "libm", "--crate-type=rlib", libm, "-o", rlib)
    run(*rust_float, "--crate-type=staticlib", "--extern", f"libm={rlib}",
        PORT / "math.rs", "-o", archive)
    return archive


def build(name, source, output):
    output = output.resolve()
    work = output.parent.parent / "devtools" / name
    work.mkdir(parents=True, exist_ok=True)
    output.parent.mkdir(parents=True, exist_ok=True)

    def compile_c(path, *extra):
        obj = work / (path.stem + ".o")
        run(CC, *CFLAGS, *extra, "-c", path, "-o", obj)
        return obj

    bridge = work / "bridge.o"
    run(*RUST, "--crate-type=lib", "--emit=obj", ABI / "bridge.rs", "-o", bridge)
    common = [
        compile_c(LIBC / "start.c"), compile_c(LIBC / "libc.c"),
        compile_c(PORT / "compat.c"), compile_c(PORT / "jump.S"), bridge,
    ]
    pending = work / (name + ".new")
    link = [
        "-T", USER / "linker.ld", "--defsym=__heap_size=12582912",
        "--build-id=none", "-z", "max-page-size=4096", "-z", "noexecstack",
        "--gc-sections", "-o", pending,
    ]

    if name in {"lua", "slimcc", "as"}:
        math = build_math(work)

    if name == "lua":
        sources = sorted(path for path in source.glob("*.c") if path.stem not in {
            "lua", "luac", "onelua", "ltests", "linit", "liolib", "loslib", "loadlib", "ldblib",
        })
        objects = [compile_c(path, "-I", source) for path in [*sources, PORT / "lua-main.c"]]
        run("ld", *link, *objects, *common, math)
    elif name == "micropython":
        port = work / "port"
        shutil.copytree(PORT / "micropython", port, dirs_exist_ok=True)
        archive = work / "objects" / "micropython.a"
        run("make", "-C", port, f"BUILD={archive.parent}", f"MICROPY_SOURCE={source}",
            f"POTOM_ABI={ABI}", f"CC={CC}")
        run("ld", *link, *common, archive)
    elif name == "slimcc":
        main = work / "main.c"
        run("patch", "-o", main, source / "main.c", PORT / "slimcc.patch")
        options = ["-I", source, "-DBOOTSTRAP_NO_FENV", '-DSLIMCC_VERSTR="slimcc 838d9fb (PotomPridumauOS)"']
        sources = [p for p in sorted(source.glob("*.c")) if p.name not in {"main.c", "platform.c"}]
        objects = [compile_c(p, *options) for p in [main, *sources, PORT / "slim-platform.c"]]
        libgcc = subprocess.check_output([CC, "-print-libgcc-file-name"], text=True).strip()
        run("ld", *link, *objects, *common, math, libgcc)
        sdk = output.parent.parent / "sdk"
        lib = sdk / "lib"
        lib.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(common[0], lib / "start.o")
        run("ld", "-r", "-o", lib / "libc.o", common[1], bridge)
        shutil.copytree(source / "slimcc_headers/include", sdk / "include", dirs_exist_ok=True)
        shutil.copytree(PORT / "include", sdk / "include", dirs_exist_ok=True, copy_function=shutil.copy)
        shutil.copyfile(source / "LICENSE", lib / "slimcc.LICENSE")
    elif name == "as":
        gas = work.parent / "gas-elf"
        gas.mkdir(exist_ok=True)
        if not (gas / "Makefile").exists():
            run(source / "configure", "--target=x86_64-elf", "--disable-nls", "--disable-werror",
                "--disable-gprof", "--disable-ld", "--disable-binutils", "--disable-gdb",
                "--disable-sim", "--disable-shared", "--without-zstd", "--without-zlib",
                "--disable-plugins", "--disable-gprofng", f"CC={CC}",
                "CFLAGS=-O2 -ffunction-sections -fdata-sections -fno-pie -no-pie -mcmodel=large "
                "-mno-red-zone -fno-stack-protector -ffreestanding", cwd=gas)
        # configure runs on Linux, but guest processes have no TLS base.
        # Python does not inherit the outer make jobserver file descriptors.
        env = {k: v for k, v in os.environ.items() if k not in {"MAKEFLAGS", "MFLAGS"}}
        run("make", "-j8", "configure-bfd", cwd=gas, env=env)
        config = gas / "bfd/config.h"
        lines = config.read_text().splitlines(keepends=True)
        adapted = "".join("#define TLS\n" if line.startswith("#define TLS ") else line for line in lines)
        if adapted != "".join(lines):
            config.write_text(adapted)
        run("make", "-j8", "all-gas", cwd=gas, env=env)
        objects = sorted((gas / "gas").glob("*.o")) + sorted((gas / "gas/config").glob("*.o"))
        # Linux configure sees glibc, but the guest needs libiberty's fallbacks.
        for filename in ("getopt.c", "getopt1.c", "fnmatch.c"):
            src = work / filename
            src.write_text((source / "libiberty" / filename).read_text()
                           .replace("defined __GLIBC__ && __GLIBC__ >= 2", "0")
                           .replace("!defined (__GNU_LIBRARY__)", "1"))
            objects.append(compile_c(src, "-I", source / "include", "-DHAVE_STRING_H=1"))
        objects.append(compile_c(PORT / "gas-compat.c"))
        objects.append(compile_c(LIBC / "sdk/wide.c"))
        run("ld", *link, "--defsym=__isoc23_sscanf=__isoc99_sscanf", *objects, *common, gas / "opcodes/.libs/libopcodes.a",
            gas / "bfd/.libs/libbfd.a", gas / "libiberty/libiberty.a", gas / "zlib/libz.a", math)
        lib = output.parent.parent / "sdk/lib"
        lib.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / "COPYING3", lib / "as.COPYING")
    else:
        raise ValueError(f"unsupported tool: {name}")
    pending.replace(output)


if __name__ == "__main__":
    if sys.argv[1] == "--math":
        build_math(Path(sys.argv[2]))
    elif sys.argv[1] == "--fetch":
        fetch(sys.argv[2], Path(sys.argv[3]))
    else:
        build(sys.argv[1], Path(sys.argv[2]).resolve(), Path(sys.argv[3]))
