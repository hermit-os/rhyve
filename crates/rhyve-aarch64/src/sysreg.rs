//! Emulation of system registers, whose accesses are trapped.

use core::arch::asm;

/// Encoding of a system register, as in the instruction (`op0:op1:CRn:CRm:op2`).
const fn encoding(op0: u64, op1: u64, crn: u64, crm: u64, op2: u64) -> u64 {
	(op0 << 14) | (op1 << 11) | (crn << 7) | (crm << 3) | op2
}

pub(crate) const ICC_SGI1R_EL1: u64 = encoding(3, 0, 12, 11, 5);

/// Decoded syndrome of a trapped `MSR` or `MRS`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Access {
	pub register: u64,
	pub rt: usize,
	pub is_read: bool,
}

impl From<u64> for Access {
	fn from(iss: u64) -> Self {
		Self {
			register: encoding(
				(iss >> 20) & 0x3,
				(iss >> 14) & 0x7,
				(iss >> 10) & 0xf,
				(iss >> 1) & 0xf,
				(iss >> 17) & 0x7,
			),
			rt: ((iss >> 5) & 0x1f) as usize,
			is_read: iss & 1 != 0,
		}
	}
}

macro_rules! read_id {
	($crm:literal, $op2:literal) => {{
		let value: u64;
		unsafe {
			asm!(
				concat!("mrs {}, S3_0_C0_C", $crm, "_", $op2),
				out(reg) value,
				options(nomem, nostack),
			);
		}
		value
	}};
}

/// Bits of the 4-bit field, which starts at `shift`.
const fn field(shift: u32) -> u64 {
	0xf << shift
}

/// Returns the value of an identification register for the guest, or `None` if
/// `register` is none of them.
///
/// Features, which would require additional state to be switched or traps to be
/// handled, are hidden: EL2, EL3, SVE, SME, pointer authentication, memory
/// tagging, the PMU and everything newer.
pub(crate) fn read_id_register(register: u64) -> Option<u64> {
	const FIRST: u64 = encoding(3, 0, 0, 1, 0);
	const LAST: u64 = encoding(3, 0, 0, 7, 7);

	const PFR0: u64 = encoding(3, 0, 0, 4, 0);
	const PFR1: u64 = encoding(3, 0, 0, 4, 1);
	const DFR0: u64 = encoding(3, 0, 0, 5, 0);
	const ISAR0: u64 = encoding(3, 0, 0, 6, 0);
	const ISAR1: u64 = encoding(3, 0, 0, 6, 1);
	const MMFR0: u64 = encoding(3, 0, 0, 7, 0);
	const MMFR1: u64 = encoding(3, 0, 0, 7, 1);
	const MMFR2: u64 = encoding(3, 0, 0, 7, 2);

	if !(FIRST..=LAST).contains(&register) {
		return None;
	}

	Some(match register {
		PFR0 => {
			const AARCH64_ONLY: u64 = 0x11;
			const GICV3: u64 = 1 << 24;
			// FP, AdvSIMD, DIT, CSV2 and CSV3
			let host = field(16) | field(20) | field(48) | field(56) | field(60);
			(read_id!(4, 0) & host) | GICV3 | AARCH64_ONLY
		}
		// BT and SSBS
		PFR1 => read_id!(4, 1) & (field(0) | field(4)),
		// Armv8 debug architecture, no PMU
		DFR0 => 0x6,
		ISAR0 => read_id!(6, 0),
		ISAR1 => {
			let pointer_authentication = field(4) | field(8) | field(24) | field(28);
			let xs_ls64 = field(56) | field(60);
			read_id!(6, 1) & !(pointer_authentication | xs_ls64)
		}
		MMFR0 => {
			const RANGE_36_BITS: u64 = 1;
			let value = read_id!(7, 0) & !(field(56) | field(60));
			(value & !field(0)) | (value & field(0)).min(RANGE_36_BITS)
		}
		MMFR1 => {
			// VMIDBits, VH, TWED, HCX and everything above
			read_id!(7, 1) & !(field(4) | field(8) | field(32) | !0 << 40)
		}
		MMFR2 => {
			// NV, FWB, EVT
			read_id!(7, 2) & !(field(24) | field(40) | field(56))
		}
		_ => 0,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decode_sgi() {
		// msr ICC_SGI1R_EL1, x3
		let iss = (3 << 20) | (5 << 17) | (12 << 10) | (3 << 5) | (11 << 1);
		let access = Access::from(iss);
		assert_eq!(access.register, ICC_SGI1R_EL1);
		assert_eq!(access.rt, 3);
		assert!(!access.is_read);
	}
}
