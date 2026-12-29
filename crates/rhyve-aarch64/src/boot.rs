//! Boot environment of the guest.

use core::mem::MaybeUninit;
use core::ops::Range;

use crate::el2::sync_caches;

/// Guest-physical start address of the RAM.
pub const RAM_START: u64 = 0x4000_0000;
/// Offset of the boot information in the guest memory.
pub const BOOT_INFO_OFFSET: u64 = 0x9000;
/// Offset of the page tables in the guest memory. The kernel is loaded behind them.
const PAGE_TABLES_OFFSET: u64 = 0x10_0000;
/// Offset of the kernel in the guest memory.
pub const KERNEL_OFFSET: u64 = 0x20_0000;

/// Guest-physical address of the root page table.
pub(crate) const BOOT_ROOT_TABLE: u64 = RAM_START + PAGE_TABLES_OFFSET;

const PAGE_SIZE: u64 = 0x1000;
const ENTRIES: u64 = 512;
/// Page, which contains the addresses of the uhyve hypercalls.
const HYPERCALL_PAGE: u64 = 0x1000;

const VALID: u64 = 1;
const TABLE_OR_PAGE: u64 = 1 << 1;
const INNER_SHAREABLE: u64 = 3 << 8;
const ACCESSED: u64 = 1 << 10;
/// Attribute 4 of [`BOOT_MAIR`].
const NORMAL: u64 = (4 << 2) | INNER_SHAREABLE | ACCESSED | TABLE_OR_PAGE | VALID;
const DEVICE: u64 = ACCESSED | TABLE_OR_PAGE | VALID;

/// Memory attributes of the Hermit loader, which the kernel relies on: device
/// (nGnRnE, nGnRE, GRE), non-cacheable and write-back.
pub(crate) const BOOT_MAIR: u64 = 0xff_440c_0400;
/// 48-bit virtual addresses, 4 KiB pages, write-back page walks and 36-bit
/// physical addresses.
pub(crate) const BOOT_TCR: u64 = {
	const REGION: u64 = (3 << 12) | (1 << 10) | (1 << 8) | 16;
	(1 << 32) | (2 << 30) | (REGION << 16) | REGION
};
/// MMU and caches enabled, `WFI`, `WFE`, `DC ZVA` and the cache maintenance are
/// not trapped.
pub(crate) const BOOT_SCTLR: u64 = (1 << 26)
	| (1 << 18)
	| (1 << 16)
	| (1 << 15)
	| (1 << 14)
	| (1 << 12)
	| (1 << 4)
	| (1 << 3)
	| (1 << 2)
	| 1;

/// Creates the page tables, which the guest boots with, and makes the loaded
/// kernel visible to its instruction fetches.
///
/// The RAM up to the end of the kernel is identity-mapped with 4 KiB pages, because
/// the kernel remaps parts of it and does not split larger blocks. The last entry
/// of the root table refers to the table itself, as the kernel expects it.
///
/// `kernel` is the range of the loaded kernel in `guest_slice`.
pub fn init_guest_memory(guest_slice: &mut [MaybeUninit<u8>], kernel: Range<usize>) {
	let level3_tables = (kernel.end as u64).div_ceil(ENTRIES * PAGE_SIZE);
	assert!(
		PAGE_TABLES_OFFSET + (5 + level3_tables) * PAGE_SIZE <= KERNEL_OFFSET,
		"kernel image is too large"
	);

	let mut write = |table: u64, index: u64, value: u64| {
		let offset = (PAGE_TABLES_OFFSET + table * PAGE_SIZE + index * 8) as usize;
		guest_slice[offset..offset + 8].write_copy_of_slice(&value.to_le_bytes());
	};
	let table = |index: u64| (BOOT_ROOT_TABLE + index * PAGE_SIZE) | NORMAL;

	write(0, 0, table(1));
	write(0, ENTRIES - 1, table(0));
	write(1, 0, table(2));
	write(1, RAM_START >> 30, table(4));
	write(2, 0, table(3));
	write(3, HYPERCALL_PAGE / PAGE_SIZE, HYPERCALL_PAGE | DEVICE);
	for i in 0..level3_tables {
		write(4, i, table(5 + i));
		for j in 0..ENTRIES {
			let paddr = RAM_START + (i * ENTRIES + j) * PAGE_SIZE;
			write(5 + i, j, paddr | NORMAL);
		}
	}

	let kernel = &guest_slice[kernel];
	sync_caches(kernel.as_ptr().cast(), kernel.len());
}
