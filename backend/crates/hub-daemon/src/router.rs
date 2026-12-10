use axum::Router;
use axum::http::Uri;
use axum::middleware;
use axum::routing::{any, get, post, put};
use tower_http::services::{ServeDir, ServeFile};

use crate::error::ApiError;
use crate::info::Info;
use crate::{
    App, events, folders, git, host, info, jobs, notifications, services, shared_env, tasks,
    watched, workspaces, worktrees,
};

/// `port` is the one the router is served on.
pub(crate) fn build(app: App, port: u16) -> Router {
    let info = Info::new(port, app.data_dir.clone());
    let api = Router::new()
        .route("/workspaces", get(workspaces::list).post(workspaces::add))
        .route(
            "/workspaces/{id}",
            put(workspaces::rename).delete(workspaces::remove),
        )
        .route("/workspaces/{id}/sources", post(workspaces::add_source))
        .route(
            "/workspaces/{id}/sources/{source_id}",
            put(workspaces::update_source).delete(workspaces::remove_source),
        )
        .route("/workspaces/{id}/env", put(shared_env::set_env))
        .route("/workspaces/{id}/approval", put(workspaces::set_approval))
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route("/jobs/{id}", get(jobs::get))
        .route("/jobs/{id}/wait", get(jobs::wait))
        .route("/jobs/{id}/done", post(jobs::done))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/approve", post(jobs::approve))
        .route("/jobs/{id}/reject", post(jobs::reject))
        .route(
            "/workspaces/{id}/secrets/{key}",
            put(shared_env::set_secret).delete(shared_env::remove_secret),
        )
        .route("/workspaces/{id}/stop", post(services::stop_workspace))
        .route("/workspaces/{id}/git", get(git::statuses))
        .route(
            "/workspaces/{id}/sources/{source_id}/git/branches",
            get(git::branches),
        )
        .route(
            "/workspaces/{id}/sources/{source_id}/git/fetch",
            post(git::fetch),
        )
        .route(
            "/workspaces/{id}/sources/{source_id}/git/pull",
            post(git::pull),
        )
        .route(
            "/workspaces/{id}/sources/{source_id}/git/checkout",
            post(git::checkout),
        )
        .route("/worktrees", get(worktrees::list).post(worktrees::create))
        .route("/worktrees/remove", post(worktrees::remove))
        .route("/worktrees/repos", get(watched::get).put(watched::put))
        .route("/info", get(move || info::get(info.clone())))
        .route("/services/{id}/run", post(services::run))
        .route("/services/{id}/stop", post(services::stop))
        .route("/services/{id}/restart", post(services::restart))
        .route("/services/{id}/build", post(services::build))
        .route(
            "/services/{id}/build-restart",
            post(services::build_restart),
        )
        .route("/services/{id}/git/branches", get(git::service_branches))
        .route("/services/{id}/git/fetch", post(git::service_fetch))
        .route("/services/{id}/git/pull", post(git::service_pull))
        .route("/services/{id}/git/checkout", post(git::service_checkout))
        .route("/services/{id}/logs", get(services::logs))
        .route("/runtime", get(services::runtime))
        .route("/events", get(events::stream))
        .route("/notifications", get(notifications::list))
        .route("/notifications/read", post(notifications::read))
        .route("/scan", post(folders::scan))
        .route("/find-repos", post(folders::find_repos))
        .route("/fs/dirs", get(folders::dirs))
        .route("/tasks/items", get(tasks::items))
        .route("/tasks/items/seen", post(tasks::seen))
        .route("/tasks/items/seen-all", post(tasks::seen_all))
        .route("/tasks/cards/hide", post(tasks::hide_card))
        .route("/tasks/cards/unhide", post(tasks::unhide_card))
        .route("/tasks/redmine/issues", get(tasks::issues))
        .route("/tasks/redmine/issues/{id}", get(tasks::issue))
        .route("/tasks/redmine/issues/{id}/children", get(tasks::children))
        .route("/tasks/redmine/search", get(tasks::search))
        .route(
            "/tasks/redmine/issues/{id}/notes/seen",
            post(tasks::notes_seen),
        )
        .route("/tasks/sources", get(tasks::sources))
        .route("/tasks/sources/{source}", put(tasks::configure))
        .route(
            "/tasks/sources/{source}/token",
            put(tasks::set_token).delete(tasks::remove_token),
        )
        .route("/tasks/sources/{source}/refetch", post(tasks::refetch))
        // An unknown API path must not be answered with the web UI.
        .fallback(unknown_path)
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() });

    // Any other path belongs to the single-page UI, which does its own routing.
    let ui = ServeDir::new(&app.ui_dir).fallback(ServeFile::new(app.ui_dir.join("index.html")));

    Router::new()
        .nest("/api", api)
        // Nesting does not cover the prefix with a trailing slash.
        .route("/api/", any(unknown_path))
        .fallback_service(ui)
        .layer(middleware::from_fn_with_state(port, host::require_local))
        .with_state(app)
}

async fn unknown_path(uri: Uri) -> ApiError {
    ApiError::not_found(format!("no such API path: {}", uri.path()))
}
