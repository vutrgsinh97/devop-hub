//! Redmine through its REST API, with GET requests only. The API token travels in a
//! header and is never part of a message.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::issues::issue_url;
use crate::sources::{Fetched, Snapshots, Source, SourceKind};
use crate::time::{format_utc, parse_rfc3339};
use crate::{Error, FetchedIssue, IssueInfo, ItemKind, ParentIssue, Reread, Result, TaskItem};

const PAGE: usize = 100;
/// How many issues a search by subject gives.
const SEARCH_LIMIT: usize = 50;
/// How much of a description is kept.
const DESCRIPTION_CHARS: usize = 500;
/// The relations that make an issue mine. Redmine cannot OR them, so each is one query.
const RELATIONS: [&str; 3] = ["assigned_to_id", "author_id", "watcher_id"];
const CURRENT_USER: &str = "/users/current.json";

/// One Redmine server and my token for it.
pub struct Redmine {
    url: String,
    token: String,
    agent: ureq::Agent,
    /// Parents that need not be asked for, if their tracker is known too.
    known_parents: BTreeMap<u64, ParentIssue>,
    /// Issues a refetch reads for their cards even if they did not change.
    backfill: Vec<u64>,
    /// Saved issues a refetch reads once more.
    reread: Reread,
    /// For backfilled issues, the time before which notes count as seen.
    seen_until: BTreeMap<u64, u64>,
}

/// A note of an issue, read when asked for and not saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: u64,
    pub author: String,
    pub created_on: u64,
    pub text: String,
    pub is_new: bool,
}

/// One issue in full with its notes, read when asked for and not saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct IssueDetails {
    pub id: u64,
    pub subject: String,
    pub project: String,
    pub author: String,
    pub created_on: u64,
    pub updated_on: u64,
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
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub target_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub parent: Option<ParentIssue>,
    /// `YYYY-MM-DD`, like `due_date`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub due_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub done_ratio: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub estimated_hours: Option<f64>,
    /// All of it, as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub description: Option<String>,
    /// Oldest first.
    pub notes: Vec<Note>,
}

/// A token goes into a header line, so it can only be visible ASCII.
pub fn check_token(token: &str) -> Result<&str> {
    let token = token.trim();
    if token.is_empty() || token.len() > 200 || !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err(Error::InvalidToken);
    }
    Ok(token)
}

#[derive(Deserialize)]
struct Named {
    id: u64,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct CurrentUser {
    user: Named,
}

#[derive(Deserialize)]
struct IssuePage<T> {
    issues: Vec<T>,
    total_count: usize,
}

#[derive(Deserialize)]
struct Issue {
    id: u64,
    subject: String,
    project: Named,
    author: Named,
    created_on: String,
}

/// The answer for one issue.
#[derive(Deserialize)]
struct Single<T> {
    issue: T,
}

/// What one issue says beyond the list it came from.
#[derive(Deserialize)]
struct Detailed {
    #[serde(default)]
    journals: Vec<Journal>,
    tracker: Option<Named>,
    status: Option<Named>,
    priority: Option<Named>,
    assigned_to: Option<Named>,
    parent: Option<Parent>,
    description: Option<String>,
    updated_on: Option<String>,
    due_date: Option<String>,
}

/// An issue with everything its details show.
#[derive(Deserialize)]
struct Full {
    #[serde(flatten)]
    issue: Issue,
    #[serde(flatten)]
    fields: Detailed,
    category: Option<Named>,
    fixed_version: Option<Named>,
    start_date: Option<String>,
    done_ratio: Option<u8>,
    estimated_hours: Option<f64>,
}

#[derive(Deserialize)]
struct Parent {
    id: u64,
}

/// Issues asked for by number.
#[derive(Deserialize)]
struct ByIds<T> {
    issues: Vec<T>,
}

/// An issue of a list with the fields of its card.
#[derive(Deserialize)]
struct Listed {
    #[serde(flatten)]
    issue: Issue,
    #[serde(flatten)]
    fields: Detailed,
}

/// An issue asked for as somebody's parent.
#[derive(Deserialize)]
struct NamedIssue {
    id: u64,
    subject: String,
    tracker: Option<Named>,
}

impl From<NamedIssue> for ParentIssue {
    fn from(issue: NamedIssue) -> Self {
        Self {
            id: issue.id,
            subject: issue.subject,
            tracker: issue.tracker.map(|tracker| tracker.name),
        }
    }
}

#[derive(Deserialize)]
struct Journal {
    id: u64,
    user: Named,
    notes: Option<String>,
    created_on: String,
    #[serde(default)]
    details: Vec<Detail>,
}

#[derive(Deserialize)]
struct Detail {
    property: String,
    name: String,
    new_value: Option<String>,
}

#[derive(Deserialize)]
struct Statuses {
    issue_statuses: Vec<Named>,
}

impl Journal {
    /// The text of the entry, if it is a note and not only a change.
    fn note(&self) -> Option<&str> {
        self.notes
            .as_deref()
            .filter(|notes| !notes.trim().is_empty())
    }

    /// What this entry set an attribute of the issue to.
    fn new_value(&self, attribute: &str) -> Option<&str> {
        self.details
            .iter()
            .find(|detail| detail.property == "attr" && detail.name == attribute)
            .and_then(|detail| detail.new_value.as_deref())
    }
}

/// Whether the address is on this Mac, where a proxy has no business.
fn is_loopback(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next(),
        None => authority.split(':').next(),
    }
    .unwrap_or_default();
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

impl Redmine {
    /// `timeout` is for one request.
    pub fn new(url: impl Into<String>, token: impl Into<String>, timeout: Duration) -> Self {
        let url = url.into();
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            // A redirect would carry the token header to wherever it points.
            .max_redirects(0)
            .http_status_as_error(false);
        if is_loopback(&url) {
            // The default takes a proxy from the environment.
            config = config.proxy(None);
        }
        Self {
            url,
            token: token.into(),
            agent: config.build().new_agent(),
            known_parents: BTreeMap::new(),
            backfill: Vec::new(),
            reread: Reread::default(),
            seen_until: BTreeMap::new(),
        }
    }

    pub fn with_known_parents(mut self, parents: BTreeMap<u64, ParentIssue>) -> Self {
        self.known_parents = parents;
        self
    }

    pub fn with_reread(mut self, reread: Reread) -> Self {
        self.reread = reread;
        self
    }

    pub fn with_backfill(mut self, issues: Vec<u64>) -> Self {
        self.backfill = issues;
        self
    }

    pub fn with_seen_until(mut self, times: BTreeMap<u64, u64>) -> Self {
        self.seen_until = times;
        self
    }

    fn me(&self) -> Result<u64> {
        Ok(self.get::<CurrentUser>(CURRENT_USER)?.user.id)
    }

    fn detail<T: DeserializeOwned>(&self, id: u64) -> Result<T> {
        let answer: Single<T> = self.get(&format!("/issues/{id}.json?include=journals"))?;
        Ok(answer.issue)
    }

    /// One issue with its notes. `seen` is the newest note marked seen; without it no
    /// note counts as new.
    pub fn details(&self, id: u64, seen: Option<u64>) -> Result<IssueDetails> {
        let me = self.me()?;
        let full: Full = self.detail(id)?;
        let Full { issue, fields, .. } = full;
        let notes = self.notes(id, &fields.journals, me, seen)?;
        let created_on = time_of(&issue.created_on)?;
        let updated_on = fields.updated_on.as_deref().map(time_of).transpose()?;
        let parent = fields
            .parent
            .map(|parent| self.named_parent(parent.id))
            .transpose()?;
        Ok(IssueDetails {
            id: issue.id,
            subject: issue.subject,
            project: issue.project.name,
            author: issue.author.name,
            created_on,
            updated_on: updated_on.unwrap_or(created_on),
            tracker: fields.tracker.map(|tracker| tracker.name),
            status: fields.status.map(|status| status.name),
            priority: fields.priority.map(|priority| priority.name),
            assignee: fields.assigned_to.map(|assignee| assignee.name),
            category: full.category.map(|category| category.name),
            target_version: full.fixed_version.map(|version| version.name),
            parent,
            start_date: full.start_date,
            due_date: fields.due_date,
            done_ratio: full.done_ratio,
            estimated_hours: full.estimated_hours,
            description: fields
                .description
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            notes,
        })
    }

    /// A number, with or without `#`, gives that issue and then its direct children;
    /// other text gives the last changed issues with it in their subject. Not saved.
    pub fn search(&self, query: &str) -> Result<Vec<IssueInfo>> {
        let query = query.trim();
        let listed = match issue_number(query) {
            Some(id) => {
                let mut found = self.by_ids::<Listed>(&[id])?;
                found.extend(self.listed_children(id)?);
                found
            }
            None => {
                let page: ByIds<Listed> = self.get(&format!(
                    "/issues.json?subject=~{}&status_id=*&sort=updated_on:desc\
                     &limit={SEARCH_LIMIT}",
                    encoded(query)
                ))?;
                page.issues
            }
        };
        self.named_infos(listed)
    }

    /// The direct children of an issue. Not saved.
    pub fn children(&self, id: u64) -> Result<Vec<IssueInfo>> {
        self.named_infos(self.listed_children(id)?)
    }

    fn listed_children(&self, id: u64) -> Result<Vec<Listed>> {
        let mut children = Vec::new();
        loop {
            let page: IssuePage<Listed> = self.get(&format!(
                "/issues.json?parent_id={id}&status_id=*&limit={PAGE}&offset={}",
                children.len()
            ))?;
            let empty = page.issues.is_empty();
            children.extend(page.issues);
            if empty || children.len() >= page.total_count {
                return Ok(children);
            }
        }
    }

    fn named_infos(&self, listed: Vec<Listed>) -> Result<Vec<IssueInfo>> {
        let mut found = listed
            .into_iter()
            .map(|listed| self.info(listed.issue, listed.fields))
            .collect::<Result<Vec<_>>>()?;
        self.name_parents(found.iter_mut().collect())?;
        Ok(found)
    }

    fn named_parent(&self, id: u64) -> Result<ParentIssue> {
        let known = self.known_parents.get(&id);
        if let Some(parent) = known.filter(|parent| parent.tracker.is_some()) {
            return Ok(parent.clone());
        }
        let found = self.by_ids::<NamedIssue>(&[id])?.pop();
        Ok(found
            .map(ParentIssue::from)
            .or_else(|| known.cloned())
            .unwrap_or(ParentIssue {
                id,
                ..ParentIssue::default()
            }))
    }

    fn notes(
        &self,
        issue: u64,
        journals: &[Journal],
        me: u64,
        seen: Option<u64>,
    ) -> Result<Vec<Note>> {
        let mut notes = Vec::new();
        for journal in journals {
            let Some(text) = journal.note() else {
                continue;
            };
            let created_on = time_of(&journal.created_on)?;
            let unseen = seen.is_some_and(|seen| journal.id > seen)
                && self
                    .seen_until
                    .get(&issue)
                    .is_none_or(|&until| created_on >= until);
            notes.push(Note {
                id: journal.id,
                author: journal.user.name.clone(),
                created_on,
                text: text.to_owned(),
                is_new: journal.user.id != me && unseen,
            });
        }
        Ok(notes)
    }

    /// Fills in the subjects and trackers of the parents, asking only for the unknown
    /// ones.
    fn name_parents(&self, mut issues: Vec<&mut IssueInfo>) -> Result<()> {
        let mut parents = self.known_parents.clone();
        parents.extend(issues.iter().map(|issue| {
            let parent = ParentIssue {
                id: issue.id,
                subject: issue.subject.clone(),
                tracker: issue.tracker.clone(),
            };
            (parent.id, parent)
        }));
        let unknown: BTreeSet<u64> = issues
            .iter()
            .filter_map(|issue| issue.parent.as_ref())
            .map(|parent| parent.id)
            .filter(|id| {
                parents
                    .get(id)
                    .is_none_or(|parent| parent.tracker.is_none())
            })
            .collect();
        let unknown: Vec<u64> = unknown.into_iter().collect();
        parents.extend(
            self.by_ids::<NamedIssue>(&unknown)?
                .into_iter()
                .map(|found| (found.id, ParentIssue::from(found))),
        );
        for parent in issues.iter_mut().filter_map(|issue| issue.parent.as_mut()) {
            if let Some(found) = parents.get(&parent.id) {
                *parent = found.clone();
            }
        }
        Ok(())
    }

    /// The issues with these numbers, in batches. Ones Redmine does not show are absent.
    fn by_ids<T: DeserializeOwned>(&self, ids: &[u64]) -> Result<Vec<T>> {
        let mut found = Vec::new();
        for ids in ids.chunks(PAGE) {
            let ids: Vec<String> = ids.iter().map(u64::to_string).collect();
            let page: ByIds<T> = self.get(&format!(
                "/issues.json?issue_id={}&status_id=*&limit={PAGE}",
                ids.join(",")
            ))?;
            found.extend(page.issues);
        }
        Ok(found)
    }

    fn info(&self, issue: Issue, fields: Detailed) -> Result<IssueInfo> {
        let updated_on = time_of(fields.updated_on.as_ref().unwrap_or(&issue.created_on))?;
        Ok(IssueInfo {
            id: issue.id,
            url: issue_url(&self.url, issue.id),
            subject: issue.subject,
            project: issue.project.name,
            tracker: fields.tracker.map(|tracker| tracker.name),
            status: fields.status.map(|status| status.name),
            priority: fields.priority.map(|priority| priority.name),
            assignee: fields.assigned_to.map(|assignee| assignee.name),
            parent: fields.parent.map(|parent| ParentIssue {
                id: parent.id,
                ..ParentIssue::default()
            }),
            description: fields.description.as_deref().and_then(excerpt),
            due_date: fields.due_date,
            updated_on,
        })
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let failed = |what: String| Error::Fetch(format!("Redmine: {what}"));
        let mut response = self
            .agent
            .get(format!("{}{path}", self.url))
            .header("X-Redmine-API-Key", &self.token)
            .call()
            .map_err(|error| failed(error.to_string()))?;
        let status = response.status().as_u16();
        match status {
            200..=299 => {}
            401 => return Err(failed("token rejected".to_owned())),
            403 | 404 if path == CURRENT_USER => {
                return Err(failed(format!(
                    "the REST API is disabled or the address is wrong (HTTP {status}). An \
                     administrator enables it under Administration → Settings → API."
                )));
            }
            300..=399 => {
                return Err(failed(format!(
                    "the server redirected (HTTP {status}); check the address"
                )));
            }
            _ => {
                let resource = path.split('?').next().unwrap_or(path);
                return Err(failed(format!("HTTP {status} for {resource}")));
            }
        }
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|error| failed(error.to_string()))?;
        serde_json::from_str(&body).map_err(|error| failed(format!("unexpected answer: {error}")))
    }

    /// The issues related to me that changed since `since`, by id.
    fn issues(&self, since: u64) -> Result<BTreeMap<u64, Issue>> {
        let mut issues = BTreeMap::new();
        // `%3E%3D` is `>=`.
        let updated = format!("%3E%3D{}", format_utc(since));
        for relation in RELATIONS {
            let mut offset = 0;
            loop {
                let page: IssuePage<Issue> = self.get(&format!(
                    "/issues.json?{relation}=me&status_id=*&updated_on={updated}\
                     &limit={PAGE}&offset={offset}"
                ))?;
                offset += page.issues.len();
                let last = page.issues.is_empty() || offset >= page.total_count;
                issues.extend(page.issues.into_iter().map(|issue| (issue.id, issue)));
                if last {
                    break;
                }
            }
        }
        Ok(issues)
    }
}

impl Source for Redmine {
    fn refetch(&self, since: u64, snapshots: &Snapshots) -> Result<Fetched> {
        let me = self.me()?;
        let statuses: HashMap<String, String> = self
            .get::<Statuses>("/issue_statuses.json")?
            .issue_statuses
            .into_iter()
            .map(|status| (status.id.to_string(), status.name))
            .collect();

        let mut items = Vec::new();
        let mut cards = Vec::new();
        let changed = self.issues(since)?;
        // The changed ones are read in full anyway.
        let unchanged: BTreeSet<u64> = self
            .backfill
            .iter()
            .chain(&self.reread.due_dates)
            .chain(&self.reread.authors)
            .chain(&self.reread.parents)
            .copied()
            .filter(|id| !changed.contains_key(id))
            .collect();
        let unchanged: Vec<u64> = unchanged.into_iter().collect();
        for issue in changed.into_values() {
            let url = issue_url(&self.url, issue.id);
            let item = |id: String, kind, reason: String, actor: &str, occurred_at| TaskItem {
                id,
                source: SourceKind::Redmine,
                kind,
                title: issue.subject.clone(),
                reason,
                url: url.clone(),
                project: issue.project.name.clone(),
                actor: Some(actor.to_owned()),
                role: None,
                occurred_at,
                seen_at: None,
            };

            let created = time_of(&issue.created_on)?;
            if created >= since && issue.author.id != me {
                items.push(item(
                    format!("redmine:issue:{}:{}", self.url, issue.id),
                    ItemKind::Issue,
                    "New issue".to_owned(),
                    &issue.author.name,
                    created,
                ));
            }

            let detail: Detailed = self.detail(issue.id)?;
            let mut note_authors = BTreeMap::new();
            let mut seen_before = 0;
            let seen_until = self.seen_until.get(&issue.id).copied().unwrap_or(since);
            for journal in &detail.journals {
                if journal.user.id == me {
                    continue;
                }
                let at = time_of(&journal.created_on)?;
                if journal.note().is_some() {
                    note_authors.insert(journal.id, journal.user.name.clone());
                    if at < seen_until {
                        seen_before = seen_before.max(journal.id);
                    }
                }
                if at < since {
                    continue;
                }
                let author = &journal.user.name;
                if journal.new_value("assigned_to_id") == Some(me.to_string().as_str()) {
                    items.push(item(
                        format!("redmine:assigned:{}:{}", self.url, journal.id),
                        ItemKind::Issue,
                        "Assigned to you".to_owned(),
                        author,
                        at,
                    ));
                }
                if let Some(status) = journal.new_value("status_id") {
                    let name = statuses
                        .get(status)
                        .map_or_else(|| format!("#{status}"), Clone::clone);
                    items.push(item(
                        format!("redmine:status:{}:{}", self.url, journal.id),
                        ItemKind::Status,
                        format!("Status → {name}"),
                        author,
                        at,
                    ));
                }
            }

            cards.push(FetchedIssue {
                info: self.info(issue, detail)?,
                note_authors,
                seen_before,
            });
        }
        let mut backfilled = Vec::new();
        let mut reread = Vec::new();
        let mut reread_authors = BTreeMap::new();
        for listed in self.by_ids::<Listed>(&unchanged)? {
            let id = listed.issue.id;
            let info = self.info(listed.issue, listed.fields)?;
            // Only for an issue the list showed: a gone one would fail every refetch.
            if self.reread.authors.contains(&id) {
                let detail: Detailed = self.detail(id)?;
                let authors: BTreeMap<u64, String> = detail
                    .journals
                    .iter()
                    .filter(|journal| journal.user.id != me && journal.note().is_some())
                    .map(|journal| (journal.id, journal.user.name.clone()))
                    .collect();
                reread_authors.insert(info.url.clone(), authors);
            }
            // `name_parents` below asks for the trackers of these too.
            if self.reread.due_dates.contains(&id) || self.reread.parents.contains(&id) {
                reread.push(info.clone());
            }
            if self.backfill.contains(&id) {
                backfilled.push(info);
            }
        }
        self.name_parents(
            cards
                .iter_mut()
                .map(|card| &mut card.info)
                .chain(&mut backfilled)
                .chain(&mut reread)
                .collect(),
        )?;

        Ok(Fetched {
            items,
            snapshots: snapshots.clone(),
            issues: cards,
            backfilled,
            asked: self.backfill.clone(),
            reread,
            reread_authors,
        })
    }
}

/// The issue number a search asks for, if it is one.
fn issue_number(query: &str) -> Option<u64> {
    let digits = query.strip_prefix('#').unwrap_or(query);
    // `parse` alone would also take a leading `+`.
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Percent-encodes a query value.
fn encoded(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn excerpt(description: &str) -> Option<String> {
    let text: String = description.trim().chars().take(DESCRIPTION_CHARS).collect();
    (!text.is_empty()).then_some(text)
}

fn time_of(text: &str) -> Result<u64> {
    parse_rfc3339(text)
        .ok_or_else(|| Error::Fetch(format!("Redmine: unexpected time in the answer: {text}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_this_machine_are_loopback() {
        for url in [
            "http://127.0.0.1:3000",
            "http://localhost/redmine",
            "https://[::1]:8443",
        ] {
            assert!(is_loopback(url), "{url}");
        }
        for url in [
            "https://redmine.example.com",
            "http://10.0.0.1",
            "http://localhost.example.com",
        ] {
            assert!(!is_loopback(url), "{url}");
        }
    }
}
