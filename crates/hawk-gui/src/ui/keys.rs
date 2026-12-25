//! The keys of the lists and the treemap.

use windows_reactor::{InputModifiers, KeyEventInfo, VirtualKey};

use crate::app::rows::Key;

const F5: VirtualKey = VirtualKey(0x74);

/// What a key press in a list asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListKey {
    /// Moves the selection, or opens and closes folders.
    Move(Key),
    /// `Enter`
    Activate,
    /// `Backspace`
    GoUp,
    /// `Ctrl+C`
    CopyPath,
    /// `Del`. There is no key for permanent deletion on purpose.
    Recycle,
}

impl ListKey {
    pub(crate) fn from_event(info: &KeyEventInfo) -> Option<Self> {
        let with = |modifier| info.modifiers.contains(modifier);
        if with(InputModifiers::ALT) || with(InputModifiers::WINDOWS) {
            return None;
        }
        if with(InputModifiers::CONTROL) {
            return (info.key == VirtualKey::C && !with(InputModifiers::SHIFT))
                .then_some(Self::CopyPath);
        }
        // Shift+Del means "delete permanently" elsewhere, so it must not do anything here.
        if with(InputModifiers::SHIFT) {
            return None;
        }
        Some(match info.key {
            VirtualKey::UP => Self::Move(Key::Up),
            VirtualKey::DOWN => Self::Move(Key::Down),
            VirtualKey::PAGE_UP => Self::Move(Key::PageUp),
            VirtualKey::PAGE_DOWN => Self::Move(Key::PageDown),
            VirtualKey::HOME => Self::Move(Key::Home),
            VirtualKey::END => Self::Move(Key::End),
            VirtualKey::LEFT => Self::Move(Key::Left),
            VirtualKey::RIGHT => Self::Move(Key::Right),
            VirtualKey::ENTER => Self::Activate,
            VirtualKey::BACK => Self::GoUp,
            VirtualKey::DELETE => Self::Recycle,
            _ => return None,
        })
    }

    /// Whether the treemap takes this key. The others belong to the buttons above the map.
    pub(crate) fn is_for_map(self) -> bool {
        matches!(self, Self::GoUp | Self::CopyPath | Self::Recycle)
    }
}

pub(crate) fn is_refresh(info: &KeyEventInfo) -> bool {
    info.key == F5 && info.modifiers == InputModifiers::NONE
}

/// `Ctrl+F`
pub(crate) fn is_find(info: &KeyEventInfo) -> bool {
    info.key == VirtualKey::F && info.modifiers == InputModifiers::CONTROL
}

/// The new position in a flat list with `count` rows, of which `page` are visible.
pub(crate) fn moved(key: Key, current: Option<usize>, count: usize, page: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let page = page.max(1);
    let target = match (key, current) {
        (Key::Left | Key::Right, _) => return None,
        (Key::Home, _) => 0,
        (Key::End, _) => last,
        (_, None) => 0,
        (Key::Up, Some(index)) => index.saturating_sub(1),
        (Key::Down, Some(index)) => index.saturating_add(1),
        (Key::PageUp, Some(index)) => index.saturating_sub(page),
        (Key::PageDown, Some(index)) => index.saturating_add(page),
    };
    let target = target.min(last);
    (current != Some(target)).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_stay_inside_the_list() {
        assert_eq!(moved(Key::Down, None, 0, 5), None);
        assert_eq!(moved(Key::Down, None, 3, 5), Some(0));
        assert_eq!(moved(Key::Up, Some(0), 3, 5), None);
        assert_eq!(moved(Key::Down, Some(1), 3, 5), Some(2));
        assert_eq!(moved(Key::Down, Some(2), 3, 5), None);
        assert_eq!(moved(Key::PageDown, Some(1), 100, 5), Some(6));
        assert_eq!(moved(Key::PageUp, Some(2), 100, 5), Some(0));
        assert_eq!(moved(Key::PageDown, Some(2), 100, 0), Some(3));
        assert_eq!(moved(Key::End, Some(0), 100, 5), Some(99));
        // The list became shorter than the old position.
        assert_eq!(moved(Key::Down, Some(50), 10, 5), Some(9));
        assert_eq!(moved(Key::Left, Some(1), 3, 5), None);
    }
}
