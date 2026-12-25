//! The content of the details dialog. It only shows, and offers nothing to do.

use windows_reactor::*;

use super::chrome::heading;
use super::root::Ui;
use crate::app::details::{Details, Listed, sheet};
use crate::app::i18n::{Text, t};
use crate::app::state::AppState;

/// What the title bar of the window and the title, the button and the borders of the dialog
/// take away from the height of the window.
const AROUND: f64 = 250.0;
/// Fits the smallest window; a tall window does not need a taller dialog than the second.
const HEIGHTS: (f64, f64) = (180.0, 560.0);
const TITLES: f64 = 130.0;

pub(super) fn content(state: &AppState, details: &Details, ui: &Ui) -> Vec<View> {
    let lang = state.lang;
    let sheet = sheet(state, details);
    let name = sheet.rows.first().map_or("", |(_, name)| name.as_str());

    let mut parts: Vec<View> = Vec::new();
    for (title, value) in &sheet.rows {
        let title = t(lang, *title);
        parts.push(
            Grid::new()
                .columns([GridLength::Pixel(TITLES), GridLength::STAR])
                .column_spacing(8.0)
                .children((
                    text(title).opacity(0.8),
                    text(value)
                        .grid_column(1)
                        .is_text_selection_enabled(true)
                        .automation_name(format!("{title}: {value}")),
                ))
                .into(),
        );
    }
    for &note in &sheet.notes {
        parts.push(text(t(lang, note)).font_size(12.0).into());
    }
    for (title, lines) in [
        (Text::LargestInside, &sheet.largest),
        (Text::ExtensionsInside, &sheet.extensions),
    ] {
        if !details.searching && lines.is_empty() {
            continue;
        }
        parts.push(heading(t(lang, title)).into());
        if details.searching {
            parts.push(text(t(lang, Text::Searching)).into());
        }
        parts.extend(lines.iter().map(line));
    }
    // A tab stop, so that the arrow keys scroll.
    let body = Border::new()
        .is_tab_stop(true)
        .automation_name(name)
        .content(
            StackPanel::new()
                .spacing(6.0)
                // Keeps the text clear of the scroll bar.
                .margin(Thickness::new(0.0, 0.0, 16.0, 0.0))
                .children(parts),
        );
    let height = (ui.split.window.height - AROUND).clamp(HEIGHTS.0, HEIGHTS.1);
    vec![ScrollViewer::new().max_height(height).content(body).into()]
}

fn line(line: &Listed) -> View {
    let spoken = [&line.name, &line.files, &line.allocated];
    let spoken: Vec<&str> = spoken
        .into_iter()
        .map(String::as_str)
        .filter(|text| !text.is_empty())
        .collect();
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto, GridLength::Pixel(84.0)])
        .column_spacing(8.0)
        .children((
            text(&line.name)
                .is_text_selection_enabled(true)
                .automation_name(spoken.join(", ")),
            text(&line.files).grid_column(1).opacity(0.8),
            text(&line.allocated)
                .grid_column(2)
                .text_alignment(TextAlignment::Right),
        ))
        .into()
}

fn text(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .text_wrapping(TextWrapping::Wrap)
}
