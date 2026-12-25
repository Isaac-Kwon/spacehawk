//! Places that must never be deleted.
//!
//! The usual names are protected on every drive, because another Windows installation or
//! a moved folder may be there. The real locations come from the environment in addition.
//! Whoever starts spacehawk controls its environment, so it can only add protection.

use std::fmt;

use hawk_platform::fs::name_to_wide;

use crate::path::{Key, PathProblem, WinPath, folded, is};

/// Why a place is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protected {
    DriveRoot,
    /// Part of Windows, installed programs or the file system, or a folder holding them.
    System,
    /// A user profile, the folder of all profiles, or a vital part of a profile.
    Profile,
    /// The environment does not tell where Windows and the user profile are.
    UnknownSystem,
}

impl fmt::Display for Protected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DriveRoot => "it is the root of a drive",
            Self::System => "it belongs to Windows or to installed programs",
            Self::Profile => "it is a user profile or a vital part of one",
            Self::UnknownSystem => "the location of the Windows folders is not known",
        })
    }
}

/// Protected with everything in them, at the top of any drive. Names starting with `$`
/// (`$Recycle.Bin`, `$MFT`, `$WINDOWS.~BT`) and `DumpStack.log*` are added in the code.
const SYSTEM_NAMES: [&str; 24] = [
    "Windows",
    "Windows.old",
    "Program Files",
    "Program Files (x86)",
    "Program Files (Arm)",
    "ProgramData",
    "Documents and Settings",
    "System Volume Information",
    "Recycler",
    "Recovery",
    "Boot",
    "EFI",
    "bootmgr",
    "bootmgr.efi",
    "BOOTNXT",
    "BOOTSECT.BAK",
    "boot.ini",
    "ntldr",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "Config.Msi",
    "WindowsApps",
    "WpSystem",
];

/// Protected with everything in them, wherever they are.
const SYSTEM_VARIABLES: [&str; 8] = [
    "SystemRoot",
    "windir",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "ProgramData",
    "ALLUSERSPROFILE",
    "CommonProgramFiles",
];

/// What is protected on this computer.
pub(crate) struct Protection {
    known: bool,
    /// Protected with their contents and the folders above them.
    system: Vec<Key>,
    /// Profile roots, protected with the folders above them.
    profiles: Vec<Key>,
    /// Folders in which every entry is a profile.
    profile_parents: Vec<Key>,
    app_data: Vec<Key>,
}

impl Protection {
    pub(crate) fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var_os(name).map(|value| name_to_wide(&value)))
    }

    pub(crate) fn from_lookup(lookup: impl Fn(&str) -> Option<Vec<u16>>) -> Self {
        let mut known = true;
        let mut location = |name: &str, required: bool| {
            let value = lookup(name).filter(|value| !value.is_empty());
            match value.as_deref().map(WinPath::parse) {
                Some(Ok(path)) => Some(path),
                // Nothing on the network can be deleted anyway.
                Some(Err(PathProblem::Network)) => None,
                None if !required => None,
                None | Some(Err(_)) => {
                    known = false;
                    None
                }
            }
        };
        let mut system = Vec::new();
        for name in SYSTEM_VARIABLES {
            let path = location(name, name == "SystemRoot");
            system.extend(path.filter(|path| !path.names.is_empty()).map(|p| p.key()));
        }
        let mut profiles = Vec::new();
        let mut profile_parents = Vec::new();
        let mut app_data = Vec::new();
        for name in ["USERPROFILE", "PUBLIC"] {
            let Some(path) = location(name, name == "USERPROFILE") else {
                continue;
            };
            let key = path.key();
            if path.names.len() > 1 {
                profile_parents.extend(path.parent().map(|parent| parent.key()));
            }
            let mut data = key.clone();
            data.push(folded(&"AppData".encode_utf16().collect::<Vec<u16>>()));
            app_data.push(data);
            profiles.push(key);
        }
        for name in ["LOCALAPPDATA", "APPDATA"] {
            app_data.extend(location(name, false).map(|path| path.key()));
        }
        Self {
            known,
            system,
            profiles,
            profile_parents,
            app_data,
        }
    }

    /// Why `path` must not be deleted, if so.
    pub(crate) fn check(&self, path: &WinPath) -> Option<Protected> {
        let Some(first) = path.names.first() else {
            return Some(Protected::DriveRoot);
        };
        if !self.known {
            return Some(Protected::UnknownSystem);
        }
        let dump = folded(&"DumpStack.log".encode_utf16().collect::<Vec<u16>>());
        if first.first() == Some(&u16::from(b'$'))
            || SYSTEM_NAMES.iter().any(|name| is(first, name))
            || folded(first).starts_with(&dump)
        {
            return Some(Protected::System);
        }
        if is(first, "Users") {
            if path.names.len() == 1 {
                return Some(Protected::Profile);
            }
            if let Some(found) = check_profile(path.names.get(1..).unwrap_or_default()) {
                return Some(found);
            }
        }
        let key = path.key();
        // `starts_with` compares whole names here.
        if self
            .system
            .iter()
            .any(|place| key.starts_with(place) || place.starts_with(&key))
        {
            return Some(Protected::System);
        }
        for parent in &self.profile_parents {
            if let Some(rest) = key.strip_prefix(parent.as_slice())
                && let Some(found) = check_profile(rest)
            {
                return Some(found);
            }
        }
        for profile in &self.profiles {
            if let Some(rest) = key.strip_prefix(profile.as_slice())
                && let Some(found) = check_in_profile(rest)
            {
                return Some(found);
            }
        }
        self.profiles
            .iter()
            .chain(&self.app_data)
            .any(|place| place.starts_with(&key))
            .then_some(Protected::Profile)
    }

    /// Whether `path` is in the application data folders, where Windows deletes
    /// permanently even when asked for the Recycle Bin (docs/feasibility.md, section 4).
    pub(crate) fn in_app_data(&self, path: &WinPath) -> bool {
        let by_name = matches!(path.names.as_slice(), [users, _, data, ..]
            if is(users, "Users") && is(data, "AppData"));
        let key = path.key();
        by_name
            || self.app_data.iter().any(|place| key.starts_with(place))
            || self.profile_parents.iter().any(|parent| {
                key.strip_prefix(parent.as_slice())
                    .and_then(|rest| rest.get(1))
                    .is_some_and(|name| is(name, "AppData"))
            })
    }
}

/// `rest` is the path below a folder of profiles. Empty means that folder itself.
fn check_profile(rest: &[Vec<u16>]) -> Option<Protected> {
    let Some((profile, inside)) = rest.split_first() else {
        return Some(Protected::Profile);
    };
    if ["Default", "Default User", "All Users"]
        .iter()
        .any(|name| is(profile, name))
    {
        return Some(Protected::System);
    }
    check_in_profile(inside)
}

/// `inside` is the path below a profile. Empty means the profile itself.
fn check_in_profile(inside: &[Vec<u16>]) -> Option<Protected> {
    let registry = folded(&"NTUSER.".encode_utf16().collect::<Vec<u16>>());
    let vital = match inside {
        [] => true,
        [name] => is(name, "AppData") || folded(name).starts_with(&registry),
        [data, name] => {
            is(data, "AppData")
                && ["Local", "LocalLow", "Roaming"]
                    .iter()
                    .any(|part| is(name, part))
        }
        _ => false,
    };
    vital.then_some(Protected::Profile)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A computer with programs on D: and profiles in an unusual place.
    pub(crate) fn protection() -> Protection {
        with(&[
            ("SystemRoot", r"C:\WINNT"),
            ("ProgramFiles", r"D:\Apps\Installed"),
            ("ProgramData", r"C:\ProgramData"),
            ("USERPROFILE", r"E:\Profiles\me"),
            ("LOCALAPPDATA", r"F:\Data\Local"),
        ])
    }

    fn with(variables: &[(&str, &str)]) -> Protection {
        Protection::from_lookup(|name| {
            variables
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| value.encode_utf16().collect())
        })
    }

    fn path(text: &str) -> WinPath {
        WinPath::parse(&text.encode_utf16().collect::<Vec<u16>>()).expect(text)
    }

    #[test]
    fn protects_system_places_on_every_drive() {
        let protection = protection();
        for text in [
            r"C:\",
            r"X:\",
            r"C:\Windows",
            r"c:\WINDOWS\System32\notepad.exe",
            r"D:\Windows\Temp\x",
            r"C:\Program Files",
            r"C:\program files (x86)\App\a.dll",
            r"C:\ProgramData\x",
            r"C:\System Volume Information",
            r"C:\$Recycle.Bin\S-1-5-21",
            r"C:\$MFT",
            r"C:\$Extend\$UsnJrnl",
            r"C:\Recovery",
            r"C:\Boot\BCD",
            r"C:\EFI",
            r"C:\bootmgr",
            r"C:\PageFile.sys",
            r"C:\hiberfil.sys",
            r"C:\swapfile.sys",
            r"C:\DumpStack.log.tmp",
            r"C:\Users",
            r"C:\Users\someone",
            r"C:\Users\Public",
            r"C:\Users\Default\Desktop\a",
            r"C:\Users\someone\AppData",
            r"C:\Users\someone\AppData\local",
            r"C:\Users\someone\ntuser.dat",
            r"C:\Users\someone\NTUSER.DAT.LOG1",
            r"C:\WINNT\x",
            r"D:\Apps",
            r"D:\apps\installed\tool\x",
            r"E:\Profiles",
            r"E:\Profiles\me",
            r"E:\Profiles\other",
            r"E:\Profiles\me\AppData\Roaming",
            r"F:\Data",
            r"F:\Data\Local",
        ] {
            assert!(protection.check(&path(text)).is_some(), "{text}");
        }
    }

    #[test]
    fn leaves_ordinary_places_alone() {
        let protection = protection();
        for text in [
            r"C:\Windows Kits.txt",
            r"C:\WindowsOld",
            r"C:\projects\target",
            r"C:\Users\someone\Downloads\a.iso",
            r"C:\Users\someone\AppData\Local\Temp",
            r"C:\Users\someone\AppData\Local\npm-cache\x",
            r"C:\projects\Windows",
            r"D:\Apps\Other",
            r"E:\Profiles\me\Downloads",
            r"F:\Data\Local\cache",
        ] {
            assert_eq!(protection.check(&path(text)), None, "{text}");
        }
    }

    #[test]
    fn refuses_everything_when_the_system_folders_are_unknown() {
        let ordinary = path(r"C:\projects\target");
        let cases: [&[(&str, &str)]; 4] = [
            &[],
            &[("SystemRoot", r"C:\Windows")],
            &[("SystemRoot", "Windows"), ("USERPROFILE", r"C:\Users\me")],
            &[
                ("SystemRoot", r"C:\Windows"),
                ("USERPROFILE", r"C:\Users\me"),
                ("ProgramFiles", r"C:\PROGRA~1"),
            ],
        ];
        for variables in cases {
            assert_eq!(
                with(variables).check(&ordinary),
                Some(Protected::UnknownSystem),
                "{variables:?}"
            );
        }
        let network_profile = [
            ("SystemRoot", r"C:\Windows"),
            ("USERPROFILE", r"\\server\me"),
        ];
        assert_eq!(with(&network_profile).check(&ordinary), None);
    }

    #[test]
    fn a_profile_at_the_top_of_a_drive_protects_only_itself() {
        let protection = with(&[("SystemRoot", r"C:\Windows"), ("USERPROFILE", r"D:\me")]);
        assert!(protection.check(&path(r"D:\me")).is_some());
        assert!(protection.check(&path(r"D:\me\AppData")).is_some());
        assert_eq!(protection.check(&path(r"D:\games")), None);
    }

    #[test]
    fn knows_the_application_data_folders() {
        let protection = protection();
        for text in [
            r"C:\Users\someone\AppData\Local\Temp\x",
            r"D:\users\other\appdata\LocalLow\x",
            r"E:\Profiles\other\AppData\x",
            r"F:\Data\Local\x",
        ] {
            assert!(protection.in_app_data(&path(text)), "{text}");
        }
        for text in [r"C:\AppData\x", r"C:\Users\someone\Documents\AppData\x"] {
            assert!(!protection.in_app_data(&path(text)), "{text}");
        }
    }
}
