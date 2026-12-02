pub const MULTIBOOT2_BOOT_MAGIC: u32 = 0x36D76289;

// Multiboot2 passes this signature in the bootloader magic argument.
pub fn multiboot_magic(magic: u32) -> bool {
    magic == MULTIBOOT2_BOOT_MAGIC
}

// The Multiboot2 information structure is required to be 8-byte aligned.
pub fn multiboot_info_addr(addr: usize) -> bool {
    addr != 0 && addr & 7 == 0
}
