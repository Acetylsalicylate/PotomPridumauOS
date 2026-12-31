# PotomPridumauOS
[Русский](README.ru.md)

PotomPridumauOS is an educational operating system written in Rust for the
x86_64 architecture. The name is temporary.

At the moment, the kernel is loaded by GRUB2 into 64-bit Long Mode, initializes
the text-mode VGA driver, PIC controllers, and the IDT, and supports keyboard
input. During startup it also validates and parses the Multiboot2 boot
information, initializes physical and virtual memory management, and displays
the memory map.

## Features

- GRUB2 and Multiboot2 kernel loading;
- transition from 32-bit protected mode to 64-bit Long Mode;
- text output in VGA text mode;
- VGA hardware cursor;
- PS/2 keyboard handling;
- Shift and Caps Lock support;
- line wrapping, scrolling, and Backspace;
- PIC remapping;
- interrupt descriptor table (IDT);
- CPU exception handlers;
- Multiboot2 boot-information validation and tag parsing;
- memory-map reporting with low-memory, kernel, and boot-information
  reservations;
- a buddy-based physical frame allocator (PMM) for physical memory below 4 GiB;
- four-level x86_64 virtual memory management (VMM), including 4 KiB mappings;
- a preemptive MLFQ-style kernel task scheduler with CPU affinity and SMP
  scheduling support;
- basic implementations of `memcpy`, `memmove`, `memset`, `memcmp`, and `bcmp`.

## Project Structure

- `boot.asm` — boot code, page tables, and the transition to Long Mode;
- `linker.ld` — kernel linker configuration;
- `grub.cfg` — GRUB bootloader configuration;
- `src/lib.rs` — kernel module declarations;
- `src/kernel.rs` — kernel entry point and panic handler;
- `src/is_ok.rs` — Multiboot2 boot magic and information-address checks;
- `src/init.rs` — boot-information initialization and memory-map reporting;
- `src/multiboot2.rs` — validated Multiboot2 information and tag parser;
- `src/io.rs` — port input and output;
- `src/vga.rs` — VGA text-mode output;
- `src/pic.rs` — PIC configuration and control;
- `src/idt.rs` — interrupt descriptor table and handlers;
- `src/keyboard.rs` — keyboard scancode handling;
- `src/mem.rs` — physical frame allocator and memory utility functions;
- `src/vm.rs` — virtual memory manager;
- `src/heap.rs` — global kernel heap allocator;
- `src/scheduler.rs` — MLFQ-style kernel task scheduler;
- `src/smp.rs` — ACPI/APIC processor discovery and startup;
- `src/timer.rs` — monotonic clock, deadlines and scheduling interrupt handlers.

## Multiboot2 Memory Map

The kernel checks the Multiboot2 boot magic and the alignment of the boot
information address before parsing the information header and tags. Invalid
headers or malformed tag lists stop kernel startup with an error.

The displayed memory map overlays occupied ranges on the ranges reported by
GRUB. If a reported range includes any of these areas, the output splits it at
the reservation boundaries and does not label those parts as available:

- `[0x00000000, 0x0009FC00)` — legacy low memory;
- the loaded kernel image — bounded by `_kernel_start` and `_kernel_end` in
  `linker.ld`;
- the Multiboot2 information structure — its bootloader-provided address and
  total size.

These reservations are applied by the physical memory manager so firmware
memory, the kernel image, and Multiboot2 information are not allocated as
available frames.

## Memory Management and Scheduling

The kernel includes a buddy-based physical frame allocator, an x86_64 virtual
memory manager, and a preemptive kernel task scheduler. See the component
documentation for APIs, initialization order, and current limitations:

- [Physical Memory Manager](docs/pmm.md);
- [Virtual Memory Manager](docs/vmm.md);
- [Kernel Task Scheduler](docs/scheduler.md).

## Requirements

The following tools are required to build the project:

- Rust with the `x86_64-unknown-none` target;
- Cargo and the matching `rust-src` component with vendored dependencies;
- Python 3.10+ with Pillow for desktop icons and resvg-py for SVG sources
  (`python3 -m pip install -r tools/icons-requirements.txt` in a virtual environment);
- Linux x86_64, Bash, GCC, GNU binutils, curl and sha256sum for C++. The first build downloads the [Clang and libc++ bundle](docs/ports.md#c23).
- NASM;
- pkg-config, patch and xz for the built-in player. The first build downloads SDL2 and FFmpeg. Use `make MEDIA=0` to omit the port.
- dosfstools and mtools for the data disk and file transfers.
- GNU `ld`;
- `grub-mkrescue`;
- `gzip`
- `grub-file`;
- x86_64 QEMU for running the kernel;
- `make`.

The Rust target configuration is already specified in the project:

```toml
[lib]
crate-type = ["staticlib"]
test = false
doctest = false
```

## Building

Build a bootable ISO image:

```sh
make
```

The build artifacts will be created in the `build/` directory:

- `build/kernel.elf` — kernel ELF file;
- `build/kernel.elf.gz` — compressed kernel and embedded filesystem, decompressed by GRUB at boot;
- `build/PotomPridumauOS.iso` — bootable ISO image.

To build only the Rust library or link the kernel, use:

```sh
make rust
make build/kernel.elf
```

## Running

Run the kernel in QEMU through the Makefile:

```sh
make run
```

This boots into the desktop. Press F1 for the terminal. QEMU attaches
an AC’97 device and a FAT32 image mounted at `/data`. Enter `ls /music`,
`play`, or `stop` in the terminal.

### Transferring files between the host and the guest

Run these commands on Linux or WSL while QEMU is stopped. The first import
creates the separate `potom-data.img` disk if needed. Changing its contents
does not require rebuilding the ISO.

```sh
make import FILE="/mnt/d/Media/My clip.mp4"
python3 tools/host-files.py put notes.md Music/ --to /data/Inbox
python3 tools/host-files.py ls /data/Inbox
make run-iso
```

`make run-iso` boots the existing `build/PotomPridumauOS.iso` and attaches
the package disk if available. Use `make run` for a first build and launch.
In the guest, press **F5 → Data → Inbox**, select a file and press Enter.
Save changes under `/data` and stop QEMU before copying files back.

```sh
make export FILE=/data/Inbox/notes.md OUT=build/export
python3 tools/host-files.py get /data/Inbox --to build/backup
```

Transfers leave existing files untouched. For a different disk, pass the
same `DATA_IMG=path` to make for import, run and export, or specify
`--image path` before the Python subcommand. New disks default to 256 MiB.
For larger videos, create a separate disk with
`make disk DATA_IMG=media.img DATA_SIZE=2G`. Existing disks keep their size.

## Cleaning

Remove build artifacts and the `build/` directory:

```sh
make clean
```

## Boot checks and userspace

The boot sequence checks that two kernel tasks pinned to CPU 0 both make
progress across timer interrupts, then reclaims their task slots. Next it
runs three programs synchronously on the bootstrap CPU in ring 3 and
reclaims their page tables and frames on return.

The first program is assembled into the kernel. The next two are
independently linked Rust executables, `build/hello.elf` on `core` and
`alloc` and `build/std-demo.elf` on the ported Rust `std`. Both ELF
files are embedded in the ISO's kernel image. The loader accepts
page-aligned, non-overlapping loadable segments within its fixed user
window. Each program gets a private address space, an 8 MiB demand-paged NX stack with a
guard page, and supervisor-only kernel mappings. A synchronous user
exception returns control to the boot code with status `-1`.

The `potom-runtime` crate supplies `_start`, `write(&[u8])`, and
`exit(i32)` for Rust `no_std` programs. Its `print!` and `println!`
macros format without allocating and return `core::fmt::Result`.
For example, `potom_runtime::println!("value = {value:#x}")?` writes
a hexadecimal value from a function returning `core::fmt::Result`. A program exports
`extern "Rust" fn user_main() -> i32`. The return value becomes the
exit status. The ABI uses `int 0x80` with the call number in RAX and
arguments in RDI and RSI. Call 0 writes up to 4096 bytes to COM1 and
returns the byte count or a negative error in RAX. Call 1 exits.
Call 2 returns monotonic nanoseconds since clock initialization.
All CPUs share the HPET counter or fall back to PIT ticks.
Call 3 reads up to 4096 bytes from COM1 into a writable user
buffer and returns `-11` if there is no input yet. Call 4 returns Unix
seconds from the RTC or a negative device error. Call 5 sleeps for the
duration in RDI (seconds) and RSI (nanoseconds, less than one billion).
It returns 0 or `-22` for an invalid nanosecond field. The programs
require an NX-capable CPU.

Both Rust executables reserve a 512 KiB heap in their writable,
non-executable ELF segment. The loader zeroes it and reclaims it on
exit. Both runtimes use the same allocator, which honors alignment,
reuses freed space, and reports exhaustion to fallible allocation APIs.

The `std` port supports ordinary Rust `fn main()`, allocation through
`std::alloc::System`, process exit, standard streams over COM1 or the
graphical terminal, and `std::env::args`. GRUB kernel arguments after the
first `--` are split on ASCII whitespace and passed to `std-demo`. The executable name
comes first, with up to 63 additional arguments in one read-only page.
For example, `multiboot2 /boot/kernel.elf -- demo 42` supplies
`["std-demo", "demo", "42"]`.

`std::env::{var, var_os, vars, vars_os, set_var, remove_var}` use a
process-local environment that starts empty. Iterators hold a snapshot, so
later updates do not affect entries already captured by the iterator.

`std::time::Instant` uses the kernel monotonic clock.
`SystemTime::now()` reads the PC CMOS
RTC as UTC with one-second resolution and interprets two-digit years
as 2000–2099. Use a UTC hardware clock (QEMU's default).
`std::thread::sleep` uses an absolute deadline. Verified local APIC timers
wake each CPU about every millisecond. The PIT fallback ticks about every 10 ms.
Managed processes support native threads on multiple CPUs. Direct RUN stays single-threaded.
Choose **Diagnostics → Native thread self-test** in GRUB to test scheduling, TLS and synchronization.
Network and OS entropy use Rust's
unsupported-platform implementations. Panics abort the user program
without unwinding.

The port lives in `userspace/std-port/`. It builds upstream Rust
`std` for the custom target using a source overlay under `build/`
and Cargo's unstable `build-std`. The build uses `RUSTC_BOOTSTRAP=1`
for this invocation and Rust's vendored dependencies so it can run
offline. It was verified with Rust 1.99.1 and uses internal Rust source
layout that may change across toolchain versions. The installed
`rust-src` is left intact.

### Boot filesystem

`make` packs `rootfs/` into the ISO's kernel image and exposes its files
at `/` in userspace. To supply a different directory, including media
files, build with `make ROOTFS_DIR=/path/to/files`. The directory contents
are loaded into guest RAM at boot. Rebuild the ISO to change them.

`std::fs` supports file reads, seeking, metadata, directory listing, and
canonical paths. `std::env::current_dir` and `set_current_dir` use a
working directory that starts at `/` for each program. The boot filesystem
is read-only. Mutating operations return `ReadOnlyFilesystem`. The packer
accepts regular files and directories.

Filesystem syscalls 6–16 use RDI, RSI, RDX and RCX for arguments.
The kernel bounds-checks user buffers and maintains up to 32 open handles
per program. Handles are released when the program returns or faults.
A cloned file shares the current position with its original.

The default `std-demo` lists `/` and reads `/examples/hello.txt`. To test a
different file, add `--file /music/example.wav` after the existing arguments
on the GRUB `multiboot2` line. The demo reports how many bytes it read.

### Writable volume and filesystem shell in QEMU

`make run-fs` creates `potom-data.img` on first use and attaches it as the
primary IDE disk. Image creation uses `mkfs.fat` from `dosfstools`. The
256 MiB FAT32 volume has the label `POTOMDATA`. This command boots a separate
ISO with the filesystem shell as the default GRUB entry. The kernel mounts
the disk at `/data`.

```text
/> cd /data
/data> mkdir notes
/data> write "notes/hello world.txt" "Hello from PotomPridumauOS"
/data> append "notes/hello world.txt" "Another line"
/data> cat "notes/hello world.txt"
/data> sync
/data> exit
```

Use `help` for the command list. `write` replaces the file contents,
`append` adds a line, and `sync` flushes the IDE disk cache. Stop QEMU
after `exit` and run `make run-fs` again to read the saved file.
`make clean` preserves the data image. Use
`make run-fs DATA_IMG=/path/to/disk.img` to select another image.

This implementation uses FAT32 over the entire virtual disk. `mv`
requires a free destination name. After QEMU stops, the host can
inspect the image with `fsck.fat -n potom-data.img` or
`mdir -i potom-data.img ::`.
Filesystem syscalls 21–28 cover writes, resizing, syncing, and directory
changes alongside the original read operations.

`make` builds `echo`, `pwd`, and `wc` as separate Rust programs and installs
them in `/bin`. The shell searches `/bin` for external commands and accepts
explicit paths to executables in the boot filesystem.

```text
/> echo "Hello from an ELF"
/> cd /examples
/examples> pwd
/examples> wc -lwc hello.txt
1 5 32 hello.txt
```

`echo -n` suppresses the final newline. `wc` takes one or more file
operands and counts lines, ASCII-whitespace-delimited words, and bytes.
Syscall 29 (`RUN`) takes a path (RDI/RSI) and NUL-terminated arguments
(RDX/RCX). It runs one child ELF synchronously, uses the path as `argv[0]`,
and passes on the working directory and COM1 streams. The argument vector
fits on one page and holds up to 64 entries including `argv[0]`.
The call returns a 32-bit exit code in the low bits, `0x100000000` on a
child fault, or a negative errno on a launch error.
`std::os::potompridumau::run` exposes this call behind the
`potompridumau_process` feature. Syscall 30 (`IS_TERMINAL`) supports
`std::io::IsTerminal` for the COM1 standard streams.

To see the checks in QEMU, select **Diagnostics → Rust runtime self-test**
in GRUB.

```sh
make
qemu-system-x86_64 -m 256M -smp 1 -cdrom build/PotomPridumauOS.iso -serial stdio -monitor none
```

Expect `scheduler self-test passed`, both `Hello from userspace` messages,
the `std` demo output, three exit statuses of 0, and
`kernel resumed after userspace examples`.
The kernel remains running after the checks.

For interactive serial input, select **Diagnostics → COM1 input demo**
in GRUB, then type into the terminal attached to
`-serial stdio`. The demo reads and prints lines until the serial stream
receives Ctrl+D. COM1 accepts LF, CR, and CRLF line endings.

### Graphical demo in QEMU

Run `make run-gui` or choose **Diagnostics → Single graphical application** in
GRUB. The boot entry requests an 800×600 framebuffer and starts
`/bin/gui-demo`. Click **Add one** or press Space or Enter to increment the
counter. The wheel adjusts the count and Esc closes the demo.

The application draws in userspace through `std::os::potompridumau::gui`
with the `potompridumau_gui` feature. Syscalls 31–33 return the display
dimensions, copy a rectangle of up to 32,768 RGB pixels and poll for the next
PS/2 input event. The kernel keeps the hardware framebuffer mapped in kernel
space. This boot mode runs one foreground graphical application.

### Desktop in QEMU

The desktop starts with shortcuts for the built-in applications.
The terminal runs the same shell as the serial recovery console. Click a
window or press Tab to focus it. Drag the title bar to move a window or
drag edges and corners to resize it. Title bar controls minimize, maximize,
restore and close windows. Click a window on the top bar to bring it forward
or minimize the active window. The Doom shortcut appears after
`postman -i doom` and disappears after `postman -r doom`.
F1 opens the terminal and F4 opens [CoolTaskManager](docs/desktop.md#cooltaskmanager).

- **F2** opens [Media Player](docs/desktop.md#media-player). Select Open to browse. Space pauses, Left and Right seek five seconds, Up and Down change volume and M toggles mute.
- **F5** opens [Files](docs/desktop.md#files). Enter opens the selected item in its associated app. E opens the editor, P previews the first 4 KiB and V switches grid/list views.
- **F6** opens [Text Editor](docs/desktop.md#text-editor). Try `/examples/notes.md`. Ctrl+P toggles source and formatted Markdown. Ctrl+S saves and Ctrl+Shift+S chooses a path on `/data`.

Esc goes back in Files or closes a dialog, the editor or the player. The editor
prompts before discarding unsaved changes. Elsewhere Esc ends the desktop
session once the editor is closed.

The compositor owns the framebuffer and raw PS/2 input. Each application
draws its own shared surface and sends a notification via IPC. The compositor
shows complete frames and delivers input to the focused
client. The boot CPU time-slices up to eight user processes in a desktop
session. Sleep and blocking waits let other processes run.

The `std::os::potompridumau` process extension exposes spawn, wait, process IDs
and IPC on syscalls 34–39. Each mailbox holds up to 32 messages of 1–4096
bytes, and the receiver gets the sender's PID from the kernel.
Syscalls 40–42 attach shell I/O to the terminal window. Child processes
inherit those streams. Syscall 43 terminates a child process so that the
shell can stop background playback.

### AC'97 audio in QEMU

Enter `play` in the desktop terminal to play `/music/snp1.mp3` in the
background. Pass a path to play a different file, such as
`play /data/track.wav`. Enter `stop` to end playback. QEMU uses
PulseAudio by default. Use `make run AUDIO_BACKEND=pipewire` for PipeWire.

The player supports MP3 and signed 16-bit PCM WAV files.
It supports mono and stereo from 8 to 48 kHz and programs the AC’97 DAC
to match the file's sample rate. Mono is sent to both output channels.

The `nanomp3` decoder and its core are vendored under `userspace/vendor/`
for offline builds. The demo reads and decodes the file in blocks and waits
for free DMA slots by sleeping between retries.
An MP3 track must keep a constant sample
rate and channel count throughout the stream.

### Local packages

`make run-fs` attaches a second FAT32 disk built from `packages/` with
`mkfs.fat` and `mcopy` (mtools). Run `postman list`, `postman -i kilo`,
`postman installed` or `postman -r kilo` in the guest. Use `postman -i -c calc`
or `postman -i -c hexdump` to compile in the guest. Postman uses slimcc
when available and falls back to the installed Clang package. Run `make packages`
on the host to refresh the repository. Existing data disks keep their size.

### Native Clang

Run `make clang` on Linux or WSL, then `make WITH_CLANG=1 run-fs` for the
serial shell or `make WITH_CLANG=1 run` for the desktop. The optional
`build/packages-clang.img` contains Clang and LLD 19.1.7 with the C and C++
SDK. Allow about 70 MiB on `/data` for installation plus space for builds.

```sh
postman -i clang
cd /data
write hello.cpp '#include <iostream>'
append hello.cpp 'int main() { std::cout << 6 * 7 << std::endl; }'
clang++ -std=c++23 hello.cpp -o hello
./hello
```

Once installed, `clang`, `clang++`, `ld.lld`, `llvm-ar` and `llvm-ranlib`
run with the package disk disconnected. The target is static x86-64 ELF.
Managed C programs can use `-pthread`. Run `make test-pthreads` to check the
C runtime on one and four virtual CPUs. The SDK
uses the project's libc and a subset of libc++ without exceptions or RTTI.
Run `make test-clang` on the host to exercise the toolchain in QEMU with
a disposable disk. [Build dependencies and examples](docs/ports.md#нативный-clang).

### Doom and Bad Apple in QEMU

Run `make run-doom` to fetch the published id Software engine and the free
Freedoom Phase 2 IWAD, build the port, and start the desktop. Run `postman -i doom` in the terminal, then press **F3** to
launch Doom and **F12** to return to the desktop. An IWAD such as
`/data/doom2.wad` or `/data/doom.wad` takes priority over the installed
Freedoom IWAD. The port builds with an x86-64 C compiler and GNU linker.
It supports single-player gameplay and sound effects. Doom music and
network play are currently unavailable.

Press **F7** to play the fullscreen Bad Apple demo and **Esc** to return to the desktop. With
`rootfs/video/bad apple.mp4` present, the build uses host FFmpeg to package
320×180 grayscale frames at 30 FPS and a PCM track. The guest streams the
result and sends audio to AC’97.

Engine source and assets are fetched under `build/`.
[id Software source](https://github.com/id-Software/DOOM) ·
[Freedoom 0.13.0](https://github.com/freedoom/freedoom/releases/tag/v0.13.0)
