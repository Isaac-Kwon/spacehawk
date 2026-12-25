//! The dialogs. There is one `ContentDialog` in the window all the time, because
//! `windows-reactor` must not remove an open one; it is filled and opened as the state says.

use hawk_actions::Plan;
use hawk_platform::DriveLetter;
use windows_reactor::*;

use super::details;
use super::root::{Message, Root, Ui};
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::input::ScanTarget;
use crate::app::settings::Theme;
use crate::app::state::{Action, AppState, Dialog};
use crate::app::view::{outcome_texts, refusal_text, results_text, with_detail};

const LIST_HEIGHT: f64 = 260.0;
/// A drive can have very many skipped folders, more than a dialog can show in good time.
const MAX_LISTED: usize = 2000;

/// Which dialog an answer belongs to. An answer to another one than the open one is stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogKind {
    ChooseTarget,
    AdminNotice,
    /// With the number of the request.
    ConfirmRecycle(u64),
    /// With the number of the request.
    ConfirmPermanent(u64),
    DeleteResults,
    Export,
    SkippedFolders,
    /// With a number that is new each time the dialog is opened.
    Details(u64),
    Settings,
}

impl DialogKind {
    pub(crate) fn of(dialog: &Dialog) -> Self {
        match dialog {
            Dialog::ChooseTarget => Self::ChooseTarget,
            Dialog::AdminNotice { .. } => Self::AdminNotice,
            Dialog::ConfirmRecycle(request) => Self::ConfirmRecycle(request.number),
            Dialog::ConfirmPermanent(request) => Self::ConfirmPermanent(request.number),
            Dialog::DeleteResults(_) => Self::DeleteResults,
            Dialog::Export { .. } => Self::Export,
            Dialog::SkippedFolders => Self::SkippedFolders,
            Dialog::Details(details) => Self::Details(details.number),
            Dialog::Settings => Self::Settings,
        }
    }
}

/// Title, buttons and content of a dialog.
struct Face {
    title: Text,
    primary: Option<Text>,
    /// The primary button can be used.
    enabled: bool,
    /// `Enter` presses the primary button. Never for deleting.
    is_default: bool,
    secondary: Option<Text>,
    close: Text,
    content: Vec<View>,
}

impl Face {
    fn new(title: Text, close: Text, content: Vec<View>) -> Self {
        Self {
            title,
            primary: None,
            enabled: true,
            is_default: false,
            secondary: None,
            close,
            content,
        }
    }
}

pub(crate) fn dialog(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> ContentDialog {
    let Some(open) = &state.dialog else {
        return ContentDialog::new().is_open(false);
    };
    let lang = state.lang;
    let face = match open {
        Dialog::ChooseTarget => choose_target(state, ui, context),
        Dialog::AdminNotice { .. } => admin_notice(lang, ui, context),
        Dialog::ConfirmRecycle(request) => confirm_recycle(lang, &request.plan),
        Dialog::ConfirmPermanent(request) => confirm_permanent(lang, &request.plan),
        Dialog::DeleteResults(outcomes) => {
            let lines = outcomes.iter().map(|outcome| outcome_texts(lang, outcome));
            let content = vec![text(t(lang, results_text(outcomes))).into(), list(lines)];
            Face::new(Text::DeleteResultTitle, Text::Close, content)
        }
        Dialog::Export { error, .. } => {
            let mut content: Vec<View> = vec![
                TextBox::new()
                    .header(t(lang, Text::ExportPath))
                    .automation_name(t(lang, Text::ExportPath))
                    .text(&ui.export_path)
                    .on_text_changed(context.callback(Message::ExportPath))
                    .into(),
                text(t(lang, Text::ExportUtc)).into(),
            ];
            if let Some(error) = error {
                let error = with_detail(t(lang, error.text), &error.detail);
                content.push(warning(&error).into());
            }
            Face {
                primary: Some(Text::ExportButton),
                is_default: true,
                ..Face::new(Text::ExportTitle, Text::Cancel, content)
            }
        }
        Dialog::SkippedFolders => skipped(state),
        Dialog::Details(entry) => {
            let content = details::content(state, entry, ui);
            Face::new(Text::Details, Text::Close, content)
        }
        Dialog::Settings => settings(state, context),
    };
    let kind = DialogKind::of(open);
    let mut dialog = ContentDialog::new()
        .is_open(true)
        .title(t(lang, face.title))
        .close_button_text(t(lang, face.close))
        .default_button(if face.is_default {
            ContentDialogButton::Primary
        } else {
            ContentDialogButton::Close
        })
        .is_primary_button_enabled(face.enabled)
        .on_closed(context.callback(move |result| Message::DialogClosed(kind, result)))
        .content(
            StackPanel::new()
                .spacing(10.0)
                .min_width(420.0)
                .children(face.content),
        );
    if let Some(primary) = face.primary {
        dialog = dialog.primary_button_text(t(lang, primary));
    }
    if let Some(secondary) = face.secondary {
        dialog = dialog.secondary_button_text(t(lang, secondary));
    }
    dialog
}

fn text(text: &str) -> TextBlock {
    TextBlock::new()
        .text(text)
        .text_wrapping(TextWrapping::Wrap)
}

fn warning(message: &str) -> TextBlock {
    text(&format!("\u{26A0} {message}")).foreground(ThemeBrush::SystemCritical)
}

/// Titles with an explanation below each, scrollable.
fn list(lines: impl Iterator<Item = (String, String)>) -> View {
    let rows: Vec<View> = lines
        .map(|(title, detail)| {
            StackPanel::new()
                .children((
                    text(&title).is_text_selection_enabled(true),
                    text(&detail).font_size(12.0).opacity(0.8),
                ))
                .into()
        })
        .collect();
    ScrollViewer::new()
        .max_height(LIST_HEIGHT)
        .content(StackPanel::new().spacing(6.0).children(rows))
        .into()
}

fn choose_target(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> Face {
    let lang = state.lang;
    let mut content: Vec<View> = vec![text(t(lang, Text::ChooseDrives)).into()];
    if state.drives.is_empty() {
        content.push(text(t(lang, Text::NoDrives)).into());
    }
    for drive in &state.drives {
        let letter = drive.letter;
        let mut caption = letter.to_string();
        if let Some(system) = &drive.file_system {
            caption.push_str("  ");
            caption.push_str(system);
        }
        if let (Some(free), Some(capacity)) = (drive.free, drive.capacity) {
            let (free, capacity) = (i18n::size(free), i18n::size(capacity));
            caption.push_str("  ");
            caption.push_str(&fill(lang, Text::DriveFree, &[&free, &capacity]));
        }
        content.push(
            CheckBox::new()
                .content(caption)
                .is_checked(ui.drives.contains(&letter))
                .on_is_checked_changed(context.callback(move |checked: Option<bool>| {
                    Message::Drive(letter, checked.unwrap_or_default())
                }))
                .into(),
        );
    }
    content.push(
        TextBox::new()
            .header(t(lang, Text::ChooseFolder))
            .automation_name(t(lang, Text::ChooseFolder))
            .placeholder_text(r"C:\Users")
            .text(&ui.folder_text)
            .on_text_changed(context.callback(Message::FolderText))
            .into(),
    );
    if !state.settings.targets.is_empty() {
        content.push(text(t(lang, Text::RecentTargets)).into());
        let recent: Vec<View> = state
            .settings
            .targets
            .iter()
            .map(|target| {
                let again = target.clone();
                Button::new()
                    .style(ButtonStyle::TextLink)
                    .content(target.text())
                    .on_click(context.callback(move |()| Message::Act(Action::Scan(again.clone()))))
                    .into()
            })
            .collect();
        content.push(
            ScrollViewer::new()
                .max_height(140.0)
                .content(StackPanel::new().children(recent))
                .into(),
        );
    }
    Face {
        primary: Some(Text::Scan),
        enabled: !ui.drives.is_empty() || !ui.folder_text.trim().is_empty(),
        is_default: true,
        ..Face::new(Text::ChooseTarget, Text::Cancel, content)
    }
}

/// What the target dialog stands for; a typed folder counts more than marked drives.
pub(crate) fn chosen_target(drives: &[DriveLetter], folder: &str) -> Option<Action> {
    if !folder.trim().is_empty() {
        return Some(Action::ScanText(folder.to_string()));
    }
    (!drives.is_empty()).then(|| Action::Scan(ScanTarget::Drives(drives.to_vec())))
}

fn admin_notice(lang: Lang, ui: &Ui, context: &ViewContext<Root>) -> Face {
    let content =
        vec![
            text(t(lang, Text::AdminBody)).into(),
            text(t(lang, Text::AdminSteps)).into(),
            CheckBox::new()
                .content(t(lang, Text::DoNotShowAgain))
                .is_checked(ui.remember)
                .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                    Message::Remember(checked.unwrap_or_default())
                }))
                .into(),
        ];
    Face {
        primary: Some(Text::AdminContinue),
        is_default: true,
        secondary: Some(Text::CloseApp),
        ..Face::new(Text::AdminTitle, Text::Cancel, content)
    }
}

/// The items of a plan with their number and size, and those that will not be deleted.
fn plan_content(lang: Lang, plan: &Plan, question: Text) -> Vec<View> {
    let mut content: Vec<View> = Vec::new();
    if plan.accepted.is_empty() {
        content.push(text(t(lang, Text::NothingToDelete)).into());
    } else {
        content.push(text(t(lang, question)).into());
        content.push(list(
            plan.accepted
                .iter()
                .map(|target| (target.path_lossy(), i18n::size(target.allocated))),
        ));
        let items = i18n::count(u64::try_from(plan.item_count()).unwrap_or(u64::MAX));
        let files = i18n::count(plan.file_count());
        let size = i18n::size(plan.allocated());
        let summary = fill(lang, Text::DeleteSummary, &[&items, &files, &size]);
        content.push(text(&summary).font_weight(FontWeight::SEMI_BOLD).into());
    }
    if !plan.refused.is_empty() {
        content.push(text(t(lang, Text::DeleteRefusedList)).into());
        content.push(list(plan.refused.iter().map(|(target, reason)| {
            (target.path_lossy(), refusal_text(lang, reason))
        })));
    }
    content
}

fn confirm_recycle(lang: Lang, plan: &Plan) -> Face {
    let mut content = plan_content(lang, plan, Text::RecycleQuestion);
    let possible = !plan.accepted.is_empty();
    if possible {
        content.push(text(t(lang, Text::RecycleNote)).into());
    }
    Face {
        primary: possible.then_some(Text::MoveToRecycleBin),
        enabled: possible,
        ..Face::new(Text::RecycleTitle, Text::Cancel, content)
    }
}

fn confirm_permanent(lang: Lang, plan: &Plan) -> Face {
    let mut content = plan_content(lang, plan, Text::PermanentQuestion);
    let possible = !plan.accepted.is_empty();
    if possible {
        content.insert(0, warning(t(lang, Text::PermanentWarning)).into());
    }
    Face {
        primary: possible.then_some(Text::DeletePermanently),
        enabled: possible,
        ..Face::new(Text::PermanentTitle, Text::Cancel, content)
    }
}

fn skipped(state: &AppState) -> Face {
    let lang = state.lang;
    let count = state.skipped().count();
    let mut content = vec![
        text(t(lang, Text::SkippedHelp)).into(),
        list(state.skipped().take(MAX_LISTED).map(|skipped| {
            let reason = if skipped.access_denied {
                t(lang, Text::SkippedDenied).to_string()
            } else {
                skipped.reason.clone()
            };
            (skipped.path.display().to_string(), reason)
        })),
    ];
    if count > MAX_LISTED {
        let rest = u64::try_from(count - MAX_LISTED).unwrap_or(u64::MAX);
        content.push(text(&format!("+ {}", i18n::count(rest))).into());
    }
    Face::new(Text::SkippedTitle, Text::Close, content)
}

const LANGUAGES: [(Option<Lang>, Text); 3] = [
    (None, Text::LanguageSystem),
    (Some(Lang::Ko), Text::LanguageKorean),
    (Some(Lang::En), Text::LanguageEnglish),
];

fn settings(state: &AppState, context: &ViewContext<Root>) -> Face {
    let lang = state.lang;
    let language = LANGUAGES
        .iter()
        .position(|&(language, _)| language == state.settings.language);
    let theme = Theme::ALL
        .into_iter()
        .position(|theme| theme == state.settings.theme);
    let themes = Theme::ALL.map(|theme| match theme {
        Theme::System => t(lang, Text::ThemeSystem),
        Theme::Light => t(lang, Text::ThemeLight),
        Theme::Dark => t(lang, Text::ThemeDark),
    });
    let content = vec![
        ComboBox::new()
            .header(t(lang, Text::Language))
            .automation_name(t(lang, Text::Language))
            .items_source(LANGUAGES.map(|(_, text)| t(lang, text)))
            .selected_index(language)
            .on_selection_changed(context.callback(Message::Language))
            .into(),
        ComboBox::new()
            .header(t(lang, Text::Theme))
            .automation_name(t(lang, Text::Theme))
            .items_source(themes)
            .selected_index(theme)
            .on_selection_changed(context.callback(Message::Theme))
            .into(),
        CheckBox::new()
            .content(t(lang, Text::ShowAdminNotice))
            .is_checked(state.settings.admin_notice)
            .on_is_checked_changed(context.callback(|checked: Option<bool>| {
                Message::Act(Action::SetAdminNotice(checked.unwrap_or_default()))
            }))
            .into(),
    ];
    Face::new(Text::Settings, Text::Close, content)
}

pub(crate) fn language_action(index: usize) -> Option<Action> {
    let (language, _) = LANGUAGES.get(index)?;
    Some(Action::SetLanguage(*language))
}

pub(crate) fn theme_action(index: usize) -> Option<Action> {
    Theme::ALL.get(index).copied().map(Action::SetTheme)
}
