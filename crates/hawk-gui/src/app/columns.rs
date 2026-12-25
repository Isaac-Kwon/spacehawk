//! How the columns of a list share its width: names get the most, and a narrow list gives
//! up its least important columns instead of its names.

/// Left and right padding of a row, with the bar that marks the selection.
const PADDING: f64 = 12.0;
/// Space between two columns.
pub(crate) const SPACING: f64 = 4.0;
/// The width of names is rounded down to a multiple of this, so that dragging a panel
/// border does not rebuild the rows for every pixel.
const NAME_STEP: f64 = 8.0;

/// What a column behind the names asks for, in device independent pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Room {
    /// The width where there is enough space.
    pub(crate) full: f64,
    /// The width that still shows the usual values.
    pub(crate) least: f64,
    /// Columns with a higher number go first when the space runs out; 0 always stays.
    pub(crate) give_up: u8,
}

impl Room {
    pub(crate) const fn new(full: f64, least: f64, give_up: u8) -> Self {
        Self {
            full,
            least,
            give_up,
        }
    }
}

/// How much of the list the names should have before other columns shrink or go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NameRoom {
    /// A share of the width.
    Share(f64),
    /// A fixed width, for names that are always short.
    Width(f64),
}

/// The columns that fit.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    /// Position and width of every column that is shown, without the names.
    pub(crate) shown: Vec<(usize, f64)>,
    /// About how much is left for the names.
    pub(crate) name: f64,
}

/// Divides `width` between the names and the other columns.
pub(crate) fn layout(width: f64, name: NameRoom, columns: &[Room]) -> Layout {
    let inner = (width - PADDING).max(0.0);
    let wanted = match name {
        NameRoom::Share(share) => inner * share,
        NameRoom::Width(width) => width,
    };
    let all = |size: fn(&Room) -> f64| -> Vec<(usize, f64)> {
        columns.iter().map(size).enumerate().collect()
    };
    let left = |shown: &[(usize, f64)]| {
        let used: f64 = shown.iter().map(|(_, width)| width + SPACING).sum();
        inner - used
    };
    let mut shown = all(|room| room.full);
    if left(&shown) < wanted {
        shown = all(|room| room.least);
    }
    while left(&shown) < wanted {
        let rank = |position: usize| columns.get(position).map_or(0, |room| room.give_up);
        let next = shown
            .iter()
            .map(|&(position, _)| position)
            .filter(|&position| rank(position) > 0)
            .max_by_key(|&position| rank(position));
        let Some(next) = next else {
            break;
        };
        shown.retain(|&(position, _)| position != next);
    }
    Layout {
        name: (left(&shown).max(0.0) / NAME_STEP).floor() * NAME_STEP,
        shown,
    }
}

/// Cuts the start off a path that is wider than `units` average characters, because its end
/// says more. Characters outside of ASCII count twice, as Korean ones are that wide.
pub(crate) fn end_of_path(path: &str, units: usize) -> String {
    let cost = |c: char| if c.is_ascii() { 1 } else { 2 };
    let whole: usize = path.chars().map(cost).sum();
    if whole <= units {
        return path.to_string();
    }
    let mut used = 1;
    let mut start = path.len();
    for (index, c) in path.char_indices().rev() {
        used += cost(c);
        if used > units {
            break;
        }
        start = index;
    }
    let tail = path.get(start..).unwrap_or(path);
    // Whole names read better, unless the last one alone is too long.
    let tail = tail
        .find('\\')
        .filter(|&at| at + 1 < tail.len())
        .and_then(|at| tail.get(at..))
        .unwrap_or(tail);
    format!("\u{2026}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: [Room; 3] = [
        Room::new(100.0, 80.0, 0),
        Room::new(100.0, 70.0, 2),
        Room::new(100.0, 90.0, 1),
    ];

    fn positions(width: f64) -> Vec<usize> {
        let layout = layout(width, NameRoom::Share(0.4), &COLUMNS);
        layout.shown.iter().map(|&(position, _)| position).collect()
    }

    #[test]
    fn a_narrow_list_shrinks_columns_and_then_gives_them_up_in_order() {
        let wide = layout(1012.0, NameRoom::Share(0.4), &COLUMNS);
        assert_eq!(wide.shown, [(0, 100.0), (1, 100.0), (2, 100.0)]);
        assert_eq!(wide.name, 688.0);
        let narrower = layout(462.0, NameRoom::Share(0.4), &COLUMNS);
        assert_eq!(narrower.shown, [(0, 80.0), (1, 70.0), (2, 90.0)]);
        assert_eq!(positions(400.0), [0, 2]);
        assert_eq!(positions(250.0), [0]);
        for width in [0.0, 1.0, f64::MIN_POSITIVE] {
            assert_eq!(positions(width), [0], "{width}");
            let layout = layout(width, NameRoom::Width(100.0), &COLUMNS);
            assert!(layout.name >= 0.0);
        }
    }

    #[test]
    fn names_never_shrink_when_the_list_grows_unless_a_column_returns() {
        let mut last = layout(0.0, NameRoom::Share(0.45), &COLUMNS);
        for width in 1..1500 {
            let next = layout(f64::from(width), NameRoom::Share(0.45), &COLUMNS);
            assert!(next.shown.len() >= last.shown.len(), "{width}");
            if next.shown == last.shown {
                assert!(next.name >= last.name, "{width}");
            }
            last = next;
        }
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(end_of_path(r"C:\a", 10), r"C:\a");
        assert_eq!(
            end_of_path(r"C:\Program Files\node\x", 12),
            "\u{2026}\\node\\x"
        );
        assert_eq!(end_of_path(r"C:\averylongname", 6), "\u{2026}gname");
        assert_eq!(end_of_path(r"C:\한글한글\가나", 9), "\u{2026}\\가나");
        assert_eq!(end_of_path("", 0), "");
        assert_eq!(end_of_path("ab", 0), "\u{2026}");
    }
}
