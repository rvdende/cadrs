//! The Part Studio toolbar's tabs as the user arranged them, kept in a file of their own
//! beside the preferences (`toolbar.ron`).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "toolbar.ron";

/// What the user changed of the tabs; the default is the built-in tabs, all shown.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolbarTabs {
    /// The tabs not shown, by id: a built-in tab's name ("surface") or a [`CustomTab::key`].
    #[serde(default)]
    pub hidden: Vec<String>,
    /// The built-in tabs the user deleted, by name.
    #[serde(default)]
    pub deleted: Vec<String>,
    /// The tabs the user made, in the order they were made.
    #[serde(default)]
    pub custom: Vec<CustomTab>,
    /// The names the user gave built-in tabs: (tab, name).
    #[serde(default)]
    pub renamed: Vec<(String, String)>,
    /// The tabs' ids in the order they show, once a tab was dragged; a tab not listed follows
    /// those that are.
    #[serde(default)]
    pub order: Vec<String>,
}

/// A toolbar tab the user made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTab {
    pub id: u32,
    pub name: String,
}

impl CustomTab {
    /// Its id among the tabs ("custom-3").
    pub fn key(&self) -> String {
        format!("custom-{}", self.id)
    }
}

impl ToolbarTabs {
    /// A new tab after the others, named "<prefix> N" with the first number not in use.
    pub fn create(&mut self, prefix: &str) -> &CustomTab {
        let id = self.custom.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        self.custom.push(CustomTab {
            id,
            name: format!("{prefix} {id}"),
        });
        &self.custom[self.custom.len() - 1]
    }

    pub fn is_hidden(&self, key: &str) -> bool {
        self.hidden.iter().any(|h| h == key)
    }

    pub fn is_deleted(&self, key: &str) -> bool {
        self.deleted.iter().any(|d| d == key)
    }

    /// Shows a hidden tab, hides a shown one.
    pub fn toggle_hidden(&mut self, key: &str) {
        match self.hidden.iter().position(|h| h == key) {
            Some(i) => {
                self.hidden.remove(i);
            }
            None => self.hidden.push(key.to_string()),
        }
    }

    /// The name the user gave a built-in tab, if any.
    pub fn name_of(&self, key: &str) -> Option<&str> {
        self.renamed
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, name)| name.as_str())
    }

    /// Names a tab: a custom one's own name, a built-in one's in [`Self::renamed`].
    pub fn rename(&mut self, key: &str, name: &str) {
        if let Some(tab) = self.custom.iter_mut().find(|t| t.key() == key) {
            tab.name = name.to_string();
            return;
        }
        self.renamed.retain(|(k, _)| k != key);
        self.renamed.push((key.to_string(), name.to_string()));
    }

    /// `keys` (every tab, in its default order) in the order the tabs show.
    pub fn ordered(&self, keys: Vec<String>) -> Vec<String> {
        let place = |key: &String| self.order.iter().position(|k| k == key);
        let mut keys = keys;
        // (Stable: the tabs not listed keep their order, after the others.)
        keys.sort_by_key(|key| place(key).unwrap_or(usize::MAX));
        keys
    }

    /// Moves tab `key` before tab `before` (none: last), among `keys` as they show now.
    pub fn move_before(&mut self, keys: Vec<String>, key: &str, before: Option<&str>) {
        let mut keys: Vec<String> = keys.into_iter().filter(|k| k != key).collect();
        let at = before
            .and_then(|b| keys.iter().position(|k| k == b))
            .unwrap_or(keys.len());
        keys.insert(at, key.to_string());
        self.order = keys;
    }

    /// Deletes a tab: a custom one is gone, a built-in one is remembered as deleted.
    pub fn delete(&mut self, key: &str) {
        self.hidden.retain(|h| h != key);
        self.order.retain(|k| k != key);
        let before = self.custom.len();
        self.custom.retain(|t| t.key() != key);
        if self.custom.len() == before && !self.is_deleted(key) {
            self.deleted.push(key.to_string());
        }
    }
}

impl ToolbarTabs {
    pub fn path(root: &Path) -> PathBuf {
        root.join(FILE)
    }

    /// Reads the tabs from a store root; the defaults when there is no file or it can't be
    /// read.
    pub fn load(root: &Path) -> Self {
        cadrs_fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|s| ron::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Writes the tabs into a store root.
    pub fn save(&self, root: &Path) -> io::Result<()> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(io::Error::other)?;
        cadrs_fs::create_dir_all(root)?;
        let path = Self::path(root);
        let tmp = path.with_extension("tmp");
        cadrs_fs::write(&tmp, text)?;
        cadrs_fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_are_made_hidden_and_deleted() {
        let mut tabs = ToolbarTabs::default();
        assert_eq!(tabs.create("Tab").key(), "custom-1");
        assert_eq!(tabs.create("Tab").name, "Tab 2");
        tabs.toggle_hidden("surface");
        assert!(tabs.is_hidden("surface"));
        tabs.toggle_hidden("surface");
        assert!(!tabs.is_hidden("surface"));
        // A custom tab is gone; a built-in one is remembered as deleted.
        tabs.delete("custom-1");
        tabs.delete("weldments");
        assert_eq!(tabs.custom.len(), 1);
        assert!(tabs.is_deleted("weldments"));
        // A built-in tab renamed, and the last tab dragged before the first.
        tabs.rename("model", "Solid");
        assert_eq!(tabs.name_of("model"), Some("Solid"));
        tabs.rename("custom-2", "Mine");
        assert_eq!(tabs.custom[0].name, "Mine");
        let keys = || vec!["model".to_string(), "surface".into(), "custom-2".into()];
        assert_eq!(tabs.ordered(keys()), keys());
        tabs.move_before(keys(), "custom-2", Some("model"));
        assert_eq!(tabs.ordered(keys()), ["custom-2", "model", "surface"]);
        tabs.move_before(tabs.ordered(keys()), "custom-2", None);
        assert_eq!(tabs.ordered(keys()), keys());
        let text = ron::to_string(&tabs).unwrap();
        assert_eq!(ron::from_str::<ToolbarTabs>(&text).unwrap(), tabs);
    }
}
