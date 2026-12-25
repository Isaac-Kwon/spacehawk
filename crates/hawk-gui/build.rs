#![forbid(unsafe_code)]

//! Restricts the DLL search for the statically imported DLLs of our executables to
//! System32 (KICKOFF section 4, linker option /DEPENDENTLOADFLAG:0x800), and gives
//! `spacehawk.exe` its icon.
//!
//! The linker takes icons from a compiled resource file (.res). That format is a plain list
//! of records, so it is written here instead of adding a dependency or calling `rc.exe`.

use std::path::{Path, PathBuf};

/// All sizes of the icon, rendered from `assets/spacehawk.svg`.
const ICON: &str = "assets/spacehawk.ico";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
/// `IDI_APPLICATION`, the ID under which frameworks look for the icon of the program.
const ICON_GROUP_ID: u16 = 32512;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={ICON}");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        // Examples are covered too: the M0 feasibility programs must show that the flag
        // does not break loading of the Windows App Runtime.
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo::rustc-link-arg-examples=/DEPENDENTLOADFLAG:0x800");
        match write_icon_resource() {
            Ok(path) => println!("cargo::rustc-link-arg-bins={}", path.display()),
            Err(message) => println!("cargo::error={ICON}: {message}"),
        }
    }
}

fn write_icon_resource() -> Result<PathBuf, String> {
    let icon = std::fs::read(ICON).map_err(|error| error.to_string())?;
    let resource = icon_resource(&icon).ok_or("not a valid icon file")?;
    let directory = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let path = Path::new(&directory).join("icon.res");
    std::fs::write(&path, resource).map_err(|error| error.to_string())?;
    Ok(path)
}

/// Converts an icon file to a resource file: one `RT_ICON` for each image, and the
/// `RT_GROUP_ICON` that lists them.
fn icon_resource(icon: &[u8]) -> Option<Vec<u8>> {
    // The directory: reserved (0), type (1 = icon), count; then 16 bytes for each image.
    let (header, entries) = icon.split_at_checked(6)?;
    let &[0, 0, 1, 0, low, high] = header else {
        return None;
    };
    let count = u16::from_le_bytes([low, high]);
    let entries = entries.get(..usize::from(count) * 16)?;

    // A resource file starts with an empty record.
    let mut resource = Vec::new();
    push_record(&mut resource, 0, 0, 0, &[])?;
    let mut group = header.to_vec();
    for (id, entry) in (1_u16..).zip(entries.as_chunks::<16>().0) {
        // Both directories describe an image alike, but the file ends with the offset of
        // the image and the group with the ID of its resource.
        let (description, offset) = entry.split_at_checked(12)?;
        let size = description.get(8..)?;
        let start = usize::try_from(u32::from_le_bytes(offset.try_into().ok()?)).ok()?;
        let length = usize::try_from(u32::from_le_bytes(size.try_into().ok()?)).ok()?;
        let image = icon.get(start..start.checked_add(length)?)?;
        push_record(&mut resource, RT_ICON, id, 0x1010, image)?;
        group.extend_from_slice(description);
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_record(&mut resource, RT_GROUP_ICON, ICON_GROUP_ID, 0x1030, &group)?;
    Some(resource)
}

/// Appends a record with a numeric type and name, padded to a multiple of four bytes.
fn push_record(out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) -> Option<()> {
    const HEADER_SIZE: u32 = 32;
    out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_le_bytes());
    out.extend_from_slice(&HEADER_SIZE.to_le_bytes());
    // 0xFFFF says that a number follows instead of a string.
    for value in [0xFFFF, kind, 0xFFFF, name] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    // Data version (4 bytes), memory flags, language (neutral), version, characteristics.
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&[0; 10]);
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
    Some(())
}
