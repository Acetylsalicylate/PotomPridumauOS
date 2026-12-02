# PotomPridumauOS

PotomPridumauOS is an educational operating system written in Rust for the
x86_64 architecture. The name is temporary.

At the moment, the kernel is loaded by GRUB2 into 64-bit Long Mode, initializes
the text-mode VGA driver, PIC controllers, and the IDT, and supports keyboard
input. During startup it also validates and parses the Multiboot2 boot
information and displays the memory map.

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
- `src/mem.rs` — basic memory utility functions.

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

These labels describe the startup memory map; they do not yet implement a
physical memory allocator.

## Requirements

The following tools are required to build the project:

- Rust with the `x86_64-unknown-none` target;
- Cargo;
- NASM;
- GNU `ld`;
- `grub-mkrescue`;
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

This command builds the ISO image first and then starts it as a bootable CD-ROM
in QEMU.

## Cleaning

Remove build artifacts and the `build/` directory:

```sh
make clean
```
