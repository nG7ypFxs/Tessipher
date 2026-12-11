ENTRY(Reset_Handler)
MEMORY {
    FLASH (rx) : ORIGIN = BENCH_FLASH_BASE, LENGTH = 4M
    RAM (rwx) : ORIGIN = BENCH_RAM_BASE, LENGTH = 16M
}
SECTIONS {
    .vectors : { KEEP(*(.vectors)) } > FLASH
    .text : { *(.text .text.*) *(.rodata .rodata.*) } > FLASH
    .ARM.extab : { *(.ARM.extab* .gnu.linkonce.armextab.*) } > FLASH
    .ARM.exidx : {
        __exidx_start = .;
        *(.ARM.exidx* .gnu.linkonce.armexidx.*)
        __exidx_end = .;
    } > FLASH
    .init_array : {
        __init_array_start = .;
        KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*))) KEEP(*(.init_array))
        __init_array_end = .;
    } > FLASH
    .data : {
        __data_start = .;
        *(.data .data.*)
        *(.got .got.*)
        . = ALIGN(8);
    } > RAM AT> FLASH
    .tdata : {
        __tls_start = .;
        *(.tdata .tdata.*)
        __data_end = .;
    } > RAM AT> FLASH
    __data_load = LOADADDR(.data);
    .tbss (NOLOAD) : {
        __bss_start = .;
        *(.tbss .tbss.*)
    } > RAM
    /* GNU ld does not advance the RAM location after .tbss. */
    .tbss_space (NOLOAD) : { . += SIZEOF(.tbss); } > RAM
    .bss (NOLOAD) : {
        *(.bss .bss.*) *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    } > RAM
    __heap_start = __bss_end;
    __stack_top = ORIGIN(RAM) + LENGTH(RAM);
    __heap_end = __stack_top - 512K;
    ASSERT(__heap_start < __heap_end, "not enough benchmark RAM")
    /DISCARD/ : { *(.comment) *(.note*) }
}
