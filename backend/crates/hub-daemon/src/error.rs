//! Every error leaves the API as `{"error": code, "message": text}`. The extractors here
//! make that true for requests axum itself would reject.

use axum::Json;
use axum::extract::{FromRequest, FromRequestParts, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use hub_core::ValidationError;
use serde::Serialize;
use serde::de::DeserializeOwned;

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ApiError {
    #[serde(skip)]
    status: StatusCode,
    error: &'static str,
    message: String,
}

pub(crate) type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    fn new(status: StatusCode, error: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            error,
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "badRequest", message)
    }

    pub fn forbidden_host() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbiddenHost",
            "only requests for 127.0.0.1 or localhost are answered",
        )
    }

    pub fn forbidden_origin() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbiddenOrigin",
            "requests from pages of another origin are refused",
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "notFound", message)
    }

    pub fn method_not_allowed() -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "methodNotAllowed",
            "this path does not support the method",
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }

    /// The service is not in a state that allows the action.
    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "refused", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_server_error() {
            tracing::error!("{}", self.message);
        }
        (self.status, Json(self)).into_response()
    }
}

impl From<hub_core::Error> for ApiError {
    fn from(error: hub_core::Error) -> Self {
        use hub_core::Error;
        let message = error.to_string();
        match error {
            Error::WorkspaceNotFound(_) | Error::SourceNotFound(_) => Self::not_found(message),
            Error::Invalid(
                ValidationError::DuplicateSourcePath(_) | ValidationError::DuplicateId(_),
            ) => Self::conflict(message),
            Error::Invalid(_) => Self::bad_request(message),
            Error::Io { .. } | Error::Json { .. } | Error::UnsupportedVersion { .. } => {
                Self::internal(message)
            }
        }
    }
}

impl From<hub_core::SecretError> for ApiError {
    fn from(error: hub_core::SecretError) -> Self {
        Self::internal(error.to_string())
    }
}

impl From<hub_supervisor::Error> for ApiError {
    fn from(error: hub_supervisor::Error) -> Self {
        use hub_supervisor::Error;
        let message = error.to_string();
        match error {
            Error::Refused { .. } => Self::refused(message),
            Error::InvalidId(_) => Self::bad_request(message),
            _ => Self::internal(message),
        }
    }
}

impl From<hub_git::Error> for ApiError {
    fn from(error: hub_git::Error) -> Self {
        use hub_git::Error;
        let message = error.to_string();
        match error {
            Error::UnknownBranch(_)
            | Error::InvalidBranch(_)
            | Error::ResolvingBranch(_)
            | Error::UnknownBase(_) => Self::bad_request(message),
            Error::UnknownWorktree(_) => Self::not_found(message),
            Error::Busy => Self::conflict(message),
            Error::Dirty
            | Error::NotHubLink(_)
            | Error::NoUpstream
            | Error::Timeout
            | Error::MainWorktree
            | Error::Locked
            | Error::Prunable
            | Error::UnreachableHead
            | Error::Nested(_)
            | Error::FetchFailed(_)
            | Error::BranchExists(_)
            | Error::FolderExists(_)
            | Error::InsideCheckout(_)
            | Error::Registered(_)
            | Error::WorktreeLeft { .. }
            | Error::BranchLeft { .. }
            | Error::Failed(_) => Self::refused(message),
            Error::NotFound => Self::internal(message),
        }
    }
}

impl From<hub_tasks::Error> for ApiError {
    fn from(error: hub_tasks::Error) -> Self {
        use hub_tasks::Error;
        let message = error.to_string();
        match error {
            Error::InvalidHost | Error::InvalidUrl | Error::InvalidToken | Error::MissingUrl => {
                Self::bad_request(message)
            }
            Error::NotEnabled(_) | Error::NoToken | Error::Fetch(_) => Self::refused(message),
            Error::Io { .. }
            | Error::Json { .. }
            | Error::UnsupportedVersion { .. }
            | Error::Secret(_) => Self::internal(message),
        }
    }
}

pub(crate) struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> ApiResult<Self> {
        match Json::<T>::from_request(request, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(ApiError::bad_request(rejection.body_text())),
        }
    }
}

pub(crate) struct ApiQuery<T>(pub T);

impl<S, T> FromRequestParts<S> for ApiQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> ApiResult<Self> {
        match Query::<T>::from_request_parts(parts, state).await {
            Ok(Query(value)) => Ok(Self(value)),
            Err(rejection) => Err(ApiError::bad_request(rejection.body_text())),
        }
    }
}

/// Runs file system work away from the request threads.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| ApiError::internal(format!("task failed: {error}")))?
}
