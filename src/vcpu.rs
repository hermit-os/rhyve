use alloc::boxed::Box;
use alloc::sync::Arc;
use core::mem::offset_of;
use core::ops::ControlFlow;
use core::time::Duration;

use hermit_sync::SpinMutex;
use rhyve_core::error::HypervisorError;
use rhyve_core::memory::GuestMemory;
use rhyve_core::{ExitReason, VcpuBackend};
use uhyve_interface::v2::HypercallAddress;
use uhyve_interface::v2::parameters::*;

use crate::arch::{self, GuestRegisters};
use crate::uart::Uart;
use crate::vm::VmId;

pub type VCpuId = usize;

/// I/O ports (besides the uhyve `Exit` hypercall) whose write ends the run.
/// `0xf4` is the `isa-debug-exit` port; `0x540` is the uhyve v1 exit port.
#[cfg(target_arch = "x86_64")]
const EXIT_PORTS: [u16; 2] = [0xf4, 0x540];

/// Initial configuration of a virtual CPU.
///
/// Describes the architectural state a [`Cpu`] starts executing with. The
/// guest-physical address space is described once at the VM level.
#[derive(Debug, Clone, Copy)]
pub struct CpuConfig {
	/// Initial instruction pointer (the guest entry point).
	pub entry_point: u64,
	/// Initial stack pointer.
	pub stack_pointer: u64,
}

/// A virtual CPU belonging to a virtual machine.
///
/// `Cpu` is the architecture-independent handle that implements [`VCpu`]. The
/// actual virtualization work is delegated to a [`VcpuBackend`] held behind a
/// trait object, so the backend can be swapped without touching `Cpu` or
/// [`Vm`](crate::vm::Vm).
pub struct Cpu {
	/// Id of the virtual machine this vCPU belongs to.
	vm_id: VmId,
	/// Id of this vCPU within its virtual machine.
	id: VCpuId,
	/// Emulated serial port (16550 UART).
	uart: Arc<SpinMutex<Uart>>,
	/// RAM of the guest, which hypercalls refer to
	mem: GuestMemory,
	/// The virtualization backend driving this vCPU.
	backend: Box<dyn VcpuBackend<GuestRegisters>>,
}

pub trait VCpu: Sized {
	type VCpuExitReasons;

	// Create new Intialization instance
	fn new(
		vm_id: VmId,
		vcpu_id: VCpuId,
		uart: Arc<SpinMutex<Uart>>,
		mem: GuestMemory,
		backend: Box<dyn VcpuBackend<GuestRegisters>>,
	) -> Self;

	/// Executes the VM, running in a loop until a VM-exit occurs.
	///
	/// Launches or resumes the VM based on its current state, handling VM-exits as they occur.
	/// Updates the VM's state based on VM-exit reasons and captures the guest register state post-exit.
	///
	/// # Returns
	///
	/// Returns `Ok(ExitReason)` indicating the reason for the VM-exit, or an `Err(HypervisorError)`
	/// if the VM fails to launch or an unknown exit reason is encountered.
	fn run(&mut self) -> Result<Self::VCpuExitReasons, HypervisorError>;
}

impl VCpu for Cpu {
	type VCpuExitReasons = ();

	/// Creates a virtual CPU, which is driven by `backend`.
	fn new(
		vm_id: VmId,
		vcpu_id: VCpuId,
		uart: Arc<SpinMutex<Uart>>,
		mem: GuestMemory,
		backend: Box<dyn VcpuBackend<GuestRegisters>>,
	) -> Self {
		Self {
			vm_id,
			id: vcpu_id,
			uart,
			mem,
			backend,
		}
	}

	fn run(&mut self) -> Result<(), HypervisorError> {
		loop {
			let reason = self.backend.run()?;

			match reason {
				#[cfg(target_arch = "x86_64")]
				ExitReason::IoInstruction(q) => {
					let is_in = (q >> 3) & 1 != 0; // Bit 3: 0 = OUT, 1 = IN
					let port = (q >> 16) as u16; // Bits 16–31: port number

					// A write to an exit port is the guest requesting shutdown; end
					// the run cleanly so the caller's output stream closes.
					if !is_in && EXIT_PORTS.contains(&port) {
						return Ok(());
					}

					if !is_in && let Ok(hypercall) = HypercallAddress::try_from(port as u64) {
						// uhyve passes the hypercall argument (a scalar value or the
						// guest-physical address of a parameter struct) in RDI; the
						// `out dx, eax` only carries a fixed magic in EAX.
						if self.hypercall(hypercall, self.registers().rdi)?.is_break() {
							return Ok(());
						}
						continue;
					}

					// Only the guest's serial port is emulated; other I/O is swallowed.
					let rax = self.registers().rax;
					if is_in {
						let value = self.read_serial(port.into());
						self.registers_mut().rax = (rax & !0xff) | u64::from(value);
					} else {
						self.write_serial(port.into(), rax as u8);
					}
				}
				#[cfg(target_arch = "aarch64")]
				ExitReason::MmioWrite { address, value } => {
					if let Ok(hypercall) = HypercallAddress::try_from(address) {
						if self.hypercall(hypercall, value)?.is_break() {
							return Ok(());
						}
						continue;
					}
					self.write_serial(address, value as u8);
				}
				#[cfg(target_arch = "aarch64")]
				ExitReason::MmioRead { address, register } => {
					let value = self.read_serial(address);
					// Register 31 is the zero register
					if let Some(register) = self.registers_mut().x.get_mut(register) {
						*register = value.into();
					}
				}
				ExitReason::Halt { deadline } => {
					halt(deadline);
					continue;
				}
				ExitReason::Shutdown => {
					return Ok(());
				}
				_ => {}
			}

			std::thread::yield_now();
		}
	}
}

/// Blocks the thread of a halted vCPU until [`arch::timestamp`] reaches `deadline`
/// or the thread is unparked.
fn halt(deadline: Option<u64>) {
	let Some(deadline) = deadline else {
		std::thread::park();
		return;
	};

	let ticks = deadline.saturating_sub(arch::timestamp());
	std::thread::park_timeout(Duration::from_micros(
		ticks.div_ceil(arch::timestamp_ticks_per_us()),
	));
}

#[allow(dead_code)]
impl Cpu {
	/// Returns the id of the virtual machine this vCPU belongs to.
	pub fn vm_id(&self) -> VmId {
		self.vm_id
	}

	/// Returns the id of this vCPU within its virtual machine.
	pub fn id(&self) -> VCpuId {
		self.id
	}

	/// Returns the guest register state captured at the last VM-exit.
	pub fn registers(&self) -> &GuestRegisters {
		self.backend.guest_registers()
	}

	/// Returns the guest register state captured at the last VM-exit.
	pub fn registers_mut(&mut self) -> &mut GuestRegisters {
		self.backend.guest_registers_mut()
	}

	/// Handles a call of the uhyve hypercall interface
	/// (<https://github.com/hermit-os/uhyve>) and breaks, if the guest exits.
	///
	/// `data` is either a scalar (exit code / byte) or the guest-physical address
	/// of a parameter struct in guest RAM. An address outside of the RAM ends the
	/// run with an error.
	fn hypercall(
		&mut self,
		hypercall: HypercallAddress,
		data: u64,
	) -> Result<ControlFlow<()>, HypervisorError> {
		/// Writes a single field of the parameters back to the guest.
		macro_rules! set_field {
			($params:ty, $field:ident, $value:expr) => {{
				// Ties the type of the value to the type of the field
				fn typed<T>(_field: fn($params) -> T, value: T) -> T {
					value
				}
				let addr = data.wrapping_add(offset_of!($params, $field) as u64);
				self.mem.write(addr, typed(|p| p.$field, $value))?;
			}};
		}

		match hypercall {
			HypercallAddress::Exit => return Ok(ControlFlow::Break(())),
			HypercallAddress::SerialWriteByte => {
				self.uart.lock().write_buffer(alloc::vec![data as u8]);
			}
			HypercallAddress::SerialWriteBuffer => {
				// SAFETY: The struct consists of integers.
				let p = unsafe { self.mem.read::<SerialWriteBufferParams>(data)? };
				let buf = self.mem.read_bytes(p.buf.as_u64(), p.len)?;
				self.uart.lock().write_buffer(buf);
			}
			HypercallAddress::FileWrite => {
				// SAFETY: The struct consists of integers.
				let p = unsafe { self.mem.read::<WriteParams>(data)? };
				let ret = if p.fd == 1 || p.fd == 2 {
					// stdout / stderr → console and the output stream.
					let buf = self.mem.read_bytes(p.buf.as_u64(), p.len)?;
					self.uart.lock().write_buffer(buf);
					p.len as i64
				} else {
					-1 // host file I/O is not supported
				};
				set_field!(WriteParams, ret, ret);
			}
			// Host file I/O is not implemented; report an error so the
			// guest fails gracefully instead of hanging.
			HypercallAddress::FileRead => {
				set_field!(ReadParams, ret, -1);
			}
			HypercallAddress::FileOpen => {
				set_field!(OpenParams, ret, -1);
			}
			HypercallAddress::FileClose => {
				set_field!(CloseParams, ret, -1);
			}
			HypercallAddress::FileLseek => {
				set_field!(LseekParams, offset, -1);
			}
			HypercallAddress::FileUnlink => {
				set_field!(UnlinkParams, ret, -1);
			}
			// No console input and no shared memory.
			_ => {}
		}

		Ok(ControlFlow::Continue(()))
	}

	/// Returns the register of the serial port at `address`, or 0 for any other
	/// address.
	fn read_serial(&self, address: u64) -> u8 {
		serial_register(address).map_or(0, |offset| self.uart.lock().read(offset))
	}

	/// Writes to the register of the serial port at `address` and ignores any
	/// other address.
	fn write_serial(&self, address: u64, value: u8) {
		if let Some(offset) = serial_register(address) {
			let _ = self.uart.lock().write(offset, value);
		}
	}
}

/// Returns the register offset, if `address` belongs to the serial port, which
/// has 8 consecutive registers.
fn serial_register(address: u64) -> Option<u16> {
	let offset = address.checked_sub(arch::SERIAL_BASE)?;
	(offset < 8).then_some(offset as u16)
}
