//! Calls from outside: what the layers a daemon puts around its host see, and
//! the host's own service at the bottom of them.

use crate::{
    Denied, InRunLogs, deny,
    env::Env,
    execution::Invoked,
    host::{self, Host, Inner},
    record::{calls, usage},
    state::{caller as storage, service::Revision, watch},
};
use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
};
use berm::{
    Client, Meter,
    tape::{Recorder, Taping},
};
use berm_api::{
    Output,
    host::{self as wire, Busy, Caller, Failure, Kind, Outcome, Source},
};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    task::{Context, Poll},
};
use tower::{
    Service, ServiceExt,
    util::{BoxCloneSyncService, BoxCloneSyncServiceLayer},
};

/// A call from outside of a public tool that takes calls from accounts, as
/// the layers around a host see it.
#[derive(Debug, Clone)]
pub struct Call {
    /// The service, as its daemon names it.
    pub service: String,
    pub tool: String,
    /// Whether the caller requested a query.
    pub query: bool,
    pub args: Bytes,
    pub caller: Option<Caller>,
    pub client: Client,
    /// The request's, as the daemon received it.
    pub headers: HeaderMap,
    /// Whether it counts a run: an event on a WebSocket connection after its
    /// opening does not.
    pub run: bool,
}

/// The result of an admitted outside call.
#[derive(Debug)]
pub struct Called {
    pub headers: HeaderMap,
    pub outcome: CalledOutcome,
}

#[derive(Debug)]
pub enum CalledOutcome {
    Ran { id: u64, output: Output },
    NotModified,
}

impl Called {
    /// Read the output when the caller expects an invocation.
    pub fn into_output(self) -> Result<(HeaderMap, Output), Denied> {
        match self.outcome {
            CalledOutcome::Ran { output, .. } => Ok((self.headers, output)),
            CalledOutcome::NotModified => Err(deny(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the request expected a tool result but received not modified",
            )),
        }
    }
}

/// A service taking calls from outside.
pub type Outside = BoxCloneSyncService<Call, Called, Denied>;

/// What a daemon puts around [`Outside`].
pub type Layers = BoxCloneSyncServiceLayer<Outside, Call, Called, Denied>;

impl<E: Env> Host<E> {
    /// Run `tool` on `service` from outside, as `caller` when there is one,
    /// counted as its use. `query` holds it to a tool the IDL marks `query`.
    /// Answers with the deprecation headers the tool's answer carries.
    pub async fn call(
        &self,
        service: &str,
        caller: Option<&Caller>,
        tool: &str,
        args: Vec<u8>,
        query: bool,
    ) -> Result<(HeaderMap, Output), Denied> {
        let called = self
            .outside(
                service,
                tool,
                query,
                args,
                caller.cloned(),
                HeaderMap::new(),
            )
            .await?;
        called.into_output()
    }

    /// A call from outside, through the daemon's layers. `query` holds it to a
    /// tool the IDL marks `query`; `headers` are the request's.
    pub async fn outside(
        &self,
        service: &str,
        tool: &str,
        query: bool,
        args: impl Into<Bytes>,
        caller: Option<Caller>,
        headers: HeaderMap,
    ) -> Result<Called, Denied> {
        let args = args.into();
        let deployed = self.deployed(service)?;
        let standing = Caller::standing(caller.as_ref(), host::split(service).0);
        let Some(spec) = deployed
            .manifest
            .tools
            .iter()
            .find(|spec| spec.name == tool && spec.visible_to(standing))
        else {
            return Err(deny(
                StatusCode::NOT_FOUND,
                format!("the service has no public tool named {tool:?}"),
            ));
        };
        if spec.socket {
            return Err(deny(
                StatusCode::UPGRADE_REQUIRED,
                format!("{tool} takes WebSocket connections at sockets/{tool}, not calls"),
            )
            .explained(Denied::SOCKET));
        }
        if query && !spec.query {
            return Err(deny(
                StatusCode::METHOD_NOT_ALLOWED,
                format!("{tool} is not a query; POST it"),
            ));
        }
        self.reaches(service, spec, caller.as_ref())?;
        if let Err(message) = deployed.check(tool, &args) {
            let invalid = deny(StatusCode::BAD_REQUEST, message);
            return Err(self.record_outside_refusal(service, tool, caller.as_ref(), invalid));
        }
        let call = Call {
            service: service.to_owned(),
            tool: tool.to_owned(),
            query,
            args,
            caller: caller.clone(),
            client: Client {
                key: None,
                ip: caller.as_ref().and_then(Caller::client_ip),
            },
            headers,
            run: true,
        };
        match self.outside.clone().oneshot(call).await {
            Err(denied) if denied.status.is_client_error() => {
                Err(self.record_outside_refusal(service, tool, caller.as_ref(), denied))
            }
            answered => answered,
        }
    }

    /// Whether `caller` reaches `spec`, a tool of `service` visible to it: refused
    /// when the service is stopped, or it takes no anonymous caller and
    /// `caller` is one. A refusal is recorded.
    pub(crate) fn reaches(
        &self,
        service: &str,
        spec: &berm_api::ToolSpec,
        caller: Option<&Caller>,
    ) -> Result<(), Denied> {
        let tool = spec.name.as_str();
        if self.stops.stopped(service) {
            return Err(deny(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("{service} is stopped"),
            )
            .explained(Denied::PAUSED));
        }
        let refused = |message: Denied| self.record_outside_refusal(service, tool, caller, message);
        if !spec.anonymous && caller.is_none() {
            return Err(refused(deny(
                StatusCode::UNAUTHORIZED,
                format!("{tool} takes no anonymous calls; call it as a caller"),
            )));
        }
        Ok(())
    }

    fn record_outside_refusal(
        &self,
        service: &str,
        tool: &str,
        caller: Option<&Caller>,
        denied: Denied,
    ) -> Denied {
        let (source, who) = counted(caller);
        self.usage
            .record(service, Kind::Tool, tool, source, who, Outcome::Refused);
        self.calls.record(
            service,
            self.calls.start(),
            tool,
            source,
            who,
            Outcome::Refused,
            Err(denied.message.clone()),
            None,
            None,
        );
        denied
    }

    /// Record a query answered without running `tool`: a run that used nothing.
    fn unchanged(&self, service: &str, tool: &str, caller: Option<&Caller>) -> Meter {
        let (source, who) = counted(caller);
        let meter = Meter {
            runs: 1,
            ..Meter::default()
        };
        self.meters.record(service, tool, meter);
        self.usage
            .record(service, Kind::Tool, tool, source, who, Outcome::Unchanged);
        self.calls.record(
            service,
            self.calls.start(),
            tool,
            source,
            who,
            Outcome::Unchanged,
            Ok(&Invoked {
                result: Output::Done(String::new()),
                denied: false,
                meter,
                own: Meter::default(),
                nested: Arc::from([]),
            }),
            None,
            None,
        );
        meter
    }

    /// The bottom of the layers: a call the layers let through, run.
    async fn run(&self, call: Call) -> Result<Called, Denied> {
        let Call {
            service,
            tool,
            args,
            caller,
            client,
            headers: conditions,
            query,
            run,
        } = call;
        let deployed = self
            .get(&service)
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such service"))?;
        if let Some(expected) = conditions.get(header::IF_MATCH) {
            let expected = expected
                .to_str()
                .map_err(|_| deny(StatusCode::BAD_REQUEST, "Invalid If-Match header"))?;
            let digest = format!("\"{}\"", deployed.digest);
            if !expected
                .split(',')
                .any(|tag| matches!(tag.trim(), "*") || tag.trim() == digest)
            {
                return Err(deny(
                    StatusCode::PRECONDITION_FAILED,
                    "The service image changed",
                ));
            }
        }
        let deprecated = deployed
            .manifest
            .tools
            .iter()
            .any(|spec| spec.name == tool && spec.deprecated);
        let mut headers = HeaderMap::new();
        if deployed.manifest.caller_storage.is_some() {
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
        }
        let (scope, name) = host::split(&service);
        if deprecated
            && let Some((since, sunset)) =
                usage::deprecation(&self.store, scope, name, &tool).await?
        {
            headers.insert(
                HeaderName::from_static("deprecation"),
                HeaderValue::from_str(&format!("@{since}")).expect("a number is a header value"),
            );
            if let Some(at) = sunset.and_then(|at| chrono::DateTime::from_timestamp(at, 0)) {
                headers.insert(
                    HeaderName::from_static("sunset"),
                    HeaderValue::from_str(&at.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
                        .expect("a date is a header value"),
                );
            }
        }
        let pool = self.pools.pool(scope);
        if pool.full() {
            return Err(Denied::memory());
        }
        if pool.shared().is_some_and(|share| share.full()) {
            return Err(Failure::from(Busy::Shared).into());
        }
        if self.reserve.full() {
            return Err(Failure::from(Busy::Memory).into());
        }
        let Ok(_slot) = self.gate.try_acquire() else {
            return Err(Failure::from(Busy::Calls).into());
        };
        if query && !headers.contains_key(header::CACHE_CONTROL) {
            let tag = Revision::read(&self.store, scope, name)
                .await?
                .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such service"))?
                .tag(&deployed.digest, caller.as_ref(), &client)?;
            let unchanged = conditions
                .get_all(header::IF_NONE_MATCH)
                .iter()
                .flat_map(|tags| tags.as_bytes().split(|byte| *byte == b','))
                .map(|held| held.trim_ascii())
                .any(|held| held == b"*" || tag == held.strip_prefix(b"W/").unwrap_or(held));
            headers.insert(header::ETAG, tag);
            if unchanged {
                metered(
                    &mut headers,
                    &self.unchanged(&service, &tool, caller.as_ref()),
                );
                return Ok(Called {
                    headers,
                    outcome: CalledOutcome::NotModified,
                });
            }
        }
        let started = self.calls.start();
        let recorder = Recorder::default();
        let kept = args.clone();
        let input = |args: &[u8]| {
            calls::ran_with(
                &deployed,
                &tool,
                args,
                caller.clone(),
                client.key.as_deref().map(str::to_owned),
            )
        };
        let (source, who) = counted(caller.as_ref());
        let account = caller.as_ref().map(|caller| caller.account().to_owned());
        let reads = watch::Reads::default();
        let invoked = watch::READS
            .scope(
                reads.clone(),
                storage::ACCOUNT.scope(
                    account,
                    self.invoke(
                        &deployed,
                        started.id,
                        Some(berm::Caller::outside(caller.as_ref(), &service)),
                        caller.as_ref().and_then(|caller| caller.key.as_deref()),
                        caller
                            .as_ref()
                            .and_then(|caller| caller.user.as_ref())
                            .map(host::user),
                        client.clone(),
                        &tool,
                        args.into(),
                        Taping::Record(recorder.clone()),
                        run,
                    ),
                ),
            )
            .await;
        let mut invoked = match invoked {
            Ok(invoked) => invoked,
            Err(e) => {
                let reason = InRunLogs::reason(&e);
                let denied = Denied::from(e);
                if denied.status.is_client_error() {
                    return Err(denied);
                }
                self.usage
                    .record(&service, Kind::Tool, &tool, source, who, Outcome::Failed);
                self.calls.record(
                    &service,
                    started,
                    &tool,
                    source,
                    who,
                    Outcome::Failed,
                    Err(reason),
                    Some(input(&kept)),
                    Some(&recorder.tape()),
                );
                let explain = denied.explain;
                let mut failure = Failure::from(&denied);
                failure
                    .headers
                    .insert(wire::LAUNCHED.into(), true.to_string());
                return Err(Denied {
                    explain,
                    ..failure.into()
                });
            }
        };
        let (Output::Done(body) | Output::Failed(body)) = &invoked.result;
        let answer = Meter {
            sent: body.len() as u64,
            ..Meter::default()
        };
        self.meters.record(&service, &tool, answer);
        invoked.meter += answer;
        let id = started.id;
        let outcome = Outcome::of(&invoked.result, invoked.denied);
        self.usage
            .record(&service, Kind::Tool, &tool, source, who, outcome);
        let failed = outcome == Outcome::Failed;
        self.calls.record(
            &service,
            started,
            &tool,
            source,
            who,
            outcome,
            Ok(&invoked),
            failed.then(|| input(&kept)),
            failed.then(|| recorder.tape()).as_ref(),
        );
        metered(&mut headers, &invoked.meter);
        if deployed
            .manifest
            .tools
            .iter()
            .any(|spec| spec.name == tool && spec.events.is_some())
        {
            let read = serde_json::to_vec(&*reads.lock()).expect("watches are JSON");
            headers.insert(
                HeaderName::from_static(wire::READS),
                HeaderValue::from_bytes(&read).expect("JSON is a header value"),
            );
        }
        if invoked.denied {
            headers.insert(
                HeaderName::from_static(wire::DENIED),
                HeaderValue::from_static("1"),
            );
        }
        Ok(Called {
            headers,
            outcome: CalledOutcome::Ran {
                id,
                output: invoked.result,
            },
        })
    }
}

/// The host's own service, at the bottom of the daemon's layers.
pub(crate) struct Bottom<E: Env>(pub(crate) Weak<Inner<E>>);

impl<E: Env> Clone for Bottom<E> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<E: Env> Service<Call> for Bottom<E> {
    type Response = Called;
    type Error = Denied;
    type Future = Pin<Box<dyn Future<Output = Result<Called, Denied>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Denied>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, call: Call) -> Self::Future {
        let host = host::alive(&self.0).map(Host);
        Box::pin(async move { host?.run(call).await })
    }
}

/// How a call from outside is counted: by its app, by its account, or as
/// anonymous without a caller.
fn counted(caller: Option<&Caller>) -> (Source, &str) {
    match caller {
        Some(Caller { app: Some(app), .. }) => (Source::App, app),
        Some(caller) => (Source::Account, &caller.id),
        None => (Source::Anonymous, ""),
    }
}

/// Tell the caller what its call used.
fn metered(headers: &mut HeaderMap, used: &Meter) {
    headers.insert(
        HeaderName::from_static(wire::METER),
        HeaderValue::from_str(&serde_json::to_string(used).expect("a meter is JSON"))
            .expect("JSON of numbers is a header value"),
    );
}
