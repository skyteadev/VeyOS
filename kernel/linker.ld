ENTRY(_start)

SECTIONS
{
    /* BIOS stage 2 loads the flat image above the conventional-memory hole. */
    . = 0x00100000;

    /* Trampoline MUST be first: 32-bit PM -> 64-bit Long Mode transition */
    .text._long_mode_entry ALIGN(16) :
    {
        KEEP(*(.text._long_mode_entry))
    }

    .text ALIGN(16) :
    {
        *(.text._start)
        *(.text .text.*)
    }

    .rodata ALIGN(16) :
    {
        *(.rodata .rodata.*)
    }

    /* Keep cacheline-aligned per-CPU atomics correctly aligned at link time. */
    .data ALIGN(64) :
    {
        *(.data .data.*)
    }

    .bss ALIGN(4096) :
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }

    __kernel_end = .;

    ASSERT(__kernel_end < 0x01FF0000, "kernel image/BSS overlaps the bootstrap stack")
    ASSERT(__kernel_end < 0x40000000, "kernel image/BSS exceeds bootstrap identity map")

    /DISCARD/ :
    {
        *(.eh_frame)
        *(.comment)
        *(.note.*)
    }
}
