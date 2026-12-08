OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

SECTIONS
{
    . = 1M;
    /* Export the loaded kernel image bounds for physical memory-map reporting. */
    _kernel_start = .;

    .text ALIGN(4K) :
    {
        KEEP(*(.multiboot2))
        *(.text .text.*)
        KEEP(*(.ap_trampoline))
    }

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
    _kernel_end = .;
    ASSERT(_kernel_end <= 0x40000000, "kernel and boot filesystem exceed the boot identity map")

    /DISCARD/ :
    {
        *(.comment)
        *(.eh_frame*)
        *(.note*)
    }
}
