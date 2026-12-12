#!/usr/bin/env python3
"""Build Lua, the minimal MicroPython port, and TinyCC for the guest."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import sys

REPO = Path(__file__).resolve().parent.parent
USER = REPO / "userspace"
PORT = USER / "devtools"
ABI = USER / "doom"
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
    "tinycc": ("https://github.com/TinyCC/tinycc.git", "79ba990875c3c316f8cd06672896063e38f40887"),
}


def run(*args, **kwargs):
    subprocess.run(args, check=True, **kwargs)


def fetch(name, destination):
    url, revision = SOURCES[name]
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        checkout = Path(tmp) / name
        run("git", "init", "-q", checkout)
        run("git", "-C", checkout, "fetch", "--depth", "1", url, revision)
        run("git", "-C", checkout, "checkout", "--detach", "FETCH_HEAD")
        checkout.rename(destination)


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

    if name in {"lua", "tcc"}:
        sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
        libm = sysroot / "lib/rustlib/src/rust/library/compiler-builtins/libm/src/lib.rs"
        math = work / "libmath.a"
        rlib = work / "liblibm.rlib"
        rust_float = [arg.replace("x86_64-unknown-none", "x86_64-unknown-linux-gnu") for arg in RUST]
        run(*rust_float, "--crate-name", "libm",
            "--crate-type=rlib", libm, "-o", rlib)
        run(*rust_float, "--crate-type=staticlib",
            "--extern", f"libm={rlib}", PORT / "math.rs", "-o", math)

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
    elif name == "tcc":
        tree = work / "source"
        shutil.copytree(source, tree, dirs_exist_ok=True, ignore=shutil.ignore_patterns(".git"))
        header = tree / "tcc.h"
        header.write_text(header.read_text().replace(
            "#if defined _WIN32 == defined TCC_TARGET_PE",
            "#if !defined(POTOM_CROSS) && defined _WIN32 == defined TCC_TARGET_PE", 1))
        version = (tree / "VERSION").read_text().strip()
        (tree / "config.h").write_text(
            f'#define TCC_VERSION "{version}"\n#define CONFIG_TCCDIR "/lib/tcc"\n'
            '#define CC_NAME CC_gcc\n')
        converter = work / "c2str"
        run(os.environ.get("HOSTCC", "cc"), "-DC2STR", tree / "conftest.c", "-o", converter)
        run(converter, tree / "include/tccdefs.h", tree / "tccdefs_.h")
        options = ["-I", tree, "-DTCC_TARGET_X86_64", "-DPOTOM_CROSS",
                   "-DCONFIG_TCC_STATIC", "-DCONFIG_TCC_SEMLOCK=0", "-DCONFIG_TCC_PREDEFS=1", f'-DPOTOM_TCC_VERSION="{version}"']
        objects = [compile_c(path, *options) for path in (tree / "libtcc.c", PORT / "tcc-main.c")]
        run("ld", *link, *objects, *common, math)
    else:
        raise ValueError(f"unsupported tool: {name}")
    pending.replace(output)


if __name__ == "__main__":
    if sys.argv[1] == "--fetch":
        fetch(sys.argv[2], Path(sys.argv[3]))
    else:
        build(sys.argv[1], Path(sys.argv[2]).resolve(), Path(sys.argv[3]))
