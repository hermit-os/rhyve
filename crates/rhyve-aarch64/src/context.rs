//! State shared with the world switch in `switch.s`.

use core::arch::global_asm;
use core::mem::{offset_of, size_of};

use crate::hvc;

/// Number of list registers used to inject interrupts.
pub const LIST_REGISTERS: usize = 4;

/// Kinds of exits, which correspond to the entries of the exception vector.
pub const EXIT_SYNC: u64 = 0;
pub const EXIT_IRQ: u64 = 1;
pub const EXIT_SERROR: u64 = 2;

/// General-purpose registers of the guest.
#[derive(Debug, Clone, Default)]
#[repr(C)]
pub struct GuestRegisters {
	pub x: [u64; 31],
	pub pc: u64,
	pub pstate: u64,
	_padding: u64,
}

/// System registers of EL0 and EL1. `switch.s` relies on the order.
#[derive(Debug, Clone, Default)]
#[repr(C)]
pub(crate) struct El1Registers {
	pub sp_el0: u64,
	pub sp_el1: u64,
	pub elr: u64,
	pub spsr: u64,
	pub sctlr: u64,
	pub cpacr: u64,
	pub ttbr0: u64,
	pub ttbr1: u64,
	pub tcr: u64,
	pub mair: u64,
	pub amair: u64,
	pub vbar: u64,
	pub esr: u64,
	pub far: u64,
	pub afsr0: u64,
	pub afsr1: u64,
	pub par: u64,
	pub contextidr: u64,
	pub tpidr_el0: u64,
	pub tpidrro_el0: u64,
	pub tpidr_el1: u64,
	pub cntkctl: u64,
}

#[derive(Debug, Clone, Default)]
#[repr(C, align(16))]
pub(crate) struct FpRegisters {
	pub q: [u128; 32],
	pub fpcr: u64,
	pub fpsr: u64,
}

#[derive(Debug, Clone, Default)]
#[repr(C)]
pub(crate) struct CpuState {
	pub regs: GuestRegisters,
	pub el1: El1Registers,
	pub fp: FpRegisters,
}

/// Configuration of EL2 for the guest and the information about the last exit.
#[derive(Debug, Clone, Default)]
#[repr(C)]
pub(crate) struct Hyp {
	pub hcr: u64,
	pub vtcr: u64,
	pub vttbr: u64,
	pub vmpidr: u64,
	/// `CNTHP_CTL_EL2` and `CNTHP_CVAL_EL2`: ends the run, when the timer of
	/// the host or the time slice expires.
	pub host_timer: [u64; 2],
	pub vmcr: u64,
	pub ap1r0: u64,
	pub lr: [u64; LIST_REGISTERS],
	pub exit_kind: u64,
	pub hpfar: u64,
	pub esr: u64,
	pub far: u64,
	pub host_hcr: u64,
	pub host_vmpidr: u64,
	pub host_mdcr: u64,
}

/// Everything the world switch accesses.
///
/// EL2 uses physical addresses, so that the context has to fit into one page.
#[derive(Debug, Clone, Default)]
#[repr(C, align(4096))]
pub(crate) struct Context {
	pub guest: CpuState,
	pub host: CpuState,
	pub hyp: Hyp,
}

const _: () = assert!(size_of::<Context>() == 4096);
const _: () = assert!(offset_of!(Context, guest) == 0);

unsafe extern "C" {
	pub(crate) static rhyve_el2_start: u8;
	pub(crate) static rhyve_el2_end: u8;
	pub(crate) static rhyve_el2_host_vectors: u8;
}

global_asm!(
	include_str!("switch.s"),
	HVC_BASE = const hvc::PROBE,
	RUN = const hvc::RUN,
	MAGIC = const hvc::MAGIC,
	MAIR_EL2 = const crate::el2::MAIR_EL2,
	SCTLR_EL2 = const crate::el2::SCTLR_EL2,
	HOST = const offset_of!(Context, host),
	HYP = const offset_of!(Context, hyp),
	PC = const offset_of!(CpuState, regs.pc),
	EL1 = const offset_of!(CpuState, el1),
	FP = const offset_of!(CpuState, fp),
	HCR = const offset_of!(Hyp, hcr),
	VTCR = const offset_of!(Hyp, vtcr),
	VTTBR = const offset_of!(Hyp, vttbr),
	VMPIDR = const offset_of!(Hyp, vmpidr),
	HOST_TIMER = const offset_of!(Hyp, host_timer),
	VMCR = const offset_of!(Hyp, vmcr),
	LR = const offset_of!(Hyp, lr),
	EXIT_KIND = const offset_of!(Hyp, exit_kind),
	HPFAR = const offset_of!(Hyp, hpfar),
	ESR = const offset_of!(Hyp, esr),
	HOST_HCR = const offset_of!(Hyp, host_hcr),
	HOST_VMPIDR = const offset_of!(Hyp, host_vmpidr),
	HOST_MDCR = const offset_of!(Hyp, host_mdcr),
	EXIT_SYNC = const EXIT_SYNC,
	EXIT_IRQ = const EXIT_IRQ,
	EXIT_SERROR = const EXIT_SERROR,
);
