//! The places news comes from: their saved settings, which hold no secrets, and what a
//! refetch of one returns.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Error, FetchedIssue, IssueInfo, Result, TaskItem};

pub const SOURCES_FILE: &str = "task-sources.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Gitlab,
    Redmine,
}

impl SourceKind {
    pub const ALL: [Self; 2] = [Self::Gitlab, Self::Redmine];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "gitlab" => Some(Self::Gitlab),
            "redmine" => Some(Self::Redmine),
            _ => None,
        }
    }

    /// For messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Gitlab => "GitLab",
            Self::Redmine => "Redmine",
        }
    }
}

/// What I am to a merge request. The order is the one a row is tagged by when I am more
/// than one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum MrRole {
    Author,
    Reviewer,
    Assignee,
}

/// Whose open merge requests are watched. All by default, also for settings saved before
/// this could be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct MrRoles {
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub author: bool,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub reviewer: bool,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub assignee: bool,
}

impl Default for MrRoles {
    fn default() -> Self {
        Self {
            author: true,
            reviewer: true,
            assignee: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitLabConfig {
    pub enabled: bool,
    pub host: String,
    pub roles: MrRoles,
}

impl GitLabConfig {
    /// The host becomes an argument of `glab`, so only what a host name and port can be.
    pub(crate) fn checked(mut self) -> Result<Self> {
        self.host = self.host.trim().to_owned();
        let valid = self
            .host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
            && !self.host.starts_with(['-', '.', ':']);
        if !valid || (self.enabled && self.host.is_empty()) {
            return Err(Error::InvalidHost);
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RedmineConfig {
    pub enabled: bool,
    /// Without a trailing slash.
    pub url: String,
}

impl RedmineConfig {
    pub(crate) fn checked(mut self) -> Result<Self> {
        self.url = self.url.trim().trim_end_matches('/').to_owned();
        if self.url.is_empty() && !self.enabled {
            return Ok(self);
        }
        let rest = self
            .url
            .strip_prefix("https://")
            .or_else(|| self.url.strip_prefix("http://"))
            .ok_or(Error::InvalidUrl)?;
        let authority = rest.split('/').next().unwrap_or_default();
        let plain = !self
            .url
            .contains(|c: char| c.is_whitespace() || c.is_control() || "?#".contains(c));
        if authority.is_empty() || authority.contains('@') || !plain {
            return Err(Error::InvalidUrl);
        }
        Ok(self)
    }

    /// The Keychain account of the API token: one per address.
    pub fn account(&self) -> String {
        format!("redmine:{}", self.url)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceConfigs {
    pub gitlab: GitLabConfig,
    pub redmine: RedmineConfig,
}

/// A merge request as last seen, to tell what changed since.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MrSnapshot {
    pub user_notes_count: u64,
    /// The head pipeline; `None` until one was read.
    #[serde(default)]
    pub pipeline: Option<PipelineSnapshot>,
    /// A review request is news only when `Reviewer` was not here before.
    #[serde(default)]
    pub roles: BTreeSet<MrRole>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineSnapshot {
    pub id: u64,
    pub status: String,
}

/// What a source remembers between refetches besides the time. Only GitLab needs it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshots {
    pub merge_requests: BTreeMap<u64, MrSnapshot>,
}

#[derive(Debug)]
pub struct Fetched {
    pub items: Vec<TaskItem>,
    pub snapshots: Snapshots,
    /// Redmine only.
    pub issues: Vec<FetchedIssue>,
    /// Redmine only: issues read just for their cards, without their notes.
    pub backfilled: Vec<IssueInfo>,
    /// Redmine only: the numbers the refetch was asked to backfill.
    pub asked: Vec<u64>,
    /// Redmine only: saved issues read once more for their cards.
    pub reread: Vec<IssueInfo>,
    /// Redmine only: for saved issues, who wrote the notes of others, by the issue's
    /// address and the note id.
    pub reread_authors: BTreeMap<String, BTreeMap<u64, String>>,
}

/// Something that can be asked for what is new. Blocks until done; either everything is
/// returned or an error, never a part. The exception: GitLab leaves out a pipeline it
/// cannot read.
pub trait Source {
    fn refetch(&self, since: u64, snapshots: &Snapshots) -> Result<Fetched>;
}
