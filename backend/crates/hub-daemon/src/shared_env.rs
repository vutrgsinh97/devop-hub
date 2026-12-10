//! The environment the services of a workspace share. Plain values are saved with the
//! workspace; of a secret only the name is, and its value stays in the secret store. No
//! answer, log line or error message of the daemon carries a secret value.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_core::{Service, Workspace};
use serde::Deserialize;

use crate::App;
use crate::error::{ApiError, ApiJson, ApiResult, blocking};
use crate::views::{self, WorkspaceView};

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SharedEnv {
    env: BTreeMap<String, String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SecretValue {
    value: String,
}

/// Replaces the plain shared values; the secrets stay as they are.
pub(crate) async fn set_env(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<SharedEnv>,
) -> ApiResult<Json<WorkspaceView>> {
    let workspace = app.registry().set_shared_env(&id, body.env)?;
    Ok(Json(views::workspace(&app, workspace).await?))
}

pub(crate) async fn set_secret(
    State(app): State<App>,
    Path((id, key)): Path<(String, String)>,
    body: Result<ApiJson<SecretValue>, ApiError>,
) -> ApiResult<Json<WorkspaceView>> {
    // The parser's own message can repeat what was sent.
    let ApiJson(body) = body.map_err(|_| ApiError::bad_request("expected {\"value\": text}"))?;
    // A variable cannot hold a NUL character.
    if body.value.is_empty() || body.value.contains('\0') {
        return Err(ApiError::bad_request(
            "the secret value is empty or has a character a variable cannot hold",
        ));
    }
    let saving = app.clone();
    let workspace = blocking(move || save_secret(&saving, &id, &key, &body.value)).await?;
    Ok(Json(views::workspace(&app, workspace).await?))
}

pub(crate) async fn remove_secret(
    State(app): State<App>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    blocking(move || {
        let _changing = app.secret_changes();
        if find_workspace(&app, &id)?.secret_env_keys.contains(&key) {
            delete_secret(&app, &id, &key)?;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// The name is recorded first, so that no value is ever stored under a name that was
/// refused. May ask the Keychain.
fn save_secret(app: &App, id: &str, key: &str, value: &str) -> ApiResult<Workspace> {
    let _changing = app.secret_changes();
    let added = app.registry().add_secret_key(id, key)?;
    if let Err(error) = app.secrets.set(&account(id, key), value) {
        if added {
            app.registry().remove_secret_key(id, key)?;
        }
        return Err(error.into());
    }
    find_workspace(app, id)
}

/// The value goes first: if the store refuses, the name stays and removing can be tried
/// again. The caller holds `secret_changes`. May ask the Keychain.
pub(crate) fn delete_secret(app: &App, id: &str, key: &str) -> ApiResult<()> {
    app.secrets.delete(&account(id, key))?;
    app.registry().remove_secret_key(id, key)?;
    Ok(())
}

/// The values of the named secrets, or a refusal naming the first that cannot be read.
/// May ask the Keychain.
pub(crate) fn read_secrets(
    app: &App,
    id: &str,
    keys: &BTreeSet<String>,
) -> ApiResult<BTreeMap<String, String>> {
    keys.iter()
        .map(|key| match app.secrets.get(&account(id, key)) {
            Ok(Some(value)) => Ok((key.clone(), value)),
            Ok(None) | Err(_) => Err(ApiError::refused(format!(
                "cannot read the shared secret {key}; save it again in the shared env of the workspace"
            ))),
        })
        .collect()
}

/// The service as it is started: its own values win over the secrets, which win over the
/// plain shared values. All of them win over the environment of the daemon.
pub(crate) fn with_shared_env(
    workspace: &Workspace,
    secrets: BTreeMap<String, String>,
    service: &Service,
) -> Service {
    let mut env = workspace.shared_env.clone();
    env.extend(secrets);
    env.extend(service.env.clone());
    Service {
        env,
        ..service.clone()
    }
}

fn find_workspace(app: &App, id: &str) -> ApiResult<Workspace> {
    let registry = app.registry();
    let workspace = registry
        .get(id)
        .ok_or_else(|| hub_core::Error::WorkspaceNotFound(id.to_owned()))?;
    Ok(workspace.clone())
}

/// The Keychain account of a shared secret.
fn account(workspace_id: &str, key: &str) -> String {
    format!("env:{workspace_id}:{key}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    // A name cannot be saved as both a plain value and a secret, but a hand-edited file
    // can hold it, so the order between the two is checked here.
    #[test]
    fn the_service_wins_over_secrets_which_win_over_shared_values() {
        let workspace = Workspace {
            shared_env: env(&[("A", "shared"), ("B", "shared"), ("C", "shared")]),
            ..Workspace::default()
        };
        let service = Service {
            env: env(&[("C", "service")]),
            ..Service::default()
        };

        let started = with_shared_env(
            &workspace,
            env(&[("B", "secret"), ("C", "secret")]),
            &service,
        );

        assert_eq!(
            started.env,
            env(&[("A", "shared"), ("B", "secret"), ("C", "service")])
        );
    }
}
