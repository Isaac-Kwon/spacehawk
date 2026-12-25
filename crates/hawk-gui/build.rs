#![forbid(unsafe_code)]

//! Restricts the DLL search for the statically imported DLLs of our executables to
//! System32 (KICKOFF section 4, linker option /DEPENDENTLOADFLAG:0x800).

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        // Examples are covered too: the M0 feasibility programs must show that the flag
        // does not break loading of the Windows App Runtime.
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo::rustc-link-arg-examples=/DEPENDENTLOADFLAG:0x800");
    }
}
