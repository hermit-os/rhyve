mod ept;
mod run;
mod vmcs;
mod vmerror;
mod vmxon;

use alloc::boxed::Box;
use core::arch::asm;
use core::arch::x86_64::_rdtsc;
use core::mem::MaybeUninit;

pub use ept::{Ept, NestedPaging, Page};
use rhyve_core::error::HypervisorError;
use rhyve_core::{ExitReason, VcpuBackend};
pub use run::GuestRegisters;
pub use vmerror::VmxBasicExitReason;
use x86_64::addr::VirtAddr;
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::registers::control::{Cr0, Cr0Flags, Cr4, Cr4Flags};
use x86_64::registers::model_specific::Msr;
use x86_64::registers::rflags::{self, RFlags};

use crate::apic::*;
use crate::fpu::FpuState;
use crate::virtual_to_physical;
use crate::vmx::run::run_vmx_vm;
use crate::vmx::vmcs::{Vmcs, control, guest, ro};
use crate::vmx::vmxon::Vmxon;

/* desired control word constrained by hardware/hypervisor capabilities */
/*#[inline(always)]
fn cap2ctrl(cap: u64, ctrl: u64) -> u64 {
	(ctrl | (cap & 0xffffffff)) & (cap >> 32)
}*/

/// Reporting Register of Basic VMX Capabilities (R/O) See Table 35-2. See Appendix A.1, Basic VMX Information (If CPUID.01H:ECX.\[bit 9\])
const IA32_VMX_BASIC: u32 = 0x480;
/// Capability Reporting Register of CR0 Bits Fixed to 0 (R/O) See Appendix A.7, VMX-Fixed Bits in CR0 (If CPUID.01H:ECX.\[bit 9\])
pub const IA32_VMX_CR0_FIXED0: u32 = 0x486;
/// Capability Reporting Register of CR0 Bits Fixed to 1 (R/O) See Appendix A.7, VMX-Fixed Bits in CR0 (If CPUID.01H:ECX.\[bit 9\])
pub const IA32_VMX_CR0_FIXED1: u32 = 0x487;
/// Capability Reporting Register of CR4 Bits Fixed to 0 (R/O) See Appendix A.8, VMX-Fixed Bits in CR4 (If CPUID.01H:ECX.\[bit 9\])
pub const IA32_VMX_CR4_FIXED0: u32 = 0x488;
/// Capability Reporting Register of CR4 Bits Fixed to 1 (R/O) See Appendix A.8, VMX-Fixed Bits in CR4 (If CPUID.01H:ECX.\[bit 9\])
pub const IA32_VMX_CR4_FIXED1: u32 = 0x489;
/// Miscellaneous VMX capabilities. Bits 4:0 hold the rate (as a right-shift of
/// the TSC) at which the VMX-preemption timer counts down.
const IA32_VMX_MISC: u32 = 0x485;
/// EPT and VPID capabilities. Bit 25 reports support for single-context INVEPT.
const IA32_VMX_EPT_VPID_CAP: u32 = 0x48c;

/// The Intel VT-x backend of a single virtual CPU.
///
/// Holds the per-CPU VMX state: the VMCS, the cached guest registers and the
/// launch state. The Extended Page Tables are *not* owned here — they belong to
/// the virtual machine and are shared between all of its vCPUs, which only need
/// the EPT pointer (a physical address) passed at construction.
pub struct VmxCpu {
	/// The VMCS (Virtual Machine Control Structure) for this vCPU.
	/// - Aligned to 4096 bytes (0x1000)
	/// - Boxed so the region keeps a stable physical address: a VMCS is bound to
	///   the address it was activated at and must never be moved.
	vmcs_region: Box<Vmcs>,

	/// Per-vCPU virtual-APIC page holding the virtualized local-APIC register
	/// state for hardware APIC virtualization. Boxed for a stable physical
	/// address, like the VMCS.
	virtual_apic_page: Box<Page>,

	/// Saved guest general-purpose registers.
	regs: GuestRegisters,

	/// Whether the VMCS has already been launched (selects VMLAUNCH vs VMRESUME).
	launched: bool,

	/// Guest entry point (initial RIP).
	entry_point: u64,

	/// Guest initial stack pointer.
	guest_rsp: u64,

	/// Emulated local-APIC timer state.
	apic_timer: ApicTimer,

	/// Interrupt vectors waiting to be injected into the guest.
	pending: PendingVectors,

	/// Right-shift applied to the TSC to obtain the VMX-preemption timer's tick
	/// rate (`IA32_VMX_MISC[4:0]`).
	preempt_scale: u8,

	/// The guest's extended FP state, preserved across runs ([`fpu`](crate::fpu)).
	guest_fpu: Box<FpuState>,
	/// Scratch area holding the host's FP state while the guest runs.
	host_fpu: Box<FpuState>,
}

impl VmxCpu {
	#[inline(always)]
	fn vmx_capture_status() -> Result<(), HypervisorError> {
		let flags = rflags::read();
		if flags.contains(RFlags::ZERO_FLAG) || flags.contains(RFlags::CARRY_FLAG) {
			Err(HypervisorError::VMCLEARFailed)
		} else {
			Ok(())
		}
	}

	/// Enables VMX operation on the current physical core and executes VMXON.
	///
	/// VMXON is a *per physical core* operation, so this does nothing if CR4.VMXE
	/// shows that the core is already in VMX operation. The core never leaves it
	/// and keeps using the VMXON region, which is therefore leaked.
	fn setup_vmxon() -> Result<(), HypervisorError> {
		const IA32_FEATURE_CONTROL: u32 = 0x3a;
		const VMX_LOCK_BIT: u64 = 1 << 0;
		const VMXON_OUTSIDE_SMX: u64 = 1 << 2;

		if Cr4::read().contains(Cr4Flags::VIRTUAL_MACHINE_EXTENSIONS) {
			return Ok(());
		}

		let mut feature_control_register = Msr::new(IA32_FEATURE_CONTROL);
		let mut features = unsafe { feature_control_register.read() };
		if features & VMX_LOCK_BIT == 0 {
			features |= VMX_LOCK_BIT | VMXON_OUTSIDE_SMX;
			unsafe { feature_control_register.write(features) };
		} else if features & VMXON_OUTSIDE_SMX == 0 {
			panic!("Unable to initialize VMX");
		}

		let ia32_vmx_cr0_fixed0 = unsafe { Msr::new(IA32_VMX_CR0_FIXED0).read() };
		let ia32_vmx_cr0_fixed1 = unsafe { Msr::new(IA32_VMX_CR0_FIXED1).read() };

		unsafe {
			Cr0::update(|flags| {
				flags.insert(Cr0Flags::from_bits(ia32_vmx_cr0_fixed0).unwrap());
				flags.intersects(Cr0Flags::from_bits_retain(ia32_vmx_cr0_fixed1));
			});
		}

		let ia32_vmx_cr4_fixed0 = unsafe { Msr::new(IA32_VMX_CR4_FIXED0).read() };
		let ia32_vmx_cr4_fixed1 = unsafe { Msr::new(IA32_VMX_CR4_FIXED1).read() };

		unsafe {
			Cr4::update(|flags| {
				flags.insert(Cr4Flags::VIRTUAL_MACHINE_EXTENSIONS);
				flags.insert(Cr4Flags::from_bits(ia32_vmx_cr4_fixed0).unwrap());
				flags.intersects(Cr4Flags::from_bits_retain(ia32_vmx_cr4_fixed1));
			});
		}

		let mut vmxon_region: Box<Vmxon> = Box::new(unsafe { MaybeUninit::zeroed().assume_init() });
		vmxon_region.init();
		let vmxon_addr =
			virtual_to_physical(VirtAddr::from_ptr(vmxon_region.as_ref() as *const Vmxon))
				.unwrap()
				.as_u64();
		unsafe {
			asm!("vmxon [{0}]", in(reg) &vmxon_addr);
		}

		if let Err(err) = Self::vmx_capture_status() {
			unsafe {
				Cr4::update(|flags| flags.remove(Cr4Flags::VIRTUAL_MACHINE_EXTENSIONS));
			}
			return Err(err);
		}
		Box::leak(vmxon_region);

		Ok(())
	}

	/// Drops translations cached for `eptp`, which may stem from a previous VM
	/// whose page tables were located at the same address.
	fn invalidate_ept(eptp: u64) -> Result<(), HypervisorError> {
		const SINGLE_CONTEXT: u64 = 1;
		const ALL_CONTEXTS: u64 = 2;

		let capabilities = unsafe { Msr::new(IA32_VMX_EPT_VPID_CAP).read() };
		let invept_type = if capabilities & (1 << 25) != 0 {
			SINGLE_CONTEXT
		} else {
			ALL_CONTEXTS
		};
		let descriptor = [eptp, 0];
		unsafe {
			asm!("invept {0}, [{1}]", in(reg) invept_type, in(reg) &descriptor);
		}
		Self::vmx_capture_status()
	}

	/// Clears and loads the VMCS, then configures its control, host and guest
	/// areas. `eptp` is the VM-wide EPT pointer shared by all vCPUs,
	/// `apic_access_hpa` the host-physical address of the VM's APIC-access page.
	fn setup_vmcs(&mut self, eptp: u64, apic_access_hpa: u64) -> Result<(), HypervisorError> {
		let vmcs_addr =
			virtual_to_physical(VirtAddr::from_ptr(self.vmcs_region.as_ref() as *const Vmcs))
				.unwrap()
				.as_u64();
		// Clear the VMCS region.
		unsafe {
			asm!("vmclear [{0}]", in(reg) &vmcs_addr);
		}
		Self::vmx_capture_status()?;

		Self::invalidate_ept(eptp)?;

		// Load current VMCS pointer.
		unsafe {
			asm!("vmptrld [{0}]", in(reg) &vmcs_addr);
		}
		Self::vmx_capture_status()?;

		let virtual_apic_hpa = self.virtual_apic_page.host_physical()?;
		self.vmcs_region.setup_controls(eptp)?;
		self.vmcs_region
			.setup_apic(virtual_apic_hpa, apic_access_hpa)?;
		self.vmcs_region.setup_host()?;
		self.vmcs_region
			.setup_guest(self.entry_point, self.guest_rsp)
	}

	/// Makes this vCPU's VMCS the current one on the executing core.
	///
	/// Needed before every entry because several vCPUs may share a physical core
	/// and each VMLAUNCH/VMRESUME operates on whichever VMCS is currently loaded.
	fn activate(&self) -> Result<(), HypervisorError> {
		let vmcs_addr =
			virtual_to_physical(VirtAddr::from_ptr(self.vmcs_region.as_ref() as *const Vmcs))
				.unwrap()
				.as_u64();
		unsafe {
			asm!("vmptrld [{0}]", in(reg) &vmcs_addr);
		}
		Self::vmx_capture_status()
	}

	/// Records a guest write to a local-APIC timer MSR, updating the emulated
	/// timer and its host-TSC deadline. As no TSC offsetting is configured, the
	/// guest's RDTSC reads the host TSC, so a programmed TSC deadline is directly
	/// comparable to the host's `_rdtsc()`.
	fn write_apic_timer_msr(&mut self, msr: u32, value: u64) {
		match msr {
			IA32_X2APIC_LVT_TIMER => {
				self.apic_timer.vector = (value & 0xff) as u8;
				self.apic_timer.masked = value & LVT_MASKED != 0;
				let mode = value & LVT_TIMER_MODE_MASK;
				self.apic_timer.tsc_deadline_mode = mode == LVT_TIMER_MODE_TSC_DEADLINE;
				self.apic_timer.periodic = mode == LVT_TIMER_MODE_PERIODIC;
				// Masking the timer disarms any pending deadline.
				if self.apic_timer.masked {
					self.apic_timer.deadline = None;
					self.apic_timer.period = None;
				}
			}
			IA32_TSC_DEADLINE => {
				// Absolute TSC deadline; writing 0 disarms the timer.
				self.apic_timer.deadline = (value != 0 && !self.apic_timer.masked).then_some(value);
				self.apic_timer.period = None; // TSC-deadline mode is one-shot
			}
			IA32_X2APIC_INIT_COUNT => {
				// One-shot / periodic count mode. The APIC timer input frequency is
				// not recovered here; approximate one count as one TSC tick, which
				// keeps the interval in the right ballpark. Guests that support the
				// TSC-deadline timer (the common case) use the MSR above instead.
				if value == 0 || self.apic_timer.masked || self.apic_timer.tsc_deadline_mode {
					self.apic_timer.deadline = None;
					self.apic_timer.period = None;
				} else {
					let ticks = value;
					self.apic_timer.deadline = Some(unsafe { _rdtsc() } + ticks);
					self.apic_timer.period = self.apic_timer.periodic.then_some(ticks);
				}
			}
			_ => {}
		}
	}

	/// Arms the VMX-preemption timer for the time remaining until the emulated
	/// APIC timer's deadline. With no timer armed it is set to its maximum so a
	/// spurious expiry (which the handler ignores) is far off.
	fn arm_preemption_timer(&self) -> Result<(), HypervisorError> {
		let value = match self.apic_timer.deadline {
			Some(deadline) => {
				let remaining = deadline.saturating_sub(unsafe { _rdtsc() });
				(remaining >> self.preempt_scale).min(u64::from(u32::MAX))
			}
			None => u64::from(u32::MAX),
		};
		self.vmcs_region
			.write(guest::VMX_PREEMPTION_TIMER_VALUE, value)
	}

	/// Delivers a pending interrupt vector to the guest before VM-entry. Injects
	/// directly if the guest can accept an interrupt now; otherwise requests an
	/// interrupt-window exit so the attempt is retried once it unblocks.
	fn inject_pending(&mut self) -> Result<(), HypervisorError> {
		if self.pending.is_empty() {
			return Ok(());
		}

		let rflags = self.vmcs_region.read(guest::RFLAGS)?;
		let interruptibility = self.vmcs_region.read(guest::INTERRUPTIBILITY_STATE)?;
		let interruptible = rflags & (1 << 9) != 0 // RFLAGS.IF
			&& interruptibility & 0b11 == 0; // not blocked by STI / MOV SS

		if interruptible && let Some(vector) = self.pending.pop() {
			// Valid (bit 31) | external-interrupt type (bits 10:8 = 0) | vector.
			let info = (1u64 << 31) | u64::from(vector);
			self.vmcs_region
				.write(control::VMENTRY_INTERRUPTION_INFO_FIELD, info)?;
		}
		self.set_interrupt_window(!self.pending.is_empty())
	}

	/// Enables or disables interrupt-window exiting in the primary controls.
	fn set_interrupt_window(&self, enable: bool) -> Result<(), HypervisorError> {
		const INTERRUPT_WINDOW_EXITING: u64 = 1 << 2;
		let mut ctrls = self
			.vmcs_region
			.read(control::PRIMARY_PROCBASED_EXEC_CONTROLS)?;
		if enable {
			ctrls |= INTERRUPT_WINDOW_EXITING;
		} else {
			ctrls &= !INTERRUPT_WINDOW_EXITING;
		}
		self.vmcs_region
			.write(control::PRIMARY_PROCBASED_EXEC_CONTROLS, ctrls)
	}

	/// Creates and fully initializes the VT-x backend of a vCPU.
	///
	/// `eptp` is the VM-wide EPT pointer, `cpu_id` becomes the guest's RSI (CPU
	/// id) and `entry_point`/`guest_rsp` its initial RIP/RSP. The boot-info
	/// pointer is passed to the guest in RDI, following the hermit kernel's entry
	/// convention.
	pub fn new(
		eptp: u64,
		apic_access_hpa: u64,
		cpu_id: u64,
		entry_point: u64,
		guest_rsp: u64,
	) -> Result<Self, HypervisorError> {
		let regs = GuestRegisters {
			rdi: crate::BOOT_INFO_OFFSET, // boot-info pointer (hermit entry arg 0)
			rsi: cpu_id,                  // CPU id (hermit entry arg 1)
			rip: entry_point,
			rsp: guest_rsp,
			rflags: 0x2, // only the reserved bit 1 is set
			..GuestRegisters::default()
		};

		// The VMX-preemption timer decrements at the TSC rate shifted right by the
		// value in IA32_VMX_MISC[4:0]; cache it for arming the timer.
		let preempt_scale = (unsafe { Msr::new(IA32_VMX_MISC).read() } & 0x1f) as u8;

		// Dropping a `VmxCpu` executes VMCLEAR, which requires VMX operation.
		Self::setup_vmxon()?;

		let mut cpu: VmxCpu = Self {
			vmcs_region: Box::new(unsafe { MaybeUninit::zeroed().assume_init() }),
			virtual_apic_page: Page::zeroed()?,
			regs,
			launched: false,
			entry_point,
			guest_rsp,
			apic_timer: ApicTimer::default(),
			pending: PendingVectors::default(),
			preempt_scale,
			guest_fpu: Box::new(FpuState::init_guest()),
			host_fpu: Box::new(FpuState::scratch()),
		};

		cpu.vmcs_region.init();
		without_interrupts(|| cpu.setup_vmcs(eptp, apic_access_hpa))?;

		Ok(cpu)
	}
}

impl Drop for VmxCpu {
	/// Detaches the VMCS from the core. The processor may otherwise still write
	/// to the region after its memory has been freed.
	fn drop(&mut self) {
		if let Some(vmcs_addr) =
			virtual_to_physical(VirtAddr::from_ptr(self.vmcs_region.as_ref() as *const Vmcs))
		{
			unsafe {
				asm!("vmclear [{0}]", in(reg) &vmcs_addr.as_u64());
			}
		}
	}
}

impl VmxCpu {
	/// Executes the vCPU until a VM-exit occurs.
	///
	/// Loads this vCPU's VMCS, restores the guest registers and performs a
	/// VMLAUNCH/VMRESUME. On VM-exit the guest register state is captured and the
	/// exit reason is decoded.
	fn enter(&mut self) -> Result<ExitReason, HypervisorError> {
		// Make sure this vCPU's VMCS is the current one on this core.
		self.activate()?;

		// Mirror the cached RIP/RSP/RFLAGS into the VMCS so a VMRESUME continues
		// where the previous VM-exit left off.
		self.vmcs_region.load_guest_registers(&self.regs)?;

		// Emulated local-APIC timer: deliver an expired timer interrupt if one is
		// pending and the guest can take it, then arm the preemption timer for the
		// time remaining until the next deadline.
		if self.apic_timer.is_due()
			&& let Some(vector) = self.apic_timer.expire()
		{
			self.pending.insert(vector);
		}
		self.inject_pending()?;
		self.arm_preemption_timer()?;

		// Swap the host's live FP state out for the guest's so the guest's
		// register file survives the run (VM-entry preserves none of it); see
		// [`fpu`](crate::fpu).
		self.host_fpu.save();
		self.guest_fpu.restore();

		// Enter the guest. Returns the RFLAGS produced by VMLAUNCH/VMRESUME.
		let flags = unsafe { run_vmx_vm(&mut self.regs) };

		// Capture the guest's FP state and put the host's back before any host
		// code (which may use FP) runs again.
		self.guest_fpu.save();
		self.host_fpu.restore();

		self.launched = true;

		// A set ZF (VMfailValid) or CF (VMfailInvalid) means VM-entry failed and
		// no VM-exit occurred.
		let rflags = RFlags::from_bits_truncate(flags);
		if rflags.contains(RFlags::ZERO_FLAG) || rflags.contains(RFlags::CARRY_FLAG) {
			let error = self.vmcs_region.instruction_error().unwrap_or(0);
			return Err(HypervisorError::VMEntryFailed(error));
		}

		// VM-exit occurred: refresh the cached RIP/RSP/RFLAGS and decode the reason.
		self.vmcs_region.save_guest_registers(&mut self.regs)?;
		let reason = self.vmcs_region.exit_reason()?;
		let basic =
			VmxBasicExitReason::from_u32(reason).ok_or(HypervisorError::UnknownVMExitReason)?;

		match basic {
			VmxBasicExitReason::ExternalInterrupt => {
				// A host interrupt forced this exit. The CPU did not acknowledge it
				// (no ack-on-exit), so it is still pending; open a one-instruction
				// window for the host's own IDT handler to service it, then resume
				// the guest at the same RIP (the interrupt was asynchronous).
				unsafe { asm!("sti; nop; cli") };
				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::Rdmsr => {
				// `rcx` holds the MSR index, which must be mapped to the matching
				// VMCS guest-state field — it is not itself a VMCS field encoding.
				let value = match self.regs.rcx as u32 {
					vmcs::IA32_FS_BASE => self.vmcs_region.read(guest::FS_BASE)?,
					vmcs::IA32_GS_BASE => self.vmcs_region.read(guest::GS_BASE)?,
					vmcs::IA32_EFER => self.vmcs_region.read(guest::IA32_EFER_FULL)?,
					// Mirror back the armed local-APIC timer deadline.
					IA32_TSC_DEADLINE => self.apic_timer.deadline.unwrap_or(0),
					_ => 0, // unknown MSR: read as zero
				};
				self.regs.rax = value & 0xffff_ffff; // EAX = low
				self.regs.rdx = value >> 32; // EDX = high

				// Advance past the RDMSR instruction.
				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::Wrmsr => {
				let value = (self.regs.rdx << 32) | (self.regs.rax & 0xffff_ffff);
				let msr = self.regs.rcx as u32;
				match msr {
					vmcs::IA32_FS_BASE => self.vmcs_region.write(guest::FS_BASE, value)?,
					vmcs::IA32_GS_BASE => self.vmcs_region.write(guest::GS_BASE, value)?,
					vmcs::IA32_EFER => self.vmcs_region.write(guest::IA32_EFER_FULL, value)?,
					// Local-APIC timer programming (x2APIC): record it and let the
					// preemption timer raise the interrupt when the deadline elapses.
					IA32_X2APIC_LVT_TIMER | IA32_TSC_DEADLINE | IA32_X2APIC_INIT_COUNT => {
						self.write_apic_timer_msr(msr, value);
					}
					_ => {} // ignorieren oder #GP
				}

				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::Cpuid => {
				// Execute CPUID on behalf of the guest and pass the result back.
				// `eax` selects the leaf, `ecx` the sub-leaf.
				let leaf = self.regs.rax as u32;
				let subleaf = self.regs.rcx as u32;
				let result = crate::guest_cpuid(leaf, subleaf);

				// Writing the 32-bit halves zero-extends into the 64-bit registers,
				// matching CPUID's behaviour in 64-bit mode.
				self.regs.rax = u64::from(result.eax);
				self.regs.rbx = u64::from(result.ebx);
				self.regs.rcx = u64::from(result.ecx);
				self.regs.rdx = u64::from(result.edx);

				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::Xsetbv => {
				// XSETBV unconditionally causes a VM-exit, so execute it on behalf
				// of the guest: `ecx` selects the XCR, `edx:eax` is the value.
				let value = (self.regs.rdx << 32) | (self.regs.rax & 0xffff_ffff);
				unsafe {
					asm!(
						"xsetbv",
						in("ecx") self.regs.rcx as u32,
						in("eax") value as u32,
						in("edx") (value >> 32) as u32,
					);
				}

				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::IoInstruction => {
				let q = self.vmcs_region.read(ro::EXIT_QUALIFICATION)?;
				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				Ok(ExitReason::IoInstruction(q))
			}
			VmxBasicExitReason::VmxPreemptionTimerExpired => {
				// The emulated local-APIC timer deadline elapsed. Its vector is
				// injected on the next entry, once the guest is interruptible.
				if let Some(vector) = self.apic_timer.expire() {
					self.pending.insert(vector);
				}
				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::Hlt => {
				const BLOCKING_BY_STI_OR_MOV_SS: u64 = 0b11;

				let len = self.vmcs_region.read(ro::VMEXIT_INSTRUCTION_LEN)?;
				self.regs.rip += len;

				// The interrupt shadow of a preceding STI ends with the HLT.
				let state = self.vmcs_region.read(guest::INTERRUPTIBILITY_STATE)?;
				self.vmcs_region.write(
					guest::INTERRUPTIBILITY_STATE,
					state & !BLOCKING_BY_STI_OR_MOV_SS,
				)?;

				if self.regs.rflags & RFlags::INTERRUPT_FLAG.bits() == 0 {
					warn!("Guest halted with disabled interrupts");
					Ok(ExitReason::Shutdown)
				} else if self.pending.is_empty() {
					Ok(ExitReason::Halt {
						deadline: self.apic_timer.deadline,
					})
				} else {
					Ok(ExitReason::Success)
				}
			}
			VmxBasicExitReason::InterruptWindow => {
				// The guest just became interruptible; a pending vector is injected
				// on the next entry by `inject_pending`.
				Ok(ExitReason::Success)
			}
			VmxBasicExitReason::TripleFault => {
				// Triple fault is used to shutdown the system
				Ok(ExitReason::Shutdown)
			}
			_ => {
				warn!("Unhandled exit reason at {:x}: {basic:?}", self.regs.rip);
				Err(HypervisorError::UnknownVMExitReason)
			}
		}
	}
}

impl VcpuBackend<GuestRegisters> for VmxCpu {
	/// Executes the vCPU until a VM-exit occurs.
	///
	/// An interrupt could switch to another vCPU, which loads its own VMCS.
	/// Consequently, interrupts are disabled while this VMCS is in use.
	fn run(&mut self) -> Result<ExitReason, HypervisorError> {
		without_interrupts(|| self.enter())
	}

	fn guest_registers(&self) -> &GuestRegisters {
		&self.regs
	}

	fn guest_registers_mut(&mut self) -> &mut GuestRegisters {
		&mut self.regs
	}
}
