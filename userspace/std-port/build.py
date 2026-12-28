#!/usr/bin/env python3
"""Prepare a private Rust source overlay and build the userspace std demo."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys


PORT = Path(__file__).resolve().parent
USERSPACE = PORT.parent


def add_branch(path, branch, before="cfg_select! {"):
    source = path.read_text()
    if source.count(before) < 1:
        raise SystemExit(f"unsupported Rust source layout in {path}")
    path.write_text(source.replace(before, f'{before}\n{branch}', 1))


def configure_std(library):
    std = library / "std/src/sys"
    add_branch(std / "alloc/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        use potompridumau as imp;
    }''')
    add_branch(std / "stdio/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::*;
    }''')
    add_branch(std / "pal/mod.rs", '''    target_os = "potompridumau" => {
        mod unsupported;
        mod potompridumau;
        pub use potompridumau::*;
        pub(crate) use potompridumau::{abi, fs_abi, gui_abi, heap, process_abi};
    }''')
    add_branch(std / "fs/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        use potompridumau as imp;
        pub use potompridumau::{chdir, getcwd};
        #[expect(dead_code)]
        mod unsupported;
    }''')
    add_branch(std / "paths/mod.rs", '''    target_os = "potompridumau" => {
        #[expect(dead_code)]
        mod unsupported;
        mod imp {
            pub use crate::sys::fs::{chdir, getcwd};
            pub use super::unsupported::{JoinPathsError, SplitPaths, current_exe, home_dir, join_paths, split_paths, temp_dir};
        }
    }''')
    unix_path = std / "path/unix.rs"
    path_source = unix_path.read_text()
    marker = 'cfg!(any(unix, target_os = "hermit", target_os = "wasi", target_os = "motor"))'
    if path_source.count(marker) != 1:
        raise SystemExit(f"unsupported Rust Unix path source layout in {unix_path}")
    unix_path.write_text(path_source.replace(marker, marker.replace(
        'target_os = "wasi"', 'target_os = "wasi", target_os = "potompridumau"'
    )))
    add_branch(std / "exit.rs", '''        target_os = "potompridumau" => crate::sys::pal::abi::exit(code),''',
               before="pub fn exit(code: i32) -> ! {\n    cfg_select! {")
    add_branch(std / "time/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        use potompridumau as imp;
    }''')
    add_branch(std / "thread/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::*;
    }''')
    env = std / "env/mod.rs"
    source = env.read_text()
    marker = '#[cfg(any(\n'
    if source.count(marker) != 1:
        raise SystemExit(f"unsupported Rust env source layout in {env}")
    env.write_text(source.replace(marker, f'{marker}    target_os = "potompridumau",\n'))
    add_branch(env, '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::*;
    }''')
    args = std / "args/mod.rs"
    original = args.read_text()
    marker = '#[cfg(any(\n'
    if original.count(marker) != 1:
        raise SystemExit(f"unsupported Rust args source layout in {args}")
    args.write_text(original.replace(marker, f'{marker}    target_os = "potompridumau",\n'))
    add_branch(args, '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::{args, Args};
        pub(crate) use potompridumau::init;
    }''')
    add_branch(std / "io/error/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::*;
    }''')
    add_branch(std / "io/mod.rs", '''        target_os = "potompridumau" => {
            mod potompridumau;
            pub use potompridumau::*;
        }''')
    os_module = library / "std/src/os/mod.rs"
    with os_module.open("a") as output:
        output.write('\n#[cfg(target_os = "potompridumau")]\npub mod potompridumau;\n')
    random = std / "random/mod.rs"
    upstream = random.read_text()
    marker = '    target_os = "l4re",'
    if upstream.count(marker) != 2:
        raise SystemExit(f"unsupported Rust random source layout in {random}")
    random.write_text(upstream.replace(marker, f'{marker}\n    target_os = "potompridumau",'))

    # Без нативного ELF TLS стандартная библиотека хранит данные по ключам.
    # Деструкторы вызывает сам поток перед THREAD_END.
    tls = std / "thread_local/mod.rs"
    add_branch(tls, '''        target_os = "potompridumau" => {
            mod potompridumau;
            pub(super) use potompridumau::{LazyKey, Key, get, set};
            pub(crate) use potompridumau::cleanup;
        }''', "pub(crate) mod key {\n    cfg_select! {")
    add_branch(tls, '        target_os = "potompridumau" => { pub(crate) fn enable() {} }',
               "mod guard {\n    cfg_select! {")
    add_branch(std / "sync/futex/mod.rs", '''    target_os = "potompridumau" => {
        mod potompridumau;
        pub use potompridumau::*;
    }''')
    # Все примитивы std используют один механизм ожидания через WAIT_WORD.
    for primitive in ("mutex", "condvar", "once", "rwlock", "thread_parking"):
        path = std / f"sync/{primitive}/mod.rs"
        add_branch(path, '        target_os = "potompridumau",', '        target_os = "hermit",')

    pal = std / "pal/potompridumau"
    pal.mkdir()
    for source, destination in [
        (PORT / "alloc.rs", std / "alloc/potompridumau.rs"),
        (PORT / "stdio.rs", std / "stdio/potompridumau.rs"),
        (PORT / "time.rs", std / "time/potompridumau.rs"),
        (PORT / "tls.rs", std / "thread_local/key/potompridumau.rs"),
        (PORT / "word.rs", std / "sync/futex/potompridumau.rs"),
        (PORT / "thread.rs", std / "thread/potompridumau.rs"),
        (PORT / "env.rs", std / "env/potompridumau.rs"),
        (PORT / "args.rs", std / "args/potompridumau.rs"),
        (PORT / "fs.rs", std / "fs/potompridumau.rs"),
        (PORT / "io_error.rs", std / "io/error/potompridumau.rs"),
        (PORT / "is_terminal.rs", std / "io/is_terminal/potompridumau.rs"),
        (PORT / "process.rs", library / "std/src/os/potompridumau.rs"),
        (PORT / "gui.rs", library / "std/src/os/potompridumau/gui.rs"),
        (PORT / "pal.rs", pal / "mod.rs"),
        (USERSPACE / "src/abi.rs", pal / "abi.rs"),
        (USERSPACE / "src/fs_abi.rs", pal / "fs_abi.rs"),
        (USERSPACE / "src/gui_abi.rs", pal / "gui_abi.rs"),
        (USERSPACE / "src/process_abi.rs", pal / "process_abi.rs"),
        (USERSPACE / "src/heap.rs", pal / "heap.rs"),
    ]:
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)


def main():
    output = Path(sys.argv[1]).resolve()
    work = output.parent / "std-port"
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    upstream = sysroot / "lib/rustlib/src/rust/library"
    if not (upstream / "vendor").is_dir():
        raise SystemExit("install the matching rust-src component with its vendored dependencies")

    inputs = [*sorted(PORT.glob("*.rs")), *sorted(PORT.glob("*.json")), Path(__file__),
              USERSPACE / "src/heap.rs", USERSPACE / "src/abi.rs",
              USERSPACE / "src/fs_abi.rs", USERSPACE / "src/process_abi.rs",
              USERSPACE / "src/gui_abi.rs",
              USERSPACE / "linker.ld"]
    fingerprint = hashlib.sha256(subprocess.check_output(["rustc", "-vV"]))
    fingerprint.update((upstream / "Cargo.lock").read_bytes())
    for path in inputs:
        fingerprint.update(hashlib.sha256(path.read_bytes()).digest())
    revision = fingerprint.hexdigest()
    source = work / "rust"
    stamp = source / "revision"
    if not stamp.exists() or stamp.read_text() != revision:
        # Prepare the replacement before removing the previous overlay.
        scratch = work / "rust.new"
        shutil.rmtree(scratch, ignore_errors=True)
        shutil.copytree(upstream, scratch / "library")
        configure_std(scratch / "library")
        (scratch / "revision").write_text(revision)
        shutil.rmtree(source, ignore_errors=True)
        scratch.rename(source)

    # Cargo's build-std source override keeps the installed toolchain untouched.
    cargo_env = os.environ.copy()
    cargo_env.update(
        RUSTC_BOOTSTRAP="1",
        RUSTC_BOOTSTRAP_SYNTHETIC_TARGET="1",
        __CARGO_TESTS_ONLY_SRC_ROOT=str(source / "library"),
        CARGO_ENCODED_RUSTFLAGS=(
            f"-Cmetadata=potom-{revision}\x1f-Clink-arg=-T{USERSPACE / 'linker.ld'}"
        ),
    )
    target = PORT / "x86_64-potompridumau.json"
    subprocess.run([
        "cargo", "build", "--release", "--offline", "--locked",
        "-Zjson-target-spec", "-Zbuild-std=std,panic_abort",
        "-Zbuild-std-features=compiler-builtins-mem",
        "--config", 'source.crates-io.replace-with="rust-src-vendor"',
        "--config", f"source.rust-src-vendor.directory={json.dumps(str(upstream / 'vendor'))}",
        "--manifest-path", USERSPACE / "std-demo/Cargo.toml",
        "--target", target, "--target-dir", work / "target",
    ], env=cargo_env, check=True)
    binaries = work / "target" / target.stem / "release"
    shutil.copyfile(binaries / "std-demo", output)
    for path in map(Path, sys.argv[2:]):
        path.parent.mkdir(parents=True, exist_ok=True)
        name = "file-tools" if path.name in {"tail", "grep", "sort", "uniq", "stat"} else path.name
        shutil.copyfile(binaries / name, path)


if __name__ == "__main__":
    main()
