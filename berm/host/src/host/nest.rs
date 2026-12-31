//! `berm.call`: local deployment names and qualified account addresses.

use crate::{
    env::{Env, Observe, Peers, Secrets},
    host::{self, Inner},
    state::{
        caller::{self, SCHEDULED},
        commit::{self, Commits},
        pool::Pools,
    },
};
use anyhow::{Result, bail};
use berm::{Caller, Calls, Callsite, Ended, Enter, Identity, Meter, Now, Ran};
use berm_api::{
    address::Address,
    host::{Allowance, Failure, Kind, Link, NestedCall, Outcome, Reply, Source, User},
};
use parking_lot::RwLock;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::Instant,
};

/// How `host`'s services call services, `depth` deep at most, committing
/// through `commits`, with `observe` told of each invocation, `now` the
/// clock `berm.now` answers, and each service drawing from its scope's pool of
/// `pools` and held to its scope's allowance of `allowances`. A service is told
/// of by its scope's handle in `handles`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calls<E: Env>(
    host: &Weak<Inner<E>>,
    depth: u32,
    commits: Commits,
    enter: Option<Enter>,
    observe: E::Observe,
    now: Now,
    pools: Arc<Pools>,
    allowances: Arc<RwLock<HashMap<String, Allowance>>>,
    handles: Arc<RwLock<HashMap<String, String>>>,
) -> Calls {
    Calls {
        depth,
        resolve: {
            let host = host.clone();
            Arc::new(move |at: &Callsite, target: &str, _: &str| {
                let key = resolve(at, target)?;
                let alive = host::alive(&host)?;
                if host::split(&key).0 == host::split(&at.service).0 && alive.holds.holds(&key) {
                    bail!("{target} is held");
                }
                if host::split(&key).0 == host::split(&at.service).0 && alive.stops.stopped(&key) {
                    bail!("{target} is stopped");
                }
                Ok(key)
            })
        },
        // A call to a service on a peer is counted there.
        called: {
            let host = host.clone();
            Arc::new(
                move |at: &Callsite, deployed: &str, tool: &str, outcome: Outcome| {
                    let Some(host) = host.upgrade() else {
                        return;
                    };
                    if host.berm.get(deployed).is_none()
                        || host::split(deployed).0 != host::split(&at.service).0
                    {
                        return;
                    }
                    host.usage.record(
                        deployed,
                        Kind::Tool,
                        tool,
                        Source::Service,
                        &at.service,
                        outcome,
                    );
                },
            )
        },
        identify: Arc::new(move |service: &str| {
            let (scope, name) = host::split(service);
            Identity {
                address: match handles.read().get(scope) {
                    Some(handle) => host::join(handle, name),
                    None => service.to_owned(),
                },
                account: E::Secrets::service_owner(service).to_owned(),
            }
        }),
        invoked: {
            let host = host.clone();
            Arc::new(move |at: &Callsite, tool: &str, used: Meter, ran: Ran| {
                let host = host.upgrade();
                let call = at.record;
                if let (Some(host), Some(call), Some(parent)) = (&host, call, at.parent) {
                    host.calls.nested(
                        call,
                        NestedCall {
                            id: at.span,
                            parent,
                            service: at.service.to_string(),
                            tool: tool.to_owned(),
                            at: ran.at,
                            ms: ran.ms,
                            outcome: ran.outcome,
                            cpu: used.cpu,
                            read: used.read,
                            written: used.written,
                        },
                    );
                }
                observe.invoked(at, call, &used);
            })
        },
        enter: commit::enter(commits, enter),
        now,
        remote: {
            let host = host.clone();
            Arc::new(move |at, deployed, tool, args, link| {
                let host = host.upgrade()?;
                let cross = host::split(&at.service).0 != host::split(deployed).0;
                if !cross && host.berm.get(deployed).is_some() {
                    return None;
                }
                let peer = if cross {
                    None
                } else {
                    Some(host.routes.peer(deployed)?)
                };
                let from = at.service.to_string();
                let (service, tool, args) = (deployed.to_owned(), tool.to_owned(), args.to_vec());
                let link = Link {
                    account: caller::authenticated_account(),
                    scheduled: SCHEDULED.try_with(|scheduled| *scheduled).unwrap_or(false),
                    retained_until: None,
                    replay: None,
                    caller: link.caller.and_then(|caller| match caller {
                        Caller::Service(name) => Some(name.to_string()),
                        _ => None,
                    }),
                    from,
                    key: link.key.as_deref().map(str::to_owned),
                    user: link.user.map(|user| User {
                        issuer: user.issuer.to_string(),
                        subject: user.subject.to_string(),
                    }),
                    client: link.client.key.as_deref().map(str::to_owned),
                    client_ip: link.client.ip,
                    depth: link.depth,
                    query: link.query,
                    timeout: link
                        .deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis() as u64,
                    stack: link
                        .stack
                        .iter()
                        .map(|service| service.to_string())
                        .collect(),
                    left: link.left,
                };
                let at = at.clone();
                Some(Box::pin(async move {
                    let reached = match peer {
                        Some(peer) => host.peers.link(&peer, &service, &tool, args, link).await,
                        None => host.peers.call(&service, &tool, args, link).await,
                    };
                    let Reply {
                        result,
                        denied,
                        meters,
                        spent,
                        ..
                    } = reached.inspect_err(|error| {
                        if let Some(spent) =
                            error.downcast_ref::<Failure>().and_then(Failure::spent)
                        {
                            at.spend(spent);
                        }
                    })?;
                    at.spend(spent);
                    for (service, tools) in meters {
                        for (tool, used) in tools {
                            at.meter_of(&service, &tool, used);
                        }
                    }
                    Ok(Ended { result, denied })
                }))
            })
        },
        pool: Arc::new(move |service: &str| pools.pool(host::split(service).0)),
        allowed: Arc::new(move |service: &str| {
            allowances.read().get(host::split(service).0).copied()
        }),
    }
}

fn resolve(at: &Callsite, target: &str) -> Result<String> {
    if target.contains('/') {
        let _: Address = target.parse()?;
        return Ok(target.to_owned());
    }
    let (scope, _) = host::split(&at.service);
    if target.is_empty() || target == "." || target == ".." || target.contains(':') {
        bail!("a service address is owner/service or a local deployment name");
    }
    Ok(host::join(scope, target))
}
