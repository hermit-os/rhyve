//! Checked access to the memory of a guest.

use alloc::vec::Vec;
use core::ptr::NonNull;

use crate::error::HypervisorError;

/// RAM of a guest, which is backed by a contiguous buffer of the host.
///
/// Guest-physical addresses originate from the guest and cannot be trusted.
/// Every access is confined to the buffer. The guest is able to change the
/// memory at any time, so that values are copied and never borrowed.
#[derive(Debug, Clone, Copy)]
pub struct GuestMemory {
	/// Guest-physical address of the first byte.
	start: u64,
	base: NonNull<u8>,
	len: usize,
}

impl GuestMemory {
	/// # Safety
	///
	/// `base` has to be valid for reads and writes of `len` initialized bytes, as
	/// long as the returned value or a copy of it is used.
	pub unsafe fn new(start: u64, base: NonNull<u8>, len: usize) -> Self {
		Self { start, base, len }
	}

	/// Returns the host address of `len` bytes at the guest-physical address `addr`.
	fn translate(&self, addr: u64, len: usize) -> Result<*mut u8, HypervisorError> {
		let offset = addr
			.checked_sub(self.start)
			.and_then(|offset| usize::try_from(offset).ok())
			.filter(|offset| offset.checked_add(len).is_some_and(|end| end <= self.len))
			.ok_or(HypervisorError::InvalidGuestAddress(addr))?;

		// SAFETY: The offset is within the buffer.
		Ok(unsafe { self.base.as_ptr().add(offset) })
	}

	/// Copies a value out of the guest.
	///
	/// # Safety
	///
	/// Every bit pattern has to be a valid `T`.
	pub unsafe fn read<T: Copy>(&self, addr: u64) -> Result<T, HypervisorError> {
		let ptr = self.translate(addr, size_of::<T>())?;
		// SAFETY: `translate` checked the range and the caller vouches for `T`.
		Ok(unsafe { ptr.cast::<T>().read_unaligned() })
	}

	/// Copies a value into the guest. `T` should not have padding, whose content
	/// would be disclosed.
	pub fn write<T: Copy>(&self, addr: u64, value: T) -> Result<(), HypervisorError> {
		let ptr = self.translate(addr, size_of::<T>())?;
		// SAFETY: `translate` checked the range.
		unsafe { ptr.cast::<T>().write_unaligned(value) };
		Ok(())
	}

	/// Copies `len` bytes out of the guest.
	pub fn read_bytes(&self, addr: u64, len: u64) -> Result<Vec<u8>, HypervisorError> {
		let len = usize::try_from(len).map_err(|_| HypervisorError::InvalidGuestAddress(addr))?;
		let ptr = self.translate(addr, len)?;

		let mut buffer = Vec::new();
		buffer
			.try_reserve_exact(len)
			.map_err(|_| HypervisorError::AllocationFailed)?;
		// SAFETY: `translate` checked the source and the capacity of the
		// destination is at least `len`.
		unsafe {
			ptr.copy_to_nonoverlapping(buffer.as_mut_ptr(), len);
			buffer.set_len(len);
		}
		Ok(buffer)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const START: u64 = 0x4000_0000;

	fn with_memory(f: impl FnOnce(GuestMemory)) {
		let mut buffer: Vec<u8> = (0..64).collect();
		let base = NonNull::new(buffer.as_mut_ptr()).unwrap();
		f(unsafe { GuestMemory::new(START, base, buffer.len()) });
	}

	fn is_rejected<T>(result: Result<T, HypervisorError>) -> bool {
		matches!(result, Err(HypervisorError::InvalidGuestAddress(_)))
	}

	#[test]
	fn access_within_memory() {
		with_memory(|memory| {
			assert_eq!(memory.read_bytes(START, 64).unwrap().len(), 64);
			assert_eq!(memory.read_bytes(START + 62, 2).unwrap(), [62, 63]);
			assert_eq!(memory.read_bytes(START + 64, 0).unwrap(), []);

			memory.write(START + 56, u64::MAX).unwrap();
			assert_eq!(unsafe { memory.read::<u64>(START + 56) }.unwrap(), u64::MAX);
		});
	}

	#[test]
	fn unaligned_access() {
		with_memory(|memory| {
			memory.write(START + 3, 0x1234_5678u32).unwrap();
			assert_eq!(
				unsafe { memory.read::<u32>(START + 3) }.unwrap(),
				0x1234_5678
			);
		});
	}

	#[test]
	fn access_outside_of_memory() {
		with_memory(|memory| {
			for addr in [0, START - 1, START + 57, START + 64, u64::MAX] {
				assert!(is_rejected(unsafe { memory.read::<u64>(addr) }));
				assert!(is_rejected(memory.write(addr, 0u64)));
				assert!(is_rejected(memory.read_bytes(addr, 8)));
			}
		});
	}

	#[test]
	fn overflowing_length() {
		with_memory(|memory| {
			assert!(is_rejected(memory.read_bytes(START, 65)));
			assert!(is_rejected(memory.read_bytes(START + 1, u64::MAX)));
			assert!(is_rejected(memory.read_bytes(START, u64::MAX)));
		});
	}
}
