fn main() {
	println!("cargo:rerun-if-changed=src/bin/shim.ld");
	if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "none" {
		let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
		println!("cargo:rustc-link-arg-bin=rhyve-shim=-T{dir}/src/bin/shim.ld");
	}
}
