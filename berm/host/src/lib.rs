//! The host every berm daemon runs: the services it holds, the state they
//! commit, and the calls into them. A daemon builds a [`Host`] over its own
//! [`Env`], authenticates its callers, nests [`router`] under the path it names
//! services by and serves its own routes beside it; everything a service
//! observes is the host's.

use axum::{
    Json,
    body::Body,
    http::{HeaderValue, Response as HttpResponse, StatusCode, header},
    response::{IntoResponse, Response},
};
use berm::bound::cpu::Overrun;
use berm_api::{Failed, UnknownPart, UnspokenAbi, host::Failure};
use serde_json::Value;
use std::fmt;

pub use api::{
    outside::{Call, Called, CalledOutcome, Layers, Outside},
    serve::{Named, Scoped, router, scope_router},
};
pub use config::Config;
pub use env::{Alone, Clock, Edges, Env, Holder, Images, Observe, Peers, Secrets, System};
pub use host::{Host, Installed, Restoring, discard};
pub use images::Stored;
pub use state::store::Store;

mod api;
mod config;
mod env;
mod events;
pub mod execution;
pub mod fixture;
mod host;
mod images;
mod record;
pub mod socket;
mod state;
#[cfg(feature = "test")]
pub mod test;
mod wake;

/// A refusal the caller can read, as `{"error": message}`.
pub fn deny(status: StatusCode, message: impl Into<String>) -> Denied {
    Denied {
        status,
        message: message.into(),
        explain: None,
        failure: None,
    }
}

#[derive(Clone, Debug)]
pub struct Denied {
    pub status: StatusCode,
    pub failure: Option<Failure>,
    pub message: String,
    /// The error code explaining it, as `E0013`.
    pub explain: Option<&'static str>,
}

impl Denied {
    pub fn manifest(error: anyhow::Error) -> Self {
        let denied = deny(StatusCode::BAD_REQUEST, format!("{error:#}"));
        if error.is::<UnspokenAbi>() || error.is::<UnknownPart>() {
            denied.explained(Self::IMAGE_FORMAT)
        } else {
            denied
        }
    }

    pub(crate) const IMAGE_FORMAT: &str = "E0118";

    pub(crate) const DATA_UNAVAILABLE: &str = "E0079";
    pub(crate) const SEEDED: &str = "E0080";
    pub(crate) const SEED_SIZE: &str = "E0081";
    pub(crate) const OTHER_SCHEMA: &str = "E0137";
    pub(crate) const NO_DATABASE: &str = "E0138";

    pub(crate) const PAUSED: &'static str = "E0018";

    /// A socket tool reached by a call, or a connection opened on a tool that
    /// is not one.
    pub(crate) const SOCKET: &'static str = "E0114";

    pub(crate) const MEMORY: &str = "E0019";

    pub(crate) fn memory() -> Self {
        deny(
            StatusCode::TOO_MANY_REQUESTS,
            "the account holds as much memory as it may; retry",
        )
        .explained(Self::MEMORY)
    }

    /// It, explained by `code`.
    pub fn explained(self, code: &'static str) -> Self {
        Self {
            explain: Some(code),
            ..self
        }
    }
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        if let Some(failure) = self.failure {
            return match HttpResponse::<Vec<u8>>::try_from(failure) {
                Ok(response) => response.map(Body::from),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        let failed = Failed {
            error: self.message,
            explain: self.explain.map(str::to_owned),
        };
        let mut response = (self.status, Json(failed)).into_response();
        // Only a tool answers `405`, and every tool takes `POST`.
        if self.status == StatusCode::METHOD_NOT_ALLOWED {
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("POST"));
        }
        response
    }
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Denied {}

/// Marks a call's failure whose cause is already in that call's run logs.
#[derive(Debug)]
pub struct InRunLogs;

impl InRunLogs {
    /// Why a call that ended in `error` did not work, as its run logs say it.
    pub(crate) fn reason(error: &anyhow::Error) -> String {
        let marked = usize::from(error.is::<Self>());
        let causes: Vec<String> = error
            .chain()
            .skip(marked)
            .map(ToString::to_string)
            .collect();
        causes.join(": ")
    }
}

impl fmt::Display for InRunLogs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the call failed on the host; its run logs say why")
    }
}

impl Denied {
    /// Whether `e` is the host's own failure, which converts to a bare
    /// `internal error`, as opposed to a refusal its caller is told about.
    pub(crate) fn internal(e: &anyhow::Error) -> bool {
        !(e.is::<Failure>()
            || e.is::<berm::bound::watchdog::Expired>()
            || e.is::<berm::MemoryLimit>()
            || e.is::<Overrun>()
            || e.is::<Self>())
    }
}

impl From<anyhow::Error> for Denied {
    fn from(e: anyhow::Error) -> Self {
        if let Some(failure) = e.downcast_ref::<Failure>() {
            return failure.clone().into();
        }
        if e.is::<berm::bound::watchdog::Expired>() {
            return deny(StatusCode::GATEWAY_TIMEOUT, e.to_string())
                .explained(berm::bound::watchdog::Expired::EXPLANATION);
        }
        if let Some(overrun) = e.downcast_ref::<Overrun>() {
            return deny(StatusCode::SERVICE_UNAVAILABLE, e.to_string())
                .explained(overrun.explanation());
        }
        if e.is::<berm::MemoryLimit>() {
            return deny(StatusCode::TOO_MANY_REQUESTS, e.to_string()).explained(Self::MEMORY);
        }
        match e.downcast::<Self>() {
            Ok(denied) => denied,
            Err(e) => {
                if !e.is::<InRunLogs>() {
                    tracing::error!("host failed: {e:#}");
                }
                deny(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
            }
        }
    }
}

impl From<&Denied> for Failure {
    fn from(denied: &Denied) -> Self {
        if let Some(failure) = &denied.failure {
            return failure.clone();
        }
        let mut body = serde_json::json!({"error":denied.message});
        if let Some(explain) = denied.explain {
            body["explain"] = explain.into();
        }
        Self {
            status: denied.status.as_u16(),
            headers: Default::default(),
            body,
        }
    }
}

impl From<Failure> for Denied {
    fn from(failure: Failure) -> Self {
        let mut denied = deny(
            StatusCode::from_u16(failure.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            failure
                .body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("request refused"),
        );
        denied.failure = Some(failure);
        denied
    }
}
