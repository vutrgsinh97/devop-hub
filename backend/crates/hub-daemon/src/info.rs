//! What the UI needs to know about the running daemon.

use std::path::PathBuf;

use axum::Json;
use serde::Serialize;

#[derive(Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Info {
    version: &'static str,
    port: u16,
    #[schema(value_type = String)]
    data_dir: PathBuf,
}

impl Info {
    /// `port` is the one the daemon is served on.
    pub(crate) fn new(port: u16, data_dir: PathBuf) -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            port,
            data_dir,
        }
    }
}

pub(crate) async fn get(info: Info) -> Json<Info> {
    Json(info)
}
