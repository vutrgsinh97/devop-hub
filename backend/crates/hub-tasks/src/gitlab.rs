//! GitLab through the `glab` command, which holds the login. Only `glab api` GET requests
//! are ever run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::sources::{Fetched, MrSnapshot, Snapshots, Source, SourceKind};
use crate::time::{format_utc, now_ms, parse_rfc3339};
use crate::{Error, ItemKind, Result, TaskItem};

/// The longest part of glab's own error output that is passed on.
const ERROR_LIMIT: usize = 500;

/// How `glab` is run. Clones share the cached user names.
#[derive(Debug, Clone)]
pub struct Glab {
    program: PathBuf,
    timeout: Duration,
    /// My user name by host.
    usernames: Arc<Mutex<HashMap<String, String>>>,
}

impl Default for Glab {
    fn default() -> Self {
        Self::new("glab", Duration::from_secs(60))
    }
}

impl Glab {
    /// `timeout` is for one call of `program`.
    pub fn new(program: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            program: program.into(),
            timeout,
            usernames: Arc::default(),
        }
    }
}

/// One GitLab server.
#[derive(Debug)]
pub struct GitLab {
    glab: Glab,
    host: String,
}

#[derive(Deserialize)]
struct User {
    username: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct MergeRequest {
    id: u64,
    iid: u64,
    project_id: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    detailed_merge_status: Option<String>,
    #[serde(default)]
    user_notes_count: u64,
    updated_at: String,
    merged_at: Option<String>,
    closed_at: Option<String>,
    web_url: String,
    author: Option<User>,
    references: Option<References>,
}

#[derive(Deserialize)]
struct References {
    /// `group/project!12`.
    full: String,
}

#[derive(Deserialize)]
struct Note {
    id: u64,
    #[serde(default)]
    system: bool,
    created_at: String,
    author: User,
}

impl MergeRequest {
    fn snapshot(&self, before: Option<&MrSnapshot>) -> MrSnapshot {
        let detailed_merge_status = match self.detailed_merge_status.as_deref() {
            // GitLab is still working it out: what was known stays.
            Some("checking" | "unchecked" | "preparing") => {
                before.and_then(|before| before.detailed_merge_status.clone())
            }
            _ => self.detailed_merge_status.clone(),
        };
        MrSnapshot {
            state: self.state.clone(),
            draft: self.draft,
            detailed_merge_status,
            user_notes_count: self.user_notes_count,
        }
    }

    /// When it was merged or closed, if it is.
    fn ended_at(&self) -> Option<&str> {
        match self.state.as_str() {
            "merged" => self.merged_at.as_deref(),
            "closed" => self.closed_at.as_deref(),
            _ => None,
        }
    }

    fn item(&self, id: String, kind: ItemKind, reason: String, occurred_at: u64) -> TaskItem {
        let project = self.references.as_ref().map_or_else(
            || format!("project {}", self.project_id),
            |references| {
                let full = &references.full;
                full.split_once('!')
                    .map_or(full.as_str(), |(project, _)| project)
                    .to_owned()
            },
        );
        TaskItem {
            id,
            source: SourceKind::Gitlab,
            kind,
            title: self.title.clone(),
            reason,
            url: self.web_url.clone(),
            project,
            actor: None,
            occurred_at,
            seen_at: None,
        }
    }
}

impl GitLab {
    pub fn new(glab: Glab, host: impl Into<String>) -> Self {
        Self {
            glab,
            host: host.into(),
        }
    }

    fn username(&self) -> Result<String> {
        let cache = || {
            self.glab
                .usernames
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(name) = cache().get(&self.host) {
            return Ok(name.clone());
        }
        let user: User = self.parse(&self.get("user")?)?;
        cache().insert(self.host.clone(), user.username.clone());
        Ok(user.username)
    }

    fn parse<T: DeserializeOwned>(&self, output: &[u8]) -> Result<T> {
        serde_json::from_slice(output).map_err(unexpected)
    }

    /// All pages of a list. Some versions of glab print one array per page.
    fn list<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        let output = self.get(path)?;
        let mut all = Vec::new();
        for page in serde_json::Deserializer::from_slice(&output).into_iter::<Vec<T>>() {
            all.extend(page.map_err(unexpected)?);
        }
        Ok(all)
    }

    /// Standard output of one GET. `glab` runs in a group of its own, so that on a
    /// timeout what it started is killed with it.
    fn get(&self, path: &str) -> Result<Vec<u8>> {
        let child = Command::new(&self.glab.program)
            .args(["api", "--hostname", &self.host])
            .args(["--paginate", "--output", "json", path])
            .env("NO_COLOR", "1")
            .env("GLAB_CHECK_UPDATE", "false")
            // It would print the request headers, token included, to the error output.
            .env_remove("GLAB_DEBUG_HTTP")
            // Any of these would replace the stored login and be sent to the saved host.
            .env_remove("GITLAB_TOKEN")
            .env_remove("GITLAB_ACCESS_TOKEN")
            .env_remove("OAUTH_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => {
                    Error::Fetch("glab was not found; is it installed and on PATH?".to_owned())
                }
                _ => Error::Fetch(format!("cannot run glab: {error}")),
            })?;
        let group = Pid::from_raw(child.id() as i32);
        let (done, finished) = mpsc::channel();
        thread::spawn(move || done.send(child.wait_with_output()));
        let output: Output = match finished.recv_timeout(self.glab.timeout) {
            Ok(output) => output.map_err(|error| Error::Fetch(format!("glab failed: {error}")))?,
            Err(_) => {
                // Gone already is fine.
                let _ = killpg(group, Signal::SIGKILL);
                return Err(Error::Fetch("glab timed out".to_owned()));
            }
        };
        if output.status.success() {
            return Ok(output.stdout);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message: String = stderr.trim().chars().take(ERROR_LIMIT).collect();
        let message = if message.is_empty() {
            output.status.to_string()
        } else {
            message
        };
        Err(Error::Fetch(format!(
            "glab failed: {message}\nCheck the login with: glab auth status --hostname {}",
            self.host
        )))
    }
}

impl Source for GitLab {
    fn refetch(&self, since: u64, previous: &Snapshots) -> Result<Fetched> {
        let started = now_ms();
        let me = self.username()?;
        let query = format!("state=all&updated_after={}&per_page=100", format_utc(since));
        let mut mine: Vec<MergeRequest> =
            self.list(&format!("merge_requests?scope=created_by_me&{query}"))?;
        // An open one may change (comments, a moved target branch) without a newer
        // `updated_at`, so all of them are compared.
        let open: Vec<MergeRequest> =
            self.list("merge_requests?scope=created_by_me&state=opened&per_page=100")?;
        let listed: HashSet<u64> = mine.iter().map(|mr| mr.id).collect();
        mine.extend(open.into_iter().filter(|mr| !listed.contains(&mr.id)));
        let reviews: Vec<MergeRequest> =
            self.list(&format!("merge_requests?scope=reviews_for_me&{query}"))?;

        let mut items = Vec::new();
        let mut snapshots = previous.clone();

        for mr in &reviews {
            if mr.state == "opened" && snapshots.review_ids.insert(mr.id) {
                let mut item = mr.item(
                    format!("gitlab:review:{}:{}", self.host, mr.id),
                    ItemKind::Review,
                    "Review requested".to_owned(),
                    time_of(&mr.updated_at)?,
                );
                item.actor = mr.author.as_ref().map(|author| author.name.clone());
                items.push(item);
            }
        }

        let mut compared = HashSet::new();
        for mr in mine.iter().chain(&reviews) {
            if !compared.insert(mr.id) {
                continue;
            }
            let before = previous.merge_requests.get(&mr.id);
            let now = mr.snapshot(before);
            let change = match before {
                Some(before) => {
                    status_change(before, &now).map(|reason| (reason, mr.updated_at.as_str()))
                }
                // Never seen before, so only the time tells whether this is news.
                None => match mr.ended_at() {
                    Some(at) if time_of(at)? >= since => Some((words(&mr.state), at)),
                    _ => None,
                },
            };
            if let Some((reason, at)) = change {
                let id = format!(
                    "gitlab:status:{}:{}:{}:{}:{}:{}",
                    self.host,
                    mr.id,
                    mr.updated_at,
                    now.state,
                    now.draft,
                    now.detailed_merge_status.as_deref().unwrap_or_default()
                );
                // An `updated_at` from before the cursor does not tell when this happened.
                let occurred_at = if time_of(&mr.updated_at)? < since {
                    started
                } else {
                    time_of(at)?
                };
                items.push(mr.item(id, ItemKind::Status, reason, occurred_at));
            }
            snapshots.merge_requests.insert(mr.id, now);
        }

        for mr in &mine {
            // Both signs, as it is not documented that a comment moves `updated_at`.
            let recounted = previous
                .merge_requests
                .get(&mr.id)
                .is_some_and(|before| before.user_notes_count != mr.user_notes_count);
            if !recounted && time_of(&mr.updated_at)? <= since {
                continue;
            }
            let notes: Vec<Note> = self.list(&format!(
                "projects/{}/merge_requests/{}/notes?sort=desc&order_by=created_at&per_page=100",
                mr.project_id, mr.iid
            ))?;
            for note in notes {
                let created = time_of(&note.created_at)?;
                if created < since || note.system || note.author.username == me {
                    continue;
                }
                let mut item = mr.item(
                    format!(
                        "gitlab:note:{}:{}:{}:{}",
                        self.host, mr.project_id, mr.iid, note.id
                    ),
                    ItemKind::Comment,
                    format!("New comment by {}", note.author.name),
                    created,
                );
                item.url = format!("{}#note_{}", mr.web_url, note.id);
                item.actor = Some(note.author.name);
                items.push(item);
            }
        }

        Ok(Fetched {
            items,
            snapshots,
            issues: Vec::new(),
            backfilled: Vec::new(),
            asked: Vec::new(),
            reread: Vec::new(),
            reread_authors: BTreeMap::new(),
        })
    }
}

/// What to say about the difference, if there is one worth saying.
fn status_change(before: &MrSnapshot, now: &MrSnapshot) -> Option<String> {
    // A new state says it all; the other fields only follow from it.
    if before.state != now.state {
        return Some(match now.state.as_str() {
            "opened" => "Reopened".to_owned(),
            other => words(other),
        });
    }
    let mut changes = Vec::new();
    if before.draft != now.draft {
        changes.push(if now.draft { "Draft on" } else { "Draft off" }.to_owned());
    }
    // Nothing known before (first seen while GitLab was checking) is not a change.
    if before.detailed_merge_status.is_some()
        && before.detailed_merge_status != now.detailed_merge_status
    {
        match now.detailed_merge_status.as_deref() {
            // Already said by "Draft on".
            Some("draft_status") | None => {}
            Some("need_rebase") => changes.push("Needs rebase".to_owned()),
            Some("conflict") => changes.push("Has conflicts".to_owned()),
            Some(other) => changes.push(words(other)),
        }
    }
    (!changes.is_empty()).then(|| changes.join(", "))
}

/// `not_approved` → `Not approved`.
fn words(value: &str) -> String {
    let mut text = value.replace('_', " ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

fn time_of(text: &str) -> Result<u64> {
    parse_rfc3339(text).ok_or_else(|| Error::Fetch(format!("unexpected time from GitLab: {text}")))
}

fn unexpected(error: serde_json::Error) -> Error {
    Error::Fetch(format!("unexpected answer from glab: {error}"))
}
