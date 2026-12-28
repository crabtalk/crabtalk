//! Embedded SEP-1865 MCP App Host Workbench served by `crab node start` at `/__ui`.

use crate::host::Daemon;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use berm_api::{
    Access, host,
    ui::{self, Csp},
};
use berm_host::{Denied, deny};
use crabtalk_sdk::{client, mcp::ui as mcp_ui};
use serde::Serialize;
use serde_json::json;
use std::{
    fs,
    sync::{Arc, LazyLock},
};

/// The workbench page, its tool calls made as the local caller `crab call`
/// makes them as by default.
static PAGE: LazyLock<String> = LazyLock::new(|| {
    let caller = host::Caller {
        account: None,
        id: client::LOCAL.to_owned(),
        key: None,
        app: None,
        user: None,
        client: None,
        agent: None,
        member: false,
    };
    let caller = json!({
        "header": host::CALLER,
        "value": serde_json::to_string(&caller).expect("a caller serializes"),
    });
    include_str!("workbench.html").replace("__CALLER__", &caller.to_string())
});

pub fn router(daemon: Arc<Daemon>) -> Router {
    Router::new()
        .route("/__ui", get(page))
        .route("/__ui/", get(page))
        .route("/__ui/api/services", get(services))
        .route("/__ui/raw/{service}/{name}", get(raw))
        .route("/__ui/{service}", get(page))
        .route("/__ui/{service}/{name}", get(page))
        .with_state(daemon)
}

async fn page() -> impl IntoResponse {
    (
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Html(PAGE.as_str()),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkbenchService {
    name: String,
    digest: String,
    description: String,
    ui: Vec<WorkbenchUi>,
    tools: Vec<WorkbenchTool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_dir: Option<String>,
}

#[derive(Serialize)]
struct WorkbenchUi {
    name: String,
    digest: String,
    size: u64,
    tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    csp: Csp,
    uri: String,
}

#[derive(Serialize)]
struct WorkbenchTool {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    description: String,
    query: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    ui: Option<String>,
    parameters: serde_json::Value,
}

async fn services(State(daemon): State<Arc<Daemon>>) -> Json<Vec<WorkbenchService>> {
    let list = daemon
        .node
        .list()
        .into_iter()
        .filter(|deployed| !daemon.node.host.stopped(&deployed.name))
        .map(|deployed| {
            let service = deployed.idl(&deployed.name);
            let live_dir = daemon
                .ui_dirs
                .get(&service.name)
                .map(|dir| dir.display().to_string());
            let tools: Vec<WorkbenchTool> = service
                .tools
                .into_iter()
                .filter(|tool| tool.callable_by(Access::Private))
                .map(|tool| WorkbenchTool {
                    name: tool.name,
                    title: tool.title,
                    description: tool.description,
                    query: tool.query,
                    ui: tool.ui,
                    parameters: tool.parameters,
                })
                .collect();
            let ui = service
                .ui
                .into_iter()
                .map(|entry| WorkbenchUi {
                    uri: mcp_ui::uri(&service.name, &service.digest, &entry.name),
                    tools: tools
                        .iter()
                        .filter(|tool| tool.ui.as_ref() == Some(&entry.name))
                        .map(|tool| tool.name.clone())
                        .collect(),
                    name: entry.name,
                    digest: entry.digest,
                    size: entry.size,
                    title: entry.title,
                    description: entry.description,
                    csp: entry.csp,
                })
                .collect();
            WorkbenchService {
                name: service.name,
                digest: service.digest,
                description: service.description,
                ui,
                tools,
                live_dir,
            }
        })
        .collect();
    Json(list)
}

async fn raw(
    State(daemon): State<Arc<Daemon>>,
    Path((service, name)): Path<(String, String)>,
) -> Result<Response, Denied> {
    ui::check_name(&name).map_err(|_| deny(StatusCode::NOT_FOUND, "no such ui view"))?;
    let csp = daemon
        .node
        .host
        .idl(&service)
        .ok()
        .and_then(|idl| idl.ui.into_iter().find(|entry| entry.name == name))
        .map(|entry| entry.csp)
        .unwrap_or_default();
    let bytes = if let Some(dir) = daemon.ui_dirs.get(&service) {
        let file = dir.join(format!("{name}.html"));
        fs::read(&file).map_err(|_| deny(StatusCode::NOT_FOUND, "no such ui view"))?
    } else {
        daemon.node.host.ui_file(&service, &name)?
    };
    let csp_header = HeaderValue::from_str(&csp.header())
        .map_err(|_| deny(StatusCode::INTERNAL_SERVER_ERROR, "invalid ui csp"))?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::CONTENT_SECURITY_POLICY, csp_header),
        ],
        bytes,
    )
        .into_response())
}
