//! Interrupt controller of the guest.
//!
//! The guest accesses the CPU interface of the GICv3 (`ICC_*_EL1`) without exits
//! through the virtualization support of the hardware. The distributor and the
//! redistributor are emulated here. Only private interrupts (SGIs and PPIs) of a
//! single vCPU are supported, because the guest does not have any device, which
//! raises a shared interrupt.

use crate::context::Hyp;

/// Guest-physical address and size of the distributor.
pub const GICD_BASE: u64 = 0x0800_0000;
pub const GICD_SIZE: u64 = 0x1_0000;
/// Guest-physical address and size of the redistributor.
pub const GICR_BASE: u64 = 0x080a_0000;
pub const GICR_SIZE: u64 = 0x2_0000;

/// Interrupt of the virtual timer (PPI 11).
pub const TIMER_INTID: u32 = 27;

mod gicd {
	pub const CTLR: u64 = 0x0;
	pub const PIDR2: u64 = 0xffe8;

	pub const CTLR_ENABLE_MASK: u64 = 0b11;
	/// Affinity routing is always enabled
	pub const CTLR_ARE: u64 = 1 << 4;
	/// There is only a single security state
	pub const CTLR_DS: u64 = 1 << 6;
}

mod gicr {
	pub const TYPER: u64 = 0x8;
	pub const TYPER_HIGH: u64 = 0xc;
	pub const WAKER: u64 = 0x14;
	pub const PIDR2: u64 = 0xffe8;

	pub const IGROUPR0: u64 = 0x1_0080;
	pub const ISENABLER0: u64 = 0x1_0100;
	pub const ICENABLER0: u64 = 0x1_0180;
	pub const ISPENDR0: u64 = 0x1_0200;
	pub const ICPENDR0: u64 = 0x1_0280;
	pub const IPRIORITYR: u64 = 0x1_0400;
	pub const IPRIORITYR_END: u64 = 0x1_0420;
	pub const ICFGR1: u64 = 0x1_0c04;

	pub const TYPER_LAST: u64 = 1 << 4;
	pub const WAKER_PROCESSOR_SLEEP: u64 = 1 << 1;
	pub const WAKER_CHILDREN_ASLEEP: u64 = 1 << 2;
}

/// GICv3
const PIDR2_ARCH_REV: u64 = 0x3 << 4;

const LR_PENDING: u64 = 1 << 62;
const LR_ACTIVE: u64 = 1 << 63;
const LR_GROUP1: u64 = 1 << 60;
const LR_PRIORITY_SHIFT: u32 = 48;
/// Raises a maintenance interrupt, when the guest finishes the interrupt.
const LR_EOI: u64 = 1 << 41;

pub(crate) struct Vgic {
	ctlr: u64,
	waker: u64,
	group: u32,
	enabled: u32,
	/// Pending edge-triggered interrupts, which are not in a list register yet.
	pending: u32,
	/// Interrupts whose level-sensitive line is asserted.
	line: u32,
	config: u32,
	priority: [u8; 32],
}

impl Vgic {
	pub fn new() -> Self {
		Self {
			ctlr: 0,
			waker: gicr::WAKER_PROCESSOR_SLEEP | gicr::WAKER_CHILDREN_ASLEEP,
			group: 0,
			enabled: 0,
			pending: 0,
			line: 0,
			config: 0,
			priority: [0; 32],
		}
	}

	/// Returns true, if `addr` belongs to the interrupt controller.
	pub fn contains(addr: u64) -> bool {
		(GICD_BASE..GICD_BASE + GICD_SIZE).contains(&addr)
			|| (GICR_BASE..GICR_BASE + GICR_SIZE).contains(&addr)
	}

	pub fn read(&self, addr: u64, size: u64) -> u64 {
		if addr < GICR_BASE {
			return match addr - GICD_BASE {
				gicd::CTLR => self.ctlr | gicd::CTLR_ARE | gicd::CTLR_DS,
				gicd::PIDR2 => PIDR2_ARCH_REV,
				_ => 0,
			};
		}

		match addr - GICR_BASE {
			gicr::TYPER => gicr::TYPER_LAST,
			gicr::TYPER_HIGH => 0,
			gicr::WAKER => self.waker,
			gicr::PIDR2 => PIDR2_ARCH_REV,
			gicr::IGROUPR0 => self.group.into(),
			gicr::ISENABLER0 | gicr::ICENABLER0 => self.enabled.into(),
			gicr::ISPENDR0 | gicr::ICPENDR0 => (self.pending | self.line).into(),
			offset @ gicr::IPRIORITYR..gicr::IPRIORITYR_END => {
				let first = (offset - gicr::IPRIORITYR) as usize;
				self.priority[first..]
					.iter()
					.take(size as usize)
					.rev()
					.fold(0, |value, priority| (value << 8) | u64::from(*priority))
			}
			gicr::ICFGR1 => self.config.into(),
			_ => 0,
		}
	}

	pub fn write(&mut self, addr: u64, size: u64, value: u64) {
		if addr < GICR_BASE {
			if addr - GICD_BASE == gicd::CTLR {
				self.ctlr = value & gicd::CTLR_ENABLE_MASK;
			}
			return;
		}

		let bits = value as u32;
		match addr - GICR_BASE {
			gicr::WAKER => {
				self.waker = if value & gicr::WAKER_PROCESSOR_SLEEP != 0 {
					gicr::WAKER_PROCESSOR_SLEEP | gicr::WAKER_CHILDREN_ASLEEP
				} else {
					0
				};
			}
			gicr::IGROUPR0 => self.group = bits,
			gicr::ISENABLER0 => self.enabled |= bits,
			gicr::ICENABLER0 => self.enabled &= !bits,
			gicr::ISPENDR0 => self.pending |= bits,
			gicr::ICPENDR0 => self.pending &= !bits,
			offset @ gicr::IPRIORITYR..gicr::IPRIORITYR_END => {
				let first = (offset - gicr::IPRIORITYR) as usize;
				let bytes = value.to_le_bytes();
				for (priority, byte) in self.priority[first..]
					.iter_mut()
					.zip(&bytes[..size as usize])
				{
					*priority = *byte;
				}
			}
			gicr::ICFGR1 => self.config = bits,
			_ => {}
		}
	}

	/// Handles a write to `ICC_SGI1R_EL1`.
	pub fn send_sgi(&mut self, value: u64) {
		const ALL_BUT_SELF: u64 = 1 << 40;
		/// Aff3, Aff2, Aff1 and the range selector
		const AFFINITY: u64 = (0xffff << 44) | (0xff << 32) | (0xff << 16);

		if value & (ALL_BUT_SELF | AFFINITY) == 0 && value & 1 != 0 {
			self.pending |= 1 << ((value >> 24) & 0xf);
		}
	}

	/// Sets the state of a level-sensitive line.
	pub fn set_line(&mut self, intid: u32, asserted: bool) {
		self.line = (self.line & !(1 << intid)) | (u32::from(asserted) << intid);
	}

	/// Hands the pending interrupts over to the list registers.
	pub fn flush(&mut self, hyp: &mut Hyp) {
		let mut listed = 0u32;
		for lr in &mut hyp.lr {
			if *lr & (LR_PENDING | LR_ACTIVE) == 0 {
				*lr = 0;
				continue;
			}

			let mask = 1u32 << (*lr as u32);
			if *lr & LR_EOI != 0 && *lr & LR_ACTIVE == 0 && self.line & mask == 0 {
				// The line was deasserted before the guest took the interrupt
				*lr = 0;
				continue;
			}
			if self.pending & self.enabled & mask != 0 {
				*lr |= LR_PENDING;
				self.pending &= !mask;
			}
			listed |= mask;
		}

		if self.ctlr == 0 {
			return;
		}

		let mut candidates = (self.pending | self.line) & self.enabled & self.group & !listed;
		for lr in hyp.lr.iter_mut().filter(|lr| **lr == 0) {
			let Some(intid) = (0..32u32)
				.filter(|intid| candidates & (1 << intid) != 0)
				.min_by_key(|intid| self.priority[*intid as usize])
			else {
				break;
			};

			let mask = 1u32 << intid;
			candidates &= !mask;
			*lr = LR_PENDING
				| LR_GROUP1
				| (u64::from(self.priority[intid as usize]) << LR_PRIORITY_SHIFT)
				| u64::from(intid);
			if self.line & mask != 0 {
				*lr |= LR_EOI;
			}
			self.pending &= !mask;
		}
	}

	/// Returns true, if an interrupt would wake up the guest.
	pub fn has_pending(&self, hyp: &Hyp) -> bool {
		hyp.lr.iter().any(|lr| lr & LR_PENDING != 0)
			|| (self.ctlr != 0 && (self.pending | self.line) & self.enabled & self.group != 0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::context::LIST_REGISTERS;

	fn enabled_vgic() -> Vgic {
		let mut vgic = Vgic::new();
		vgic.write(GICD_BASE + gicd::CTLR, 4, 0b10);
		vgic.write(GICR_BASE + gicr::IGROUPR0, 4, 0xffff_ffff);
		vgic.write(GICR_BASE + gicr::ISENABLER0, 4, (1 << TIMER_INTID) | 0b11);
		vgic
	}

	#[test]
	fn waker() {
		let mut vgic = Vgic::new();
		assert_eq!(vgic.read(GICR_BASE + gicr::WAKER, 4), 0b110);
		vgic.write(GICR_BASE + gicr::WAKER, 4, 0);
		assert_eq!(vgic.read(GICR_BASE + gicr::WAKER, 4), 0);
	}

	#[test]
	fn priorities_are_byte_accessible() {
		let mut vgic = Vgic::new();
		vgic.write(GICR_BASE + gicr::IPRIORITYR + 4, 4, 0x4433_2211);
		assert_eq!(vgic.read(GICR_BASE + gicr::IPRIORITYR + 6, 1), 0x33);
		vgic.write(GICR_BASE + gicr::IPRIORITYR + 5, 1, 0xaa);
		assert_eq!(vgic.read(GICR_BASE + gicr::IPRIORITYR + 4, 4), 0x4433_aa11);
	}

	#[test]
	fn line_is_injected_once() {
		let mut vgic = enabled_vgic();
		let mut hyp = Hyp::default();

		vgic.set_line(TIMER_INTID, true);
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr[0] & 0xffff_ffff, u64::from(TIMER_INTID));
		assert_ne!(hyp.lr[0] & LR_PENDING, 0);

		// The guest handles the interrupt, while the line is still asserted
		hyp.lr[0] = (hyp.lr[0] & !LR_PENDING) | LR_ACTIVE;
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr[0] & LR_PENDING, 0);
		assert_eq!(hyp.lr[1], 0);

		// The guest finished without clearing the cause
		hyp.lr[0] &= !LR_ACTIVE;
		vgic.flush(&mut hyp);
		assert_ne!(hyp.lr[0] & LR_PENDING, 0);
	}

	#[test]
	fn deasserted_line_is_retracted() {
		let mut vgic = enabled_vgic();
		let mut hyp = Hyp::default();

		vgic.set_line(TIMER_INTID, true);
		vgic.flush(&mut hyp);
		vgic.set_line(TIMER_INTID, false);
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr, [0; LIST_REGISTERS]);
		assert!(!vgic.has_pending(&hyp));
	}

	#[test]
	fn active_sgi_becomes_pending_again() {
		let mut vgic = enabled_vgic();
		let mut hyp = Hyp::default();

		vgic.send_sgi((1 << 24) | 1);
		vgic.flush(&mut hyp);
		hyp.lr[0] = (hyp.lr[0] & !LR_PENDING) | LR_ACTIVE;
		vgic.send_sgi((1 << 24) | 1);
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr[0] >> 62, 0b11);
		assert_eq!(hyp.lr[1], 0);
	}

	#[test]
	fn sgi_for_another_core_is_ignored() {
		let mut vgic = enabled_vgic();
		vgic.send_sgi((1 << 24) | 0b10);
		vgic.send_sgi((1 << 40) | (1 << 24) | 1);
		assert_eq!(vgic.pending, 0);
	}

	#[test]
	fn disabled_interrupt_stays_pending() {
		let mut vgic = enabled_vgic();
		let mut hyp = Hyp::default();

		vgic.write(GICR_BASE + gicr::ICENABLER0, 4, 0b10);
		vgic.send_sgi((1 << 24) | 1);
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr, [0; LIST_REGISTERS]);

		vgic.write(GICR_BASE + gicr::ISENABLER0, 4, 0b10);
		assert!(vgic.has_pending(&hyp));
		vgic.flush(&mut hyp);
		assert_eq!(hyp.lr[0] & 0xffff_ffff, 1);
	}
}
