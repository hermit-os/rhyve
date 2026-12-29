.arch_extension fp

.section .text
.global _start
_start:
	mov	x19, x0

	mrs	x9, CurrentEL
	cmp	x9, #(2 << 2)
	b.ne	3f

	msr	daifset, #0xf

	// Stage 2 off, EL1 is AArch64, pointer authentication is not trapped
	movz	x9, #0x8000, lsl #16
	movk	x9, #0x0300, lsl #32
	msr	hcr_el2, x9
	movz	x9, #0x30c5, lsl #16
	movk	x9, #0x0830
	msr	sctlr_el2, x9
	msr	vttbr_el2, xzr
	isb

	// EL1 may use the counters and timers without an offset
	mov	x9, #3
	msr	cnthctl_el2, x9
	msr	cntvoff_el2, xzr
	msr	cnthp_ctl_el2, xzr

	// Do not trap FP/SIMD
	mov	x9, #0x33ff
	msr	cptr_el2, x9
	msr	hstr_el2, xzr

	// EL1 owns all performance counters, if there are any
	mrs	x10, id_aa64dfr0_el1
	ubfx	x10, x10, #8, #4
	mov	x9, xzr
	cbz	x10, 1f
	cmp	x10, #0xf
	b.eq	1f
	mrs	x9, pmcr_el0
	ubfx	x9, x9, #11, #5
1:	msr	mdcr_el2, x9

	mrs	x9, midr_el1
	msr	vpidr_el2, x9
	mrs	x9, mpidr_el1
	msr	vmpidr_el2, x9

	// EL1 may use the system registers of the GICv3
	mrs	x9, id_aa64pfr0_el1
	ubfx	x9, x9, #24, #4
	cbz	x9, 2f
	mrs	x9, S3_4_C12_C9_5	// ICC_SRE_EL2
	orr	x9, x9, #(1 << 0)
	orr	x9, x9, #(1 << 3)
	msr	S3_4_C12_C9_5, x9
	isb
	msr	S3_4_C12_C11_0, xzr	// ICH_HCR_EL2
2:
	adr	x9, vectors
	msr	vbar_el2, x9
	isb

3:	ldr	x9, ={LOADER_BASE}
	ldr	w10, [x9]
	ldr	w11, =0x464c457f
	cmp	w10, w11
	b.ne	park
	ldr	x10, [x9, #24]		// e_entry
	mov	x0, x19
	br	x10

park:
	wfe
	b	park

sync_el1:
	mrs	x9, esr_el2
	lsr	x9, x9, #26
	cmp	x9, #0x16		// HVC
	b.ne	park
	ldr	x9, ={PROBE}
	cmp	x0, x9
	b.eq	1f
	ldr	x9, ={SET_VECTORS}
	cmp	x0, x9
	b.eq	2f
	smc	#0
	eret
1:	ldr	x0, ={MAGIC}
	eret
2:	msr	vbar_el2, x1
	mov	x0, xzr
	eret

.ltorg

.balign 2048
vectors:
	.rept	8
	.balign	128
	b	park
	.endr
	.balign	128
	b	sync_el1
	.rept	7
	.balign	128
	b	park
	.endr
	.balign	128
