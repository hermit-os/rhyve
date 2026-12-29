//! Access to EL2.
//!
//! rhyve runs in EL1. `rhyve-shim` keeps EL2 reachable, so that [`init`] is able
//! to install the world switch of this crate there. The code in EL2 uses an
//! identity mapping, which covers only the regions rhyve needs.

use core::arch::asm;

use hermit_sync::{InterruptTicketMutex, without_interrupts};
use rhyve_core::error::HypervisorError;
use rhyve_core::virtual_to_physical;

use crate::context::{rhyve_el2_end, rhyve_el2_host_vectors, rhyve_el2_start};
use crate::hvc;

/// Attribute 0 is normal memory (write-back), attribute 1 is device memory.
pub(crate) const MAIR_EL2: u64 = 0x00ff;
/// MMU, data and instruction caches enabled, besides the RES1 bits.
pub(crate) const SCTLR_EL2: u64 = 0x30c5_0830 | (1 << 12) | (1 << 2) | 1;

const BLOCK_NORMAL: u64 = 1 | (1 << 6) | (3 << 8) | (1 << 10);
const BLOCK_DEVICE: u64 = 1 | (1 << 2) | (1 << 6) | (1 << 10) | (1 << 54);
const GIB: u64 = 1 << 30;

/// Maintenance interrupt of the GIC (PPI 9).
const MAINTENANCE_INTID: u64 = 25;
/// Interrupt of the EL2 physical timer (PPI 10).
const HYP_TIMER_INTID: u64 = 26;

/// Level 1 table, which maps up to 512 GiB.
#[repr(C, align(4096))]
struct Table([u64; 512]);

struct El2 {
	table: Table,
	enabled: bool,
}

static EL2: InterruptTicketMutex<El2> = InterruptTicketMutex::new(El2 {
	table: Table([0; 512]),
	enabled: false,
});

/// # Safety
///
/// Depends on the function `id`, see [`hvc`].
pub(crate) unsafe fn call(id: u64, arg1: u64, arg2: u64) -> u64 {
	let result;
	unsafe {
		asm!(
			"hvc #0",
			inlateout("x0") id => result,
			inlateout("x1") arg1 => _,
			inlateout("x2") arg2 => _,
			clobber_abi("C"),
		);
	}
	result
}

pub(crate) fn physical<T>(ptr: *const T) -> Result<u64, HypervisorError> {
	virtual_to_physical(ptr as u64).ok_or(HypervisorError::AllocationFailed)
}

/// Size of the physical addresses in the encoding of `TCR_EL2.PS`, limited to 48 bits.
pub(crate) fn physical_address_range() -> u64 {
	let mmfr0: u64;
	unsafe {
		asm!("mrs {}, id_aa64mmfr0_el1", out(reg) mmfr0, options(nomem, nostack));
	}
	(mmfr0 & 0xf).min(5)
}

/// Writes the data cache lines of the range back to memory and drops stale instructions.
pub(crate) fn sync_caches(start: *const u8, len: usize) {
	let ctr: u64;
	unsafe {
		asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack));
	}
	let line = 4usize << ((ctr >> 16) & 0xf);
	let end = start as usize + len;
	for addr in (start as usize & !(line - 1)..end).step_by(line) {
		unsafe {
			asm!("dc cvac, {}", in(reg) addr, options(nostack));
		}
	}
	unsafe {
		asm!("dsb ish", "ic ialluis", "dsb ish", "isb", options(nostack));
	}
}

impl El2 {
	fn map(&mut self, paddr: u64, flags: u64) -> Result<(), HypervisorError> {
		let entry = self
			.table
			.0
			.get_mut((paddr / GIB) as usize)
			.ok_or(HypervisorError::AllocationFailed)?;
		let descriptor = (paddr & !(GIB - 1)) | flags;
		if *entry == 0 {
			*entry = descriptor;
			sync_caches((entry as *const u64).cast(), 8);
		}
		if *entry == descriptor {
			Ok(())
		} else {
			Err(HypervisorError::VmUnsupported)
		}
	}

	fn enable(&mut self) -> Result<(), HypervisorError> {
		let start = &raw const rhyve_el2_start;
		let len = &raw const rhyve_el2_end as usize - start as usize;
		let vectors = physical(&raw const rhyve_el2_host_vectors)?;
		let table = physical(&raw const self.table)?;

		self.map(physical(start)?, BLOCK_NORMAL)?;
		sync_caches(start, len);
		sync_caches((&raw const self.table).cast(), size_of::<Table>());

		// 39-bit addresses, inner shareable write-back page walks with 4 KiB pages
		let tcr = (1 << 31)
			| (1 << 23)
			| (physical_address_range() << 16)
			| (3 << 12)
			| (1 << 10)
			| (1 << 8)
			| 25;
		unsafe {
			call(hvc::SET_VECTORS, vectors, 0);
			call(hvc::ENABLE_MMU, table, tcr);
		}
		self.enabled = true;

		Ok(())
	}
}

/// Checks if [`init`] is able to take over EL2.
pub fn is_available() -> bool {
	unsafe { call(hvc::PROBE, 0, 0) == hvc::MAGIC }
}

/// Installs the world switch in EL2 of the current core.
///
/// `gicr_base` is the physical address of the redistributors of the GICv3.
///
/// # Safety
///
/// `gicr_base` has to be valid and [`rhyve_core::set_host_memory`] must have been called.
pub unsafe fn init(gicr_base: u64) -> Result<(), HypervisorError> {
	if !is_available() {
		return Err(HypervisorError::VmUnsupported);
	}

	let mut el2 = EL2.lock();
	if el2.enabled {
		return Ok(());
	}
	el2.enable()?;
	el2.map(gicr_base, BLOCK_DEVICE)?;

	unsafe { enable_host_interrupts(gicr_base) }
}

/// Unmasks the interrupts, which return control from the guest to rhyve.
///
/// They are level-triggered and rhyve removes their cause while it leaves the
/// guest. Consequently, the host never has to handle them.
unsafe fn enable_host_interrupts(gicr_base: u64) -> Result<(), HypervisorError> {
	const GICR_TYPER: u64 = 0x8;
	const TYPER_LAST: u64 = 1 << 4;
	const TYPER_VLPIS: u64 = 1 << 1;
	const SGI_BASE: u64 = 0x1_0000;
	const GICR_ISENABLER0: u64 = SGI_BASE + 0x100;
	const GICR_IPRIORITYR: u64 = SGI_BASE + 0x400;

	let mpidr: u64;
	unsafe {
		asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nomem, nostack));
	}
	let affinity = (mpidr & 0xff_ffff) | ((mpidr >> 8) & 0xff00_0000);

	let mut frame = gicr_base;
	loop {
		let typer = unsafe { call(hvc::READ64, frame + GICR_TYPER, 0) };
		if typer >> 32 == affinity {
			break;
		}
		if typer & TYPER_LAST != 0 {
			return Err(HypervisorError::VmUnsupported);
		}
		frame += if typer & TYPER_VLPIS != 0 {
			0x4_0000
		} else {
			0x2_0000
		};
	}

	for intid in [MAINTENANCE_INTID, HYP_TIMER_INTID] {
		unsafe {
			call(hvc::WRITE8, frame + GICR_IPRIORITYR + intid, 0);
			call(hvc::WRITE32, frame + GICR_ISENABLER0, 1 << intid);
		}
	}

	Ok(())
}

/// Makes the page at `paddr` accessible for the code in EL2.
pub(crate) fn map_normal(paddr: u64) -> Result<(), HypervisorError> {
	EL2.lock().map(paddr, BLOCK_NORMAL)?;
	unsafe {
		asm!("dsb ishst", "isb", options(nostack));
	}
	Ok(())
}

/// Drops all cached translations of the virtual machine.
pub(crate) fn flush_vm(vttbr: u64) {
	without_interrupts(|| unsafe { call(hvc::FLUSH_VM, vttbr, 0) });
}
