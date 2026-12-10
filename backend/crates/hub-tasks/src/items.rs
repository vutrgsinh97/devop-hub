//! The saved items and source settings. Every change is written to disk before it becomes
//! visible.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hub_core::fsutil::write_atomically;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::hidden::{HIDDEN_FILE, Hidden, card_url};
use crate::issues::{ISSUES_FILE, Issues, issue_url};
use crate::sources::{
    Fetched, GitLabConfig, MrRole, RedmineConfig, SOURCES_FILE, Snapshots, SourceConfigs,
    SourceKind,
};
use crate::time::now_ms;
use crate::{Error, IssueCard, ParentIssue, Reread, Result};

pub const ITEMS_FILE: &str = "task-items.json";
const FORMAT_VERSION: u64 = 1;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// How far the first refetch of a source looks back.
const FIRST_LOOK_BACK_MS: u64 = 7 * DAY_MS;
/// How long a seen item is kept after it was marked.
const SEEN_KEPT_MS: u64 = 30 * DAY_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Review,
    Status,
    Comment,
    Issue,
    Pipeline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct TaskItem {
    /// The key of the event, so that a refetch never adds the same one twice.
    pub id: String,
    pub source: SourceKind,
    pub kind: ItemKind,
    /// Of the merge request or issue.
    pub title: String,
    pub reason: String,
    pub url: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub actor: Option<String>,
    /// GitLab only: what I am to the merge request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub role: Option<MrRole>,
    pub occurred_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub seen_at: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Items {
    items: Vec<TaskItem>,
    /// When the last successful refetch of a source started.
    cursors: BTreeMap<SourceKind, u64>,
    snapshots: Snapshots,
}

/// Only one `TaskStore` should own a directory: it does not reload or lock the files.
#[derive(Debug)]
pub struct TaskStore {
    dir: PathBuf,
    items: Items,
    issues: Issues,
    hidden: Hidden,
    configs: SourceConfigs,
    /// Why the last refetch failed. Not saved: after a restart nothing has failed yet.
    errors: BTreeMap<SourceKind, String>,
}

impl TaskStore {
    /// Missing files or directory are an empty store.
    pub fn load(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        let mut store = Self {
            items: read(&dir.join(ITEMS_FILE))?,
            issues: read(&dir.join(ISSUES_FILE))?,
            hidden: read(&dir.join(HIDDEN_FILE))?,
            configs: read(&dir.join(SOURCES_FILE))?,
            errors: BTreeMap::new(),
            dir,
        };
        store.drop_redmine_comments()?;
        store.drop_orphaned_hidden()?;
        Ok(store)
    }

    /// Redmine notes used to be items; now they are counted on their issue.
    fn drop_redmine_comments(&mut self) -> Result<()> {
        let old =
            |item: &TaskItem| item.source == SourceKind::Redmine && item.kind == ItemKind::Comment;
        if !self.items.items.iter().any(old) {
            return Ok(());
        }
        let mut items = self.items.clone();
        items.items.retain(|item| !old(item));
        self.commit(items)
    }

    pub fn configs(&self) -> &SourceConfigs {
        &self.configs
    }

    /// Another host starts over: its merge requests have nothing to do with the old ones.
    pub fn set_gitlab(&mut self, config: GitLabConfig) -> Result<()> {
        let config = config.checked()?;
        let moved = config.host != self.configs.gitlab.host;
        let mut configs = self.configs.clone();
        configs.gitlab = config;
        self.set_configs(configs, moved.then_some(SourceKind::Gitlab))
    }

    pub fn set_redmine(&mut self, config: RedmineConfig) -> Result<()> {
        let config = config.checked()?;
        let moved = config.url != self.configs.redmine.url;
        let mut configs = self.configs.clone();
        configs.redmine = config;
        self.set_configs(configs, moved.then_some(SourceKind::Redmine))
    }

    fn set_configs(&mut self, configs: SourceConfigs, moved: Option<SourceKind>) -> Result<()> {
        // The cursor goes first: if the second write fails, the old address is only
        // fetched again, while a new address with an old cursor would miss news.
        if let Some(source) = moved {
            let mut items = self.items.clone();
            items.cursors.remove(&source);
            if source == SourceKind::Gitlab {
                items.snapshots = Snapshots::default();
            }
            self.commit(items)?;
            self.errors.remove(&source);
        }
        // Saved issues belong to the old server: their notes could not be marked seen.
        if moved == Some(SourceKind::Redmine) && !self.issues.is_empty() {
            self.commit_issues(Issues::default())?;
            self.drop_orphaned_hidden()?;
        }
        write(&self.dir, SOURCES_FILE, &configs)?;
        self.configs = configs;
        Ok(())
    }

    /// Newest first. `None` does not filter.
    pub fn items(&self, source: Option<SourceKind>, seen: Option<bool>) -> Vec<TaskItem> {
        let mut found: Vec<TaskItem> = self
            .items
            .items
            .iter()
            .filter(|item| source.is_none_or(|source| item.source == source))
            .filter(|item| seen.is_none_or(|seen| item.seen_at.is_some() == seen))
            .cloned()
            .collect();
        found.sort_by(|a, b| b.occurred_at.cmp(&a.occurred_at).then(a.id.cmp(&b.id)));
        found
    }

    /// Unseen items, and for Redmine also the issues with new notes.
    pub fn unseen(&self, source: SourceKind) -> usize {
        let items = self
            .items
            .items
            .iter()
            .filter(|item| item.source == source && item.seen_at.is_none())
            .count();
        match source {
            SourceKind::Redmine => items + self.issues.with_new_notes(),
            SourceKind::Gitlab => items,
        }
    }

    /// The Redmine issues with their items. Hidden ones only with `include_hidden`.
    pub fn issue_cards(&self, include_hidden: bool) -> Vec<IssueCard> {
        let mut cards = self
            .issues
            .cards(self.items(Some(SourceKind::Redmine), None));
        for card in &mut cards {
            card.hidden = self.is_hidden(SourceKind::Redmine, &card.info.url);
        }
        cards.retain(|card| include_hidden || !card.hidden);
        cards
    }

    /// Whether the card of this merge request or issue is hidden. `url` may carry an
    /// anchor.
    pub fn is_hidden(&self, source: SourceKind, url: &str) -> bool {
        self.hidden.contains(source, card_url(url))
    }

    /// Marks the items and notes of a card seen and hides it. A card with nothing saved
    /// is not remembered.
    pub fn hide_card(&mut self, source: SourceKind, url: &str) -> Result<()> {
        self.mark(|item| item.source == source && card_url(&item.url) == url)?;
        if source == SourceKind::Redmine {
            let mut issues = self.issues.clone();
            issues.mark_all_notes_seen_of(url);
            self.commit_issues(issues)?;
        }
        let mut hidden = self.hidden.clone();
        hidden.hide(source, url, now_ms());
        self.commit_hidden(hidden)?;
        self.drop_orphaned_hidden()
    }

    pub fn unhide_card(&mut self, source: SourceKind, url: &str) -> Result<()> {
        let mut hidden = self.hidden.clone();
        hidden.unhide(source, url);
        self.commit_hidden(hidden)
    }

    /// The Redmine issues a refetch starting at `now` should read for their cards.
    pub fn issues_to_backfill(&self, now: u64) -> Vec<u64> {
        self.issues
            .lacking(&self.items.items, &self.configs.redmine.url, now)
    }

    /// For the backfilled issues, the time before which notes count as seen.
    pub fn notes_seen_until(&self) -> BTreeMap<u64, u64> {
        self.issues.seen_until()
    }

    /// The saved issues and their parents as parents, by issue number.
    pub fn known_parents(&self) -> BTreeMap<u64, ParentIssue> {
        self.issues.known_parents()
    }

    /// The saved issues a refetch should read once more; none after the first one.
    pub fn issues_to_reread(&self) -> Reread {
        self.issues.to_reread()
    }

    /// Of an issue of the configured server; `None` when it is not saved.
    pub fn seen_note_id(&self, issue: u64) -> Option<u64> {
        let url = issue_url(&self.configs.redmine.url, issue);
        self.issues.get(&url).map(|issue| issue.seen_note_id)
    }

    /// Marks the notes up to `note`. An issue that is not saved is ignored.
    pub fn mark_notes_seen(&mut self, issue: u64, note: u64) -> Result<()> {
        let mut issues = self.issues.clone();
        issues.mark_notes_seen(&issue_url(&self.configs.redmine.url, issue), note);
        self.commit_issues(issues)
    }

    /// Ids that are not (or no longer) there are ignored.
    pub fn mark_seen(&mut self, ids: &[String]) -> Result<()> {
        let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
        self.mark(|item| ids.contains(item.id.as_str()))
    }

    /// For Redmine also the new notes of all issues.
    pub fn mark_all_seen(&mut self, source: SourceKind) -> Result<()> {
        self.mark(|item| item.source == source)?;
        if source != SourceKind::Redmine {
            return Ok(());
        }
        let mut issues = self.issues.clone();
        issues.mark_all_notes_seen();
        self.commit_issues(issues)
    }

    fn mark(&mut self, wanted: impl Fn(&TaskItem) -> bool) -> Result<()> {
        let now = now_ms();
        let mut items = self.items.clone();
        for item in &mut items.items {
            if item.seen_at.is_none() && wanted(item) {
                item.seen_at = Some(now);
            }
        }
        self.commit(items)?;
        self.drop_orphaned_hidden()
    }

    pub fn last_refetch(&self, source: SourceKind) -> Option<u64> {
        self.items.cursors.get(&source).copied()
    }

    /// The time a refetch starting at `now` should ask from.
    pub fn since(&self, source: SourceKind, now: u64) -> u64 {
        self.last_refetch(source)
            .unwrap_or_else(|| now.saturating_sub(FIRST_LOOK_BACK_MS))
    }

    pub fn snapshots(&self) -> &Snapshots {
        &self.items.snapshots
    }

    /// Saves the result of a refetch that began at `started`. Returns how many items are
    /// new.
    pub fn apply(&mut self, source: SourceKind, fetched: Fetched, started: u64) -> Result<usize> {
        let mut items = self.items.clone();
        let mut known: HashSet<String> = items.items.iter().map(|item| item.id.clone()).collect();
        let before = items.items.len();
        items.items.extend(
            fetched
                .items
                .into_iter()
                .filter(|item| known.insert(item.id.clone())),
        );
        let added = items.items.len() - before;
        // A hidden card comes back for an item that is new here, whenever it happened.
        let mut hidden = self.hidden.clone();
        hidden
            .cards
            .retain(|card| !items.items[before..].iter().any(|item| card.has(item)));
        if source == SourceKind::Gitlab {
            items.snapshots = fetched.snapshots;
        }
        items.cursors.insert(source, started);
        // Before the items: if their write fails the cursor stays and all is fetched
        // again, while a moved cursor without the issues would lose new notes.
        if source == SourceKind::Redmine {
            let mut issues = self.issues.clone();
            issues.merge(fetched.issues);
            issues.prune(&items.items, &fetched.asked, now_ms());
            // After the pruning, which would drop an idle one again at once.
            issues.backfill(fetched.backfilled, started);
            issues.apply_reread(fetched.reread, fetched.reread_authors);
            // Or for new notes.
            hidden.cards.retain(|card| {
                card.source != source
                    || !issues
                        .get(&card.url)
                        .is_some_and(|issue| issue.new_notes > 0)
            });
            self.commit_issues(issues)?;
        }
        // Before the items, for the same reason: a card must not stay hidden once the
        // cursor has passed what should bring it back.
        self.commit_hidden(hidden)?;
        self.commit(items)?;
        self.drop_orphaned_hidden()?;
        self.errors.remove(&source);
        Ok(added)
    }

    pub fn last_error(&self, source: SourceKind) -> Option<&str> {
        self.errors.get(&source).map(String::as_str)
    }

    pub fn set_error(&mut self, source: SourceKind, message: Option<String>) {
        match message {
            Some(message) => self.errors.insert(source, message),
            None => self.errors.remove(&source),
        };
    }

    fn commit_issues(&mut self, issues: Issues) -> Result<()> {
        write(&self.dir, ISSUES_FILE, &issues)?;
        self.issues = issues;
        Ok(())
    }

    /// Forgets the hidden cards that no saved item or issue points to anymore.
    fn drop_orphaned_hidden(&mut self) -> Result<()> {
        let mut hidden = self.hidden.clone();
        hidden.cards.retain(|card| {
            let issue = card.source == SourceKind::Redmine && self.issues.get(&card.url).is_some();
            issue || self.items.items.iter().any(|item| card.has(item))
        });
        self.commit_hidden(hidden)
    }

    /// Writes only a change, so that no file appears before something is hidden.
    fn commit_hidden(&mut self, hidden: Hidden) -> Result<()> {
        if hidden == self.hidden {
            return Ok(());
        }
        write(&self.dir, HIDDEN_FILE, &hidden)?;
        self.hidden = hidden;
        Ok(())
    }

    fn commit(&mut self, mut items: Items) -> Result<()> {
        let oldest = now_ms().saturating_sub(SEEN_KEPT_MS);
        items
            .items
            .retain(|item| item.seen_at.is_none_or(|seen| seen >= oldest));
        write(&self.dir, ITEMS_FILE, &items)?;
        self.items = items;
        Ok(())
    }
}

#[derive(Serialize)]
struct Versioned<'a, T> {
    version: u64,
    #[serde(flatten)]
    content: &'a T,
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(source) => return Err(io_error(path, source)),
    };
    let json_error = |source| Error::Json {
        path: path.to_owned(),
        source,
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(json_error)?;
    // Checked before the content, which another version may shape differently.
    let version = value["version"].as_u64().unwrap_or(0);
    if version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion {
            path: path.to_owned(),
            version,
        });
    }
    serde_json::from_value(value).map_err(json_error)
}

fn write<T: Serialize>(dir: &Path, name: &str, content: &T) -> Result<()> {
    let target = dir.join(name);
    let file = Versioned {
        version: FORMAT_VERSION,
        content,
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|source| Error::Json {
        path: target.clone(),
        source,
    })?;
    fs::create_dir_all(dir).map_err(|source| io_error(dir, source))?;
    write_atomically(&target, &json).map_err(|source| io_error(&target, source))
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}
