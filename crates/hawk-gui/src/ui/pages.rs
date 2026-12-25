//! The panels: the tabs at the top right with the hints and the breakdown of the used
//! space, and the treemap at the bottom.

use std::sync::Arc;

use windows_reactor::*;

use super::chrome::{entry_menu, heading};
use super::keys::ListKey;
use super::list::RowList;
use super::root::{Message, Root, Ui};
use super::treemap::{TreemapInput, TreemapView};
use super::{basket, changes, cleanup, search};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::state::{Accuracy, Action, AppState, PartSummary, Tab};
use crate::app::view::{accuracy_text, hint_texts, usage_lines, with_detail};

pub(super) const HELP_HEIGHT: f64 = 84.0;
/// A few lines of help above or below a list; more of it scrolls.
pub(super) const NOTE_HEIGHT: f64 = 40.0;
/// A list keeps at least this height, which is a few rows.
pub(super) const LEAST_LIST: f64 = 80.0;

const TABS: [(Tab, Text); 7] = [
    (Tab::Extensions, Text::Extensions),
    (Tab::LargeFiles, Text::LargeFiles),
    (Tab::Search, Text::SearchTab),
    (Tab::Hints, Text::CleanupTab),
    (Tab::Basket, Text::Basket),
    (Tab::Changes, Text::Changes),
    (Tab::Reconciliation, Text::Reconciliation),
];

/// The tab with this caption.
pub(crate) fn tab_of(lang: Lang, caption: &str) -> Option<Tab> {
    TABS.into_iter()
        .find(|&(_, text)| t(lang, text) == caption)
        .map(|(tab, _)| tab)
}

pub(crate) fn tabs(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> Grid {
    let lang = state.lang;
    let captions: Vec<View> = TABS
        .into_iter()
        .map(|(tab, text)| {
            SelectorBarItem::new()
                .text(t(lang, text))
                .is_selected(state.tab == tab)
                .into()
        })
        .collect();
    let bar = SelectorBar::new()
        .items(captions)
        .on_selected_text_changed(context.callback(Message::Tab));
    // In a narrow panel the last captions are reached by scrolling.
    let bar = ScrollViewer::new()
        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Auto)
        .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
        .content(bar);
    // Keys, so that changing the tab makes a new list instead of reusing the old one.
    let page: View = match state.tab {
        Tab::Extensions => {
            component::<RowList>("extensions", ui.sources.extensions(state, context)).into()
        }
        Tab::LargeFiles => component::<RowList>("files", ui.sources.files(state, context)).into(),
        Tab::Search => search::page(state, ui, context),
        Tab::Hints => cleanup::page(state, ui, context),
        Tab::Basket => basket::page(state, ui, context),
        Tab::Changes => changes::page(state, ui, context),
        Tab::Reconciliation => usage(state, context),
    };
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((bar, Border::new().grid_row(1).content(page)))
}

pub(super) fn hints(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let help = ui
        .sources
        .hint_group()
        .and_then(|group| state.hints.get(group))
        .map_or("", |group| t(lang, hint_texts(group.kind).1));
    let text = |text: &str| {
        TextBlock::new()
            .text(text)
            .font_size(12.0)
            .margin(Thickness::uniform(6.0))
            .text_wrapping(TextWrapping::Wrap)
    };
    let list = component::<RowList>("hints", ui.sources.hints(state, context));
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .children((
            text(t(lang, Text::HintsHelp)),
            Border::new().grid_row(1).content(list),
            // Long explanations scroll, so that the list keeps its place.
            ScrollViewer::new()
                .grid_row(2)
                .max_height(HELP_HEIGHT)
                .content(text(help).automation_live_setting(AutomationLiveSetting::Polite)),
        ))
        .into()
}

/// The breakdown of the used space, one section for each drive.
fn usage(state: &AppState, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let mut sections: Vec<View> = Vec::new();
    if state.reconciliation_stale {
        sections.push(wrapped(t(lang, Text::ReconcileStale)).into());
    }
    for part in &state.parts {
        sections.push(usage_of(lang, part));
    }
    let is_known = state
        .parts
        .iter()
        .any(|part| matches!(part.reconciliation, Some(Ok(_))));
    let toggle = |text, checked: bool| {
        CheckBox::new()
            .content(t(lang, text))
            .is_checked(checked)
            .is_enabled(is_known)
    };
    sections.push(heading(t(lang, Text::Treemap)).into());
    sections.push(
        CheckBox::new()
            .content(t(lang, Text::FolderBlocks))
            .is_checked(state.treemap_blocks)
            .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                Message::Act(Action::SetTreemapBlocks(checked.unwrap_or_default()))
            }))
            .into(),
    );
    sections.push(
        CheckBox::new()
            .content(t(lang, Text::ColorByAge))
            .is_checked(state.treemap_age)
            .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                Message::Act(Action::SetTreemapAge(checked.unwrap_or_default()))
            }))
            .into(),
    );
    sections.push(
        toggle(Text::ShowFreeSpace, state.show_free)
            .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                Message::Act(Action::SetShowFree(checked.unwrap_or_default()))
            }))
            .into(),
    );
    sections.push(
        toggle(Text::ShowUnexplained, state.show_unexplained)
            .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                Message::Act(Action::SetShowUnexplained(checked.unwrap_or_default()))
            }))
            .into(),
    );
    if !is_known {
        sections.push(small(t(lang, Text::TreemapSpaceHelp)).into());
    }
    ScrollViewer::new()
        .content(
            StackPanel::new()
                .spacing(8.0)
                .margin(Thickness::uniform(8.0))
                .children(sections),
        )
        .into()
}

fn wrapped(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .text_wrapping(TextWrapping::Wrap)
}

fn usage_of(lang: Lang, part: &PartSummary) -> View {
    let mut rows: Vec<View> = vec![heading(&part.root.display().to_string()).into()];
    if let Some(failure) = &part.failure {
        rows.push(wrapped(&with_detail(t(lang, Text::ScanFailed), failure)).into());
        return StackPanel::new().spacing(4.0).children(rows).into();
    }
    rows.push(wrapped(t(lang, accuracy_text(part.accuracy))).into());
    if let Some(reason) = &part.fallback {
        rows.push(wrapped(&with_detail(t(lang, Text::FellBack), reason)).into());
    }
    if part.accuracy != Accuracy::Exact {
        rows.push(small(t(lang, Text::EstimatedHelp)).into());
    }
    match &part.reconciliation {
        Some(Ok(drive)) => {
            for line in usage_lines(lang, drive) {
                let spoken = format!("{}: {}, {}", line.title, line.size, line.certainty);
                rows.push(
                    Grid::new()
                        .columns([GridLength::Star(2.0), GridLength::STAR, GridLength::STAR])
                        .column_spacing(8.0)
                        .children((
                            wrapped(line.title).automation_name(spoken),
                            wrapped(&line.size)
                                .grid_column(1)
                                .text_alignment(TextAlignment::Right),
                            wrapped(line.certainty).grid_column(2),
                        ))
                        .into(),
                );
                if !line.note.is_empty() {
                    rows.push(small(&line.note).into());
                }
            }
            if drive.unexplained < 0 {
                rows.push(wrapped(t(lang, Text::ReconcileNegative)).into());
            }
        }
        Some(Err(reason)) => {
            let text = with_detail(t(lang, Text::ReconcileFailed), reason);
            rows.push(wrapped(&text).into());
        }
        None => {}
    }
    StackPanel::new().spacing(4.0).children(rows).into()
}

fn small(text: &str) -> TextBlock {
    wrapped(text)
        .font_size(11.0)
        .margin(Thickness::new(12.0, 0.0, 0.0, 4.0))
}

pub(crate) fn tree(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> Border {
    Border::new().content(component::<RowList>(
        "tree",
        ui.sources.tree(state, context),
    ))
}

pub(crate) fn map(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let help = if state.treemap_blocks {
        Text::TreemapBlocksHelp
    } else {
        Text::TreemapHelp
    };
    let Some(tree) = &state.tree else {
        return wrapped(t(state.lang, help))
            .margin(Thickness::uniform(12.0))
            .into();
    };
    let folder = String::from_utf16_lossy(&tree.path_wide(state.zoom));
    let allocated = i18n::size(tree.total_allocated(state.zoom));
    let colors = if state.treemap_age {
        Text::ColorsShowAge
    } else {
        Text::ColorsShowExtension
    };
    let name = format!(
        "{}. {}",
        fill(state.lang, Text::AccessibleTreemap, &[&folder, &allocated]),
        t(state.lang, colors)
    );
    let input = TreemapInput {
        lang: state.lang,
        tree: Arc::clone(tree),
        revision: state.tree_revision,
        zoom: state.zoom,
        selected: state.selected,
        highlight: state.extension_highlight.clone(),
        free: state.treemap_free(),
        unexplained: state.treemap_unexplained(),
        dark: ui.dark,
        by_age: state.treemap_age,
        blocks: state.treemap_blocks.then(|| Arc::clone(&state.open_blocks)),
        on_event: context.callback(Message::Map),
    };
    let sender = context.sender();
    let keys = RoutedCallback::new(move |info: KeyEventInfo| {
        ListKey::from_event(&info)
            .filter(|key| key.is_for_map())
            .is_some_and(|key| sender.send(Message::MapKey(key)))
    });
    Border::new()
        .is_tab_stop(true)
        .focus_on_pointer_release(true)
        .automation_name(name)
        .automation_help_text(t(state.lang, help))
        .on_preview_key_down(keys)
        .content(component::<TreemapView>("map", input))
        .menu(entry_menu(state, true, context))
}
