//! Copying text to the clipboard.

use crate::error::PlatformError;

/// Puts UTF-16 text on the clipboard.
///
/// WinRT accepts this only on a thread with a user interface whose window is in the
/// foreground, so unlike the storage functions it belongs on the UI thread. It is short.
/// On platforms other than Windows it returns [`PlatformError::Unsupported`].
pub fn set_text(text: &[u16]) -> Result<(), PlatformError> {
    imp::set_text(text)
}

#[cfg(windows)]
mod imp {
    use windows::ApplicationModel::DataTransfer::{Clipboard, DataPackage};
    use windows::core::HSTRING;

    use crate::error::PlatformError;

    fn failed(error: windows::core::Error) -> PlatformError {
        PlatformError::WinRt {
            code: error.code().0,
            message: error.message(),
        }
    }

    pub fn set_text(text: &[u16]) -> Result<(), PlatformError> {
        let package = DataPackage::new().map_err(failed)?;
        package.SetText(&HSTRING::from_wide(text)).map_err(failed)?;
        Clipboard::SetContent(&package).map_err(failed)?;
        // Without a flush the text disappears with the program. The copy itself has already
        // succeeded, so a failure here is not worth an error message.
        _ = Clipboard::Flush();
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::error::PlatformError;

    pub fn set_text(_text: &[u16]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported)
    }
}
