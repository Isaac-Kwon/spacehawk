//! Thin safe wrappers over WinRT storage APIs.
//!
//! Every function here is **blocking**: it calls `.join()` on a WinRT asynchronous
//! operation and must never run on the UI thread.
//!
//! Paths must be absolute; a `\\?\` prefix is removed before the call. On platforms
//! other than Windows every function returns [`PlatformError::Unsupported`].

use std::path::Path;

use crate::error::PlatformError;

/// Deletes a file with `StorageDeleteOption::Default`, which means "to the Recycle Bin
/// when the volume has one". **Blocking.**
///
/// Warning: where no Recycle Bin exists (for example many removable and network drives),
/// Windows deletes the file **permanently and silently**. Milestone M5 must detect that
/// case *before* calling this function (KICKOFF rule 2).
pub fn recycle_file(path: &Path) -> Result<(), PlatformError> {
    imp::recycle_file(path)
}

/// What [`delete_item`] asks Windows to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMode {
    /// `StorageDeleteOption::Default`. Windows may still delete permanently without
    /// saying so (see [`recycle_file`]): prove beforehand that it recycles there.
    Recycle,
    /// `StorageDeleteOption::PermanentDelete`.
    Permanent,
}

/// Deletes a file, or a folder with its contents. **Blocking.**
///
/// Fails without deleting when the object Windows opened reports another path than
/// `path`, for example because `path` contains a short (8.3) name. The caller must have
/// ruled out links: how `DeleteAsync` treats them is not documented.
pub fn delete_item(path: &Path, is_dir: bool, mode: DeleteMode) -> Result<(), PlatformError> {
    imp::delete_item(path, is_dir, mode)
}

/// The `System.FileAllocationSize` property of a file, in bytes. **Blocking.**
pub fn file_allocation_size(path: &Path) -> Result<u64, PlatformError> {
    imp::file_allocation_size(path)
}

/// `(capacity, free)` in bytes of the volume holding the folder `root` (such as `C:\`),
/// from `System.Capacity` and `System.FreeSpace`. **Blocking.**
pub fn volume_space(root: &Path) -> Result<(u64, u64), PlatformError> {
    imp::volume_space(root)
}

/// The file system name of the volume holding the folder `root`, such as `NTFS`, from
/// the `System.Volume.FileSystem` property. **Blocking.**
pub fn volume_file_system(root: &Path) -> Result<String, PlatformError> {
    imp::volume_file_system(root)
}

/// The display languages of the Windows user as tags such as `ko-KR`, best first.
pub fn preferred_languages() -> Result<Vec<String>, PlatformError> {
    imp::preferred_languages()
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use windows::Foundation::Collections::{IIterable, IMap};
    use windows::Foundation::{IPropertyValue, PropertyType};
    use windows::Storage::FileProperties::StorageItemContentProperties;
    use windows::Storage::{StorageDeleteOption, StorageFile, StorageFolder};
    use windows::System::UserProfile::GlobalizationPreferences;
    use windows::core::{HSTRING, IInspectable, Interface};

    use super::DeleteMode;
    use crate::error::PlatformError;
    use crate::path::plain_path;
    use crate::recycle_bin::same_path;

    fn failed(error: windows::core::Error) -> PlatformError {
        PlatformError::WinRt {
            code: error.code().0,
            message: error.message(),
        }
    }

    fn winrt_path(path: &Path) -> Result<HSTRING, PlatformError> {
        let plain = plain_path(path);
        if !plain.is_absolute() {
            return Err(PlatformError::InvalidInput(format!(
                "path is not absolute: {}",
                plain.display()
            )));
        }
        Ok(HSTRING::from(plain.as_path()))
    }

    fn file(path: &Path) -> Result<StorageFile, PlatformError> {
        StorageFile::GetFileFromPathAsync(&winrt_path(path)?)
            .map_err(failed)?
            .join()
            .map_err(failed)
    }

    pub fn recycle_file(path: &Path) -> Result<(), PlatformError> {
        file(path)?
            .DeleteAsync(StorageDeleteOption::Default)
            .map_err(failed)?
            .join()
            .map_err(failed)
    }

    pub fn delete_item(path: &Path, is_dir: bool, mode: DeleteMode) -> Result<(), PlatformError> {
        let wanted = winrt_path(path)?;
        let option = match mode {
            DeleteMode::Recycle => StorageDeleteOption::Default,
            DeleteMode::Permanent => StorageDeleteOption::PermanentDelete,
        };
        let deletion = if is_dir {
            let folder = StorageFolder::GetFolderFromPathAsync(&wanted)
                .map_err(failed)?
                .join()
                .map_err(failed)?;
            check_same(&folder.Path().map_err(failed)?, &wanted)?;
            folder.DeleteAsync(option)
        } else {
            let file = file(path)?;
            check_same(&file.Path().map_err(failed)?, &wanted)?;
            file.DeleteAsync(option)
        };
        deletion.map_err(failed)?.join().map_err(failed)
    }

    fn check_same(opened: &HSTRING, wanted: &HSTRING) -> Result<(), PlatformError> {
        if same_path(opened, wanted) {
            Ok(())
        } else {
            Err(PlatformError::InvalidInput(format!(
                "Windows opened {} instead of {}",
                opened.to_string_lossy(),
                wanted.to_string_lossy()
            )))
        }
    }

    pub fn file_allocation_size(path: &Path) -> Result<u64, PlatformError> {
        let properties = file(path)?.Properties().map_err(failed)?;
        let [size] = retrieve(&properties, ["System.FileAllocationSize"])?;
        Ok(size)
    }

    fn folder_properties(path: &Path) -> Result<StorageItemContentProperties, PlatformError> {
        let folder = StorageFolder::GetFolderFromPathAsync(&winrt_path(path)?)
            .map_err(failed)?
            .join()
            .map_err(failed)?;
        folder.Properties().map_err(failed)
    }

    pub fn volume_space(root: &Path) -> Result<(u64, u64), PlatformError> {
        let properties = folder_properties(root)?;
        let [capacity, free] = retrieve(&properties, ["System.Capacity", "System.FreeSpace"])?;
        Ok((capacity, free))
    }

    pub fn volume_file_system(root: &Path) -> Result<String, PlatformError> {
        const NAME: &str = "System.Volume.FileSystem";
        let map = retrieve_map(&folder_properties(root)?, &[NAME])?;
        let value = lookup(&map, NAME)?;
        match value.Type().map_err(failed)? {
            PropertyType::String => value
                .GetString()
                .map(|text| text.to_string_lossy())
                .map_err(failed),
            other => Err(unexpected_type(NAME, other)),
        }
    }

    pub fn preferred_languages() -> Result<Vec<String>, PlatformError> {
        let languages = GlobalizationPreferences::Languages().map_err(failed)?;
        let count = languages.Size().map_err(failed)?;
        (0..count)
            .map(|index| {
                let tag = languages.GetAt(index).map_err(failed)?;
                Ok(tag.to_string_lossy())
            })
            .collect()
    }

    /// Retrieves numeric properties by name, in the order asked for.
    fn retrieve<const N: usize>(
        properties: &StorageItemContentProperties,
        names: [&str; N],
    ) -> Result<[u64; N], PlatformError> {
        let map = retrieve_map(properties, &names)?;
        let mut values = [0; N];
        for (value, name) in values.iter_mut().zip(names) {
            *value = lookup_u64(&map, name)?;
        }
        Ok(values)
    }

    fn retrieve_map(
        properties: &StorageItemContentProperties,
        names: &[&str],
    ) -> Result<IMap<HSTRING, IInspectable>, PlatformError> {
        let wanted: Vec<HSTRING> = names.iter().map(|&name| HSTRING::from(name)).collect();
        let wanted = IIterable::<HSTRING>::from(wanted);
        properties
            .RetrievePropertiesAsync(&wanted)
            .map_err(failed)?
            .join()
            .map_err(failed)
    }

    fn unexpected_type(name: &str, kind: PropertyType) -> PlatformError {
        PlatformError::Malformed(format!(
            "property {name} has unexpected type PropertyType({})",
            kind.0
        ))
    }

    fn lookup(
        map: &IMap<HSTRING, IInspectable>,
        name: &str,
    ) -> Result<IPropertyValue, PlatformError> {
        let key = HSTRING::from(name);
        if !map.HasKey(&key).map_err(failed)? {
            return Err(PlatformError::Malformed(format!(
                "property {name} was not returned"
            )));
        }
        // A property without a value comes back as a null object, reported as an error.
        let boxed = map.Lookup(&key).map_err(|error| {
            PlatformError::Malformed(format!("property {name} has no value: {error:?}"))
        })?;
        boxed.cast().map_err(|_| {
            let class = boxed
                .GetRuntimeClassName()
                .map(|class| class.to_string_lossy())
                .unwrap_or_default();
            PlatformError::Malformed(format!(
                "property {name} is not a simple value (runtime class '{class}')"
            ))
        })
    }

    fn lookup_u64(map: &IMap<HSTRING, IInspectable>, name: &str) -> Result<u64, PlatformError> {
        let value = lookup(map, name)?;
        match value.Type().map_err(failed)? {
            PropertyType::UInt64 => value.GetUInt64().map_err(failed),
            PropertyType::UInt32 => value.GetUInt32().map(u64::from).map_err(failed),
            other => Err(unexpected_type(name, other)),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    use super::DeleteMode;
    use crate::error::PlatformError;

    pub fn delete_item(
        _path: &Path,
        _is_dir: bool,
        _mode: DeleteMode,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn recycle_file(_path: &Path) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn file_allocation_size(_path: &Path) -> Result<u64, PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn volume_space(_root: &Path) -> Result<(u64, u64), PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn volume_file_system(_root: &Path) -> Result<String, PlatformError> {
        Err(PlatformError::Unsupported)
    }

    pub fn preferred_languages() -> Result<Vec<String>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}
