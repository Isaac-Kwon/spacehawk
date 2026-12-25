//! A small, bounds-checked reader for the parts of a PE image that CI verifies: the
//! dependent load flags and the names of imported DLLs.

/// The Windows loader refuses images with more sections than this.
const MAX_SECTIONS: u16 = 96;
/// Upper bound of import descriptors walked in one table.
const MAX_DESCRIPTORS: u32 = 4096;
/// Upper bound of a DLL name, terminator included.
const MAX_NAME: usize = 260;

const DIRECTORY_IMPORT: u32 = 1;
const DIRECTORY_LOAD_CONFIG: u32 = 10;
const DIRECTORY_DELAY_IMPORT: u32 = 13;

/// DLLs that ship with Windows and may be imported statically.
const SYSTEM_DLLS: [&str; 39] = [
    "kernel32.dll",
    "kernelbase.dll",
    "ntdll.dll",
    "user32.dll",
    "gdi32.dll",
    "advapi32.dll",
    "shell32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "combase.dll",
    "bcrypt.dll",
    "bcryptprimitives.dll",
    "ws2_32.dll",
    "userenv.dll",
    "shlwapi.dll",
    "d2d1.dll",
    "d3d11.dll",
    "dxgi.dll",
    "dwrite.dll",
    "dwmapi.dll",
    "dcomp.dll",
    "comctl32.dll",
    "uxtheme.dll",
    "imm32.dll",
    "version.dll",
    "propsys.dll",
    "windowscodecs.dll",
    "rpcrt4.dll",
    "sechost.dll",
    "msvcrt.dll",
    "ucrtbase.dll",
    "coremessaging.dll",
    "powrprof.dll",
    "winmm.dll",
    "crypt32.dll",
    "psapi.dll",
    "dbghelp.dll",
    "shcore.dll",
    "kernel.appcore.dll",
];

/// True if `name` is a Windows system DLL or an API set.
pub fn is_system_dll(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("api-ms-win-")
        || name.starts_with("ext-ms-win-")
        || SYSTEM_DLLS.contains(&name.as_str())
}

/// What was read from an image.
#[derive(Debug)]
pub struct PeInfo {
    pub machine: u16,
    /// PE32+ (64-bit) rather than PE32.
    pub plus: bool,
    pub subsystem: u16,
    /// `None` if there is no load configuration or it is too old to hold the field.
    pub load_flags: Option<u16>,
    pub imports: Vec<String>,
    pub delay_imports: Vec<String>,
}

struct Section {
    address: u32,
    /// Bytes of the section that exist in the file and are mapped.
    length: u32,
    file_offset: u32,
}

struct Image<'a> {
    data: &'a [u8],
    sections: Vec<Section>,
    /// File offset of the first data directory.
    directories: u64,
    directory_count: u32,
}

fn bytes(data: &[u8], offset: u64, length: usize) -> Result<&[u8], String> {
    usize::try_from(offset)
        .ok()
        .and_then(|start| data.get(start..start.checked_add(length)?))
        .ok_or_else(|| format!("truncated: {length} bytes at offset {offset:#x}"))
}

fn u16_at(data: &[u8], offset: u64) -> Result<u16, String> {
    let mut raw = [0; 2];
    raw.copy_from_slice(bytes(data, offset, 2)?);
    Ok(u16::from_le_bytes(raw))
}

fn u32_at(data: &[u8], offset: u64) -> Result<u32, String> {
    let mut raw = [0; 4];
    raw.copy_from_slice(bytes(data, offset, 4)?);
    Ok(u32::from_le_bytes(raw))
}

fn add(base: u64, offset: u64) -> Result<u64, String> {
    base.checked_add(offset)
        .ok_or_else(|| "offset overflow".to_string())
}

impl Image<'_> {
    fn offset_of(&self, rva: u32) -> Result<u64, String> {
        for section in &self.sections {
            if let Some(delta) = rva.checked_sub(section.address)
                && delta < section.length
            {
                return add(u64::from(section.file_offset), u64::from(delta));
            }
        }
        Err(format!("RVA {rva:#x} is not backed by any section"))
    }

    /// The RVA of a data directory, or `None` if the image does not have it.
    fn directory(&self, index: u32) -> Result<Option<u32>, String> {
        if index >= self.directory_count {
            return Ok(None);
        }
        let entry = add(self.directories, u64::from(index) * 8)?;
        let rva = u32_at(self.data, entry)?;
        Ok((rva != 0).then_some(rva))
    }

    fn name(&self, rva: u32) -> Result<String, String> {
        let start = usize::try_from(self.offset_of(rva)?).map_err(|e| e.to_string())?;
        let tail = self.data.get(start..).ok_or("DLL name outside the file")?;
        let length = tail
            .iter()
            .take(MAX_NAME)
            .position(|&b| b == 0)
            .ok_or("unterminated DLL name")?;
        let name = tail.get(..length).ok_or("unterminated DLL name")?;
        if name.is_empty() || !name.iter().all(u8::is_ascii_graphic) {
            return Err("DLL name is empty or not printable ASCII".to_string());
        }
        Ok(name.iter().map(|&b| char::from(b)).collect())
    }

    /// Walks a table of fixed-size descriptors up to the one without a DLL name, which is
    /// where the loader stops too.
    fn dll_names(
        &self,
        directory: u32,
        stride: u32,
        name_field: u64,
        delayed: bool,
    ) -> Result<Vec<String>, String> {
        let Some(table) = self.directory(directory)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for index in 0..MAX_DESCRIPTORS {
            let rva = index
                .checked_mul(stride)
                .and_then(|skip| table.checked_add(skip))
                .ok_or("descriptor RVA overflow")?;
            let descriptor = self.offset_of(rva)?;
            let name_rva = u32_at(self.data, add(descriptor, name_field)?)?;
            if name_rva == 0 {
                return Ok(names);
            }
            // Delay descriptors without this bit hold virtual addresses (pre-2002 linkers).
            if delayed && u32_at(self.data, descriptor)? & 1 == 0 {
                return Err("unsupported address-based delay import descriptor".to_string());
            }
            names.push(self.name(name_rva)?);
        }
        Err("import table has no terminator".to_string())
    }

    fn load_flags(&self, plus: bool) -> Result<Option<u16>, String> {
        let Some(rva) = self.directory(DIRECTORY_LOAD_CONFIG)? else {
            return Ok(None);
        };
        let start = self.offset_of(rva)?;
        let field: u32 = if plus { 78 } else { 54 };
        if u32_at(self.data, start)? < field + 2 {
            return Ok(None);
        }
        // The field must lie in the same section as the start of the structure.
        let last = rva.checked_add(field + 1).ok_or("RVA overflow")?;
        self.offset_of(last)?;
        u16_at(self.data, add(start, u64::from(field))?).map(Some)
    }
}

/// Reads the image in `data`. Malformed input gives an error, never a panic.
pub fn parse(data: &[u8]) -> Result<PeInfo, String> {
    if bytes(data, 0, 2)? != b"MZ" {
        return Err("not a PE file: no MZ signature".to_string());
    }
    let header = u64::from(u32_at(data, 0x3C)?);
    if bytes(data, header, 4)? != b"PE\0\0" {
        return Err("not a PE file: no PE signature".to_string());
    }
    let coff = add(header, 4)?;
    let machine = u16_at(data, coff)?;
    let section_count = u16_at(data, add(coff, 2)?)?;
    let optional_size = u64::from(u16_at(data, add(coff, 16)?)?);
    let optional = add(coff, 20)?;
    let plus = match u16_at(data, optional)? {
        0x10B => false,
        0x20B => true,
        magic => return Err(format!("unknown optional header magic {magic:#x}")),
    };
    let first_directory: u64 = if plus { 112 } else { 96 };
    if optional_size < first_directory {
        return Err("optional header is too small".to_string());
    }
    let subsystem = u16_at(data, add(optional, 68)?)?;
    // NumberOfRvaAndSizes precedes the directories; only those inside the header count.
    let declared = u32_at(data, add(optional, first_directory - 4)?)?;
    let room = u32::try_from((optional_size - first_directory) / 8).map_err(|e| e.to_string())?;

    if section_count > MAX_SECTIONS {
        return Err(format!("too many sections: {section_count}"));
    }
    let table = add(optional, optional_size)?;
    let mut sections = Vec::with_capacity(usize::from(section_count));
    for index in 0..section_count {
        let entry = add(table, u64::from(index) * 40)?;
        let virtual_size = u32_at(data, add(entry, 8)?)?;
        let raw_size = u32_at(data, add(entry, 16)?)?;
        sections.push(Section {
            address: u32_at(data, add(entry, 12)?)?,
            length: if virtual_size == 0 {
                raw_size
            } else {
                raw_size.min(virtual_size)
            },
            file_offset: u32_at(data, add(entry, 20)?)?,
        });
    }

    let image = Image {
        data,
        sections,
        directories: add(optional, first_directory)?,
        directory_count: declared.min(room),
    };
    Ok(PeInfo {
        machine,
        plus,
        subsystem,
        load_flags: image.load_flags(plus)?,
        imports: image.dll_names(DIRECTORY_IMPORT, 20, 12, false)?,
        delay_imports: image.dll_names(DIRECTORY_DELAY_IMPORT, 32, 4, true)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIONAL: usize = 0x98;

    fn put(image: &mut [u8], offset: usize, value: &[u8]) {
        image[offset..offset + value.len()].copy_from_slice(value);
    }

    fn put16(image: &mut [u8], offset: usize, value: u16) {
        put(image, offset, &value.to_le_bytes());
    }

    fn put32(image: &mut [u8], offset: usize, value: u32) {
        put(image, offset, &value.to_le_bytes());
    }

    /// File offset of an RVA in the only section (RVA 0x1000 at file offset 0x400).
    fn at(rva: usize) -> usize {
        rva - 0x1000 + 0x400
    }

    fn directory(image: &mut [u8], index: usize, rva: u32) {
        put32(image, OPTIONAL + 112 + index * 8, rva);
        put32(image, OPTIONAL + 112 + index * 8 + 4, 0x40);
    }

    /// A PE32+ image with one import, one delay import and a load configuration.
    fn synthetic() -> Vec<u8> {
        let mut image = vec![0; 0x800];
        put(&mut image, 0, b"MZ");
        put32(&mut image, 0x3C, 0x80);
        put(&mut image, 0x80, b"PE\0\0");
        put16(&mut image, 0x84, 0x8664);
        put16(&mut image, 0x86, 1);
        put16(&mut image, 0x94, 240);
        put16(&mut image, OPTIONAL, 0x20B);
        put16(&mut image, OPTIONAL + 68, 3);
        put32(&mut image, OPTIONAL + 108, 16);
        let section = OPTIONAL + 240;
        put32(&mut image, section + 8, 0x400);
        put32(&mut image, section + 12, 0x1000);
        put32(&mut image, section + 16, 0x400);
        put32(&mut image, section + 20, 0x400);

        directory(&mut image, 1, 0x1000);
        put32(&mut image, at(0x1000) + 12, 0x1100);
        put(&mut image, at(0x1100), b"KERNEL32.dll\0");
        directory(&mut image, 13, 0x1140);
        put32(&mut image, at(0x1140), 1);
        put32(&mut image, at(0x1140) + 4, 0x11C0);
        put(&mut image, at(0x11C0), b"vcruntime140.dll\0");
        directory(&mut image, 10, 0x1200);
        put32(&mut image, at(0x1200), 0x100);
        put16(&mut image, at(0x1200) + 78, 0x800);
        image
    }

    #[test]
    fn reads_a_synthetic_image() {
        let info = parse(&synthetic()).expect("parses");
        assert_eq!(info.machine, 0x8664);
        assert!(info.plus);
        assert_eq!(info.subsystem, 3);
        assert_eq!(info.load_flags, Some(0x800));
        assert_eq!(info.imports, ["KERNEL32.dll"]);
        assert_eq!(info.delay_imports, ["vcruntime140.dll"]);
    }

    #[test]
    fn short_or_missing_load_config_is_absent() {
        let mut image = synthetic();
        put32(&mut image, at(0x1200), 79);
        assert_eq!(parse(&image).expect("parses").load_flags, None);
        put32(&mut image, OPTIONAL + 112 + 80, 0);
        assert_eq!(parse(&image).expect("parses").load_flags, None);
    }

    #[test]
    fn broken_references_are_errors() {
        let mut image = synthetic();
        put32(&mut image, at(0x1000) + 12, 0xFFFF_FFF0);
        assert!(parse(&image).is_err());
        let mut image = synthetic();
        put32(&mut image, 0x3C, u32::MAX);
        assert!(parse(&image).is_err());
        let mut image = synthetic();
        put16(&mut image, 0x86, u16::MAX);
        assert!(parse(&image).is_err());
    }

    #[test]
    fn truncated_and_garbage_input_never_panics() {
        let image = synthetic();
        for length in 0..image.len() {
            let result = parse(&image[..length]);
            // Everything referenced ends inside the load configuration.
            assert_eq!(result.is_ok(), length >= at(0x1200) + 80, "{length}");
        }
        // Seeded xorshift: mutate single header and table bytes of a valid image.
        let mut state: u64 = 0x5EED_1234;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let mut mutated = image.clone();
            for _ in 0..4 {
                let value = next();
                let offset = (value % 0x800) as usize;
                mutated[offset] = (value >> 32) as u8;
            }
            let _ = parse(&mutated);
        }
        assert!(parse(b"MZ").is_err());
        assert!(parse(&[0xFF; 4096]).is_err());
    }

    #[test]
    fn system_dll_allowlist() {
        for name in [
            "KERNEL32.dll",
            "api-ms-win-core-synch-l1-2-0.dll",
            "Ext-MS-Win-x.dll",
        ] {
            assert!(is_system_dll(name), "{name}");
        }
        assert!(!is_system_dll("vcruntime140.dll"));
        assert!(!is_system_dll("evil.dll"));
    }
}
