//! Boots in EL2 ahead of the Hermit loader and stays resident there.
//!
//! The Hermit loader drops to EL1 and leaves nothing behind, which could be
//! called to get back to EL2. The shim initializes EL2, installs exception
//! vectors that let rhyve replace them later, and starts the loader.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
#[path = "../hvc.rs"]
#[allow(dead_code)]
mod hvc;

#[cfg(not(target_os = "none"))]
fn main() {
	panic!("rhyve-shim has to be built for aarch64-unknown-none-softfloat");
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
	loop {}
}

/// Load address of the Hermit loader, which starts with its ELF header.
#[cfg(target_os = "none")]
const LOADER_BASE: u32 = 0x4040_0000;

#[cfg(target_os = "none")]
core::arch::global_asm!(
	include_str!("shim.s"),
	LOADER_BASE = const LOADER_BASE,
	PROBE = const hvc::PROBE,
	SET_VECTORS = const hvc::SET_VECTORS,
	MAGIC = const hvc::MAGIC,
);
