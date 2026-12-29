use alloc::boxed::Box;
use core::arch::x86_64::_rdtsc;
use core::mem::MaybeUninit;
use core::ops::Range;

use hermit_entry::boot_info::SerialPortBase;
use rhyve_core::VcpuBackend;
use rhyve_core::error::HypervisorError;
pub use rhyve_x86::BOOT_INFO_OFFSET;
use rhyve_x86::svm::{Npt, SvmCpu};
pub use rhyve_x86::vmx::GuestRegisters;
use rhyve_x86::vmx::{Ept, NestedPaging, Page, VmxCpu};
use rhyve_x86::{HypervisorExtension, check_supported_cpu};
use vm_fdt::FdtWriterResult;
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{OffsetPageTable, PageTable, Translate};

use crate::fdt::Fdt;
use crate::sys_get_processor_frequency;
use crate::vcpu::CpuConfig;
use crate::vm::VmConfig;

/// Guest-physical start address of the RAM.
pub const RAM_START: u64 = 0;
/// Offset of the kernel in the guest memory.
pub const KERNEL_OFFSET: u64 = 0x8_0000;
/// I/O port base of the guest's emulated serial port.
pub const SERIAL_BASE: u64 = 0x800;
/// Initial guest stack pointer (grows down, below the loaded kernel).
pub const BOOT_STACK: u64 = 0x70000;

/// Guest-physical base of the local APIC MMIO (default `IA32_APIC_BASE`).
const LAPIC_BASE: u64 = 0xFEE0_0000;
/// Guest-physical base of the I/O APIC MMIO.
const IOAPIC_BASE: u64 = 0xFEC0_0000;

/// Checks the support of virtualization and returns the name of the backend.
pub fn init() -> Result<&'static str, HypervisorError> {
	Ok(match check_supported_cpu()? {
		HypervisorExtension::Vmx => "Intel VT-x (VMX)",
		HypervisorExtension::Svm => "AMD-V (SVM)",
	})
}

pub fn serial_port_base() -> Option<SerialPortBase> {
	SerialPortBase::new(SERIAL_BASE as u16)
}

/// Translates a host-virtual to a host-physical address.
pub fn virtual_to_physical(vaddr: u64) -> Option<u64> {
	let level_4_table = Cr3::read().0.start_address().as_u64() as *mut PageTable;
	// SAFETY: The hermit kernel identity-maps the physical memory.
	let page_table =
		unsafe { OffsetPageTable::new(&mut *level_4_table, VirtAddr::new_truncate(0)) };

	page_table
		.translate_addr(VirtAddr::try_new(vaddr).ok()?)
		.map(|paddr| paddr.as_u64())
}

/// Returns the time in ticks of the unit [`ExitReason::Halt`](rhyve_core::ExitReason::Halt) uses.
pub fn timestamp() -> u64 {
	unsafe { _rdtsc() }
}

pub fn timestamp_ticks_per_us() -> u64 {
	sys_get_processor_frequency().into()
}

/// Sets up the guest's boot GDT and page tables in guest memory.
pub fn init_guest_memory(guest_slice: &mut [MaybeUninit<u8>], _kernel: Range<usize>) {
	rhyve_x86::init_guest_memory(guest_slice);
}

/// The guest finds its interrupt controller and timer without a device tree.
pub fn describe_devices(fdt: Fdt) -> FdtWriterResult<Fdt> {
	Ok(fdt)
}

/// Guest-physical address space of a virtual machine.
pub struct GuestAddressSpace {
	/// Nested page tables mapping the guest-physical address space, shared by all
	/// vCPUs of the VM.
	paging: Box<dyn NestedPaging>,
	/// APIC-access page for hardware APIC virtualization, mapped at [`LAPIC_BASE`]
	/// in the guest. Owned here so it stays alive while the EPT references it.
	#[allow(dead_code)]
	apic_access_page: Box<Page>,
	/// Dummy page backing the (not yet emulated) I/O APIC MMIO, so guest accesses
	/// do not fault. Owned here for the same reason.
	#[allow(dead_code)]
	ioapic_page: Box<Page>,
	/// Host-physical address of the APIC-access page, handed to each vCPU.
	apic_access_hpa: u64,
}

impl GuestAddressSpace {
	pub fn new(config: &VmConfig) -> Result<Self, HypervisorError> {
		// Backend-selection point: pick the nested-paging scheme matching the host
		// CPU's virtualization extension (AMD-V NPT or Intel VT-x EPT). This must
		// agree with the vCPU backend chosen in `create_backend`.
		let mut paging: Box<dyn NestedPaging> =
			if matches!(check_supported_cpu(), Ok(HypervisorExtension::Svm)) {
				Box::new(unsafe { Npt::new(config.guest_base, config.guest_size)? })
			} else {
				Box::new(unsafe { Ept::new(config.guest_base, config.guest_size)? })
			};

		// Back the APIC MMIO regions: the local APIC via a dedicated APIC-access
		// page (used by hardware APIC virtualization), the I/O APIC via a plain
		// page so its accesses do not fault until it is emulated.
		let apic_access_page = Page::zeroed()?;
		let ioapic_page = Page::zeroed()?;
		let apic_access_hpa = apic_access_page.host_physical()?;
		paging.map_mmio(LAPIC_BASE, apic_access_hpa)?;
		paging.map_mmio(IOAPIC_BASE, ioapic_page.host_physical()?)?;

		Ok(Self {
			paging,
			apic_access_page,
			ioapic_page,
			apic_access_hpa,
		})
	}

	/// Creates the virtualization backend of a vCPU, which runs in this address
	/// space.
	pub fn create_backend(
		&self,
		vcpu_id: u64,
		config: &CpuConfig,
	) -> Result<Box<dyn VcpuBackend<GuestRegisters>>, HypervisorError> {
		let nested_paging_pointer = self.paging.pointer()?;

		// Backend-selection point: pick the virtualization extension the host CPU
		// supports. The paging scheme chosen in `new` must match (both query the
		// same CPU, so they agree).
		Ok(
			if matches!(check_supported_cpu(), Ok(HypervisorExtension::Svm)) {
				Box::new(SvmCpu::new(
					nested_paging_pointer,
					self.apic_access_hpa,
					vcpu_id,
					config.entry_point,
					config.stack_pointer,
				)?)
			} else {
				Box::new(VmxCpu::new(
					nested_paging_pointer,
					self.apic_access_hpa,
					vcpu_id,
					config.entry_point,
					config.stack_pointer,
				)?)
			},
		)
	}
}
