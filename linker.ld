/* Link the 64-bit x86 kernel as a standalone ELF image. */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

SECTIONS
{
    /* GRUB loads the kernel at the conventional 1 MiB physical address. */
    . = 1M;
    /* Export the loaded kernel image bounds for physical memory-map reporting. */
    _kernel_start = .;

    /* Keep the Multiboot2 header in the loaded image for GRUB discovery. */
    .text ALIGN(4K) :
    {
        KEEP(*(.multiboot2))
        *(.text .text.*)
        KEEP(*(.ap_trampoline))
    }

    /* Page-align each output section for simple kernel memory protection. */
    .rodata ALIGN(4K) :
    {
        *(.rodata .rodata.*)
    }

    .data ALIGN(4K) :
    {
        *(.data .data.*)
    }

    .bss ALIGN(4K) :
    {
        *(COMMON)
        *(.bss .bss.*)
    }
    /* Used by the physical memory manager to reserve the loaded image. */
    _kernel_end = .;

    /DISCARD/ :
    {
        *(.comment)
        *(.eh_frame*)
        *(.note*)
    }
}