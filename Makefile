AS      := nasm
LD      := ld
CARGO   := cargo

ASFLAGS := -f elf64
LDFLAGS := -m elf_x86_64 -T linker.ld -nostdlib \
           --build-id=none -z max-page-size=0x1000 -z noexecstack --gc-sections

TARGET    := x86_64-unknown-none
RUST_LIB  := target/$(TARGET)/release/libPotomPridumauOS.a
BUILD_DIR := build
ISO_DIR   := $(BUILD_DIR)/isodir
USER_ELF  := $(BUILD_DIR)/hello.elf
STD_ELF   := $(BUILD_DIR)/std-demo.elf
UTILITY_ELFS := $(addprefix $(BUILD_DIR)/bin/,echo pwd wc)
ROOTFS_DIR ?= rootfs
AUDIO_BACKEND ?= pa
DATA_IMG  ?= potom-data.img
USB_DISK  ?=
ROOTFS_IMG := $(BUILD_DIR)/rootfs.img
KERNEL    := $(BUILD_DIR)/kernel.elf
ISO       := $(BUILD_DIR)/PotomPridumauOS.iso
FS_ISO    := $(BUILD_DIR)/PotomPridumauOS-fs.iso
USB_ISO   := $(BUILD_DIR)/PotomPridumauOS-usb.iso

.PHONY: all rust run run-audio run-fs run-usb run-usb-host disk clean force-rootfs

all: $(ISO)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(USER_ELF): userspace/Cargo.toml userspace/Cargo.lock userspace/build.rs userspace/linker.ld .cargo/config.toml Makefile $(wildcard userspace/src/*.rs) | $(BUILD_DIR)
	RUSTFLAGS="-C relocation-model=static -C code-model=large" \
		$(CARGO) build --release --locked --manifest-path userspace/Cargo.toml --target-dir $(BUILD_DIR)/userspace
	cp $(BUILD_DIR)/userspace/$(TARGET)/release/hello $@

$(STD_ELF) $(UTILITY_ELFS) &: Makefile userspace/linker.ld userspace/src/abi.rs userspace/src/audio_abi.rs userspace/src/fs_abi.rs userspace/src/process_abi.rs userspace/src/heap.rs \
           $(wildcard userspace/vendor/*/Cargo.toml userspace/vendor/*/src/*.rs userspace/vendor/*/src/*/*.rs) \
           $(wildcard userspace/std-port/* userspace/std-demo/Cargo.* userspace/std-demo/src/*.rs userspace/std-demo/src/bin/*.rs) | $(BUILD_DIR)
	python3 userspace/std-port/build.py $(STD_ELF) $(UTILITY_ELFS)

$(ROOTFS_IMG): tools/pack-rootfs.py $(UTILITY_ELFS) force-rootfs | $(BUILD_DIR)
	python3 tools/pack-rootfs.py "$(ROOTFS_DIR)" $@ $(UTILITY_ELFS)

$(BUILD_DIR)/boot.o: boot.asm $(USER_ELF) $(STD_ELF) $(ROOTFS_IMG) | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

rust: $(RUST_LIB)

$(RUST_LIB): Cargo.toml Cargo.lock .cargo/config.toml userspace/src/audio_abi.rs userspace/src/fs_abi.rs userspace/src/process_abi.rs $(wildcard src/*.rs src/usb/*.rs) \
             $(wildcard userspace/vendor/*/Cargo.toml userspace/vendor/*/src/*.rs userspace/vendor/*/src/*/*.rs)
	$(CARGO) build --release --locked --offline

$(KERNEL): $(BUILD_DIR)/boot.o $(RUST_LIB) linker.ld
	$(LD) $(LDFLAGS) $(BUILD_DIR)/boot.o $(RUST_LIB) -o $@
	grub-file --is-x86-multiboot2 $@

$(ISO): $(KERNEL) grub.cfg
	mkdir -p $(ISO_DIR)/boot/grub
	cp $(KERNEL) $(ISO_DIR)/boot/kernel.elf
	cp grub.cfg $(ISO_DIR)/boot/grub/grub.cfg
	grub-mkrescue -o $@ $(ISO_DIR)

$(FS_ISO) $(USB_ISO): $(BUILD_DIR)/PotomPridumauOS-%.iso: $(KERNEL) grub.cfg Makefile
	mkdir -p $(BUILD_DIR)/isodir-$*/boot/grub
	cp $(KERNEL) $(BUILD_DIR)/isodir-$*/boot/kernel.elf
	sed 's/^set default=0$$/set default=$*-shell/' grub.cfg > $(BUILD_DIR)/isodir-$*/boot/grub/grub.cfg
	grub-mkrescue -o $@ $(BUILD_DIR)/isodir-$*

run: $(ISO)
	qemu-system-x86_64 -smp 4 -cdrom $(ISO) -serial stdio -monitor none

run-audio: $(ISO)
	qemu-system-x86_64 -m 256M -smp 4 -cdrom $(ISO) -serial stdio -monitor none \
		-audiodev $(AUDIO_BACKEND),id=audio,out.frequency=48000 -device AC97,audiodev=audio

disk: $(DATA_IMG)

$(DATA_IMG):
	@set -eu; temp=$$(mktemp "$@.XXXXXX"); trap 'rm -f "$$temp"' EXIT; \
		truncate -s 64M "$$temp"; mkfs.fat -F 32 -n POTOMDATA "$$temp"; ln "$$temp" "$@"

run-fs: $(FS_ISO) $(DATA_IMG)
	qemu-system-x86_64 -m 256M -smp 4 -cdrom $(FS_ISO) -boot order=d \
		-drive "file=$(DATA_IMG),format=raw,if=ide,index=0" -display none -serial stdio -monitor none

run-usb: $(USB_ISO) $(DATA_IMG)
	qemu-system-x86_64 -m 256M -smp 4 -cdrom $(USB_ISO) -boot order=d \
		-device qemu-xhci,id=xhci -drive "file=$(DATA_IMG),format=raw,if=none,id=usbdata" \
		-device usb-storage,bus=xhci.0,drive=usbdata -display none -serial stdio -monitor none

run-usb-host: $(USB_ISO)
	python3 tools/run-usb-host.py "$(USB_DISK)" "$(USB_ISO)"

clean:
	$(CARGO) clean
	rm -rf $(BUILD_DIR)
