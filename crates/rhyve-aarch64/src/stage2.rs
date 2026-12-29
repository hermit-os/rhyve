//! Stage 2 translation: maps the guest-physical (intermediate physical) address
//! space to host-physical memory.
//!
//! The guest buffer is not guaranteed to be physically contiguous. 2 MiB blocks
//! are used where it is, and 4 KiB pages otherwise.

use alloc::alloc::{Layout, alloc_zeroed};
use alloc::boxed::Box;
use alloc::vec::Vec;

use hermit_sync::InterruptTicketMutex;
use rhyve_core::error::HypervisorError;

use crate::el2::{self, physical};

const PAGE_SIZE: usize = 0x1000;
const BLOCK_SIZE: usize = 0x20_0000;
const ENTRY_COUNT: usize = 512;

/// Highest guest-physical address, which the tables are able to map. It has to
/// be covered by the physical address range reported to the guest.
const ADDRESS_SPACE_END: u64 = 1 << 36;

const VALID: u64 = 1;
const TABLE_OR_PAGE: u64 = 1 << 1;
/// Normal write-back memory, readable, writable, inner shareable and accessed.
const RAM: u64 = VALID | (0xf << 2) | (3 << 6) | (3 << 8) | (1 << 10);

#[repr(C, align(4096))]
struct Table([u64; ENTRY_COUNT]);

fn alloc_table() -> Result<Box<Table>, HypervisorError> {
	let ptr = unsafe { alloc_zeroed(Layout::new::<Table>()) }.cast::<Table>();
	if ptr.is_null() {
		return Err(HypervisorError::AllocationFailed);
	}
	// SAFETY: `ptr` is a zeroed allocation with the layout of `Table`.
	Ok(unsafe { Box::from_raw(ptr) })
}

/// Virtual machine identifiers in use. 0 belongs to the host.
static VMIDS: InterruptTicketMutex<[u64; 4]> = InterruptTicketMutex::new([1, 0, 0, 0]);

struct Vmid(u8);

impl Vmid {
	fn new() -> Result<Self, HypervisorError> {
		for (i, word) in VMIDS.lock().iter_mut().enumerate() {
			let bit = word.trailing_ones();
			if bit < u64::BITS {
				*word |= 1 << bit;
				return Ok(Self((i as u32 * u64::BITS + bit) as u8));
			}
		}
		Err(HypervisorError::AllocationFailed)
	}
}

impl Drop for Vmid {
	fn drop(&mut self) {
		VMIDS.lock()[usize::from(self.0) / 64] &= !(1 << (self.0 % 64));
	}
}

/// Stage 2 tables of a virtual machine.
pub struct Stage2 {
	root: Box<Table>,
	/// Lower-level tables. The hardware references them by their physical address.
	_tables: Vec<Box<Table>>,
	vmid: Vmid,
}

impl Stage2 {
	/// Maps `size` bytes of guest-physical memory at `guest_start` to the
	/// buffer at `host_base`.
	///
	/// # Safety
	///
	/// The buffer has to outlive the virtual machine.
	pub unsafe fn new(
		guest_start: u64,
		host_base: *const u8,
		size: usize,
	) -> Result<Self, HypervisorError> {
		assert!((guest_start as usize).is_multiple_of(BLOCK_SIZE));
		assert!((host_base as usize).is_multiple_of(BLOCK_SIZE));
		assert!(size.is_multiple_of(BLOCK_SIZE));

		if guest_start + size as u64 > ADDRESS_SPACE_END {
			return Err(HypervisorError::AllocationFailed);
		}

		let mut root = alloc_table()?;
		let mut tables = Vec::new();

		let guest_end = guest_start + size as u64;
		for (l1_index, root_entry) in root.0.iter_mut().enumerate() {
			let gib_start = (l1_index as u64) << 30;
			if gib_start >= guest_end || gib_start + (1 << 30) <= guest_start {
				continue;
			}

			let mut level2 = alloc_table()?;
			for (l2_index, entry) in level2.0.iter_mut().enumerate() {
				let ipa = gib_start | ((l2_index as u64) << 21);
				if ipa < guest_start || ipa >= guest_end {
					continue;
				}
				let host = host_base.wrapping_add((ipa - guest_start) as usize);
				*entry = Self::map_2mib(host, &mut tables)?;
			}
			*root_entry = physical(&raw const *level2)? | TABLE_OR_PAGE | VALID;
			tables.push(level2);
		}

		let stage2 = Self {
			root,
			_tables: tables,
			vmid: Vmid::new()?,
		};
		el2::flush_vm(stage2.vttbr()?);

		Ok(stage2)
	}

	/// Returns the level 2 descriptor for the 2 MiB of host memory at `host`.
	fn map_2mib(host: *const u8, tables: &mut Vec<Box<Table>>) -> Result<u64, HypervisorError> {
		let mut level3 = alloc_table()?;
		for (i, entry) in level3.0.iter_mut().enumerate() {
			*entry = physical(host.wrapping_add(i * PAGE_SIZE))? | RAM | TABLE_OR_PAGE;
		}

		let first = level3.0[0];
		let is_block = (first & !0xfff).is_multiple_of(BLOCK_SIZE as u64)
			&& (0u64..)
				.zip(&level3.0)
				.all(|(i, entry)| *entry == first + i * PAGE_SIZE as u64);
		if is_block {
			return Ok(first & !TABLE_OR_PAGE);
		}

		let descriptor = physical(&raw const *level3)? | TABLE_OR_PAGE | VALID;
		tables.push(level3);
		Ok(descriptor)
	}

	/// Value of `VTTBR_EL2`: the address of the root table and the VMID.
	pub fn vttbr(&self) -> Result<u64, HypervisorError> {
		Ok(physical(&raw const *self.root)? | (u64::from(self.vmid.0) << 48))
	}
}

/// Value of `VTCR_EL2`: 36-bit guest-physical addresses, which are translated by
/// a walk starting at level 1.
pub(crate) fn vtcr() -> u64 {
	const T0SZ: u64 = 64 - ADDRESS_SPACE_END.ilog2() as u64;
	const START_AT_LEVEL1: u64 = 1 << 6;
	const WALK_WRITE_BACK: u64 = (1 << 8) | (1 << 10);
	const WALK_INNER_SHAREABLE: u64 = 3 << 12;

	(1 << 31)
		| (el2::physical_address_range() << 16)
		| WALK_INNER_SHAREABLE
		| WALK_WRITE_BACK
		| START_AT_LEVEL1
		| T0SZ
}
