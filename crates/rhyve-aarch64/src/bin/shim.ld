ENTRY(_start)

SECTIONS
{
	/* QEMU stores the device tree at the start of the RAM and the Hermit loader is linked to 0x40400000. */
	. = 0x40200000;
	.text : { *(.text .text.*) }
	.rodata : { *(.rodata .rodata.*) }
	.data : { *(.data .data.*) }
	.bss : { *(.bss .bss.*) }
	/DISCARD/ : { *(.eh_frame .eh_frame_hdr .comment) }
}
