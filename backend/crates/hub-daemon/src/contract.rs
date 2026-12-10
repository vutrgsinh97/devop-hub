//! The API contract clients generate their types from: every request body, response and
//! event payload. Routes and query parameters are not described.

use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(
    info(title = "devops-hub API", description = "Generated from the daemon's types."),
    components(schemas(
        // Errors.
        crate::error::ApiError,
        // Workspaces, sources, shared env.
        crate::views::WorkspaceView,
        crate::views::SourceView,
        crate::workspaces::Name,
        crate::workspaces::Approval,
        hub_core::Source,
        crate::shared_env::SharedEnv,
        crate::shared_env::SecretValue,
        // Services.
        crate::services::RuntimeView,
        crate::services::WorkspaceStop,
        crate::services::LogLines,
        // Events.
        crate::events::Message,
        // Git.
        crate::git::Statuses,
        crate::git::Branches,
        crate::git::Checkout,
        hub_git::GitStatus,
        // Worktrees.
        crate::worktrees::Listing,
        crate::worktrees::Create,
        crate::worktrees::Ready,
        crate::worktrees::Remove,
        crate::watched::Repos,
        // Jobs.
        crate::jobs::Job,
        crate::jobs::Create,
        crate::jobs::Reject,
        // Notifications.
        crate::notifications::Notification,
        crate::notifications::Read,
        // Folders and info.
        crate::folders::Folder,
        crate::folders::Listing,
        hub_core::Service,
        crate::info::Info,
        // Tasks.
        crate::tasks::ItemView,
        crate::tasks::Seen,
        crate::tasks::SeenAll,
        crate::tasks::CardRef,
        hub_tasks::IssueCard,
        hub_tasks::IssueDetails,
        hub_tasks::IssueInfo,
        crate::tasks::NotesSeen,
        crate::tasks::SourceView,
        crate::tasks::Settings,
        crate::tasks::Token,
        crate::tasks::Refetched,
    ))
)]
struct Contract;

/// The contract as it is checked in at `contract/openapi.json`.
pub fn openapi_json() -> String {
    let mut json = Contract::openapi()
        .to_pretty_json()
        .expect("the contract is plain data");
    json.push('\n');
    json
}

#[cfg(test)]
mod tests {
    use super::openapi_json;

    #[test]
    fn checked_in_contract_is_up_to_date() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../contract/openapi.json"
        );
        let checked_in = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            checked_in == openapi_json(),
            "contract/openapi.json is out of date; from the repository root run: \
             pnpm -C frontend gen:api (it also refreshes frontend/src/api/schema.ts)"
        );
    }
}
