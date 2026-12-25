//! The basket tab: the collected entries, what deleting them would free, and the buttons.
//!
//! Nothing here deletes by itself. The two buttons for it open the usual confirmation.

use std::rc::Rc;
use std::sync::Arc;

use hawk_actions::How;
use hawk_model::{NodeId, Tree};
use windows_reactor::*;

use super::keys::{ListKey, moved};
use super::list::{CellContent, ListEvent, ListInput, RowContent, RowList, Rows};
use super::lists::{ALLOCATED, Cached, NoRows, Parts, address, blank, input, plain, with_marks};
use super::pages::{LEAST_LIST, NOTE_HEIGHT};
use super::root::{Message, Root, Ui};
use crate::app::basket::{BasketAction, BasketItem};
use crate::app::columns::NameRoom;
use crate::app::details::DetailsAction;
use crate::app::i18n::{self, Lang, Text, fill, t};
use crate::app::state::{Accuracy, Action, AppState};
use crate::app::view::marks_signs;

const EXPLORER: &str = "explorer";
const COPY: &str = "copy";
const ZOOM_IN: &str = "zoom-in";
const REMOVE: &str = "remove";
const DETAILS: &str = "details";

pub(crate) enum BasketMessage {
    List(ListEvent),
    Menu(Key),
}

/// The rows of the lists of this tab.
pub(crate) struct BasketSource {
    items: Cached,
}

impl BasketSource {
    pub(crate) fn new() -> Self {
        Self {
            items: Cached::new(),
        }
    }

    /// Brings the rows up to date after every action; must be cheap when nothing changed.
    pub(crate) fn refresh(&mut self, state: &AppState) {
        let (lang, items) = (state.lang, &state.basket.items);
        // A new tree gives the entries new numbers, so its revision counts too.
        let stamp = (state.tree_revision, address(items), lang);
        self.items.renew(stamp, || match &state.tree {
            Some(tree) => Rc::new(ItemSource {
                lang,
                tree: Arc::clone(tree),
                items: Arc::clone(items),
            }),
            None => Rc::new(NoRows),
        });
    }

    fn list(&self, state: &AppState, context: &ViewContext<Root>) -> ListInput {
        let lang = state.lang;
        let parts = Parts {
            name: Text::Basket,
            empty: if state.basket.items.is_empty() {
                t(lang, Text::BasketEmpty).to_string()
            } else {
                String::new()
            },
            columns: vec![
                plain(lang, Text::ColumnPath, None),
                plain(lang, Text::ColumnAllocated, Some(ALLOCATED)),
            ],
            name_room: NameRoom::Share(0.5),
            selected: marked(state).map(|(index, _)| index),
            reveal: 0,
            menu: item_menu(state, context),
            on_event: context.callback(|event| Message::Basket(BasketMessage::List(event))),
        };
        input(lang, &self.items, state.tree_revision, parts)
    }
}

struct ItemSource {
    lang: Lang,
    tree: Arc<Tree>,
    items: Arc<Vec<BasketItem>>,
}

impl Rows for ItemSource {
    fn count(&self) -> usize {
        self.items.len()
    }

    fn key(&self, index: usize) -> u32 {
        self.items.get(index).map_or(u32::MAX, |item| item.id.0)
    }

    fn content(&self, index: usize) -> RowContent {
        let Some(item) = self.items.get(index) else {
            return blank();
        };
        let path = String::from_utf16_lossy(&self.tree.path_wide(item.id));
        let allocated = i18n::size(item.allocated);
        let flags = self.tree.flags(item.id);
        let details = with_marks(&path, self.lang, flags);
        RowContent {
            description: format!("{}, {allocated}", details.replace('\n', ", ")),
            details: Some(details),
            text: path,
            is_path: true,
            note: marks_signs(flags),
            cells: vec![CellContent::Text(allocated)],
            ..blank()
        }
    }
}

/// The marked row and its entry.
fn marked(state: &AppState) -> Option<(usize, NodeId)> {
    let index = state.basket.selected?;
    Some((index, state.basket.items.get(index)?.id))
}

/// The usual context menu deletes the selected entry; this one only looks at it or takes it
/// out. A missing mark does not count, because the right click that opens the menu makes one.
fn item_menu(state: &AppState, context: &ViewContext<Root>) -> Menu {
    let item = |key: &'static str, text| {
        let label = t(state.lang, text);
        if state.basket.items.is_empty() {
            MenuItem::disabled(key, label)
        } else {
            MenuItem::item(key, label)
        }
    };
    Menu::new(
        [
            item(EXPLORER, Text::ShowInExplorer),
            item(COPY, Text::CopyPath),
            item(ZOOM_IN, Text::ZoomIn),
            MenuItem::separator("line-1"),
            item(REMOVE, Text::RemoveFromBasket),
            MenuItem::separator("line-2"),
            item(DETAILS, Text::Details),
        ],
        context.callback(|key| Message::Basket(BasketMessage::Menu(key))),
    )
}

/// How many entries there are and how much space they take.
fn summary(state: &AppState) -> String {
    let basket = &state.basket;
    let count = i18n::count(u64::try_from(basket.items.len()).unwrap_or(u64::MAX));
    let allocated = i18n::size(basket.allocated);
    let text = fill(state.lang, Text::BasketSummary, &[&count, &allocated]);
    match state.accuracy() {
        Some(Accuracy::Estimated | Accuracy::Mixed) => {
            let estimated = t(state.lang, Text::EstimatedValue).to_lowercase();
            format!("{text} ({estimated})")
        }
        _ => text,
    }
}

pub(crate) fn page(state: &AppState, ui: &Ui, context: &ViewContext<Root>) -> View {
    let lang = state.lang;
    let has_items = !state.basket.items.is_empty();
    let can_delete = has_items && state.tree.is_some() && !state.is_busy();
    let line = |text: &str| {
        TextBlock::new()
            .text(text)
            .font_size(12.0)
            .text_wrapping(TextWrapping::Wrap)
    };
    let label = |text| {
        TextBlock::new()
            .text(t(lang, text))
            .font_size(12.0)
            .text_wrapping(TextWrapping::Wrap)
    };
    // Two columns fit the narrowest panel, where four buttons side by side would not.
    let button = |text, label: TextBlock, enabled: bool| {
        Button::new()
            .padding(Thickness::xy(6.0, 4.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .automation_name(t(lang, text))
            .is_enabled(enabled)
            .content(label)
    };
    let mut permanent = label(Text::DeletePermanently);
    if can_delete {
        permanent = permanent.foreground(ThemeBrush::SystemCritical);
    }
    let act = |action: fn() -> BasketAction| {
        context.callback(move |()| Message::Act(Action::Basket(action())))
    };
    let columns = [GridLength::STAR, GridLength::STAR];
    let sorting = Grid::new().columns(columns).column_spacing(6.0).children((
        button(
            Text::RemoveFromBasket,
            label(Text::RemoveFromBasket),
            marked(state).is_some(),
        )
        .on_click(act(|| BasketAction::RemoveSelected)),
        button(Text::EmptyBasket, label(Text::EmptyBasket), has_items)
            .grid_column(1)
            .on_click(act(|| BasketAction::Clear)),
    ));
    // The wide gap and the colour keep permanent deletion apart.
    let deleting = Grid::new()
        .grid_row(1)
        .columns(columns)
        .column_spacing(24.0)
        .children((
            button(
                Text::MoveToRecycleBin,
                label(Text::MoveToRecycleBin),
                can_delete,
            )
            .on_click(act(|| BasketAction::Delete(How::Recycle))),
            button(Text::DeletePermanently, permanent, can_delete)
                .grid_column(1)
                .on_click(act(|| BasketAction::Delete(How::Permanent))),
        ));
    let buttons = Grid::new()
        .grid_row(3)
        .rows([GridLength::Auto, GridLength::Auto])
        .row_spacing(6.0)
        .margin(Thickness::uniform(6.0))
        .children((sorting, deleting));
    // Nothing to explain while the basket is empty; the list needs the space.
    let notes = if has_items {
        format!(
            "{} {}",
            t(lang, Text::BasketLimits),
            t(lang, Text::BasketHelp)
        )
    } else {
        t(lang, Text::BasketHelp).to_string()
    };
    Grid::new()
        .rows([
            GridLength::STAR.min(LEAST_LIST),
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .children((
            Border::new().content(component::<RowList>(
                "basket",
                ui.basket.list(state, context),
            )),
            line(&summary(state))
                .grid_row(1)
                .margin(Thickness::new(6.0, 4.0, 6.0, 0.0))
                .font_weight(FontWeight::SEMI_BOLD)
                .automation_live_setting(AutomationLiveSetting::Polite),
            ScrollViewer::new()
                .grid_row(2)
                .max_height(NOTE_HEIGHT)
                .content(line(&notes).margin(Thickness::xy(6.0, 2.0))),
            buttons,
        ))
        .into()
}

impl Root {
    pub(super) fn basket_event(
        &mut self,
        message: BasketMessage,
        context: &ComponentContext<Self>,
    ) {
        match message {
            BasketMessage::List(event) => self.basket_list_event(event, context),
            BasketMessage::Menu(key) => match key.as_str() {
                Some(EXPLORER) => self.on_marked(|_| Action::ShowInExplorer, context),
                Some(COPY) => self.on_marked(|_| Action::CopyPath, context),
                Some(ZOOM_IN) => self.on_marked(Action::ZoomIn, context),
                Some(DETAILS) => {
                    self.on_marked(|_| Action::Details(DetailsAction::Open), context);
                }
                Some(REMOVE) => self.act(Action::Basket(BasketAction::RemoveSelected), context),
                _ => {}
            },
        }
    }

    fn basket_list_event(&mut self, event: ListEvent, context: &ComponentContext<Self>) {
        let action = match event {
            ListEvent::Select(index) => BasketAction::Select(index),
            ListEvent::Key(ListKey::Move(key), page) => {
                let current = marked(&self.state).map(|(index, _)| index);
                match moved(key, current, self.state.basket.items.len(), page) {
                    Some(index) => BasketAction::Select(index),
                    None => return,
                }
            }
            // Here `Del` takes the row out of the basket. It never deletes a file.
            ListEvent::Key(ListKey::Recycle, _) => BasketAction::RemoveSelected,
            ListEvent::Open(_) | ListEvent::Key(ListKey::Activate, _) => {
                // The first click of a double click has marked the row.
                return self.on_marked(Action::ZoomIn, context);
            }
            ListEvent::Key(key @ (ListKey::CopyPath | ListKey::Details), _) => {
                if self.select_marked(context).is_some() {
                    self.key(key, context);
                }
                return;
            }
            ListEvent::Key(ListKey::GoUp, _) => return self.key(ListKey::GoUp, context),
            ListEvent::Toggle(_) | ListEvent::Sort(_) => return,
        };
        self.act(Action::Basket(action), context);
    }

    /// Does something with the entry of the marked row.
    fn on_marked(&mut self, action: fn(NodeId) -> Action, context: &ComponentContext<Self>) {
        if let Some(id) = self.select_marked(context) {
            self.act(action(id), context);
        }
    }

    /// Makes the entry of the marked row the selected one, on which the commands act: another
    /// list may have selected something else since. `None` if that is not possible.
    fn select_marked(&mut self, context: &ComponentContext<Self>) -> Option<NodeId> {
        let (index, id) = marked(&self.state)?;
        if self.state.selected != Some(id) {
            self.act(Action::Basket(BasketAction::Select(index)), context);
        }
        (self.state.selected == Some(id)).then_some(id)
    }
}
