//! The parts around the panels: top bar, filter fields, notice, status bar and menus.

use hawk_actions::How;
use hawk_model::NodeKind;
use windows_reactor::*;

use super::root::{Message, Root, Ui};
use crate::app::basket::BasketAction;
use crate::app::details::DetailsAction;
use crate::app::i18n::{Text, fill, t};
use crate::app::state::{Action, AppState, ExportFormat, FilterField, ScanPhase, SimpleDialog};
use crate::app::view::{notice_text, selection_text, status_text, usage_summary};

/// What the items of all menus do. The keys of the items are the names below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    ShowInExplorer,
    CopyPath,
    OpenTerminal,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    RefreshSelected,
    RefreshAll,
    AddToBasket,
    Recycle,
    Permanent,
    ExportCsv,
    ExportJson,
    Settings,
    ClearHighlight,
    /// Switches the colours of the treemap between age and extension.
    TreemapColors,
    /// Switches the treemap between folder blocks and all files.
    TreemapBlocks,
    /// Splits the selected folder in the block view, or merges it again.
    ToggleBlock,
    Details,
}

impl Command {
    const ALL: [Self; 19] = [
        Self::ShowInExplorer,
        Self::CopyPath,
        Self::OpenTerminal,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::RefreshSelected,
        Self::RefreshAll,
        Self::AddToBasket,
        Self::Recycle,
        Self::Permanent,
        Self::ExportCsv,
        Self::ExportJson,
        Self::Settings,
        Self::ClearHighlight,
        Self::TreemapColors,
        Self::TreemapBlocks,
        Self::ToggleBlock,
        Self::Details,
    ];

    fn facts(self) -> (&'static str, Text) {
        match self {
            Self::ShowInExplorer => ("explorer", Text::ShowInExplorer),
            Self::CopyPath => ("copy", Text::CopyPath),
            Self::OpenTerminal => ("terminal", Text::OpenTerminal),
            Self::ZoomIn => ("zoom-in", Text::ZoomIn),
            Self::ZoomOut => ("zoom-out", Text::ZoomOut),
            Self::ZoomReset => ("zoom-reset", Text::ZoomReset),
            Self::RefreshSelected => ("refresh-selected", Text::RefreshSelected),
            Self::RefreshAll => ("refresh-all", Text::RefreshAll),
            Self::AddToBasket => ("basket", Text::AddToBasket),
            Self::Recycle => ("recycle", Text::MoveToRecycleBin),
            Self::Permanent => ("permanent", Text::DeletePermanently),
            Self::ExportCsv => ("export-csv", Text::ExportCsv),
            Self::ExportJson => ("export-json", Text::ExportJson),
            Self::Settings => ("settings", Text::Settings),
            Self::ClearHighlight => ("clear-highlight", Text::ClearHighlight),
            Self::TreemapColors => ("treemap-colors", Text::ColorByAge),
            Self::TreemapBlocks => ("treemap-blocks", Text::FolderBlocks),
            Self::ToggleBlock => ("toggle-block", Text::SplitBlock),
            Self::Details => ("details", Text::Details),
        }
    }

    pub(crate) fn from_key(key: &Key) -> Option<Self> {
        let name = key.as_str()?;
        Self::ALL
            .into_iter()
            .find(|command| command.facts().0 == name)
    }

    fn item(self, state: &AppState, enabled: bool) -> MenuItem {
        let (key, text) = match self.facts() {
            // Menus have no check marks, so the item names what it changes to.
            (key, Text::ColorByAge) if state.treemap_age => (key, Text::ColorByExtension),
            (key, Text::FolderBlocks) if state.treemap_blocks => (key, Text::FullTreemap),
            (key, Text::SplitBlock) if is_split(state) => (key, Text::MergeBlock),
            facts => facts,
        };
        let label = t(state.lang, text);
        if enabled {
            MenuItem::item(key, label)
        } else {
            MenuItem::disabled(key, label)
        }
    }
}

fn is_split(state: &AppState) -> bool {
    state
        .selected
        .is_some_and(|id| state.open_blocks.contains(&id))
}

/// The context menu of the folder tree, the large files, the hints and the treemap.
///
/// `on_entry` is false only when something else than an entry is marked in the list. An
/// empty selection does not count, because the right click that opens the menu makes one.
pub(crate) fn entry_menu(state: &AppState, on_entry: bool, context: &ViewContext<Root>) -> Menu {
    let quiet = on_entry && !state.is_busy();
    let is_file = state
        .tree
        .as_ref()
        .zip(state.selected)
        .is_some_and(|(tree, id)| tree.kind(id) == NodeKind::File);
    let is_zoomed = state.selected == Some(state.zoom);
    let on_block = on_entry && state.treemap_blocks && !is_file && !is_zoomed;
    Menu::new(
        [
            Command::ShowInExplorer.item(state, on_entry),
            Command::CopyPath.item(state, on_entry),
            Command::OpenTerminal.item(state, on_entry),
            MenuItem::separator("line-1"),
            Command::ZoomIn.item(state, on_entry),
            Command::ZoomOut.item(state, true),
            Command::ZoomReset.item(state, true),
            // The keyboard's way to the blocks: the map cannot take Enter from its buttons.
            Command::ToggleBlock.item(state, on_block),
            Command::TreemapBlocks.item(state, true),
            Command::TreemapColors.item(state, true),
            Command::RefreshSelected.item(state, quiet),
            MenuItem::separator("line-2"),
            Command::AddToBasket.item(state, on_entry && state.tree.is_some()),
            Command::Recycle.item(state, quiet),
            Command::Permanent.item(state, quiet),
            MenuItem::separator("line-3"),
            Command::Details.item(state, on_entry && state.tree.is_some()),
        ],
        context.callback(Message::Menu),
    )
}

pub(crate) fn extension_menu(state: &AppState, context: &ViewContext<Root>) -> Menu {
    let clear = Command::ClearHighlight;
    let item = match &state.highlight {
        Some(highlight) => {
            let name = highlight.name(state.lang);
            let label = fill(state.lang, Text::ClearHighlightOf, &[&name]);
            MenuItem::item(clear.facts().0, label)
        }
        None => clear.item(state, false),
    };
    Menu::new([item], context.callback(Message::Menu))
}

fn more_menu(state: &AppState, context: &ViewContext<Root>) -> Menu {
    let ready = state.tree.is_some() && !state.is_busy();
    let export = ready && !state.exporting;
    Menu::new(
        [
            Command::RefreshAll.item(state, ready),
            Command::RefreshSelected.item(state, ready),
            MenuItem::separator("line-1"),
            Command::ExportCsv.item(state, export),
            Command::ExportJson.item(state, export),
            MenuItem::separator("line-2"),
            Command::TreemapBlocks.item(state, true),
            Command::TreemapColors.item(state, true),
            Command::Settings.item(state, true),
        ],
        context.callback(Message::Menu),
    )
}

pub(crate) fn top_bar(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let sender = context.sender();
    // A text box reports no keys, so Enter is caught on the way to it.
    let enter = RoutedCallback::new(move |info: KeyEventInfo| {
        info.key == VirtualKey::ENTER && sender.send(Message::ScanTyped)
    });
    let target = Border::new()
        .grid_column(1)
        .on_preview_key_down(enter)
        .content(
            TextBox::new()
                .text(&ui.target_text)
                .placeholder_text(t(lang, Text::TargetHint))
                .automation_name(t(lang, Text::Target))
                .on_text_changed(context.callback(Message::TargetText)),
        );
    let running = matches!(state.scan, ScanPhase::Checking | ScanPhase::Running { .. });
    let cancelling = matches!(
        state.scan,
        ScanPhase::Running {
            cancelling: true,
            ..
        }
    );
    let scan = if running {
        Button::new()
            .content(t(lang, Text::CancelScan))
            .style(ButtonStyle::Default)
            .is_enabled(!cancelling)
            .on_click(context.callback(|()| Message::Act(Action::CancelScan)))
    } else {
        Button::new()
            .content(t(lang, Text::Scan))
            .style(ButtonStyle::Accent)
            .is_enabled(state.deleting.is_none())
            .on_click(context.callback(|()| Message::ScanTyped))
    };
    Grid::new()
        .columns([
            GridLength::Auto,
            GridLength::Star(3.0),
            GridLength::Auto,
            GridLength::Star(2.0),
            GridLength::Auto,
            GridLength::Auto,
        ])
        .column_spacing(8.0)
        .children((
            Button::new().content(t(lang, Text::ChooseTarget)).on_click(
                context.callback(|()| Message::Act(Action::OpenDialog(SimpleDialog::ChooseTarget))),
            ),
            target,
            scan.grid_column(2),
            filter_box(state, FilterField::Name, Text::FilterName, context).grid_column(3),
            ToggleButton::new()
                .grid_column(4)
                .content(t(lang, Text::Filter))
                .is_checked(ui.filter_open)
                .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                    Message::ShowFilter(checked.unwrap_or_default())
                })),
            DropDownButton::new()
                .grid_column(5)
                .content(t(lang, Text::More))
                .menu(more_menu(state, context)),
        ))
        .into()
}

fn filter_box(
    state: &AppState,
    field: FilterField,
    name: Text,
    context: &ViewContext<Root>,
) -> TextBox {
    let input = &state.filter_input;
    let text = match field {
        FilterField::Name => &input.name,
        FilterField::Extension => &input.extension,
        FilterField::MinSize => &input.min_size,
        FilterField::MaxSize => &input.max_size,
        FilterField::After => &input.after,
        FilterField::Before => &input.before,
    };
    TextBox::new()
        .text(text)
        .placeholder_text(t(state.lang, name))
        .automation_name(t(state.lang, name))
        .on_text_changed(context.callback(move |text| Message::Filter(field, text)))
}

/// The remaining filter fields, shown on request. They act on the list of large files.
pub(crate) fn filter_bar(state: &AppState, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let fields = [
        (FilterField::Extension, Text::FilterExtension, None),
        (
            FilterField::MinSize,
            Text::FilterMinSize,
            Some((Text::FilterSizeHint, Text::FilterBadSize)),
        ),
        (
            FilterField::MaxSize,
            Text::FilterMaxSize,
            Some((Text::FilterSizeHint, Text::FilterBadSize)),
        ),
        (
            FilterField::After,
            Text::FilterAfter,
            Some((Text::FilterDateHint, Text::FilterBadDate)),
        ),
        (
            FilterField::Before,
            Text::FilterBefore,
            Some((Text::FilterDateHint, Text::FilterBadDate)),
        ),
    ];
    let mut cells: Vec<View> = Vec::with_capacity(fields.len() + 1);
    for (column, (field, name, hints)) in (0..).zip(fields) {
        let wrong = state.filter_errors.contains(&field);
        // The line below the field says what is wrong; red alone would not be enough.
        let note = hints.map_or("", |(hint, bad)| t(lang, if wrong { bad } else { hint }));
        let mut line = TextBlock::new()
            .text(note)
            .font_size(11.0)
            .text_wrapping(TextWrapping::Wrap);
        if wrong {
            line = line
                .foreground(ThemeBrush::SystemCritical)
                .automation_live_setting(AutomationLiveSetting::Polite);
        }
        cells.push(
            StackPanel::new()
                .grid_column(column)
                .children((filter_box(state, field, name, context), line))
                .into(),
        );
    }
    cells.push(
        Button::new()
            .grid_column(5)
            .vertical_alignment(VerticalAlignment::Top)
            .content(t(lang, Text::ClearFilter))
            .on_click(context.callback(|()| Message::Act(Action::ClearFilter)))
            .into(),
    );
    Grid::new()
        .columns([
            GridLength::STAR,
            GridLength::STAR,
            GridLength::STAR,
            GridLength::STAR,
            GridLength::STAR,
            GridLength::Auto,
        ])
        .column_spacing(8.0)
        .children(cells)
        .into()
}

pub(crate) fn notice(state: &AppState, context: &ViewContext<Root>) -> InfoBar {
    let (text, is_error) = match &state.notice {
        Some(notice) => (notice_text(state.lang, notice), notice.is_error),
        None => (String::new(), false),
    };
    InfoBar::new()
        .message(text)
        .severity(if is_error {
            InfoBarSeverity::Error
        } else {
            InfoBarSeverity::Informational
        })
        .is_open(state.notice.is_some())
        .is_closable(true)
        .on_closed(context.callback(|()| Message::Act(Action::DismissNotice)))
}

pub(crate) fn status_bar(state: &AppState, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let mut status = status_text(state);
    if state.is_partial() && matches!(state.scan, ScanPhase::Running { .. }) {
        status = format!("{status} · {}", t(lang, Text::PartialResults));
    }
    let path = state.selected_path().unwrap_or_default();
    let facts = selection_text(state).unwrap_or_default();
    let mut usage: Vec<String> = Vec::new();
    for part in &state.parts {
        if let Some(summary) = usage_summary(lang, part) {
            usage.push(if state.parts.len() > 1 {
                format!("{} {summary}", part.root.display())
            } else {
                summary
            });
        }
    }
    if state.reconciliation_stale && !usage.is_empty() {
        usage.push(t(lang, Text::ReconcileStale).to_string());
    }
    let usage = usage.join(" | ");

    // `None` when nothing runs, `Some(None)` when the end cannot be foreseen.
    let progress = if let Some(deleting) = &state.deleting {
        Some((deleting.total > 0).then(|| deleting.done as f64 / deleting.total as f64))
    } else {
        match &state.scan {
            ScanPhase::Running { progress, .. } => Some(progress.fraction()),
            ScanPhase::Checking => Some(None),
            _ if state.exporting || state.is_busy() => Some(None),
            _ => None,
        }
    };
    let bar: View = match progress {
        Some(fraction) => ProgressBar::new()
            .grid_column(1)
            .width(160.0)
            .vertical_alignment(VerticalAlignment::Center)
            .automation_name(&status)
            .minimum(0.0)
            .maximum(1.0)
            .value(fraction.unwrap_or(0.0))
            .is_indeterminate(fraction.is_none())
            .into(),
        None => Border::new().grid_column(1).into(),
    };
    let cancel: View = match &state.deleting {
        Some(deleting) => Button::new()
            .grid_column(2)
            .content(t(lang, Text::Cancel))
            .is_enabled(!deleting.cancelling)
            .on_click(context.callback(|()| Message::Act(Action::CancelDelete)))
            .into(),
        None => Border::new().grid_column(2).into(),
    };
    let skipped: View = if state.skipped().next().is_some() {
        Button::new()
            .grid_column(3)
            .content(t(lang, Text::SkippedTitle))
            .on_click(
                context
                    .callback(|()| Message::Act(Action::OpenDialog(SimpleDialog::SkippedFolders))),
            )
            .into()
    } else {
        Border::new().grid_column(3).into()
    };
    let line = |text: &str| {
        TextBlock::new()
            .text(text)
            .font_size(12.0)
            .vertical_alignment(VerticalAlignment::Center)
            .text_trimming(TextTrimming::CharacterEllipsis)
    };
    // A running scan changes the text many times a second, too often to be read out.
    let live = if progress.is_some() {
        AutomationLiveSetting::Off
    } else {
        AutomationLiveSetting::Polite
    };
    let first = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            line(&path).is_text_selection_enabled(true),
            line(&facts).grid_column(1),
        ));
    let second = Grid::new()
        .grid_row(1)
        .columns([
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
            // While there is nothing to say, the status needs the space.
            if usage.is_empty() {
                GridLength::Auto
            } else {
                GridLength::STAR
            },
        ])
        .column_spacing(12.0)
        .children((
            line(&status).automation_live_setting(live),
            bar,
            cancel,
            skipped,
            line(&usage)
                .grid_column(4)
                .text_alignment(TextAlignment::Right),
        ));
    Grid::new()
        .rows([GridLength::Auto, GridLength::Auto])
        .row_spacing(2.0)
        .children((first, second))
        .into()
}

/// The action of a menu item; `None` if it needs a selection and there is none.
pub(crate) fn command_action(command: Command, state: &AppState) -> Option<Action> {
    Some(match command {
        Command::ShowInExplorer => Action::ShowInExplorer,
        Command::CopyPath => Action::CopyPath,
        Command::OpenTerminal => Action::OpenTerminal,
        Command::ZoomOut => Action::ZoomOut,
        Command::ZoomReset => Action::ZoomReset,
        Command::RefreshSelected => Action::RefreshSelected,
        Command::RefreshAll => Action::RefreshAll,
        Command::AddToBasket => Action::Basket(BasketAction::AddSelected),
        Command::Recycle => Action::RequestDelete(How::Recycle),
        Command::Permanent => Action::RequestDelete(How::Permanent),
        Command::ExportCsv => Action::RequestExport(ExportFormat::Csv),
        Command::ExportJson => Action::RequestExport(ExportFormat::Json),
        Command::Settings => Action::OpenDialog(SimpleDialog::Settings),
        Command::ClearHighlight => Action::HighlightExtension(None),
        Command::TreemapColors => Action::SetTreemapAge(!state.treemap_age),
        Command::TreemapBlocks => Action::SetTreemapBlocks(!state.treemap_blocks),
        Command::ToggleBlock if is_split(state) => Action::MergeBlock(state.selected?),
        Command::ToggleBlock => Action::SplitBlock(state.selected?),
        Command::ZoomIn => Action::ZoomIn(state.selected?),
        Command::Details => Action::Details(DetailsAction::Open),
    })
}

/// The heading of a panel.
pub(crate) fn heading(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .font_weight(FontWeight::SEMI_BOLD)
        .automation_heading_level(AutomationHeadingLevel::Level2)
}
