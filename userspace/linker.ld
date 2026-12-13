OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS
{
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = 0x8000000000;
    .text : { *(.text .text.* .ltext .ltext.*) } :text
    .rodata ALIGN(4K) : { *(.rodata .rodata.* .lrodata .lrodata.*) } :rodata
    .data ALIGN(4K) : { *(.data .data.* .ldata .ldata.*) *(.got .got.*)
        . = ALIGN(8);
        __init_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*))) KEEP(*(.init_array))
        __init_array_end = .;
        __fini_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.fini_array.*))) KEEP(*(.fini_array))
        __fini_array_end = .;
    } :data
    .bss : { *(.bss .bss.* .lbss .lbss.*) *(COMMON) } :data
    .heap ALIGN(4K) (NOLOAD) :
    {
        __heap_start = .;
        . += __heap_size;
    } :data
    /DISCARD/ : { *(.eh_frame*) *(.comment) *(.note*) }
}
