use alloc::boxed::Box;
use core::arch::asm;

use fdt::Fdt as HostFdt;
use hermit_entry::boot_info::SerialPortBase;
use hermit_sync::without_interrupts;
pub use rhyve_aarch64::{
	BOOT_INFO_OFFSET, GuestRegisters, KERNEL_OFFSET, RAM_START, init_guest_memory, timestamp,
};
use rhyve_aarch64::{
	El2Cpu, GICD_BASE, GICD_SIZE, GICR_BASE, GICR_SIZE, Stage2, timestamp_frequency,
};
use rhyve_core::VcpuBackend;
use rhyve_core::error::HypervisorError;
use vm_fdt::FdtWriterResult;

use crate::fdt::Fdt;
use crate::vcpu::CpuConfig;
use crate::vm::VmConfig;

/// Guest-physical base of the emulated serial port. The kernel expects it here and
/// the uhyve hypercalls start behind its registers.
pub const SERIAL_BASE: u64 = 0x1000;
/// Initial guest stack pointer. The kernel expects the start of its stack.
pub const BOOT_STACK: u64 = RAM_START + 0x7_0000;

/// Address of the device tree, which describes the machine rhyve runs on. QEMU
/// stores it at the start of the RAM and the Hermit loader depends on it, too.
const HOST_FDT: u64 = 0x4000_0000;

/// Takes over EL2 and returns the name of the backend.
pub fn init() -> Result<&'static str, HypervisorError> {
	if virtual_to_physical(HOST_FDT) != Some(HOST_FDT) {
		return Err(HypervisorError::VmUnsupported);
	}
	// SAFETY: The page is mapped and `from_ptr` checks the magic number.
	let fdt = unsafe { HostFdt::from_ptr(HOST_FDT as *const u8) }
		.map_err(|_| HypervisorError::VmUnsupported)?;
	let gicr = fdt
		.find_compatible(&["arm,gic-v3"])
		.and_then(|node| node.reg()?.nth(1))
		.ok_or(HypervisorError::VmUnsupported)?;

	// SAFETY: The address originates from the device tree.
	unsafe { rhyve_aarch64::init(gicr.starting_address as u64)? };

	Ok("Arm EL2")
}

pub fn serial_port_base() -> Option<SerialPortBase> {
	SerialPortBase::new(SERIAL_BASE)
}

/// Translates a host-virtual to a host-physical address.
pub fn virtual_to_physical(vaddr: u64) -> Option<u64> {
	const FAULT: u64 = 1;
	const ADDRESS_MASK: u64 = 0xf_ffff_ffff_f000;

	let par: u64 = without_interrupts(|| {
		let par;
		unsafe {
			asm!(
				"at s1e1r, {vaddr}",
				"isb",
				"mrs {par}, par_el1",
				vaddr = in(reg) vaddr,
				par = out(reg) par,
				options(nostack),
			);
		}
		par
	});

	(par & FAULT == 0).then_some((par & ADDRESS_MASK) | (vaddr & 0xfff))
}

pub fn timestamp_ticks_per_us() -> u64 {
	(timestamp_frequency() / 1_000_000).max(1)
}

/// Describes the CPU, the interrupt controller, the timer and the serial port.
pub fn describe_devices(fdt: Fdt) -> FdtWriterResult<Fdt> {
	fdt.cpu("arm,armv8")?
		.gic(
			GICD_BASE..GICD_BASE + GICD_SIZE,
			GICR_BASE..GICR_BASE + GICR_SIZE,
		)?
		.timer()?
		.serial(SERIAL_BASE)
}

/// Guest-physical address space of a virtual machine.
pub struct GuestAddressSpace {
	stage2: Stage2,
}

impl GuestAddressSpace {
	pub fn new(config: &VmConfig) -> Result<Self, HypervisorError> {
		let stage2 = unsafe { Stage2::new(RAM_START, config.guest_base, config.guest_size)? };

		Ok(Self { stage2 })
	}

	/// Creates the virtualization backend of a vCPU, which runs in this address
	/// space.
	pub fn create_backend(
		&self,
		vcpu_id: u64,
		config: &CpuConfig,
	) -> Result<Box<dyn VcpuBackend<GuestRegisters>>, HypervisorError> {
		Ok(Box::new(El2Cpu::new(
			self.stage2.vttbr()?,
			vcpu_id,
			config.entry_point,
			config.stack_pointer,
			RAM_START + BOOT_INFO_OFFSET,
		)?))
	}
}
