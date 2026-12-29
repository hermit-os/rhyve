//! Virtual CPU backend.

use alloc::boxed::Box;
use core::arch::asm;

use hermit_sync::without_interrupts;
use rhyve_core::error::HypervisorError;
use rhyve_core::{ExitReason, VcpuBackend};

use crate::boot::{BOOT_MAIR, BOOT_ROOT_TABLE, BOOT_SCTLR, BOOT_TCR};
use crate::context::{Context, EXIT_IRQ, EXIT_SYNC, GuestRegisters};
use crate::vgic::{TIMER_INTID, Vgic};
use crate::{el2, hvc, stage2, sysreg};

mod hcr {
	/// Stage 2 translation
	pub const VM: u64 = 1 << 0;
	pub const SWIO: u64 = 1 << 1;
	/// Physical interrupts leave the guest, virtual ones are delivered to it
	pub const FMO: u64 = 1 << 3;
	pub const IMO: u64 = 1 << 4;
	pub const AMO: u64 = 1 << 5;
	/// Broadcast the cache and TLB maintenance
	pub const FB: u64 = 1 << 9;
	pub const BSU_INNER: u64 = 1 << 10;
	/// Trap `WFI`
	pub const TWI: u64 = 1 << 13;
	/// Trap the identification registers
	pub const TID3: u64 = 1 << 18;
	/// Trap `SMC`
	pub const TSC: u64 = 1 << 19;
	/// Trap implementation-defined and auxiliary registers
	pub const TIDCP: u64 = 1 << 20;
	pub const TACR: u64 = 1 << 21;
	/// EL1 is AArch64
	pub const RW: u64 = 1 << 31;
}

mod ec {
	pub const WFX: u64 = 0x01;
	pub const HVC64: u64 = 0x16;
	pub const SMC64: u64 = 0x17;
	pub const SYS64: u64 = 0x18;
	pub const INSTRUCTION_ABORT: u64 = 0x20;
	pub const DATA_ABORT: u64 = 0x24;
}

const CPACR_FPEN: u64 = 3 << 20;
/// EL1h with masked exceptions
const PSTATE_BOOT: u64 = 0x3c5;
const PSTATE_IRQ_MASKED: u64 = 1 << 7;

/// Limits the time a guest runs without an exit to 10 ms. The scheduler of the
/// host is cooperative and polls its network stack only when it is entered.
const TIME_SLICES_PER_SECOND: u64 = 100;

const TIMER_ENABLE: u64 = 1 << 0;
const TIMER_IMASK: u64 = 1 << 1;

macro_rules! read_sysreg {
	($register:literal) => {{
		let value: u64;
		unsafe {
			asm!(concat!("mrs {}, ", $register), out(reg) value, options(nostack));
		}
		value
	}};
}

macro_rules! write_sysreg {
	($register:literal, $value:expr) => {{
		let value: u64 = $value;
		unsafe {
			asm!(concat!("msr ", $register, ", {}"), in(reg) value, options(nostack));
		}
	}};
}

/// Returns the current value of the counter, which the timers are based on.
pub fn timestamp() -> u64 {
	unsafe {
		asm!("isb", options(nostack));
	}
	read_sysreg!("cntvct_el0")
}

/// Returns the frequency of [`timestamp`] in Hz.
pub fn timestamp_frequency() -> u64 {
	read_sysreg!("cntfrq_el0") & 0xffff_ffff
}

/// Virtual timer of EL1. The guest and the host use the same one.
#[derive(Debug, Clone, Copy, Default)]
struct Timer {
	ctl: u64,
	cval: u64,
}

impl Timer {
	fn save() -> Self {
		Self {
			ctl: read_sysreg!("cntv_ctl_el0") & (TIMER_ENABLE | TIMER_IMASK),
			cval: read_sysreg!("cntv_cval_el0"),
		}
	}

	fn restore(&self) {
		write_sysreg!("cntv_ctl_el0", 0);
		write_sysreg!("cntv_cval_el0", self.cval);
		write_sysreg!("cntv_ctl_el0", self.ctl);
		unsafe {
			asm!("isb", options(nostack));
		}
	}

	/// Returns the time at which the timer raises an interrupt.
	fn deadline(&self) -> Option<u64> {
		(self.ctl & (TIMER_ENABLE | TIMER_IMASK) == TIMER_ENABLE).then_some(self.cval)
	}
}

/// A virtual CPU, which runs in EL1 with stage 2 translation.
pub struct El2Cpu {
	context: Box<Context>,
	context_pa: u64,
	timer: Timer,
	vgic: Vgic,
}

impl El2Cpu {
	/// Creates a vCPU, which starts at `entry_point` with the page tables of
	/// [`init_guest_memory`](crate::init_guest_memory) and the address of the
	/// boot information in the first argument.
	pub fn new(
		vttbr: u64,
		vcpu_id: u64,
		entry_point: u64,
		stack_pointer: u64,
		boot_info: u64,
	) -> Result<Self, HypervisorError> {
		/// RES1 bit of `MPIDR_EL1`
		const MPIDR_RES1: u64 = 1 << 31;

		if vcpu_id != 0 {
			// `Vgic` models a single redistributor
			return Err(HypervisorError::VmUnsupported);
		}

		let mut context = Box::<Context>::default();
		let context_pa = el2::physical(&raw const *context)?;
		el2::map_normal(context_pa)?;

		let guest = &mut context.guest;
		guest.regs.x[0] = boot_info;
		guest.regs.x[1] = vcpu_id;
		guest.regs.pc = entry_point;
		guest.regs.pstate = PSTATE_BOOT;
		guest.el1.sp_el1 = stack_pointer;
		guest.el1.sctlr = BOOT_SCTLR;
		guest.el1.cpacr = CPACR_FPEN;
		guest.el1.ttbr0 = BOOT_ROOT_TABLE;
		guest.el1.tcr = BOOT_TCR;
		guest.el1.mair = BOOT_MAIR;

		context.hyp.hcr = hcr::VM
			| hcr::SWIO
			| hcr::FMO
			| hcr::IMO
			| hcr::AMO
			| hcr::FB
			| hcr::BSU_INNER
			| hcr::TWI
			| hcr::TID3
			| hcr::TSC
			| hcr::TIDCP
			| hcr::TACR
			| hcr::RW;
		context.hyp.vtcr = stage2::vtcr();
		context.hyp.vttbr = vttbr;
		context.hyp.vmpidr = MPIDR_RES1 | vcpu_id;

		Ok(Self {
			context,
			context_pa,
			timer: Timer::default(),
			vgic: Vgic::new(),
		})
	}

	fn is_timer_due(&self) -> bool {
		self.timer
			.deadline()
			.is_some_and(|deadline| timestamp() >= deadline)
	}

	/// Runs the guest until its next exit. Interrupts have to be disabled.
	fn enter(&mut self) -> Result<ExitReason, HypervisorError> {
		let timer_due = self.is_timer_due();
		self.vgic.set_line(TIMER_INTID, timer_due);
		self.vgic.flush(&mut self.context.hyp);

		let host_timer = Timer::save();
		let time_slice = timestamp() + timestamp_frequency() / TIME_SLICES_PER_SECOND;
		self.context.hyp.host_timer = [
			TIMER_ENABLE,
			host_timer.deadline().unwrap_or(u64::MAX).min(time_slice),
		];

		// The virtual interrupt of an expired timer is already pending. Mask the
		// physical one, because it would leave the guest immediately.
		let mut timer = self.timer;
		if timer_due {
			timer.ctl |= TIMER_IMASK;
		}
		timer.restore();
		unsafe {
			el2::call(hvc::RUN, self.context_pa, 0);
		}
		self.timer = Timer::save();
		if timer_due {
			self.timer.ctl &= !TIMER_IMASK;
		}
		host_timer.restore();

		match self.context.hyp.exit_kind {
			EXIT_SYNC => self.handle_sync(),
			// The host services the interrupt as soon as it enables them again
			EXIT_IRQ => Ok(ExitReason::Success),
			_ => {
				error!("SError in the guest: {:#x}", self.context.hyp.esr);
				Err(HypervisorError::UnknownVMExitReason)
			}
		}
	}

	fn handle_sync(&mut self) -> Result<ExitReason, HypervisorError> {
		let esr = self.context.hyp.esr;
		let iss = esr & 0x1ff_ffff;

		match (esr >> 26) & 0x3f {
			ec::WFX => {
				self.skip_instruction();
				self.vgic.set_line(TIMER_INTID, self.is_timer_due());
				if self.vgic.has_pending(&self.context.hyp) {
					return Ok(ExitReason::Success);
				}

				let deadline = self.timer.deadline();
				if deadline.is_none() && self.regs().pstate & PSTATE_IRQ_MASKED != 0 {
					warn!("Guest halted with disabled interrupts");
					return Ok(ExitReason::Shutdown);
				}
				Ok(ExitReason::Halt { deadline })
			}
			ec::HVC64 => Ok(self.handle_psci()),
			ec::SMC64 => {
				self.skip_instruction();
				Ok(self.handle_psci())
			}
			ec::SYS64 => {
				self.handle_sysreg(iss.into());
				Ok(ExitReason::Success)
			}
			ec::DATA_ABORT => self.handle_data_abort(iss),
			ec::INSTRUCTION_ABORT => {
				error!(
					"Guest executes unmapped memory at {:#x} ({:#x})",
					self.regs().pc,
					self.fault_address()
				);
				Err(HypervisorError::UnknownVMExitReason)
			}
			_ => {
				warn!("Unhandled exit at {:#x}: {esr:#x}", self.regs().pc);
				self.inject_undefined();
				Ok(ExitReason::Success)
			}
		}
	}

	fn handle_psci(&mut self) -> ExitReason {
		const PSCI_VERSION: u64 = 0x8400_0000;
		const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;
		const PSCI_SYSTEM_RESET: u64 = 0x8400_0009;
		const VERSION_1_0: u64 = 1 << 16;
		const NOT_SUPPORTED: u64 = -1i64 as u64;

		self.context.guest.regs.x[0] = match self.regs().x[0] & 0xffff_ffff {
			PSCI_SYSTEM_OFF | PSCI_SYSTEM_RESET => return ExitReason::Shutdown,
			PSCI_VERSION => VERSION_1_0,
			_ => NOT_SUPPORTED,
		};
		ExitReason::Success
	}

	fn handle_sysreg(&mut self, access: sysreg::Access) {
		if access.is_read
			&& let Some(value) = sysreg::read_id_register(access.register)
		{
			self.write_register(access.rt, value);
		} else if !access.is_read && access.register == sysreg::ICC_SGI1R_EL1 {
			self.vgic.send_sgi(self.read_register(access.rt));
		} else {
			debug!(
				"Unsupported system register at {:#x}: {access:x?}",
				self.regs().pc
			);
			self.inject_undefined();
			return;
		}
		self.skip_instruction();
	}

	fn handle_data_abort(&mut self, iss: u64) -> Result<ExitReason, HypervisorError> {
		const VALID_SYNDROME: u64 = 1 << 24;
		const STAGE1_WALK: u64 = 1 << 7;
		const WRITE: u64 = 1 << 6;

		let address = self.fault_address();
		if iss & VALID_SYNDROME == 0 || iss & STAGE1_WALK != 0 {
			error!(
				"Guest accesses unmapped memory at {address:#x}, PC={:#x}",
				self.regs().pc
			);
			return Err(HypervisorError::UnknownVMExitReason);
		}

		let size = 1u64 << ((iss >> 22) & 0x3);
		let register = ((iss >> 16) & 0x1f) as usize;
		let mask = u64::MAX >> (64 - 8 * size);
		self.skip_instruction();

		if iss & WRITE != 0 {
			let value = self.read_register(register) & mask;
			if Vgic::contains(address) {
				self.vgic.write(address, size, value);
				return Ok(ExitReason::Success);
			}
			return Ok(ExitReason::MmioWrite { address, value });
		}

		if Vgic::contains(address) {
			let value = self.vgic.read(address, size) & mask;
			self.write_register(register, value);
			return Ok(ExitReason::Success);
		}
		Ok(ExitReason::MmioRead { address, register })
	}

	/// Raises an undefined instruction exception in the guest.
	fn inject_undefined(&mut self) {
		const ESR_IL: u64 = 1 << 25;
		const MODE_MASK: u64 = 0xf;
		const MODE_EL1T: u64 = 0x4;
		const MODE_EL1H: u64 = 0x5;

		let guest = &mut self.context.guest;
		let vector = match guest.regs.pstate & MODE_MASK {
			MODE_EL1H => 0x200,
			MODE_EL1T => 0x000,
			_ => 0x400,
		};
		guest.el1.elr = guest.regs.pc;
		guest.el1.spsr = guest.regs.pstate;
		guest.el1.esr = ESR_IL;
		guest.regs.pc = guest.el1.vbar + vector;
		guest.regs.pstate = PSTATE_BOOT;
	}

	/// Guest-physical address of the last abort.
	fn fault_address(&self) -> u64 {
		let hyp = &self.context.hyp;
		((hyp.hpfar & 0xfff_ffff_fff0) << 8) | (hyp.far & 0xfff)
	}

	fn skip_instruction(&mut self) {
		self.context.guest.regs.pc += 4;
	}

	fn regs(&self) -> &GuestRegisters {
		&self.context.guest.regs
	}

	/// Reads the register `index`, where 31 is the zero register.
	fn read_register(&self, index: usize) -> u64 {
		self.regs().x.get(index).copied().unwrap_or(0)
	}

	fn write_register(&mut self, index: usize, value: u64) {
		if let Some(register) = self.context.guest.regs.x.get_mut(index) {
			*register = value;
		}
	}
}

impl VcpuBackend<GuestRegisters> for El2Cpu {
	/// Interrupts are disabled until the state of the host is restored and the
	/// exit is decoded.
	fn run(&mut self) -> Result<ExitReason, HypervisorError> {
		without_interrupts(|| self.enter())
	}

	fn guest_registers(&self) -> &GuestRegisters {
		&self.context.guest.regs
	}

	fn guest_registers_mut(&mut self) -> &mut GuestRegisters {
		&mut self.context.guest.regs
	}
}
