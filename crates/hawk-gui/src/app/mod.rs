//! The half of the application that does not know how it is drawn.
//!
//! [`state::AppState`] changes only through [`state::Action`]s and answers with
//! [`state::Effect`]s; [`worker`] carries those out on other threads and reports back with
//! further actions. Nothing here uses the user interface crates, and nothing here is
//! specific to Windows except what the crates below it do.

pub(crate) mod basket;
pub(crate) mod changes;
pub(crate) mod cleanup;
pub(crate) mod columns;
pub(crate) mod details;
pub(crate) mod i18n;
pub(crate) mod input;
pub(crate) mod rows;
pub(crate) mod search;
pub(crate) mod settings;
pub(crate) mod state;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod types;
pub(crate) mod view;
pub(crate) mod worker;
pub(crate) mod zone;
