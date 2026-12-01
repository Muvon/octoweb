use std::{env, path::PathBuf, process::Command};

fn main() {
	// Compile the small ARC bridge against the same target as Rust, including universal builds.
	let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
		"aarch64" => "arm64",
		"x86_64" => "x86_64",
		other => panic!("unsupported macOS architecture: {other}"),
	};
	for name in ["video", "menu_download", "sidebar_player"] {
		let source = format!("src/{name}.m");
		let object = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(format!("{name}.o"));
		let status = Command::new("xcrun")
			.args([
				"--sdk",
				"macosx",
				"clang",
				"-arch",
				arch,
				"-fobjc-arc",
				"-O2",
				"-Wall",
				"-Werror",
				"-c",
				&source,
				"-o",
			])
			.arg(&object)
			.env(
				"MACOSX_DEPLOYMENT_TARGET",
				env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "13.0".into()),
			)
			.status()
			.expect("compile the native bridge with Xcode Command Line Tools");
		assert!(status.success(), "{source} compilation failed");
		println!("cargo:rerun-if-changed={source}");
		println!("cargo:rustc-link-arg={}", object.display());
	}
	println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
	for framework in [
		"AVFoundation",
		"AVKit",
		"CoreMedia",
		"CoreVideo",
		"VideoToolbox",
		"QuartzCore",
		"UniformTypeIdentifiers",
	] {
		println!("cargo:rustc-link-lib=framework={framework}");
	}
}
