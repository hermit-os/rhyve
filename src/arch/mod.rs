//! Architecture-specific part of rhyve: selects the virtualization backend and
//! describes the boot environment of the guest.

cfg_select! {
	target_arch = "x86_64" => {
		mod x86_64;
		pub use self::x86_64::*;
	}
	target_arch = "aarch64" => {
		mod aarch64;
		pub use self::aarch64::*;
	}
}
