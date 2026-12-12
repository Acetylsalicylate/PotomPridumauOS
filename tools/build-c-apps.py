#!/usr/bin/env python3
"""Build a C utility or package executable against the guest libc."""
import os
from pathlib import Path
import subprocess
import sys

REPO = Path(__file__).resolve().parent.parent
USER = REPO / "userspace"
LIBC = USER / "libc"
DOOM = USER / "doom"
VENDOR = USER / "vendor"


def replace(source, first, last, replacement):
    start = source.index(first)
    end = source.index(last, start)
    return source[:start] + replacement + source[end:]


def build(output, source=None):
    directory = output.parent
    work = directory.parent / "c-apps" / (output.name if source is None else directory.name)
    work.mkdir(parents=True, exist_ok=True)
    directory.mkdir(parents=True, exist_ok=True)
    cc = os.environ.get("CC", "cc")
    flags = [
        "-O2", "-std=gnu11", "-fno-pie", "-fno-stack-protector", "-ffreestanding",
        "-ffunction-sections", "-fdata-sections", "-mno-red-zone", "-mcmodel=large",
        "-I", DOOM, "-I", VENDOR / "sbase",
    ]

    def compile_c(source, *extra):
        output = work / (source.stem + ".o")
        subprocess.run([cc, *flags, *extra, "-c", source, "-o", output], check=True)
        return output

    bridge = work / "bridge.o"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-type=lib", "--emit=obj",
        "--target=x86_64-unknown-none", "-C", "panic=abort", "-C", "opt-level=2",
        "-C", "relocation-model=static", "-C", "code-model=large", "-C", "no-redzone=yes",
        DOOM / "bridge.rs", "-o", bridge,
    ], check=True)
    common = [compile_c(LIBC / "libc.c"), compile_c(LIBC / "start.c"), bridge]

    def link(objects):
        pending = work / "program.new"
        subprocess.run([
            "ld", "-T", USER / "linker.ld", "--defsym=__heap_size=4194304", "--build-id=none",
            "-z", "max-page-size=4096", "-z", "noexecstack", "--gc-sections",
            "-o", pending, *objects, *common,
        ], check=True)
        pending.replace(output)

    if source is not None:
        link([compile_c(source)])
        return
    if output.name == "head":
        sbase = VENDOR / "sbase"
        link([compile_c(sbase / name) for name in (
            "head.c", "libutil/eprintf.c", "libutil/fshut.c", "libutil/strtonum.c",
        )])
        return
    if output.name != "kilo":
        raise ValueError(f"unknown utility {output.name}")

    kilo = (VENDOR / "kilo/kilo.c").read_text()
    kilo = replace(kilo, "static struct termios orig_termios", "/* Read a key", r'''
extern ssize_t kilo_read(int, void *, size_t);
static int enableRawMode(int fd) {
    (void)fd;
    const char sequence[] = "\x1b[?1049h";
    write(STDOUT_FILENO, sequence, sizeof(sequence) - 1);
    return 0;
}
#define read kilo_read

''')
    kilo = replace(kilo, "int getCursorPosition", "int is_separator", '''
static int getWindowSize(int ifd, int ofd, int *rows, int *cols) {
    (void)ifd;
    (void)ofd;
    *rows = 13;
    *cols = 49;
    return 0;
}

''')
    kilo = kilo.replace("    signal(SIGWINCH, handleSigWinCh);", "")
    kilo = kilo.replace('HL_COMMENT,row->size-i', 'HL_COMMENT,row->rsize-i')
    kilo = kilo.replace('    free(line);\n    fclose(fp);', '    if (ferror(fp)) { perror("Reading file"); exit(1); }\n    free(line);\n    fclose(fp);')
    kilo = replace(kilo, "    /* Use truncate +", "    close(fd);", """    if (write(fd,buf,len) != len) goto writeerr;
    if (ftruncate(fd,len) == -1) goto writeerr;

""")
    source = work / "kilo.c"
    source.write_text(kilo.replace("#define _POSIX_C_SOURCE 200809L", ""))
    link([compile_c(source, "-Dmain=kilo_main", "-Dexit=kilo_exit", "-include", LIBC / "ascii.h"),
                  compile_c(LIBC / "kilo-terminal.c")])


if __name__ == "__main__":
    build(Path(sys.argv[1]).resolve(), Path(sys.argv[2]) if len(sys.argv) == 3 else None)
