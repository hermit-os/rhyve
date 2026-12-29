use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use vm_fdt::{FdtWriter, FdtWriterNode, FdtWriterResult};

pub struct Fdt {
	writer: FdtWriter,
	root_node: FdtWriterNode,
	bootargs: Option<String>,
}

impl Fdt {
	pub fn new(platform: &str) -> FdtWriterResult<Self> {
		let mut writer = FdtWriter::new()?;

		let root_node = writer.begin_node("")?;
		writer.property_string("compatible", &format!("hermit,{platform}"))?;
		writer.property_u32("#address-cells", 0x2)?;
		writer.property_u32("#size-cells", 0x2)?;

		let bootargs = None;

		Ok(Self {
			writer,
			root_node,
			bootargs,
		})
	}

	pub fn finish(mut self) -> FdtWriterResult<Vec<u8>> {
		let chosen_node = self.writer.begin_node("chosen")?;
		if let Some(bootargs) = &self.bootargs {
			self.writer.property_string("bootargs", bootargs)?;
		}
		self.writer.end_node(chosen_node)?;

		self.writer.end_node(self.root_node)?;

		self.writer.finish()
	}

	#[expect(unused)]
	pub fn rsdp(mut self, rsdp: u64) -> FdtWriterResult<Self> {
		let rsdp_node = self.writer.begin_node(&format!("hermit,rsdp@{rsdp:x}"))?;
		self.writer.property_array_u64("reg", &[rsdp, 1])?;
		self.writer.end_node(rsdp_node)?;

		Ok(self)
	}

	pub fn memory(mut self, memory: Range<u64>) -> FdtWriterResult<Self> {
		let memory_node = self
			.writer
			.begin_node(format!("memory@{:x}", memory.start).as_str())?;
		self.writer.property_string("device_type", "memory")?;
		self.writer
			.property_array_u64("reg", &[memory.start, memory.end - memory.start])?;
		self.writer.end_node(memory_node)?;

		Ok(self)
	}
}

#[cfg(target_arch = "aarch64")]
impl Fdt {
	const GIC_PHANDLE: u32 = 1;
	/// Interrupt types and flags of the GIC binding.
	const SPI: u32 = 0;
	const PPI: u32 = 1;
	const LEVEL_HIGH: u32 = 4;

	/// Describes a single CPU.
	pub fn cpu(mut self, compatible: &str) -> FdtWriterResult<Self> {
		let cpus_node = self.writer.begin_node("cpus")?;
		self.writer.property_u32("#address-cells", 1)?;
		self.writer.property_u32("#size-cells", 0)?;
		let cpu_node = self.writer.begin_node("cpu@0")?;
		self.writer.property_string("device_type", "cpu")?;
		self.writer.property_string("compatible", compatible)?;
		self.writer.property_u32("reg", 0)?;
		self.writer.end_node(cpu_node)?;
		self.writer.end_node(cpus_node)?;

		Ok(self)
	}

	/// Describes a GICv3 with its distributor and redistributor.
	pub fn gic(mut self, gicd: Range<u64>, gicr: Range<u64>) -> FdtWriterResult<Self> {
		let gic_node = self.writer.begin_node(&format!("intc@{:x}", gicd.start))?;
		self.writer.property_string("compatible", "arm,gic-v3")?;
		self.writer.property_u32("#interrupt-cells", 3)?;
		self.writer.property_null("interrupt-controller")?;
		self.writer.property_array_u64(
			"reg",
			&[
				gicd.start,
				gicd.end - gicd.start,
				gicr.start,
				gicr.end - gicr.start,
			],
		)?;
		self.writer.property_phandle(Self::GIC_PHANDLE)?;
		self.writer.end_node(gic_node)?;

		Ok(self)
	}

	/// Describes the timers of the CPU. Only the virtual one is supported.
	pub fn timer(mut self) -> FdtWriterResult<Self> {
		/// PPIs of the secure, non-secure, virtual and hypervisor timer
		const PPIS: [u32; 4] = [13, 14, 11, 10];

		let timer_node = self.writer.begin_node("timer")?;
		self.writer
			.property_string("compatible", "arm,armv8-timer")?;
		self.writer
			.property_u32("interrupt-parent", Self::GIC_PHANDLE)?;
		self.writer.property_array_u32(
			"interrupts",
			PPIS.map(|ppi| [Self::PPI, ppi, Self::LEVEL_HIGH])
				.as_flattened(),
		)?;
		self.writer.end_node(timer_node)?;

		Ok(self)
	}

	/// Describes a 16550-compatible serial port.
	pub fn serial(mut self, base: u64) -> FdtWriterResult<Self> {
		let serial_node = self.writer.begin_node(&format!("serial@{base:x}"))?;
		self.writer.property_string("compatible", "ns16550a")?;
		self.writer
			.property_u32("interrupt-parent", Self::GIC_PHANDLE)?;
		self.writer.property_array_u64("reg", &[base, 8])?;
		self.writer
			.property_array_u32("interrupts", &[Self::SPI, 1, Self::LEVEL_HIGH])?;
		self.writer.end_node(serial_node)?;

		Ok(self)
	}
}
