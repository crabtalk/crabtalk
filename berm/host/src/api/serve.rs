//! The routes a host serves for one service, and for one scope, for a daemon
//! to nest under the paths it names them by.

use crate::{
    Called, CalledOutcome, Denied,
    env::Env,
    host::Host,
    socket::{self, Frame, Socket},
};
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{
        Path, Query, State,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{get, post},
};
use berm_api::{
    Listing, Runtime, Service, Setting, Terms,
    host::{
        self, CallPage, CallStats, Caller, CronJob, Crons, Live, Memory, Metered, NestedCall, Page,
        ToolUpdate, Usage, Wakes,
    },
};
use serde::Deserialize;
use tokio::io::AsyncReadExt;

/// The service a request is for, as its daemon names it. The daemon puts it in
/// the request's extensions before [`router`] runs, and the [`Caller`] a call
/// is made as beside it when there is one.
#[derive(Debug, Clone)]
pub struct Named(pub String);

/// The scope a request is for, as its daemon names it, put in the request's
/// extensions before [`scope_router`] runs.
#[derive(Debug, Clone)]
pub struct Scoped(pub String);

/// One scope's routes, relative to where the daemon nests them.
pub fn scope_router<E: Env>(host: Host<E>) -> Router {
    Router::new()
        .route("/calls", get(scope_calls::<E>))
        .route("/calls/stats", get(scope_call_stats::<E>))
        .route("/memory", get(memory::<E>))
        .with_state(host)
}

/// One service's routes, relative to where the daemon nests them.
pub fn router<E: Env>(host: Host<E>) -> Router {
    Router::new()
        .route("/", get(listing::<E>))
        .route("/idl", get(idl::<E>))
        .route("/skills/{skill}/{*path}", get(skill_file::<E>))
        .route("/ui/{view}", get(ui_file::<E>))
        .route(host::EXPORT, get(export::<E>))
        .route("/runtime", get(runtime::<E>))
        .route("/terms", get(terms::<E>))
        .route("/usage", get(usage::<E>))
        .route("/meters", get(meters::<E>))
        .route("/live", get(live::<E>))
        .route("/logs", get(logs::<E>))
        .route("/calls", get(calls::<E>))
        .route("/calls/stats", get(call_stats::<E>))
        .route("/calls/{id}/input", get(call_input::<E>))
        .route("/calls/{id}/nested", get(call_nested::<E>))
        .route("/calls/{id}/tape", get(call_tape::<E>))
        .route("/calls/{id}/image", get(call_image::<E>))
        .route("/crons", get(crons::<E>))
        .route("/crons/{tool}/runs", post(run_cron::<E>))
        .route("/wakes", get(wakes::<E>))
        .route(
            "/tools/{tool}",
            post(call::<E>).get(query::<E>).patch(update::<E>),
        )
        .route("/tools/{tool}/webhook", post(webhook::<E>))
        .route("/sockets/{tool}", get(socket::<E>))
        .route("/vars", get(vars::<E>))
        .with_state(host)
}

/// The service as anyone it is visible to sees it.
async fn listing<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Listing>, Denied> {
    Ok(Json(host.listing(&service).await?))
}

async fn idl<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Service>, Denied> {
    Ok(Json(host.idl(&service)?))
}

/// One file of one of the service's skills, as its image holds it.
async fn skill_file<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(SkillFile { skill, path }): Path<SkillFile>,
) -> Result<Vec<u8>, Denied> {
    host.skill_file(&service, &skill, &path)
}

/// The skill file a path names, among the daemon's own path parameters.
#[derive(Deserialize)]
struct SkillFile {
    skill: String,
    path: String,
}

/// One HTML view of the service's MCP App UIs, as its image holds it.
async fn ui_file<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(UiView { view }): Path<UiView>,
) -> Result<Vec<u8>, Denied> {
    host.ui_file(&service, &view)
}

/// The UI view a path names, among the daemon's own path parameters.
#[derive(Deserialize)]
struct UiView {
    view: String,
}

/// How the service runs, for its owners.
async fn runtime<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Runtime>, Denied> {
    Ok(Json(host.runtime(&service).await?))
}

/// What a call of each public tool is held to.
async fn terms<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Terms>, Denied> {
    Ok(Json(host.terms(&service)?))
}

/// `?since=&until=`: days counted from the Unix epoch, `until` excluded.
#[derive(Deserialize)]
struct Days {
    since: Option<i32>,
    until: Option<i32>,
}

/// Who uses the service on the days asked, or over the last 30 without them.
async fn usage<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Query(Days { since, until }): Query<Days>,
) -> Result<Json<Vec<Usage>>, Denied> {
    let days = since.zip(until).map(|(since, until)| since..until);
    Ok(Json(host.usage(&service, days).await?))
}

/// What the service used over the last 30 days, a day each.
async fn meters<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Vec<Metered>>, Denied> {
    Ok(Json(host.meters(&service).await?))
}

/// What the service is using now.
async fn live<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Live>, Denied> {
    Ok(Json(host.live(&service).await?))
}

/// The service's logs, oldest first, after the sequence number `after`, a
/// page at a time, with the next page in `Link`.
async fn logs<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Query(page): Query<Page>,
) -> Result<impl IntoResponse, Denied> {
    let (logs, link) = host.logs(&service, page).await?;
    Ok((
        AppendHeaders(link.map(|link| (header::LINK, link))),
        Json(logs),
    ))
}

/// The service's runs, newest first, below the id `before`, a page at a time,
/// with the next page in `Link`.
async fn calls<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Query(page): Query<CallPage>,
) -> Result<impl IntoResponse, Denied> {
    let (calls, link) = host.calls(&service, page).await?;
    Ok((
        AppendHeaders(link.map(|link| (header::LINK, link))),
        Json(calls),
    ))
}

/// The runs of the scope's services, newest first, below the id `before`, a
/// page at a time, with the next page in `Link`.
async fn scope_calls<E: Env>(
    State(host): State<Host<E>>,
    Extension(Scoped(scope)): Extension<Scoped>,
    Query(page): Query<CallPage>,
) -> Result<impl IntoResponse, Denied> {
    let (calls, link) = host.scope_calls(&scope, page).await?;
    Ok((
        AppendHeaders(link.map(|link| (header::LINK, link))),
        Json(calls),
    ))
}

/// The memory the scope's services hold, and its limit.
async fn memory<E: Env>(
    State(host): State<Host<E>>,
    Extension(Scoped(scope)): Extension<Scoped>,
) -> Json<Memory> {
    Json(host.memory(&scope))
}

/// What the service's calls on the page asked count to, by time and by facet.
async fn call_stats<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Query(page): Query<CallPage>,
) -> Result<Json<CallStats>, Denied> {
    Ok(Json(host.call_stats(&service, page).await?))
}

/// What the scope's calls on the page asked count to, by time and by facet.
async fn scope_call_stats<E: Env>(
    State(host): State<Host<E>>,
    Extension(Scoped(scope)): Extension<Scoped>,
    Query(page): Query<CallPage>,
) -> Result<Json<CallStats>, Denied> {
    Ok(Json(host.scope_call_stats(&scope, page).await?))
}

/// What one of the service's calls that failed ran with.
/// The calls a run made past its first, in the order they began.
async fn call_nested<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(CallId { id }): Path<CallId>,
) -> Result<Json<Vec<NestedCall>>, Denied> {
    Ok(Json(host.call_nested(&service, id).await?))
}

async fn call_input<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(CallId { id }): Path<CallId>,
) -> Result<impl IntoResponse, Denied> {
    Ok(Json(host.call_input(&service, id).await?))
}

/// One of the service's calls that failed, as berm recorded its answers from
/// outside the guest.
async fn call_tape<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(CallId { id }): Path<CallId>,
) -> Result<impl IntoResponse, Denied> {
    Ok((
        [(header::CONTENT_TYPE, "application/octet-stream")],
        host.call_tape(&service, id).await?,
    ))
}

/// The image one of the service's calls that failed ran.
async fn call_image<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(CallId { id }): Path<CallId>,
) -> Result<impl IntoResponse, Denied> {
    Ok((
        [(header::CONTENT_TYPE, "application/wasm")],
        host.call_image(&service, id).await?,
    ))
}

/// The service's cron tools.
async fn crons<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Crons>, Denied> {
    Ok(Json(host.crons(&service).await?))
}

/// Set the expression one of the service's cron tools runs on.
/// Run one of the service's cron tools now, and answer it once the run ended.
async fn run_cron<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(Tool { tool }): Path<Tool>,
) -> Result<Json<CronJob>, Denied> {
    Ok(Json(host.run_cron(&service, &tool).await?))
}

/// The wakes armed to call the service's tools that have not run.
async fn wakes<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Wakes>, Denied> {
    Ok(Json(host.armed(&service).await?))
}

/// Run one tool. The body is the argument object byte for byte as the service
/// will read it.
async fn call<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    caller: Option<Extension<Caller>>,
    Path(Tool { tool }): Path<Tool>,
    headers: HeaderMap,
    args: Bytes,
) -> Result<Response, Denied> {
    let caller = caller.map(|Extension(caller)| caller);
    let called = host
        .outside(&service, &tool, false, args, caller, headers)
        .await?;
    Ok(outside_response(called))
}

/// The tool a route names, among the daemon's own path parameters.
#[derive(Deserialize)]
struct Tool {
    tool: String,
}

/// The call a path names, beside whatever names its service.
#[derive(Deserialize)]
struct CallId {
    id: u64,
}

/// `?args=` on a `GET`: the argument object, URL-encoded JSON.
#[derive(Deserialize)]
struct Arguments {
    #[serde(default)]
    args: String,
}

/// Run one `query` tool, its argument object in `?args=`. The `ETag` changes
/// with the service's shared data, image and vars, and with the caller.
async fn query<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    caller: Option<Extension<Caller>>,
    Path(Tool { tool }): Path<Tool>,
    Query(arguments): Query<Arguments>,
    headers: HeaderMap,
) -> Result<Response, Denied> {
    let called = host
        .outside(
            &service,
            &tool,
            true,
            arguments.args.into_bytes(),
            caller.map(|Extension(caller)| caller),
            headers,
        )
        .await?;
    Ok(outside_response(called))
}

fn outside_response(called: Called) -> Response {
    match called.outcome {
        CalledOutcome::Ran { output, .. } => (called.headers, Json(output)).into_response(),
        CalledOutcome::NotModified => (StatusCode::NOT_MODIFIED, called.headers).into_response(),
    }
}

/// Hand a webhook to the service's `#[tool(webhook)]` tool `tool`, the body byte
/// for byte as it was sent.
async fn webhook<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(Tool { tool }): Path<Tool>,
    event: Bytes,
) -> Result<StatusCode, Denied> {
    host.webhook(&service, &tool, event).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Open a WebSocket connection on a socket tool, as the request's caller. The
/// tool takes the `open` event before the upgrade, so a refusal answers the
/// request itself.
async fn socket<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    caller: Option<Extension<Caller>>,
    Path(Tool { tool }): Path<Tool>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, Denied> {
    let caller = caller.map(|Extension(caller)| caller);
    let socket = host.open_socket(&service, &tool, caller, headers).await?;
    let (closing, id) = (host.clone(), socket.id.clone());
    Ok(upgrade
        .on_failed_upgrade(move |_| {
            tokio::spawn(async move { closing.close_socket(&id, socket::ABNORMAL).await });
        })
        .on_upgrade(move |client| bridge(host, socket, client)))
}

/// Carry frames between `client` and `socket` until either end closes, then
/// hand its tool the `close` event. A refused message closes the connection.
async fn bridge<E: Env>(host: Host<E>, mut socket: Socket, mut client: WebSocket) {
    let code = loop {
        tokio::select! {
            frame = socket.frames.recv() => match frame {
                Some(Frame::Text(text)) => {
                    if client.send(Message::Text(text.into())).await.is_err() {
                        break socket::ABNORMAL;
                    }
                }
                Some(Frame::Close(code)) => {
                    let _ = client
                        .send(Message::Close(Some(CloseFrame { code, reason: "".into() })))
                        .await;
                    break code;
                }
                None => break socket::ABNORMAL,
            },
            message = client.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    if let Err(denied) = host.socket_message(&socket.id, text.to_string()).await {
                        let code = if denied.status.is_client_error() { 1008 } else { 1011 };
                        let reason = denied.message.chars().take(120).collect::<String>();
                        let _ = client
                            .send(Message::Close(Some(CloseFrame { code, reason: reason.into() })))
                            .await;
                        break code;
                    }
                }
                Some(Ok(Message::Binary(_))) => {
                    let _ = client
                        .send(Message::Close(Some(CloseFrame { code: 1003, reason: "text messages only".into() })))
                        .await;
                    break 1003;
                }
                Some(Ok(Message::Close(frame))) => break frame.map_or(1005, |frame| frame.code),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break socket::ABNORMAL,
            },
        }
    };
    host.close_socket(&socket.id, code).await;
}

/// Set or clear a deprecated tool's sunset.
async fn update<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
    Path(Tool { tool }): Path<Tool>,
    Json(update): Json<ToolUpdate>,
) -> Result<StatusCode, Denied> {
    host.sunset(&service, &tool, update.sunset).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn vars<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Json<Vec<Setting>>, Denied> {
    Ok(Json(host.vars(&service).await?))
}

async fn export<E: Env>(
    State(host): State<Host<E>>,
    Extension(Named(service)): Extension<Named>,
) -> Result<Response, Denied> {
    let file = host.export(&service).await?;
    sqlite_file(file, service.rsplit('/').next().unwrap_or(&service)).await
}

pub(crate) async fn sqlite_file(
    file: tempfile::NamedTempFile,
    name: &str,
) -> Result<Response, Denied> {
    let (file, reader, length) = tokio::task::spawn_blocking(move || {
        let length = file.as_file().metadata()?.len();
        let reader = file.reopen()?;
        Ok::<_, std::io::Error>((file, reader, length))
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(|error| crate::deny(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let reader = tokio::fs::File::from_std(reader);
    let stream =
        futures_util::stream::try_unfold((reader, file), |(mut reader, file)| async move {
            let mut chunk = vec![0; 64 * 1024];
            let read = reader.read(&mut chunk).await?;
            if read == 0 {
                return Ok::<_, std::io::Error>(None);
            }
            chunk.truncate(read);
            Ok(Some((chunk, (reader, file))))
        });
    let filename = format!("attachment; filename=\"{name}.sqlite\"");
    let disposition = HeaderValue::from_str(&filename)
        .map_err(|error| crate::deny(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(host::SQLITE)),
            (header::CONTENT_DISPOSITION, disposition),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            ),
            (header::CONTENT_LENGTH, HeaderValue::from(length)),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}
