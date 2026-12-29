//! Interface between EL1 and the code in EL2.
//!
//! The function identifier is passed in `x0`. Calls with an unknown identifier
//! (e.g. PSCI) are forwarded to the firmware.

/// Returns [`MAGIC`].
pub const PROBE: u64 = 0xc600_ff00;
/// Sets `VBAR_EL2` to the physical address `x1`.
pub const SET_VECTORS: u64 = 0xc600_ff01;
/// Enables the EL2 MMU. `x1` is `TTBR0_EL2`, `x2` is `TCR_EL2`.
pub const ENABLE_MMU: u64 = 0xc600_ff02;
/// Reads 64 bits from the physical address `x1`.
pub const READ64: u64 = 0xc600_ff03;
/// Writes the 32-bit value `x2` to the physical address `x1`.
pub const WRITE32: u64 = 0xc600_ff04;
/// Writes the 8-bit value `x2` to the physical address `x1`.
pub const WRITE8: u64 = 0xc600_ff05;
/// Drops all translations of the virtual machine with the `VTTBR_EL2` `x1`.
pub const FLUSH_VM: u64 = 0xc600_ff06;
/// Runs the vCPU with the context at the physical address `x1` until its next exit.
pub const RUN: u64 = 0xc600_ff07;

/// Reply to [`PROBE`].
pub const MAGIC: u64 = 0x6568_7679_6872;
