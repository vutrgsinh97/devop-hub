//! The Redmine issues a refetch has seen: what their cards say, and which notes are new.
//! Notes themselves are not saved.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::{SourceKind, TaskItem};

pub const ISSUES_FILE: &str = "redmine-issues.json";
/// How long an issue with nothing unseen is kept after its last update.
const IDLE_KEPT_MS: u64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ParentIssue {
    pub id: u64,
    /// Empty when Redmine did not show the parent.
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub tracker: Option<String>,
}

/// The numbers of the saved issues to read once more, for what was not saved before.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reread {
    /// Without a due date.
    pub due_dates: Vec<u64>,
    /// With new notes but not their authors.
    pub authors: Vec<u64>,
    /// With a parent whose tracker is not saved.
    pub parents: Vec<u64>,
}

/// What a card says about an issue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase", default)]
pub struct IssueInfo {
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub id: u64,
    /// Of the issue's page; it also tells two servers' equal numbers apart.
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub url: String,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub subject: String,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub tracker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub assignee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub parent: Option<ParentIssue>,
    /// Only the beginning, as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub description: Option<String>,
    /// `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub due_date: Option<String>,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub updated_on: u64,
}

/// An issue as a refetch found it.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedIssue {
    pub info: IssueInfo,
    /// Of all notes that other people wrote, by note id.
    pub note_authors: BTreeMap<u64, String>,
    /// The newest of them from before the time the refetch asked from, or for a
    /// backfilled issue from before its backfill: what counts as seen for an issue that
    /// was not saved yet or was only backfilled.
    pub seen_before: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredIssue {
    #[serde(flatten)]
    pub info: IssueInfo,
    /// The newest note by someone else.
    pub last_note_id: u64,
    pub seen_note_id: u64,
    pub new_notes: usize,
    /// The notes `new_notes` counts: marking may stop below the newest one.
    #[serde(default)]
    pub new_note_ids: Vec<u64>,
    /// Who wrote them, by note id, so that marking some also drops their authors.
    #[serde(default)]
    pub new_note_authors: BTreeMap<u64, String>,
    /// Set while the issue is only backfilled: its note ids are not known yet, and the
    /// notes written before this time count as seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_until: Option<u64>,
}

impl StoredIssue {
    /// What was seen never goes back.
    fn see_up_to(&mut self, note: u64) {
        self.seen_note_id = self.seen_note_id.max(note);
        let seen = self.seen_note_id;
        self.new_note_ids.retain(|&id| id > seen);
        self.new_note_authors.retain(|&id, _| id > seen);
        self.new_notes = self.new_note_ids.len();
    }

    /// Each once, in the order of their first new note.
    fn distinct_new_note_authors(&self) -> Vec<String> {
        let mut authors: Vec<String> = Vec::new();
        for author in self.new_note_authors.values() {
            if !authors.contains(author) {
                authors.push(author.clone());
            }
        }
        authors
    }

    /// An issue with nothing unseen that has not changed since `oldest` is dropped.
    fn is_kept(&self, unseen: &HashSet<&str>, oldest: u64) -> bool {
        self.new_notes > 0
            || unseen.contains(self.info.url.as_str())
            || self.info.updated_on >= oldest
    }
}

/// The addresses of the Redmine issues with unseen items.
fn unseen_urls(items: &[TaskItem]) -> HashSet<&str> {
    items
        .iter()
        .filter(|item| item.source == SourceKind::Redmine && item.seen_at.is_none())
        .map(|item| item.url.as_str())
        .collect()
}

/// A saved issue with its items, newest first.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct IssueCard {
    #[serde(flatten)]
    pub info: IssueInfo,
    pub new_notes: usize,
    pub new_note_authors: Vec<String>,
    pub hidden: bool,
    pub items: Vec<TaskItem>,
}

impl IssueCard {
    fn latest(&self) -> u64 {
        let item = self.items.first().map_or(0, |item| item.occurred_at);
        item.max(self.info.updated_on)
    }
}

/// By the address of the issue's page.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Issues {
    issues: BTreeMap<String, StoredIssue>,
    /// Set by the first refetch that did the `Reread`: an issue may well have no due
    /// date, so its absence alone would ask forever.
    #[serde(rename = "rereadDone")]
    reread_done: bool,
    /// The same for parent trackers. A flag of its own: files with `rereadDone` already
    /// set were saved without them.
    #[serde(rename = "parentRereadDone")]
    parent_reread_done: bool,
}

pub(crate) fn issue_url(base: &str, id: u64) -> String {
    format!("{base}/issues/{id}")
}

impl Issues {
    pub fn is_empty(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn get(&self, url: &str) -> Option<&StoredIssue> {
        self.issues.get(url)
    }

    pub fn with_new_notes(&self) -> usize {
        self.issues
            .values()
            .filter(|issue| issue.new_notes > 0)
            .count()
    }

    /// What is known of issues as parents, by number, so that one is not asked for again.
    pub fn known_parents(&self) -> BTreeMap<u64, ParentIssue> {
        let parents = self
            .issues
            .values()
            .filter_map(|issue| issue.info.parent.as_ref())
            .filter(|parent| !parent.subject.is_empty())
            .map(|parent| (parent.id, parent.clone()));
        let own = self.issues.values().map(|issue| {
            let parent = ParentIssue {
                id: issue.info.id,
                subject: issue.info.subject.clone(),
                tracker: issue.info.tracker.clone(),
            };
            (parent.id, parent)
        });
        // Later entries win: an issue's own fields are the fresher ones.
        parents.chain(own).collect()
    }

    pub fn to_reread(&self) -> Reread {
        let numbers = |done: bool, wanted: fn(&StoredIssue) -> bool| {
            self.issues
                .values()
                .filter(|issue| !done && wanted(issue))
                .map(|issue| issue.info.id)
                .collect()
        };
        Reread {
            due_dates: numbers(self.reread_done, |issue| issue.info.due_date.is_none()),
            authors: numbers(self.reread_done, |issue| {
                issue.new_notes > 0 && issue.new_note_authors.is_empty()
            }),
            parents: numbers(self.parent_reread_done, |issue| {
                let parent = issue.info.parent.as_ref();
                parent.is_some_and(|parent| parent.tracker.is_none())
            }),
        }
    }

    /// Saves what the `Reread` found, for the issues that are still saved. What was seen
    /// stays as it is. `authors` are of all notes by others, by the issue's address.
    pub fn apply_reread(
        &mut self,
        found: Vec<IssueInfo>,
        authors: BTreeMap<String, BTreeMap<u64, String>>,
    ) {
        for info in found {
            if let Some(issue) = self.issues.get_mut(&info.url) {
                issue.info = info;
            }
        }
        for (url, mut authors) in authors {
            if let Some(issue) = self.issues.get_mut(&url) {
                authors.retain(|id, _| issue.new_note_ids.contains(id));
                issue.new_note_authors = authors;
            }
        }
        self.reread_done = true;
        self.parent_reread_done = true;
    }

    pub fn merge(&mut self, fetched: Vec<FetchedIssue>) {
        for issue in fetched {
            let seen_note_id = match self.issues.get(&issue.info.url) {
                None => issue.seen_before,
                Some(stored) if stored.seen_until.is_some() => {
                    stored.seen_note_id.max(issue.seen_before)
                }
                Some(stored) => stored.seen_note_id,
            };
            let last_note_id = issue.note_authors.keys().next_back().copied();
            let mut new_note_authors = issue.note_authors;
            new_note_authors.retain(|&id, _| id > seen_note_id);
            let new_note_ids: Vec<u64> = new_note_authors.keys().copied().collect();
            let stored = StoredIssue {
                last_note_id: last_note_id.unwrap_or(0),
                seen_note_id,
                new_notes: new_note_ids.len(),
                new_note_ids,
                new_note_authors,
                seen_until: None,
                info: issue.info,
            };
            self.issues.insert(stored.info.url.clone(), stored);
        }
    }

    /// Saves issues read only for their cards at `at`; saved ones stay as they are.
    pub fn backfill(&mut self, found: Vec<IssueInfo>, at: u64) {
        for info in found {
            self.issues
                .entry(info.url.clone())
                .or_insert_with(|| StoredIssue {
                    info,
                    seen_until: Some(at),
                    ..StoredIssue::default()
                });
        }
    }

    /// The numbers of the issues of the server at `base` that have items but are not
    /// saved, or would be dropped by a `prune` at `now`: their cards would be bare.
    pub fn lacking(&self, items: &[TaskItem], base: &str, now: u64) -> Vec<u64> {
        let unseen = unseen_urls(items);
        let oldest = now.saturating_sub(IDLE_KEPT_MS);
        let numbers: BTreeSet<u64> = items
            .iter()
            .filter(|item| item.source == SourceKind::Redmine)
            .filter(|item| {
                !self
                    .issues
                    .get(&item.url)
                    .is_some_and(|issue| issue.is_kept(&unseen, oldest))
            })
            // Another server's numbers mean other issues.
            .filter_map(|item| {
                let id = item.url.rsplit('/').next()?.parse().ok()?;
                (item.url == issue_url(base, id)).then_some(id)
            })
            .collect();
        numbers.into_iter().collect()
    }

    /// The times before which notes count as seen, by issue number.
    pub fn seen_until(&self) -> BTreeMap<u64, u64> {
        self.issues
            .values()
            .filter_map(|issue| Some((issue.info.id, issue.seen_until?)))
            .collect()
    }

    /// Drops the issues with nothing unseen that have not changed for a long time. One
    /// with items that is not in `asked` stays: its items were marked seen while the
    /// refetch ran, so nothing would put it back. The next refetch asks for it.
    pub fn prune(&mut self, items: &[TaskItem], asked: &[u64], now: u64) {
        let unseen = unseen_urls(items);
        let with_items: HashSet<&str> = items
            .iter()
            .filter(|item| item.source == SourceKind::Redmine)
            .map(|item| item.url.as_str())
            .collect();
        let oldest = now.saturating_sub(IDLE_KEPT_MS);
        self.issues.retain(|url, issue| {
            issue.is_kept(&unseen, oldest)
                || (with_items.contains(url.as_str()) && !asked.contains(&issue.info.id))
        });
    }

    /// `note` is the newest one the user has been shown.
    pub fn mark_notes_seen(&mut self, url: &str, note: u64) {
        if let Some(issue) = self.issues.get_mut(url) {
            issue.see_up_to(note);
        }
    }

    pub fn mark_all_notes_seen_of(&mut self, url: &str) {
        if let Some(issue) = self.issues.get_mut(url) {
            issue.see_up_to(issue.last_note_id);
        }
    }

    pub fn mark_all_notes_seen(&mut self) {
        for issue in self.issues.values_mut() {
            issue.see_up_to(issue.last_note_id);
        }
    }

    /// `items` are Redmine's, newest first. None of the cards is marked hidden.
    pub fn cards(&self, items: Vec<TaskItem>) -> Vec<IssueCard> {
        let mut cards: BTreeMap<String, IssueCard> = self
            .issues
            .iter()
            .map(|(url, issue)| {
                let card = IssueCard {
                    info: issue.info.clone(),
                    new_notes: issue.new_notes,
                    new_note_authors: issue.distinct_new_note_authors(),
                    hidden: false,
                    items: Vec::new(),
                };
                (url.clone(), card)
            })
            .collect();
        for item in items {
            cards
                .entry(item.url.clone())
                // Items saved before their issue was: show what they know themselves.
                .or_insert_with(|| IssueCard {
                    info: IssueInfo {
                        id: item
                            .url
                            .rsplit('/')
                            .next()
                            .and_then(|id| id.parse().ok())
                            .unwrap_or_default(),
                        url: item.url.clone(),
                        subject: item.title.clone(),
                        project: item.project.clone(),
                        ..IssueInfo::default()
                    },
                    new_notes: 0,
                    new_note_authors: Vec::new(),
                    hidden: false,
                    items: Vec::new(),
                })
                .items
                .push(item);
        }
        let mut cards: Vec<IssueCard> = cards.into_values().collect();
        cards.sort_by(|a, b| {
            b.latest()
                .cmp(&a.latest())
                .then_with(|| a.info.url.cmp(&b.info.url))
        });
        cards
    }
}
