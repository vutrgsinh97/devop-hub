//! The Tasks menu: news from GitLab and Redmine. Marking seen keeps a card listed;
//! hiding takes it off until something new. Both are only read: GitLab through
//! `glab api` GET requests, Redmine through its REST API.

mod error;
mod gitlab;
mod hidden;
mod issues;
mod items;
mod redmine;
mod secrets;
mod sources;
mod time;

pub use error::{Error, Result};
pub use gitlab::{GitLab, Glab};
pub use hidden::HIDDEN_FILE;
pub use issues::{
    FetchedIssue, ISSUES_FILE, IssueCard, IssueInfo, ParentIssue, Reread, StoredIssue,
};
pub use items::{ITEMS_FILE, ItemKind, TaskItem, TaskStore};
pub use redmine::{IssueDetails, Note, Redmine, check_token};
pub use secrets::{Keychain, SecretStore};
pub use sources::{
    Fetched, GitLabConfig, MrSnapshot, PipelineSnapshot, RedmineConfig, SOURCES_FILE, Snapshots,
    Source, SourceConfigs, SourceKind,
};
pub use time::now_ms;
