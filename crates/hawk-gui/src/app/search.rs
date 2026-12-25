//! The search over every file and folder of the scan.

use std::sync::Arc;

use hawk_model::Tree;
use hawk_model::search::{Found, Kinds, Query, search};

use super::i18n::{self, Text, fill, t};
use super::state::{Action, AppState, Effect, Latest};
use super::worker::settled;

/// Most entries in the list of matches.
pub(crate) const SEARCH_LIMIT: usize = 1000;

/// What to search for and what was found.
#[derive(Debug, Clone, Default)]
pub(crate) struct Search {
    /// The search field as typed.
    pub(crate) text: String,
    pub(crate) kinds: Kinds,
    /// What the text means.
    query: Query,
    /// The matches in the current tree. While a search is running they may still be those of
    /// an earlier text. `None` if there is no answer yet, or nothing to search for.
    pub(crate) found: Option<Arc<Found>>,
    pub(crate) searching: bool,
    requests: Latest,
}

pub(crate) enum SearchAction {
    /// Text was typed in the search field.
    SetText(String),
    SetKinds(Kinds),
    Found {
        latest: Latest,
        tree_revision: u64,
        found: Arc<Found>,
    },
}

pub(crate) enum SearchEffect {
    Find {
        latest: Latest,
        tree_revision: u64,
        tree: Arc<Tree>,
        query: Query,
        kinds: Kinds,
        /// The user may still be typing, so wait a moment first.
        typing: bool,
    },
}

/// The choices in the order of the menu.
pub(crate) const KINDS: [(Kinds, Text); 3] = [
    (Kinds::All, Text::SearchAll),
    (Kinds::Files, Text::SearchFiles),
    (Kinds::Folders, Text::SearchFolders),
];

impl AppState {
    pub(crate) fn search_action(&mut self, action: SearchAction) -> Vec<Effect> {
        match action {
            SearchAction::SetText(text) => {
                let query = Query::parse(&text);
                self.search.text = text;
                // Another space changes nothing.
                if query != self.search.query {
                    self.search.query = query;
                    return self.find_matches(true);
                }
            }
            SearchAction::SetKinds(kinds) => {
                if self.search.kinds != kinds {
                    self.search.kinds = kinds;
                    return self.find_matches(false);
                }
            }
            SearchAction::Found {
                latest,
                tree_revision,
                found,
            } => {
                if latest.is_current() && tree_revision == self.tree_revision {
                    self.search.found = Some(found);
                    self.search.searching = false;
                }
            }
        }
        Vec::new()
    }

    /// Called whenever `tree` was cleared or replaced, also by a partial one: the entries
    /// found before have other numbers now.
    pub(crate) fn search_tree_changed(&mut self) -> Vec<Effect> {
        self.search.found = None;
        self.find_matches(false)
    }

    fn find_matches(&mut self, typing: bool) -> Vec<Effect> {
        let tree_revision = self.tree_revision;
        let tree = self.tree.clone();
        let search = &mut self.search;
        // Also ends a running search whose answer nobody needs any more.
        let latest = search.requests.next();
        let tree = tree.filter(|_| !search.query.is_empty());
        search.searching = tree.is_some();
        let Some(tree) = tree else {
            search.found = None;
            return Vec::new();
        };
        vec![Effect::Search(SearchEffect::Find {
            latest,
            tree_revision,
            tree,
            query: search.query.clone(),
            kinds: search.kinds,
            typing,
        })]
    }

    /// What the empty list says.
    pub(crate) fn search_empty_text(&self) -> &'static str {
        let search = &self.search;
        let text = if search.query.is_empty() {
            Text::SearchNothingTyped
        } else if self.tree.is_none() && !self.is_busy() {
            Text::SearchNoScan
        } else if search.searching || self.tree.is_none() {
            // A scan has begun, and its first results are searched at once.
            Text::Searching
        } else if search.found.is_none() {
            // The search has failed, which the notice says.
            return "";
        } else if self.is_partial() {
            Text::SearchNoMatchYet
        } else {
            Text::SearchNoMatch
        };
        t(self.lang, text)
    }

    /// The line below the list: how much was found, and what limits the answer.
    pub(crate) fn search_summary(&self) -> String {
        let (lang, search) = (self.lang, &self.search);
        // The empty list says all there is to say.
        let Some(found) = search.found.as_ref().filter(|found| found.count() > 0) else {
            return String::new();
        };
        if search.searching {
            return t(lang, Text::Searching).to_string();
        }
        let mut line = fill(
            lang,
            Text::SearchSummary,
            &[
                &i18n::count(found.files),
                &i18n::count(found.folders),
                &i18n::size(found.allocated),
            ],
        );
        let shown = found.entries.len() as u64;
        if found.count() > shown {
            line.push_str("; ");
            line.push_str(&fill(lang, Text::SearchShown, &[&i18n::count(shown)]));
        }
        if self.is_partial() {
            line.push_str(". ");
            line.push_str(t(lang, Text::SearchPartial));
        }
        line
    }
}

/// Carries out an effect on a worker thread.
pub(crate) fn perform(effect: SearchEffect, send: &dyn Fn(Action)) {
    let SearchEffect::Find {
        latest,
        tree_revision,
        tree,
        query,
        kinds,
        typing,
    } = effect;
    if typing && !settled(&latest) {
        return;
    }
    let is_outdated = || !latest.is_current();
    if is_outdated() {
        return;
    }
    if let Some(found) = search(&tree, &query, kinds, SEARCH_LIMIT, &is_outdated) {
        send(Action::Search(SearchAction::Found {
            latest: latest.clone(),
            tree_revision,
            found: Arc::new(found),
        }));
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
