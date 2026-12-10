//! GitLab through the `glab` command, which holds the login. Only `glab api` GET requests
//! are ever run.

use std::collections::{BTreeMap, BTreeSet, HashMap};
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

use crate::sources::{
    Fetched, MrRole, MrRoles, MrSnapshot, PipelineSnapshot, Snapshots, Source, SourceKind,
};
use crate::time::{now_ms, parse_rfc3339};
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
    roles: MrRoles,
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
    #[serde(default)]
    user_notes_count: u64,
    updated_at: String,
    web_url: String,
    references: Option<References>,
    /// Not in the answer: which of my lists it was on.
    #[serde(skip)]
    roles: BTreeSet<MrRole>,
}

/// What only the answer for a single merge request has.
#[derive(Deserialize)]
struct MergeRequestDetail {
    head_pipeline: Option<Pipeline>,
}

#[derive(Deserialize)]
struct Pipeline {
    id: u64,
    status: String,
    finished_at: Option<String>,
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
            role: self.roles.first().copied(),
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
            roles: MrRoles::default(),
        }
    }

    pub fn with_roles(mut self, roles: MrRoles) -> Self {
        self.roles = roles;
        self
    }

    /// The open merge requests of every watched role, each once.
    fn watched(&self, me: &str) -> Result<Vec<MergeRequest>> {
        let lists = [
            (
                self.roles.author,
                MrRole::Author,
                "scope=created_by_me".to_owned(),
            ),
            (
                self.roles.reviewer,
                MrRole::Reviewer,
                format!("scope=all&reviewer_username={me}"),
            ),
            (
                self.roles.assignee,
                MrRole::Assignee,
                "scope=assigned_to_me".to_owned(),
            ),
        ];
        let mut watched: Vec<MergeRequest> = Vec::new();
        let mut places = HashMap::new();
        for (_, role, filter) in lists.into_iter().filter(|(on, ..)| *on) {
            let path = format!("merge_requests?{filter}&state=opened&per_page=100");
            for mr in self.list::<MergeRequest>(&path)? {
                let place = *places.entry(mr.id).or_insert_with(|| {
                    watched.push(mr);
                    watched.len() - 1
                });
                watched[place].roles.insert(role);
            }
        }
        Ok(watched)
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

    /// The head pipeline of a merge request, and the row if it has news. `before` is the
    /// one remembered.
    fn pipeline(
        &self,
        mr: &MergeRequest,
        before: Option<&PipelineSnapshot>,
        since: u64,
        started: u64,
    ) -> Result<(Option<PipelineSnapshot>, Option<TaskItem>)> {
        // The lists do not carry it.
        let path = format!("projects/{}/merge_requests/{}", mr.project_id, mr.iid);
        // One that cannot be read must not hold back the news of the others.
        let Ok(output) = self.get(&path) else {
            return Ok((before.cloned(), None));
        };
        let detail: MergeRequestDetail = self.parse(&output)?;
        let Some(pipeline) = detail.head_pipeline else {
            return Ok((before.cloned(), None));
        };
        let now = PipelineSnapshot {
            id: pipeline.id,
            status: pipeline.status,
        };
        let finished = pipeline.finished_at.as_deref().map(time_of).transpose()?;
        let changed = match before {
            Some(before) => *before != now,
            // Never read before, so only the time tells whether this is news.
            None => finished.is_some_and(|at| at >= since),
        };
        let reason = match now.status.as_str() {
            "success" => "Pipeline passed",
            "failed" => "Pipeline failed",
            "canceled" => "Pipeline canceled",
            _ => return Ok((Some(now), None)),
        };
        if !changed {
            return Ok((Some(now), None));
        }
        // A retry that ends the same way is a row only if a refetch saw it unfinished, as
        // only the id and status are compared. The finish time gives that row its own id.
        let id = format!(
            "gitlab:pipeline:{}:{}:{}:{}:{}",
            self.host,
            mr.id,
            now.id,
            now.status,
            pipeline.finished_at.as_deref().unwrap_or_default()
        );
        let mut item = mr.item(
            id,
            ItemKind::Pipeline,
            reason.to_owned(),
            finished.unwrap_or(started),
        );
        // The anchor keeps the row on the card of its merge request.
        item.url = format!("{}#pipeline_{}", mr.web_url, now.id);
        Ok((Some(now), Some(item)))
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
        // All open ones, as one may change (comments, its pipeline) without a newer
        // `updated_at`.
        let watched = self.watched(&me)?;

        let mut items = Vec::new();
        let mut snapshots = previous.clone();
        // One that left my review list is news again if it comes back.
        if self.roles.reviewer {
            for snapshot in snapshots.merge_requests.values_mut() {
                snapshot.roles.remove(&MrRole::Reviewer);
            }
        }

        for mr in &watched {
            let before = previous.merge_requests.get(&mr.id);
            let was_reviewer =
                before.is_some_and(|before| before.roles.contains(&MrRole::Reviewer));
            if mr.roles.contains(&MrRole::Reviewer) && !was_reviewer {
                // The time of the request is not in the list. It is part of the id, so
                // that a later request for the same one is a row of its own.
                let id = format!("gitlab:review:{}:{}:{started}", self.host, mr.id);
                let mut item = mr.item(id, ItemKind::Review, "Review requested".into(), started);
                item.role = Some(MrRole::Reviewer);
                items.push(item);
            }
            let (pipeline, item) = self.pipeline(
                mr,
                before.and_then(|before| before.pipeline.as_ref()),
                since,
                started,
            )?;
            items.extend(item);
            let mut roles = mr.roles.clone();
            // Not asked while it is off, so what was known stays.
            if !self.roles.reviewer && was_reviewer {
                roles.insert(MrRole::Reviewer);
            }
            snapshots.merge_requests.insert(
                mr.id,
                MrSnapshot {
                    user_notes_count: mr.user_notes_count,
                    pipeline,
                    roles,
                },
            );
        }

        for mr in &watched {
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

fn time_of(text: &str) -> Result<u64> {
    parse_rfc3339(text).ok_or_else(|| Error::Fetch(format!("unexpected time from GitLab: {text}")))
}

fn unexpected(error: serde_json::Error) -> Error {
    Error::Fetch(format!("unexpected answer from glab: {error}"))
}
