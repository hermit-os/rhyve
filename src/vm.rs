use alloc::sync::Arc;
use alloc::vec::Vec;

use hermit_sync::SpinMutex;
use rhyve_core::error::*;
use tokio::sync::mpsc::UnboundedSender;

use crate::arch::GuestAddressSpace;
use crate::uart::Uart;
use crate::vcpu::{Cpu, CpuConfig, VCpu};

pub type VmId = usize;

/// Configuration describing a virtual machine's guest memory.
#[derive(Debug, Clone, Copy)]
pub struct VmConfig {
	/// Host-virtual base address of the guest memory buffer, which is mapped to
	/// the guest-physical address [`RAM_START`](crate::arch::RAM_START).
	pub guest_base: *mut u8,
	/// Size of the guest memory buffer in bytes.
	pub guest_size: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct VmMemoryLayout {
	pub start_addr: *mut u8,
	#[allow(dead_code)]
	pub len: usize,
}

impl VmMemoryLayout {
	pub fn new(start_addr: *mut u8, len: usize) -> Self {
		Self { start_addr, len }
	}
}

/// A virtual machine: the guest's physical address space plus the set of virtual
/// CPUs that execute within it.
///
/// The nested page tables are built once and owned here; every [`Cpu`] of this
/// VM shares them.
/// This is what lets a single VM manage several vCPUs over one guest-physical
/// address space, regardless of the active backend.
pub struct Vm {
	/// Id of the virtual machine instance.
	id: VmId,
	/// Guest-physical address space, shared by all vCPUs of this VM.
	address_space: GuestAddressSpace,
	/// Emulated serial port (16550 UART).
	uart: Arc<SpinMutex<Uart>>,
	/// Describe the host memory layout of the VM
	mem: VmMemoryLayout,
	/// The virtual CPUs managed by this VM.
	cpus: Vec<Cpu>,
}

pub trait VirtualMachine: Sized {
	type Config;

	// Initialize new virtual machine
	fn new(vm_id: VmId, config: Self::Config) -> Result<Self, HypervisorError>;
}

impl VirtualMachine for Vm {
	type Config = VmConfig;

	/// Creates a virtual machine and builds the nested page tables that map its
	/// guest-physical address space. No vCPU exists yet; add them with
	/// [`Vm::create_cpu`].
	fn new(id: VmId, config: Self::Config) -> Result<Self, HypervisorError> {
		Ok(Self {
			id,
			address_space: GuestAddressSpace::new(&config)?,
			uart: Arc::new(SpinMutex::new(Uart::new())),
			mem: VmMemoryLayout::new(config.guest_base, config.guest_size),
			cpus: Vec::new(),
		})
	}
}

#[allow(dead_code)]
impl Vm {
	/// Returns the id of this virtual machine.
	pub fn id(&self) -> VmId {
		self.id
	}

	/// Attaches the channel the guest's serial output is streamed into. Call
	/// before the first run.
	pub fn set_output_sink(&self, sink: UnboundedSender<Vec<u8>>) {
		self.uart.lock().set_sink(sink);
	}

	/// Adds a virtual CPU to this VM and returns a mutable reference to it.
	///
	/// The new vCPU shares this VM's nested page tables and starts executing at
	/// `entry_point` with `stack_pointer` as its initial stack. Its id is assigned
	/// in creation order, starting at 0 for the boot CPU.
	pub fn create_cpu(
		&mut self,
		entry_point: u64,
		stack_pointer: u64,
	) -> Result<&mut Cpu, HypervisorError> {
		let config = CpuConfig {
			entry_point,
			stack_pointer,
		};
		let vcpu_id = self.cpus.len();
		let backend = self.address_space.create_backend(vcpu_id as u64, &config)?;
		self.cpus.push(Cpu::new(
			self.id,
			vcpu_id,
			self.uart.clone(),
			self.mem,
			backend,
		));

		Ok(self.cpus.last_mut().unwrap())
	}

	/// Returns the virtual CPUs managed by this VM.
	pub fn cpus(&self) -> &[Cpu] {
		&self.cpus
	}

	/// Returns the virtual CPUs managed by this VM mutably.
	pub fn cpus_mut(&mut self) -> &mut [Cpu] {
		&mut self.cpus
	}
}
