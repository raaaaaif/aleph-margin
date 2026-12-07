/* Minimal STM32H747XI Cortex-M7 memory map matching Aleph sensor-fw
 * Flash: 1 MB (Bank 1), DTCM SRAM: 128 KB (zero-wait-state data TCM)
 */
MEMORY
{
    FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 1024K
    DTCM  (rwx) : ORIGIN = 0x20000000, LENGTH = 128K
}

ENTRY(aleph_m7_guard_step)

SECTIONS
{
    .text : ALIGN(4)
    {
        KEEP(*(.text.aleph_m7_guard_*))
        *(.text .text.*)
    } > FLASH

    .rodata : ALIGN(4)
    {
        *(.rodata .rodata.*)
    } > FLASH

    .data : ALIGN(4)
    {
        *(.data .data.*)
    } > DTCM AT > FLASH

    .bss (NOLOAD) : ALIGN(4)
    {
        *(.bss .bss.*)
        *(COMMON)
    } > DTCM

    /DISCARD/ :
    {
        *(.ARM.exidx .ARM.exidx.*)
        *(.ARM.extab .ARM.extab.*)
    }
}
