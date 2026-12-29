//! WebSocket connections on socket tools, `#[tool(socket)]`. The host holds
//! each connection; the service runs only while it handles one of its events,
//! as a call of its socket tool by the caller who opened it. An idle
//! connection holds no guest memory.

use crate::{
    Denied,
    api::outside::{Call, CalledOutcome},
    deny,
    env::Env,
    host::{self, Host, Inner},
};
use anyhow::{Context, bail};
use axum::http::{HeaderMap, StatusCode};
use berm::{Callsite, Client, Refused, Syscall};
use berm_abi::{self as abi, wire};
use berm_api::{Output, host::Caller};
use parking_lot::Mutex;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tokio::sync::mpsc;
use tower::ServiceExt;

/// The close code for a connection that ended without a close frame.
pub const ABNORMAL: u16 = 1006;

/// What the host sends a connection's client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    /// Close it with this code.
    Close(u16),
}

/// A connection the host holds open: its ID, and the frames its service sends
/// its client, in order.
pub struct Socket {
    pub id: String,
    pub frames: mpsc::UnboundedReceiver<Frame>,
}

/// Every connection a host holds, by ID.
#[derive(Default)]
pub(crate) struct Sockets(Mutex<HashMap<String, Arc<Connection>>>);

/// One connection: the socket tool it was opened on and who opened it.
pub(crate) struct Connection {
    service: String,
    tool: String,
    caller: Option<Caller>,
    headers: HeaderMap,
    frames: mpsc::UnboundedSender<Frame>,
}

impl Sockets {
    fn get(&self, id: &str) -> Option<Arc<Connection>> {
        self.0.lock().get(id).cloned()
    }

    /// The connection `id`, when it is open and `service`'s. Refused when
    /// another service's.
    fn of(&self, service: &str, id: &str) -> anyhow::Result<Option<Arc<Connection>>> {
        match self.get(id) {
            Some(connection) if connection.service != service => {
                bail!(Refused(format!(
                    "connection {id} belongs to another service"
                )))
            }
            connection => Ok(connection),
        }
    }
}

/// A connection whose `open` event is running, forgotten when it drops
/// before the event succeeds.
struct Opening<'a> {
    sockets: &'a Sockets,
    id: &'a str,
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.sockets.0.lock().remove(self.id);
    }
}

impl<E: Env> Host<E> {
    /// Open a connection on `service`'s socket tool `tool` as `caller`, who
    /// must reach it as they would a call. The tool takes the `open` event
    /// first; when it fails, the connection is refused.
    pub async fn open_socket(
        &self,
        service: &str,
        tool: &str,
        caller: Option<Caller>,
        headers: HeaderMap,
    ) -> Result<Socket, Denied> {
        let deployed = self.deployed(service)?;
        let standing = Caller::standing(caller.as_ref(), host::split(service).0);
        let Some(spec) = deployed
            .manifest
            .tools
            .iter()
            .find(|spec| spec.name == tool && spec.visible_to(standing) && spec.socket)
        else {
            return Err(deny(
                StatusCode::NOT_FOUND,
                format!("the service has no socket tool named {tool:?}"),
            )
            .explained(Denied::SOCKET));
        };
        self.reaches(service, spec, caller.as_ref())?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let (sender, frames) = mpsc::unbounded_channel();
        let connection = Arc::new(Connection {
            service: service.to_owned(),
            tool: tool.to_owned(),
            caller,
            headers,
            frames: sender,
        });
        self.sockets.0.lock().insert(id.clone(), connection.clone());
        let opening = Opening {
            sockets: &self.sockets,
            id: &id,
        };
        self.event(&connection, json!({"open": {"connection": id}}), true)
            .await?;
        std::mem::forget(opening);
        Ok(Socket { id, frames })
    }

    /// Hand the connection `id`'s socket tool the text `data` its client sent.
    /// A connection that closed is skipped.
    pub async fn socket_message(&self, id: &str, data: String) -> Result<(), Denied> {
        let Some(connection) = self.sockets.get(id) else {
            return Ok(());
        };
        self.event(
            &connection,
            json!({"message": {"connection": id, "data": data}}),
            false,
        )
        .await
    }

    /// Forget the connection `id`, which closed with `code`, and hand its
    /// socket tool the `close` event. Closing one that closed already does
    /// nothing.
    pub async fn close_socket(&self, id: &str, code: u16) {
        let Some(connection) = self.sockets.0.lock().remove(id) else {
            return;
        };
        let closed = self
            .event(
                &connection,
                json!({"close": {"connection": id, "code": code}}),
                false,
            )
            .await;
        if let Err(denied) = closed {
            tracing::debug!(service = connection.service, connection = id, %denied.message, "a close event was refused");
        }
    }

    /// Call the connection's socket tool with `event` as its opener, through
    /// the daemon's layers. Only the `open` event counts a run. A tool that
    /// fails is a refusal carrying its message.
    async fn event(
        &self,
        connection: &Connection,
        event: serde_json::Value,
        run: bool,
    ) -> Result<(), Denied> {
        let call = Call {
            service: connection.service.clone(),
            tool: connection.tool.clone(),
            query: false,
            args: serde_json::to_vec(&json!({ "event": event }))
                .map_err(anyhow::Error::from)?
                .into(),
            caller: connection.caller.clone(),
            client: Client {
                key: None,
                ip: connection.caller.as_ref().and_then(Caller::client_ip),
            },
            headers: connection.headers.clone(),
            run,
        };
        let called = self.outside.clone().oneshot(call).await?;
        match called.outcome {
            CalledOutcome::Ran {
                output: Output::Failed(message),
                ..
            } => Err(deny(StatusCode::FORBIDDEN, message)),
            _ => Ok(()),
        }
    }
}

/// `berm.socket.send` and `berm.socket.close`, reaching only the connections
/// of the service asking.
pub(crate) fn syscalls<E: Env>(host: &Weak<Inner<E>>) -> [Syscall; 2] {
    let sending = host.clone();
    let closing = host.clone();
    [
        Syscall {
            name: abi::SOCKET_SEND.to_owned(),
            call: Arc::new(move |at: Callsite, request: Vec<u8>| {
                let host = host::alive(&sending);
                Box::pin(async move {
                    let host = host?;
                    let fields = wire::fields(&request).context("an unreadable send")?;
                    let (message, ids) = fields.split_first().context("a send with no message")?;
                    let message = std::str::from_utf8(message).context("a message is UTF-8")?;
                    for id in ids {
                        let id = std::str::from_utf8(id).context("a connection ID is UTF-8")?;
                        if let Some(connection) = host.sockets.of(&at.service, id)? {
                            let _ = connection.frames.send(Frame::Text(message.to_owned()));
                        }
                    }
                    Ok(Vec::new())
                })
            }),
        },
        Syscall {
            name: abi::SOCKET_CLOSE.to_owned(),
            call: Arc::new(move |at: Callsite, request: Vec<u8>| {
                let host = host::alive(&closing);
                Box::pin(async move {
                    let host = host?;
                    let fields = wire::fields(&request).context("an unreadable close")?;
                    let [id, code] = fields[..] else {
                        bail!("a close is a connection and a code");
                    };
                    let id = std::str::from_utf8(id).context("a connection ID is UTF-8")?;
                    let code: u16 = std::str::from_utf8(code)
                        .ok()
                        .and_then(|code| code.parse().ok())
                        .context("a close code is a number")?;
                    if let Some(connection) = host.sockets.of(&at.service, id)? {
                        let _ = connection.frames.send(Frame::Close(code));
                    }
                    Ok(Vec::new())
                })
            }),
        },
    ]
}
