//! The Tasks menu: items, source settings and refetching. The store is never held while
//! a source is asked.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_tasks::{
    Fetched, GitLab, GitLabConfig, IssueCard, IssueDetails, IssueInfo, MrRoles, Redmine,
    RedmineConfig, Source, SourceKind, TaskItem, check_token, now_ms,
};
use serde::{Deserialize, Serialize};

use crate::App;
use crate::error::{ApiError, ApiJson, ApiQuery, ApiResult, blocking};

/// The sources with a refetch or a change of settings running.
#[derive(Clone, Default)]
pub(crate) struct Running(Arc<Mutex<HashSet<SourceKind>>>);

/// Holds a source until dropped.
struct Held {
    running: Running,
    source: SourceKind,
}

impl Running {
    fn hold(&self, source: SourceKind) -> ApiResult<Held> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.insert(source) {
            return Err(ApiError::conflict(format!(
                "{} is being refetched or changed",
                source.label()
            )));
        }
        Ok(Held {
            running: self.clone(),
            source,
        })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.running
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.source);
    }
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = TaskSourceView)]
pub(crate) struct SourceView {
    source: SourceKind,
    enabled: bool,
    /// GitLab only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    host: Option<String>,
    /// GitLab only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    roles: Option<MrRoles>,
    /// Redmine only, like `token_set`. The token itself is never sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    token_set: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    last_refetch_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    last_error: Option<String>,
    unseen: usize,
}

/// May ask the Keychain, so call it off the request threads.
fn view(app: &App, source: SourceKind) -> SourceView {
    let (configs, last_refetch_at, last_error, unseen) = {
        let store = app.tasks();
        (
            store.configs().clone(),
            store.last_refetch(source),
            store.last_error(source).map(str::to_owned),
            store.unseen(source),
        )
    };
    let roles = (source == SourceKind::Gitlab).then_some(configs.gitlab.roles);
    let (enabled, host, url, token_set, unreadable) = match source {
        SourceKind::Gitlab => (
            configs.gitlab.enabled,
            Some(configs.gitlab.host),
            None,
            None,
            None,
        ),
        SourceKind::Redmine => {
            let (token_set, unreadable) = match app.token_set(&configs.redmine) {
                Ok(set) => (set, None),
                Err(error) => (false, Some(error.to_string())),
            };
            let redmine = configs.redmine;
            (
                redmine.enabled,
                None,
                Some(redmine.url),
                Some(token_set),
                unreadable,
            )
        }
    };
    SourceView {
        source,
        enabled,
        host,
        roles,
        url,
        token_set,
        last_refetch_at,
        last_error: unreadable.or(last_error),
        unseen,
    }
}

fn kind(name: &str) -> ApiResult<SourceKind> {
    SourceKind::from_name(name).ok_or_else(|| ApiError::not_found(format!("no source: {name}")))
}

/// Only Redmine takes a token.
fn redmine_only(name: &str) -> ApiResult<()> {
    if kind(name)? != SourceKind::Redmine {
        return Err(ApiError::not_found(format!("{name} takes no token")));
    }
    Ok(())
}

pub(crate) async fn sources(State(app): State<App>) -> ApiResult<Json<Vec<SourceView>>> {
    blocking(move || {
        Ok(Json(
            SourceKind::ALL.map(|source| view(&app, source)).into(),
        ))
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Settings {
    enabled: bool,
    #[serde(default)]
    host: String,
    #[serde(default)]
    roles: MrRoles,
    #[serde(default)]
    url: String,
}

pub(crate) async fn configure(
    State(app): State<App>,
    Path(name): Path<String>,
    ApiJson(settings): ApiJson<Settings>,
) -> ApiResult<Json<SourceView>> {
    let source = kind(&name)?;
    let held = app.running.hold(source)?;
    blocking(move || {
        let _held = held;
        let enabled = settings.enabled;
        match source {
            SourceKind::Gitlab => app.tasks().set_gitlab(GitLabConfig {
                enabled,
                host: settings.host,
                roles: settings.roles,
            })?,
            SourceKind::Redmine => app.tasks().set_redmine(RedmineConfig {
                enabled,
                url: settings.url,
            })?,
        }
        Ok(Json(view(&app, source)))
    })
    .await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Token {
    token: String,
}

pub(crate) async fn set_token(
    State(app): State<App>,
    Path(name): Path<String>,
    body: Result<ApiJson<Token>, ApiError>,
) -> ApiResult<StatusCode> {
    redmine_only(&name)?;
    // The parser's own message can repeat what was sent.
    let ApiJson(body) = body.map_err(|_| ApiError::bad_request("expected {\"token\": text}"))?;
    let held = app.running.hold(SourceKind::Redmine)?;
    blocking(move || {
        let _held = held;
        let token = check_token(&body.token)?;
        app.save_token(Some(token))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub(crate) async fn remove_token(
    State(app): State<App>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    redmine_only(&name)?;
    let held = app.running.hold(SourceKind::Redmine)?;
    blocking(move || {
        let _held = held;
        app.save_token(None)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refetched {
    new_items: usize,
}

pub(crate) async fn refetch(
    State(app): State<App>,
    Path(name): Path<String>,
) -> ApiResult<Json<Refetched>> {
    let source = kind(&name)?;
    let held = app.running.hold(source)?;
    blocking(move || {
        let _held = held;
        let started = now_ms();
        let result = fetch(&app, source, started).and_then(|fetched| {
            app.tasks()
                .apply(source, fetched, started)
                .map_err(ApiError::from)
        });
        match result {
            Ok(new_items) => Ok(Json(Refetched { new_items })),
            Err(error) => {
                app.tasks()
                    .set_error(source, Some(error.message().to_owned()));
                Err(error)
            }
        }
    })
    .await
}

fn not_enabled(source: SourceKind) -> ApiError {
    ApiError::from(hub_tasks::Error::NotEnabled(source.label()))
}

/// May ask the Keychain, so call it off the request threads.
fn redmine_client(app: &App, config: RedmineConfig) -> ApiResult<Redmine> {
    if !config.enabled {
        return Err(not_enabled(SourceKind::Redmine));
    }
    let token = app.read_token(&config)?.ok_or(hub_tasks::Error::NoToken)?;
    Ok(Redmine::new(config.url, token, app.redmine_timeout))
}

fn fetch(app: &App, source: SourceKind, now: u64) -> ApiResult<Fetched> {
    let (configs, since, snapshots, parents, lacking, reread, seen_until) = {
        let store = app.tasks();
        (
            store.configs().clone(),
            store.since(source, now),
            store.snapshots().clone(),
            store.known_parents(),
            store.issues_to_backfill(now),
            store.issues_to_reread(),
            store.notes_seen_until(),
        )
    };
    let client: Box<dyn Source> = match source {
        SourceKind::Gitlab => {
            if !configs.gitlab.enabled {
                return Err(not_enabled(source));
            }
            let gitlab = configs.gitlab;
            Box::new(GitLab::new(app.glab.clone(), gitlab.host).with_roles(gitlab.roles))
        }
        SourceKind::Redmine => Box::new(
            redmine_client(app, configs.redmine)?
                .with_known_parents(parents)
                .with_backfill(lacking)
                .with_reread(reread)
                .with_seen_until(seen_until),
        ),
    };
    Ok(client.refetch(since, &snapshots)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IssueFilter {
    #[serde(default)]
    include_hidden: bool,
}

pub(crate) async fn issues(
    State(app): State<App>,
    ApiQuery(filter): ApiQuery<IssueFilter>,
) -> Json<Vec<IssueCard>> {
    Json(app.tasks().issue_cards(filter.include_hidden))
}

fn issue_number(id: &str) -> ApiResult<u64> {
    id.parse()
        .map_err(|_| ApiError::not_found(format!("no issue: {id}")))
}

/// Read from Redmine every time.
pub(crate) async fn issue(
    State(app): State<App>,
    Path(id): Path<String>,
) -> ApiResult<Json<IssueDetails>> {
    let id = issue_number(&id)?;
    blocking(move || {
        let (config, seen, seen_until, parents) = {
            let store = app.tasks();
            (
                store.configs().redmine.clone(),
                store.seen_note_id(id),
                store.notes_seen_until(),
                store.known_parents(),
            )
        };
        let redmine = redmine_client(&app, config)?
            .with_seen_until(seen_until)
            .with_known_parents(parents);
        Ok(Json(redmine.details(id, seen)?))
    })
    .await
}

/// For reads that show issues and save nothing. May ask the Keychain.
fn browsing_client(app: &App) -> ApiResult<Redmine> {
    let (config, parents) = {
        let store = app.tasks();
        (store.configs().redmine.clone(), store.known_parents())
    };
    Ok(redmine_client(app, config)?.with_known_parents(parents))
}

#[derive(Deserialize)]
pub(crate) struct Search {
    #[serde(default)]
    q: String,
}

/// Read from Redmine every time.
pub(crate) async fn search(
    State(app): State<App>,
    ApiQuery(search): ApiQuery<Search>,
) -> ApiResult<Json<Vec<IssueInfo>>> {
    if search.q.trim().is_empty() {
        return Err(ApiError::bad_request("q: expected text or an issue number"));
    }
    blocking(move || Ok(Json(browsing_client(&app)?.search(&search.q)?))).await
}

/// Read from Redmine every time.
pub(crate) async fn children(
    State(app): State<App>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<IssueInfo>>> {
    let id = issue_number(&id)?;
    blocking(move || Ok(Json(browsing_client(&app)?.children(id)?))).await
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotesSeen {
    /// The newest note the user has been shown.
    note_id: u64,
}

pub(crate) async fn notes_seen(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<NotesSeen>,
) -> ApiResult<StatusCode> {
    app.tasks()
        .mark_notes_seen(issue_number(&id)?, body.note_id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct Filter {
    source: Option<SourceKind>,
    seen: Option<bool>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ItemView {
    #[serde(flatten)]
    item: TaskItem,
    /// Whether its card is hidden.
    hidden: bool,
}

pub(crate) async fn items(
    State(app): State<App>,
    ApiQuery(filter): ApiQuery<Filter>,
) -> Json<Vec<ItemView>> {
    let store = app.tasks();
    let items = store.items(filter.source, filter.seen);
    Json(
        items
            .into_iter()
            .map(|item| ItemView {
                hidden: store.is_hidden(item.source, &item.url),
                item,
            })
            .collect(),
    )
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CardRef {
    source: SourceKind,
    /// Of the merge request or issue.
    url: String,
}

pub(crate) async fn hide_card(
    State(app): State<App>,
    ApiJson(card): ApiJson<CardRef>,
) -> ApiResult<StatusCode> {
    app.tasks().hide_card(card.source, &card.url)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn unhide_card(
    State(app): State<App>,
    ApiJson(card): ApiJson<CardRef>,
) -> ApiResult<StatusCode> {
    app.tasks().unhide_card(card.source, &card.url)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Seen {
    ids: Vec<String>,
}

pub(crate) async fn seen(
    State(app): State<App>,
    ApiJson(body): ApiJson<Seen>,
) -> ApiResult<StatusCode> {
    app.tasks().mark_seen(&body.ids)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SeenAll {
    source: SourceKind,
}

pub(crate) async fn seen_all(
    State(app): State<App>,
    ApiJson(body): ApiJson<SeenAll>,
) -> ApiResult<StatusCode> {
    app.tasks().mark_all_seen(body.source)?;
    Ok(StatusCode::NO_CONTENT)
}
