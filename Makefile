QEMU_RAM ?= 1G
QEMU_CPU ?= max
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
UTILITY_ELFS := $(addprefix $(BUILD_DIR)/bin/,postman ld echo pwd wc tail grep sort uniq stat gui-demo desktop desktop-counter desktop-clock desktop-files desktop-editor thread-test std-demo bad-apple)
C_APP_ELFS := $(addprefix $(BUILD_DIR)/bin/,head kilo)
DEVTOOLS_SRC ?= $(BUILD_DIR)/devtools-src
SLIMCC_SDK := $(addprefix $(BUILD_DIR)/sdk/,lib/start.o lib/libc.o lib/slimcc.LICENSE) \
              $(patsubst userspace/devtools/%,$(BUILD_DIR)/sdk/%,$(wildcard userspace/devtools/include/*.h userspace/devtools/include/sys/*.h))
DEVTOOLS_ELFS :=
ifneq ($(wildcard $(DEVTOOLS_SRC)/lua/lua.h),)
DEVTOOLS_ELFS += $(BUILD_DIR)/bin/lua
endif
ifneq ($(wildcard $(DEVTOOLS_SRC)/micropython/py/py.mk),)
DEVTOOLS_ELFS += $(BUILD_DIR)/bin/micropython
endif
TOOLCHAIN_SOURCES := $(wildcard $(DEVTOOLS_SRC)/slimcc/slimcc.h $(DEVTOOLS_SRC)/binutils-2.44/configure)
ifneq ($(strip $(filter test-postman test-toolchain devtools,$(MAKECMDGOALS)) $(TOOLCHAIN_SOURCES)),)
DEVTOOLS_ELFS += $(BUILD_DIR)/bin/slimcc $(BUILD_DIR)/bin/as
SDK_ARGS := --sdk $(BUILD_DIR)/sdk
SDK_FILES := $(SLIMCC_SDK) $(BUILD_DIR)/sdk/lib/as.COPYING
endif
ROOTFS_DIR ?= rootfs
DOOM_SRC ?= $(BUILD_DIR)/id-doom
DOOM_REV := a77dfb96cb91780ca334d0d4cfd86957558007e0
FREEDOOM_ZIP := $(BUILD_DIR)/freedoom-0.13.0.zip
FREEDOOM_WAD := $(BUILD_DIR)/doom-data/doom2.wad
ifneq ($(and $(wildcard $(DOOM_SRC)/linuxdoom-1.10/doomdef.h),$(wildcard $(FREEDOOM_WAD))),)
DOOM_ELF := $(BUILD_DIR)/bin/doom
DOOM_ASSETS := $(FREEDOOM_WAD)
endif
BAD_APPLE := $(ROOTFS_DIR)/video/bad\ apple.mp4
ifneq ($(wildcard $(BAD_APPLE)),)
VIDEO := $(BUILD_DIR)/bad-apple.pav
endif
AUDIO_BACKEND ?= pa
CLANG_IMG := $(BUILD_DIR)/packages-clang.img
PACKAGES_IMG := $(if $(filter 1,$(WITH_CLANG)),$(CLANG_IMG),$(BUILD_DIR)/packages.img)
PACKAGES_DRIVE := -drive "file=$(PACKAGES_IMG),format=raw,if=ide,index=1"
DATA_IMG  ?= potom-data.img
DATA_SIZE ?= 256M
USB_DISK  ?=
ROOTFS_IMG := $(BUILD_DIR)/rootfs.img
KERNEL    := $(BUILD_DIR)/kernel.elf
ISO       := $(BUILD_DIR)/PotomPridumauOS.iso
FS_ISO    := $(BUILD_DIR)/PotomPridumauOS-fs.iso
USB_ISO   := $(BUILD_DIR)/PotomPridumauOS-usb.iso
GUI_ISO   := $(BUILD_DIR)/PotomPridumauOS-gui.iso
DESKTOP_ISO := $(BUILD_DIR)/PotomPridumauOS-desktop.iso

.PHONY: all packages test-postman test-toolchain devtools devtools-source rust run run-audio run-fs run-usb run-usb-host run-gui run-desktop doom-source doom-data run-doom disk clean force-rootfs

all: $(ISO)

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(USER_ELF): userspace/Cargo.toml userspace/Cargo.lock userspace/build.rs userspace/linker.ld .cargo/config.toml Makefile $(wildcard userspace/src/*.rs) | $(BUILD_DIR)
	RUSTFLAGS="-C relocation-model=static -C code-model=large" \
		$(CARGO) build --release --locked --manifest-path userspace/Cargo.toml --target-dir $(BUILD_DIR)/userspace
	cp $(BUILD_DIR)/userspace/$(TARGET)/release/hello $@

$(STD_ELF) $(UTILITY_ELFS) &: Makefile userspace/linker.ld $(wildcard userspace/src/*_abi.rs) userspace/src/abi.rs userspace/src/heap.rs \
           $(wildcard userspace/vendor/*/Cargo.toml userspace/vendor/*/src/*.rs userspace/vendor/*/src/*/*.rs) \
           $(wildcard userspace/std-port/* userspace/gui-toolkit/Cargo.toml userspace/gui-toolkit/src/*.rs userspace/std-demo/Cargo.* userspace/std-demo/src/*.rs userspace/std-demo/src/bin/*.rs userspace/std-demo/src/bin/*/*.rs) | $(BUILD_DIR)
	python3 userspace/std-port/build.py $(STD_ELF) $(UTILITY_ELFS)

ifneq ($(VIDEO),)
$(VIDEO): $(BAD_APPLE) tools/encode-video.py | $(BUILD_DIR)
	python3 tools/encode-video.py "$<" $@
endif

$(C_APP_ELFS): tools/build-c-apps.py userspace/linker.ld userspace/runtime/bridge.rs userspace/runtime/platform.h \
                 $(wildcard userspace/src/*_abi.rs userspace/libc/* userspace/vendor/kilo/* userspace/vendor/sbase/* userspace/vendor/sbase/libutil/*) | $(BUILD_DIR)
	CC="$(CC)" python3 tools/build-c-apps.py $@

DEVTOOLS_DEPS := tools/build-devtools.py userspace/linker.ld userspace/runtime/bridge.rs userspace/runtime/platform.h \
                 $(wildcard userspace/src/*_abi.rs userspace/libc/* userspace/devtools/* userspace/devtools/include/* userspace/devtools/include/sys/* userspace/devtools/micropython/*)

devtools: $(addprefix $(BUILD_DIR)/bin/,lua micropython slimcc as ld) $(SDK_FILES)

test-postman: $(FS_ISO) $(PACKAGES_IMG)
	python3 tools/test-toolchain.py $^

test-toolchain: $(FS_ISO)
	python3 tools/test-toolchain.py $<

devtools-source: $(addsuffix /.git/HEAD,$(addprefix $(DEVTOOLS_SRC)/,lua micropython slimcc)) $(DEVTOOLS_SRC)/binutils-2.44/configure

$(DEVTOOLS_SRC)/%/.git/HEAD:
	python3 tools/build-devtools.py --fetch "$*" "$(DEVTOOLS_SRC)/$*"

$(BUILD_DIR)/bin/lua: $(DEVTOOLS_SRC)/lua/.git/HEAD $(DEVTOOLS_DEPS) $(wildcard $(DEVTOOLS_SRC)/lua/*.[ch])
	CC="$(CC)" python3 tools/build-devtools.py lua "$(DEVTOOLS_SRC)/lua" "$@"

$(BUILD_DIR)/bin/micropython: $(DEVTOOLS_SRC)/micropython/.git/HEAD $(DEVTOOLS_DEPS) \
                             $(wildcard $(DEVTOOLS_SRC)/micropython/py/*.[ch])
	CC="$(CC)" python3 tools/build-devtools.py micropython "$(DEVTOOLS_SRC)/micropython" "$@"

$(DEVTOOLS_SRC)/binutils-2.44/configure:
	python3 tools/build-devtools.py --fetch binutils "$(DEVTOOLS_SRC)/binutils-2.44"

$(BUILD_DIR)/bin/as $(BUILD_DIR)/sdk/lib/as.COPYING &: $(DEVTOOLS_SRC)/binutils-2.44/configure $(DEVTOOLS_DEPS) userspace/libc/sdk/wide.c
	CC="$(CC)" python3 tools/build-devtools.py as "$(DEVTOOLS_SRC)/binutils-2.44" "$(BUILD_DIR)/bin/as"

$(BUILD_DIR)/bin/slimcc $(SLIMCC_SDK) &: $(DEVTOOLS_SRC)/slimcc/.git/HEAD $(DEVTOOLS_DEPS) $(wildcard $(DEVTOOLS_SRC)/slimcc/*.[ch])
	CC="$(CC)" python3 tools/build-devtools.py slimcc "$(DEVTOOLS_SRC)/slimcc" "$(BUILD_DIR)/bin/slimcc"

CXX_APPS := $(BUILD_DIR)/bin/cxx-check $(BUILD_DIR)/bin/ctm
.PHONY: cxx
cxx: $(CXX_APPS)

$(BUILD_DIR)/cxx/ready: tools/build-cxx.sh tools/potom-clang++ userspace/runtime/platform.h \
        tools/build-devtools.py userspace/devtools/math.rs $(wildcard userspace/libc/sdk/*.c) \
        $(wildcard userspace/runtime/*.rs userspace/src/*.rs userspace/libc/* userspace/libcxx/include/* userspace/gui-toolkit/src/*.rs) userspace/libcxx/runtime.cpp userspace/libcxx/filesystem.cpp | $(BUILD_DIR)
	CC="$(CC)" bash tools/build-cxx.sh
	touch $@

$(BUILD_DIR)/bin/ctm: userspace/ctm/main.cpp userspace/ctm/ProcessInfo.h
$(BUILD_DIR)/bin/cxx-check: userspace/libcxx/check.cpp
$(CXX_APPS): $(BUILD_DIR)/cxx/ready tools/link-cxx userspace/linker.ld
	tools/potom-clang++ $(filter %.cpp,$^) -o $(BUILD_DIR)/cxx/$(@F).o
	tools/link-cxx $@ $(BUILD_DIR)/cxx/$(@F).o

# LLVM and the native SDK only belong to the optional package disk.
.PHONY: clang test-clang test-clang-cross
test-clang-cross: $(BUILD_DIR)/cxx/ready
	bash tools/test-clang-cross.sh

.PHONY: test-pthreads
test-pthreads: $(BUILD_DIR)/cxx/ready $(USER_ELF) $(STD_ELF) $(RUST_LIB)
	bash tools/test-pthreads.sh

clang: $(CLANG_IMG)
.PHONY: sdl2 test-sdl2
sdl2: $(BUILD_DIR)/sdl2/lib/libSDL2.a

$(BUILD_DIR)/sdl2/lib/libSDL2.a: tools/build-sdl2.sh tools/potom-clang $(wildcard userspace/sdl2/*) | $(BUILD_DIR)/cxx/ready
	bash tools/build-sdl2.sh

test-sdl2: sdl2 $(USER_ELF) $(STD_ELF) $(RUST_LIB)
	bash tools/test-pthreads.sh sdl2

.PHONY: ffmpeg test-ffmpeg
MEDIA ?= 1
FFMPEG_BINS := $(addprefix $(BUILD_DIR)/ffmpeg/bin/,ffmpeg ffprobe ffplay)
PLAYER := $(BUILD_DIR)/bin/desktop-player
ifeq ($(MEDIA),1)
DEVTOOLS_ELFS += $(FFMPEG_BINS) $(PLAYER)
endif
$(FFMPEG_BINS) $(PLAYER) test-ffmpeg: private export POTOM_C_SDK := $(abspath $(BUILD_DIR)/c-runtime/share)
$(BUILD_DIR)/c-runtime/share/libc.a: $(BUILD_DIR)/cxx/ready tools/build-clang-sdk.py \
        userspace/devtools/compat.c userspace/devtools/gas-compat.c userspace/devtools/jump.S
	CC="$(CC)" python3 tools/build-clang-sdk.py --c-only

ffmpeg: $(FFMPEG_BINS)

$(FFMPEG_BINS) &: tools/build-ffmpeg.sh $(BUILD_DIR)/sdl2/lib/libSDL2.a $(BUILD_DIR)/c-runtime/share/libc.a
	bash tools/build-ffmpeg.sh

# Resolve the C runtime's libm before the GUI's standalone panic handler.
$(PLAYER): userspace/player/main.c userspace/player/media.c userspace/player/media.h $(FFMPEG_BINS) \
           $(BUILD_DIR)/cxx/ready tools/potom-clang userspace/linker.ld Makefile
	tools/potom-clang -Iuserspace/libcxx/include -I$(BUILD_DIR)/ffmpeg/include -std=gnu11 -pthread -O2 -Wall -Wextra \
		$(filter %.c,$^) -L$(BUILD_DIR)/ffmpeg/lib -lavformat -lavcodec -lswscale -lswresample -lavutil \
		$(BUILD_DIR)/c-runtime/share/libm.a $(BUILD_DIR)/cxx/libgui.a -o $@

test-ffmpeg: ffmpeg $(USER_ELF) $(STD_ELF) $(RUST_LIB)
	bash tools/test-pthreads.sh ffmpeg

.PHONY: test-editor-model test-desktop-apps test-host-files
test-editor-model: | $(BUILD_DIR)
	rustc --edition=2024 --test userspace/std-demo/src/bin/editor/document.rs -o $(BUILD_DIR)/test-document
	$(BUILD_DIR)/test-document
	rustc --edition=2024 --crate-type=rlib --crate-name potom_gui_toolkit userspace/gui-toolkit/src/lib.rs -o $(BUILD_DIR)/libpotom_gui_toolkit.rlib
	rustc --edition=2024 --test userspace/std-demo/src/bin/editor/markdown.rs --extern potom_gui_toolkit=$(BUILD_DIR)/libpotom_gui_toolkit.rlib -o $(BUILD_DIR)/test-markdown
	$(BUILD_DIR)/test-markdown

test-host-files:
	python3 tools/test-host-files.py

test-desktop-apps: test-editor-model test-host-files $(ISO)
	python3 tools/test-files.py $(ISO)
	python3 tools/test-editor.py $(ISO)
	python3 tools/test-player.py $(ISO)

CLANG_NATIVE := $(BUILD_DIR)/llvm-native/ready
CLANG_SDK := $(addprefix $(BUILD_DIR)/clang-sdk/share/,start.o libc.a libc++.a libm.a libbuiltins.a \
             linker.ld headers.pfs $(addsuffix -license.txt,llvm clang lld compiler-rt headers libcxx libm rust-builtins))

$(CLANG_NATIVE): tools/build-clang.sh tools/configure-llvm.sh tools/llvm-overlay.py \
        userspace/clang/native/include/__config_site | $(BUILD_DIR)/cxx/ready
	bash tools/build-clang.sh
	touch $@

$(CLANG_SDK) &: $(CLANG_NATIVE) $(BUILD_DIR)/cxx/ready tools/build-clang-sdk.py tools/build-devtools.py \
        tools/pack-rootfs.py userspace/linker.ld $(wildcard userspace/libc/sdk/*.c) \
        userspace/devtools/compat.c userspace/devtools/gas-compat.c userspace/devtools/math.rs userspace/devtools/jump.S
	CC="$(CC)" python3 tools/build-clang-sdk.py

$(BUILD_DIR)/bin/clang: $(CLANG_NATIVE) $(CLANG_SDK) tools/link-clang.py userspace/clang/native/main.cpp
	python3 tools/link-clang.py

$(BUILD_DIR)/clang-port/launcher: userspace/clang/native/launcher.c tools/build-c-apps.py \
        userspace/linker.ld userspace/runtime/bridge.rs userspace/runtime/platform.h \
        $(wildcard userspace/src/*_abi.rs userspace/libc/*.[ch]) | $(BUILD_DIR)
	CC="$(CC)" python3 tools/build-c-apps.py $@ $<

test-clang: $(FS_ISO) $(CLANG_IMG) $(ISO)
	python3 tools/test-toolchain.py $< --clang $(CLANG_IMG) $(ISO)

$(ROOTFS_IMG): tools/pack-rootfs.py $(UTILITY_ELFS) $(CXX_APPS) $(BUILD_DIR)/bin/head $(DEVTOOLS_ELFS) $(SDK_FILES) $(VIDEO) force-rootfs | $(BUILD_DIR)
	python3 tools/pack-rootfs.py "$(ROOTFS_DIR)" $@ $(UTILITY_ELFS) $(CXX_APPS) $(BUILD_DIR)/bin/head $(DEVTOOLS_ELFS) --icons userspace/icons $(SDK_ARGS) \
		$(if $(VIDEO),--video $(VIDEO))

$(BUILD_DIR)/bin/doom: tools/build-doom.py userspace/runtime/bridge.rs userspace/runtime/platform.h userspace/linker.ld userspace/src/abi.rs \
                      $(wildcard userspace/src/*_abi.rs userspace/doom/* userspace/libc/libc.c $(DOOM_SRC)/linuxdoom-1.10/*.[ch]) | $(BUILD_DIR)
	CC="$(CC)" python3 tools/build-doom.py "$(DOOM_SRC)" $@

doom-source: $(DOOM_SRC)/linuxdoom-1.10/doomdef.h

$(DOOM_SRC)/linuxdoom-1.10/doomdef.h: | $(BUILD_DIR)
	git clone --no-checkout https://github.com/id-Software/DOOM.git "$(DOOM_SRC)"
	git -C "$(DOOM_SRC)" checkout --detach $(DOOM_REV)

doom-data: $(FREEDOOM_WAD)

$(FREEDOOM_ZIP): | $(BUILD_DIR)
	curl --fail --location --output "$@.tmp" https://github.com/freedoom/freedoom/releases/download/v0.13.0/freedoom-0.13.0.zip
	mv "$@.tmp" "$@"

$(FREEDOOM_WAD): $(FREEDOOM_ZIP) tools/extract-doom-data.py
	python3 tools/extract-doom-data.py "$<" "$(dir $@)"

$(BUILD_DIR)/boot.o: boot.asm $(USER_ELF) $(STD_ELF) $(ROOTFS_IMG) | $(BUILD_DIR)
	$(AS) $(ASFLAGS) $< -o $@

rust: $(RUST_LIB)

$(RUST_LIB): Cargo.toml Cargo.lock .cargo/config.toml $(wildcard userspace/src/*_abi.rs src/*.rs src/smp/*.rs src/timer/*.rs src/user_tasks/*.rs src/vm/*.rs src/usb/*.rs src/usb/xhci/*.rs) \
             $(wildcard userspace/vendor/*/Cargo.toml userspace/vendor/*/src/*.rs userspace/vendor/*/src/*/*.rs)
	$(CARGO) build --release --locked --offline

$(KERNEL): $(BUILD_DIR)/boot.o $(RUST_LIB) linker.ld
	$(LD) $(LDFLAGS) $(BUILD_DIR)/boot.o $(RUST_LIB) -o $@
	grub-file --is-x86-multiboot2 $@

# GRUB detects gzip by magic, so all menu entries keep the same kernel path.
$(KERNEL).gz: $(KERNEL) Makefile
	gzip -n -9 -c $< > $@.tmp
	mv $@.tmp $@

$(ISO): $(KERNEL).gz grub.cfg Makefile
	mkdir -p $(ISO_DIR)/boot/grub
	cp $(KERNEL).gz $(ISO_DIR)/boot/kernel.elf
	cp grub.cfg $(ISO_DIR)/boot/grub/grub.cfg
	grub-mkrescue --compress=gz --modules=gzio -o $@ $(ISO_DIR)

$(FS_ISO): GRUB_ENTRY = fs-shell
$(USB_ISO): GRUB_ENTRY = usb-shell
$(GUI_ISO): GRUB_ENTRY = diagnostics>gui
$(DESKTOP_ISO): GRUB_ENTRY = desktop

$(FS_ISO) $(USB_ISO) $(GUI_ISO) $(DESKTOP_ISO): $(BUILD_DIR)/PotomPridumauOS-%.iso: $(KERNEL).gz grub.cfg Makefile
	mkdir -p $(BUILD_DIR)/isodir-$*/boot/grub
	cp $(KERNEL).gz $(BUILD_DIR)/isodir-$*/boot/kernel.elf
	sed 's/^set default=desktop$$/set default="$(GRUB_ENTRY)"/' grub.cfg > $(BUILD_DIR)/isodir-$*/boot/grub/grub.cfg
	grub-mkrescue --compress=gz --modules=gzio -o $@ $(BUILD_DIR)/isodir-$*

packages: $(PACKAGES_IMG)

# Explicitly requesting packages also picks up removed package directories.
ifneq ($(filter packages,$(MAKECMDGOALS)),)
.PHONY: force-packages
$(PACKAGES_IMG): force-packages
endif

$(CLANG_IMG): $(BUILD_DIR)/bin/clang $(BUILD_DIR)/clang-port/launcher $(CLANG_SDK)
$(BUILD_DIR)/packages.img $(CLANG_IMG): tools/build-packages.py $(BUILD_DIR)/bin/kilo $(DOOM_ELF) $(DOOM_ASSETS) \
                  $(wildcard packages/* packages/*/* packages/*/share/* packages/*/bin/*) | $(BUILD_DIR)
	CC="$(CC)" python3 tools/build-packages.py packages "$@" "$(if $(DOOM_ELF),$(DOOM_SRC))" $(if $(filter $(CLANG_IMG),$@),--clang)

.PHONY: run-vfio check-vfio
VFIO_GPU ?= 0000:01:00.0

check-vfio:
	@set -eu; gpu=/sys/bus/pci/devices/$(VFIO_GPU); \
	test -d "$$gpu/iommu_group" || { echo "No IOMMU group for $(VFIO_GPU)"; exit 1; }; \
	group=$$(readlink -f "$$gpu/iommu_group"); \
	for dev in "$$group"/devices/*; do \
		case $$(cat "$$dev/class") in 0x0604*) continue ;; esac; \
		test "$$(readlink -f "$$dev/driver")" = /sys/bus/pci/drivers/vfio-pci || \
			{ echo "$${dev##*/} must be bound to vfio-pci"; exit 1; }; \
	done; \
	for node in /dev/kvm /dev/vfio/vfio /dev/vfio/"$${group##*/}"; do \
		test -r "$$node" && test -w "$$node" || { echo "Need read/write access to $$node"; exit 1; }; \
	done

# Keep the emulated VGA for the console. Only expose the GPU function to the guest.
run-vfio: QEMU_CPU = host
run-vfio: VFIO_ARGS = -accel kvm -device vfio-pci,host=$(VFIO_GPU),rombar=0
run-vfio: check-vfio
run run-vfio: $(ISO) $(DATA_IMG) $(PACKAGES_IMG)

# Boot a prebuilt image after a host transfer, even without the cross toolchain.
.PHONY: run-iso
run-iso: $(DATA_IMG)
run-iso: PACKAGES_DRIVE := $(if $(wildcard $(PACKAGES_IMG)),$(PACKAGES_DRIVE))
run run-vfio run-iso:
	@test -r "$(ISO)" || { echo 'Missing $(ISO). Build it with make first.'; exit 1; }
	qemu-system-x86_64 -m $(QEMU_RAM) -smp 4 -cpu $(QEMU_CPU) $(VFIO_ARGS) -cdrom $(ISO) -boot order=d -serial stdio -monitor none \
		-drive "file=$(DATA_IMG),format=raw,if=ide,index=0" $(PACKAGES_DRIVE) \
		-audiodev $(AUDIO_BACKEND),id=audio,out.frequency=48000 -device AC97,audiodev=audio

run-audio: run

disk: $(DATA_IMG)

# These targets only touch the data disk. FILE and OUT may include spaces.
.PHONY: import export
import export: export FILE := $(FILE)
import export: export OUT := $(OUT)
import: $(DATA_IMG)
	@test -n "$$FILE" || { echo 'Use make import FILE="path/to/file or folder"'; exit 1; }
	python3 tools/host-files.py --image "$(DATA_IMG)" put -- "$$FILE"

export:
	@test -n "$$FILE" || { echo 'Use make export FILE=/data/notes.md OUT=build/export'; exit 1; }
	python3 tools/host-files.py --image "$(DATA_IMG)" get "$$FILE" --to "$${OUT:-.}"

$(DATA_IMG):
	@set -eu; temp=$$(mktemp "$@.XXXXXX"); trap 'rm -f "$$temp"' EXIT; \
		truncate -s "$(DATA_SIZE)" "$$temp"; mkfs.fat -F 32 -n POTOMDATA "$$temp"; ln "$$temp" "$@"

.PHONY: test-fat
test-fat: $(FS_ISO) $(USB_ISO)
	python3 tools/test-fat.py $(FS_ISO) $(USB_ISO)

run-fs: $(FS_ISO) $(DATA_IMG) $(PACKAGES_IMG)
	qemu-system-x86_64 -m $(QEMU_RAM) -smp 4 -cpu $(QEMU_CPU) -cdrom $(FS_ISO) -boot order=d \
		-drive "file=$(DATA_IMG),format=raw,if=ide,index=0" $(PACKAGES_DRIVE) -display none -serial stdio -monitor none

run-usb: $(USB_ISO) $(DATA_IMG) $(PACKAGES_IMG)
	qemu-system-x86_64 -m $(QEMU_RAM) -smp 4 -cpu $(QEMU_CPU) -cdrom $(USB_ISO) -boot order=d \
		-device qemu-xhci,id=xhci -drive "file=$(DATA_IMG),format=raw,if=none,id=usbdata" \
		-device usb-storage,bus=xhci.0,drive=usbdata $(PACKAGES_DRIVE) -display none -serial stdio -monitor none

run-usb-host: $(USB_ISO)
	python3 tools/run-usb-host.py "$(USB_DISK)" "$(USB_ISO)"

run-gui: $(GUI_ISO)
	qemu-system-x86_64 -m $(QEMU_RAM) -smp 4 -cpu $(QEMU_CPU) -cdrom $(GUI_ISO) -serial stdio -monitor none

run-desktop: run

run-doom: doom-source doom-data
	$(MAKE) run

clean:
	$(CARGO) clean
	rm -rf $(BUILD_DIR)
