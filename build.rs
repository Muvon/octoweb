use std::{env, path::PathBuf, process::Command};

fn main() {
	// Compile the small ARC bridge against the same target as Rust, including universal builds.
	let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
		"aarch64" => "arm64",
		"x86_64" => "x86_64",
		other => panic!("unsupported macOS architecture: {other}"),
	};
	let object = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("video.o");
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
			"src/video.m",
			"-o",
		])
		.arg(&object)
		.env(
			"MACOSX_DEPLOYMENT_TARGET",
			env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "13.0".into()),
		)
		.status()
		.expect("compile the AVFoundation bridge with Xcode Command Line Tools");
	assert!(status.success(), "video.m compilation failed");
	println!("cargo:rerun-if-changed=src/video.m");
	println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
	println!("cargo:rustc-link-arg={}", object.display());
	for framework in [
		"AVFoundation",
		"CoreMedia",
		"CoreVideo",
		"VideoToolbox",
		"QuartzCore",
		"UniformTypeIdentifiers",
	] {
		println!("cargo:rustc-link-lib=framework={framework}");
	}
}
