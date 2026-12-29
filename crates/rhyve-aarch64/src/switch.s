// Code running in EL2.
//
// EL1 calls it with `hvc` and passes the function identifier in x0 (see hvc.rs).
// x9-x17 are not preserved. There is no stack: while a guest runs, SP_EL2 holds
// the physical address of its `Context`.

.arch_extension fp

.set EC_HVC64, 0x16

.macro save_el1 base
	mrs	x9, sp_el0
	mrs	x10, sp_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 0]
	mrs	x9, elr_el1
	mrs	x10, spsr_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 1]
	mrs	x9, sctlr_el1
	mrs	x10, cpacr_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 2]
	mrs	x9, ttbr0_el1
	mrs	x10, ttbr1_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 3]
	mrs	x9, tcr_el1
	mrs	x10, mair_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 4]
	mrs	x9, amair_el1
	mrs	x10, vbar_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 5]
	mrs	x9, esr_el1
	mrs	x10, far_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 6]
	mrs	x9, afsr0_el1
	mrs	x10, afsr1_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 7]
	mrs	x9, par_el1
	mrs	x10, contextidr_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 8]
	mrs	x9, tpidr_el0
	mrs	x10, tpidrro_el0
	stp	x9, x10, [\base, #{EL1} + 16 * 9]
	mrs	x9, tpidr_el1
	mrs	x10, cntkctl_el1
	stp	x9, x10, [\base, #{EL1} + 16 * 10]
	mrs	x9, elr_el2
	mrs	x10, spsr_el2
	stp	x9, x10, [\base, #{PC}]
.endm

.macro restore_el1 base
	ldp	x9, x10, [\base, #{EL1} + 16 * 0]
	msr	sp_el0, x9
	msr	sp_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 1]
	msr	elr_el1, x9
	msr	spsr_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 2]
	msr	sctlr_el1, x9
	msr	cpacr_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 3]
	msr	ttbr0_el1, x9
	msr	ttbr1_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 4]
	msr	tcr_el1, x9
	msr	mair_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 5]
	msr	amair_el1, x9
	msr	vbar_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 6]
	msr	esr_el1, x9
	msr	far_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 7]
	msr	afsr0_el1, x9
	msr	afsr1_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 8]
	msr	par_el1, x9
	msr	contextidr_el1, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 9]
	msr	tpidr_el0, x9
	msr	tpidrro_el0, x10
	ldp	x9, x10, [\base, #{EL1} + 16 * 10]
	msr	tpidr_el1, x9
	msr	cntkctl_el1, x10
	ldp	x9, x10, [\base, #{PC}]
	msr	elr_el2, x9
	msr	spsr_el2, x10
.endm

.macro save_fp base
	add	x9, \base, #{FP}
	stp	q0, q1, [x9, #32 * 0]
	stp	q2, q3, [x9, #32 * 1]
	stp	q4, q5, [x9, #32 * 2]
	stp	q6, q7, [x9, #32 * 3]
	stp	q8, q9, [x9, #32 * 4]
	stp	q10, q11, [x9, #32 * 5]
	stp	q12, q13, [x9, #32 * 6]
	stp	q14, q15, [x9, #32 * 7]
	stp	q16, q17, [x9, #32 * 8]
	stp	q18, q19, [x9, #32 * 9]
	stp	q20, q21, [x9, #32 * 10]
	stp	q22, q23, [x9, #32 * 11]
	stp	q24, q25, [x9, #32 * 12]
	stp	q26, q27, [x9, #32 * 13]
	stp	q28, q29, [x9, #32 * 14]
	stp	q30, q31, [x9, #32 * 15]
	mrs	x10, fpcr
	mrs	x11, fpsr
	add	x9, x9, #512
	stp	x10, x11, [x9]
.endm

.macro restore_fp base
	add	x9, \base, #{FP}
	ldp	q0, q1, [x9, #32 * 0]
	ldp	q2, q3, [x9, #32 * 1]
	ldp	q4, q5, [x9, #32 * 2]
	ldp	q6, q7, [x9, #32 * 3]
	ldp	q8, q9, [x9, #32 * 4]
	ldp	q10, q11, [x9, #32 * 5]
	ldp	q12, q13, [x9, #32 * 6]
	ldp	q14, q15, [x9, #32 * 7]
	ldp	q16, q17, [x9, #32 * 8]
	ldp	q18, q19, [x9, #32 * 9]
	ldp	q20, q21, [x9, #32 * 10]
	ldp	q22, q23, [x9, #32 * 11]
	ldp	q24, q25, [x9, #32 * 12]
	ldp	q26, q27, [x9, #32 * 13]
	ldp	q28, q29, [x9, #32 * 14]
	ldp	q30, q31, [x9, #32 * 15]
	add	x9, x9, #512
	ldp	x10, x11, [x9]
	msr	fpcr, x10
	msr	fpsr, x11
.endm

.section .text.rhyve_el2, "ax"

.global rhyve_el2_start
.balign 4096
rhyve_el2_start:

host_call:
	mrs	x9, esr_el2
	lsr	x9, x9, #26
	cmp	x9, #EC_HVC64
	b.ne	park

	// The identifiers of rhyve are consecutive
	ldr	x9, ={HVC_BASE}
	sub	x9, x0, x9
	cmp	x9, #({RUN} - {HVC_BASE})
	b.hi	host_forward
	adr	x10, 1f
	add	x10, x10, x9, lsl #2
	br	x10
1:	b	host_probe
	b	host_set_vectors
	b	host_enable_mmu
	b	host_read64
	b	host_write32
	b	host_write8
	b	host_flush_vm
	b	host_run

host_forward:
	smc	#0
	eret

host_probe:
	ldr	x0, ={MAGIC}
	eret

host_set_vectors:
	msr	vbar_el2, x1
	b	host_success

host_enable_mmu:
	msr	ttbr0_el2, x1
	msr	tcr_el2, x2
	ldr	x9, ={MAIR_EL2}
	msr	mair_el2, x9
	isb
	tlbi	alle2
	dsb	ish
	ic	iallu
	dsb	ish
	isb
	ldr	x9, ={SCTLR_EL2}
	msr	sctlr_el2, x9
	b	host_success

host_read64:
	ldr	x0, [x1]
	dsb	sy
	eret

host_write32:
	str	w2, [x1]
	dsb	sy
	b	host_success

host_write8:
	strb	w2, [x1]
	dsb	sy
	b	host_success

host_flush_vm:
	msr	vttbr_el2, x1
	dsb	ishst
	isb
	tlbi	vmalls12e1is
	dsb	ish
	isb
	msr	vttbr_el2, xzr
	b	host_success

host_success:
	mov	x0, xzr
	isb
	eret

.ltorg

host_run:
	mov	sp, x1

	add	x0, x1, #{HOST}
	stp	x18, x19, [x0, #8 * 18]
	stp	x20, x21, [x0, #8 * 20]
	stp	x22, x23, [x0, #8 * 22]
	stp	x24, x25, [x0, #8 * 24]
	stp	x26, x27, [x0, #8 * 26]
	stp	x28, x29, [x0, #8 * 28]
	str	x30, [x0, #8 * 30]
	save_el1 x0
	save_fp x0

	add	x1, sp, #{HYP}
	mrs	x9, hcr_el2
	str	x9, [x1, #{HOST_HCR}]
	mrs	x9, vmpidr_el2
	str	x9, [x1, #{HOST_VMPIDR}]
	mrs	x9, mdcr_el2
	str	x9, [x1, #{HOST_MDCR}]
	orr	x9, x9, #(3 << 5)		// TPMCR, TPM
	orr	x9, x9, #(7 << 9)		// TDA, TDOSA, TDRA
	msr	mdcr_el2, x9
	ldr	x9, [x1, #{HCR}]
	msr	hcr_el2, x9
	ldr	x9, [x1, #{VTCR}]
	msr	vtcr_el2, x9
	ldr	x9, [x1, #{VTTBR}]
	msr	vttbr_el2, x9
	ldr	x9, [x1, #{VMPIDR}]
	msr	vmpidr_el2, x9

	ldp	x9, x10, [x1, #{HOST_TIMER}]
	msr	cnthp_cval_el2, x10
	msr	cnthp_ctl_el2, x9

	ldp	x9, x10, [x1, #{VMCR}]
	msr	S3_4_C12_C11_7, x9		// ICH_VMCR_EL2
	msr	S3_4_C12_C9_0, x10		// ICH_AP1R0_EL2
	ldp	x9, x10, [x1, #{LR}]
	msr	S3_4_C12_C12_0, x9		// ICH_LR0_EL2
	msr	S3_4_C12_C12_1, x10		// ICH_LR1_EL2
	ldp	x9, x10, [x1, #{LR} + 16]
	msr	S3_4_C12_C12_2, x9		// ICH_LR2_EL2
	msr	S3_4_C12_C12_3, x10		// ICH_LR3_EL2
	mov	x9, #1
	msr	S3_4_C12_C11_0, x9		// ICH_HCR_EL2

	adr	x9, guest_vectors
	msr	vbar_el2, x9

	mov	x0, sp
	restore_el1 x0
	restore_fp x0
	ldp	x2, x3, [x0, #8 * 2]
	ldp	x4, x5, [x0, #8 * 4]
	ldp	x6, x7, [x0, #8 * 6]
	ldp	x8, x9, [x0, #8 * 8]
	ldp	x10, x11, [x0, #8 * 10]
	ldp	x12, x13, [x0, #8 * 12]
	ldp	x14, x15, [x0, #8 * 14]
	ldp	x16, x17, [x0, #8 * 16]
	ldp	x18, x19, [x0, #8 * 18]
	ldp	x20, x21, [x0, #8 * 20]
	ldp	x22, x23, [x0, #8 * 22]
	ldp	x24, x25, [x0, #8 * 24]
	ldp	x26, x27, [x0, #8 * 26]
	ldp	x28, x29, [x0, #8 * 28]
	ldr	x30, [x0, #8 * 30]
	ldp	x0, x1, [x0]
	isb
	eret
	dsb	nsh
	isb

// x0 is the type of the exit, the x0 and x1 of the guest are already saved
guest_exit:
	add	x1, sp, #{HYP}
	str	x0, [x1, #{EXIT_KIND}]

	mov	x0, sp
	stp	x2, x3, [x0, #8 * 2]
	stp	x4, x5, [x0, #8 * 4]
	stp	x6, x7, [x0, #8 * 6]
	stp	x8, x9, [x0, #8 * 8]
	stp	x10, x11, [x0, #8 * 10]
	stp	x12, x13, [x0, #8 * 12]
	stp	x14, x15, [x0, #8 * 14]
	stp	x16, x17, [x0, #8 * 16]
	stp	x18, x19, [x0, #8 * 18]
	stp	x20, x21, [x0, #8 * 20]
	stp	x22, x23, [x0, #8 * 22]
	stp	x24, x25, [x0, #8 * 24]
	stp	x26, x27, [x0, #8 * 26]
	stp	x28, x29, [x0, #8 * 28]
	str	x30, [x0, #8 * 30]
	save_el1 x0
	save_fp x0

	mrs	x9, esr_el2
	mrs	x10, far_el2
	stp	x9, x10, [x1, #{ESR}]
	mrs	x9, hpfar_el2
	str	x9, [x1, #{HPFAR}]

	dsb	sy
	mrs	x9, S3_4_C12_C11_7
	mrs	x10, S3_4_C12_C9_0
	stp	x9, x10, [x1, #{VMCR}]
	mrs	x9, S3_4_C12_C12_0
	mrs	x10, S3_4_C12_C12_1
	stp	x9, x10, [x1, #{LR}]
	mrs	x9, S3_4_C12_C12_2
	mrs	x10, S3_4_C12_C12_3
	stp	x9, x10, [x1, #{LR} + 16]
	msr	S3_4_C12_C11_0, xzr

	msr	cnthp_ctl_el2, xzr
	msr	vttbr_el2, xzr
	ldr	x9, [x1, #{HOST_HCR}]
	msr	hcr_el2, x9
	ldr	x9, [x1, #{HOST_VMPIDR}]
	msr	vmpidr_el2, x9
	ldr	x9, [x1, #{HOST_MDCR}]
	msr	mdcr_el2, x9

	adr	x9, rhyve_el2_host_vectors
	msr	vbar_el2, x9

	add	x0, sp, #{HOST}
	restore_el1 x0
	restore_fp x0
	ldp	x18, x19, [x0, #8 * 18]
	ldp	x20, x21, [x0, #8 * 20]
	ldp	x22, x23, [x0, #8 * 22]
	ldp	x24, x25, [x0, #8 * 24]
	ldp	x26, x27, [x0, #8 * 26]
	ldp	x28, x29, [x0, #8 * 28]
	ldr	x30, [x0, #8 * 30]
	mov	x0, xzr
	isb
	eret
	dsb	nsh
	isb

// An unexpected exception: nobody is left who could report it
park:
	wfe
	b	park

.macro guest_vector kind
	.balign	128
	stp	x0, x1, [sp]
	mov	x0, #\kind
	b	guest_exit
.endm

.macro park_vector
	.balign	128
	b	park
.endm

.global rhyve_el2_host_vectors
.balign 2048
rhyve_el2_host_vectors:
	.rept	8
	park_vector
	.endr
	.balign	128
	b	host_call
	.rept	7
	park_vector
	.endr

.balign 2048
guest_vectors:
	.rept	8
	park_vector
	.endr
	.rept	2
	guest_vector {EXIT_SYNC}
	guest_vector {EXIT_IRQ}
	guest_vector {EXIT_IRQ}
	guest_vector {EXIT_SERROR}
	.endr
	.balign	128

.global rhyve_el2_end
rhyve_el2_end:
