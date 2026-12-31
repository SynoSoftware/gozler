//! The folders that the person marked with `Ctrl+D` (DESIGN.md: Favorites).

use super::panel::{last_name, same_folder};
use super::settings::readable;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Favorite {
    pub(crate) name: String,
    pub(crate) folder: String,
}

/// The favorites in the person's order. Nothing here asks a drive or a
/// server about a folder, so a menu of them opens at once while one of them
/// does not answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Favorites(#[serde(deserialize_with = "readable")] Vec<Favorite>);

impl Favorites {
    pub(crate) fn as_slice(&self) -> &[Favorite] {
        &self.0
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn contains(&self, folder: &str) -> bool {
        (self.0.iter()).any(|favorite| same_folder(&favorite.folder, folder))
    }

    /// Adds `folder` at the end under its own name, or removes it.
    pub(crate) fn toggle(&mut self, folder: &str) {
        if self.contains(folder) {
            self.0
                .retain(|favorite| !same_folder(&favorite.folder, folder));
        } else {
            self.0.push(Favorite {
                name: last_name(folder).to_owned(),
                folder: folder.to_owned(),
            });
        }
    }

    /// Whether the favorite at `at` took `name`: a blank name would leave an
    /// empty row in the menu.
    pub(crate) fn rename(&mut self, at: usize, name: String) -> bool {
        match self.0.get_mut(at) {
            Some(favorite) if !name.trim().is_empty() => {
                favorite.name = name;
                true
            }
            _ => false,
        }
    }

    pub(crate) fn remove(&mut self, at: usize) {
        if at < self.0.len() {
            self.0.remove(at);
        }
    }

    pub(crate) fn swap(&mut self, a: usize, b: usize) {
        if a.max(b) < self.0.len() {
            self.0.swap(a, b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_folder_in_another_spelling_is_the_same_favorite() {
        let mut favorites = Favorites::default();
        favorites.toggle(r"C:\Work\Invoices");
        favorites.toggle(r"C:\");
        let names: Vec<&str> = (favorites.as_slice().iter())
            .map(|favorite| favorite.name.as_str())
            .collect();
        assert_eq!(names, ["Invoices", r"C:\"]);

        favorites.toggle(r"c:\work\invoices\");
        assert!(!favorites.contains(r"C:\Work\Invoices"));
        assert!(favorites.contains("c:"));
    }
}
