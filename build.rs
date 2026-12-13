use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=swift-bridge/CapyMacOS.swift");

    println!("cargo:rerun-if-changed=swift-bridge/Reading.swift");
    println!("cargo:rerun-if-changed=macos-shuttle/Sources/OCRReading.swift");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".to_string());
    let swift_arch = match arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => other,
    };
    let swift_target = format!("{}-apple-macosx14.0", swift_arch);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let lib_path = out_dir.join("libcapy_macos.a");

    let status = Command::new("swiftc")
        .args([
            "-O",
            "-whole-module-optimization",
            "-swift-version",
            "5",
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-module-name",
            "CapyMacOS",
            "-target",
            &swift_target,
            "swift-bridge/CapyMacOS.swift",
            "swift-bridge/Reading.swift",
            "macos-shuttle/Sources/OCRReading.swift",
            "-o",
        ])
        .arg(&lib_path)
        .status()
        .expect("Failed to invoke swiftc");

    if !status.success() {
        panic!("swiftc failed to compile swift-bridge/CapyMacOS.swift");
    }

    // Discover Swift runtime library paths dynamically via `swiftc -print-target-info`
    if let Ok(output) = Command::new("swiftc")
        .args(["-target", &swift_target, "-print-target-info"])
        .output()
    {
        if output.status.success() {
            if let Ok(info_str) = String::from_utf8(output.stdout) {
                for line in info_str.lines() {
                    let trimmed = line.trim().trim_matches(',').trim_matches('"');
                    if trimmed.contains("/lib/swift/macosx") || trimmed == "/usr/lib/swift" {
                        println!("cargo:rustc-link-search=native={}", trimmed);
                    }
                }
            }
        }
    }

    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=capy_macos");

    for fw in [
        "Foundation",
        "AppKit",
        "CoreGraphics",
        "CoreMedia",
        "ApplicationServices",
        "Vision",
        "ScreenCaptureKit",
        "ImageIO",
        "UniformTypeIdentifiers",
        "Security",
        "CryptoKit",
    ] {
        println!("cargo:rustc-link-lib=framework={}", fw);
    }
}
