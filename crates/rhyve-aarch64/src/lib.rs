//! Hardware-virtualization backend for the rhyve hypervisor on AArch64.
//!
//! rhyve runs in EL1, as every Hermit application. The guest also runs in EL1,
//! but behind stage 2 translation ([`Stage2`]). The switch between them takes
//! place in EL2, which rhyve reaches by hypercalls:
//!
//! 1. The binary `rhyve-shim` of this crate boots in EL2, stays resident there
//!    and starts the Hermit loader.
//! 2. [`init`] replaces the exception vectors of the shim by the world switch of
//!    this crate (`switch.s`).
//! 3. [`El2Cpu`] runs a guest until the next exit and decodes its reason.

#![cfg_attr(not(test), no_std)]

#[macro_use]
extern crate log;
extern crate alloc;

mod boot;
mod context;
mod el2;
mod hvc;
mod stage2;
mod sysreg;
mod vcpu;
mod vgic;

pub use boot::{BOOT_INFO_OFFSET, KERNEL_OFFSET, RAM_START, init_guest_memory};
pub use context::GuestRegisters;
pub use el2::{init, is_available};
pub use stage2::Stage2;
pub use vcpu::{El2Cpu, timestamp, timestamp_frequency};
pub use vgic::{GICD_BASE, GICD_SIZE, GICR_BASE, GICR_SIZE};
