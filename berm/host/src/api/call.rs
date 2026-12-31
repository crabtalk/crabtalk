//! What a daemon's routes ask of a host: calls from peers, and reading and
//! setting what each service is.

use crate::{
    Denied, InRunLogs, Stored, deny,
    env::{Env, Images},
    host::{self, Host},
    record::{calls, logs, meter, records, usage},
    state::service::{self, Revision},
    wake::table,
};
use axum::{body::Bytes, http::StatusCode};
use berm::{
    Client, Meters, Refused, Service,
    tape::{Recorder, Taping},
};
use berm_api::{
    Deps, Listing, Logged, Meter, Output, Setting, Terms, ToolTerms,
    host::{
        self as wire, Allowance, Failure, Kind, Link, Metered, Outcome, Reply, Route, Share,
        Source, Usage, Used,
    },
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// The most logs or calls one page answers.
const MAX_PAGE: i64 = 1000;

/// The error code a webhook for a tool that takes none carries.
const NO_WEBHOOK_TOOL: &str = "E0014";

impl<E: Env> Host<E> {
    /// `service`'s IDL. An unscoped service's README is addressed by its
    /// name; a scoped one's is left for whoever knows its owner's address.
    pub fn idl(&self, service: &str) -> Result<berm_api::Service, Denied> {
        let deployed = self.deployed(service)?;
        let (scope, name) = host::split(service);
        let mut idl = deployed.idl(name);
        if scope.is_empty() {
            idl.addressed(name);
        }
        Ok(idl)
    }

    /// The bytes of `service`'s skill `skill`'s file `path`.
    pub fn skill_file(&self, service: &str, skill: &str, path: &str) -> Result<Vec<u8>, Denied> {
        self.deployed(service)?
            .skill_file(skill, path)
            .map_err(|e| deny(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such skill file"))
    }

    /// The bytes of `service`'s bundled UI view `name`.
    pub fn ui_file(&self, service: &str, name: &str) -> Result<Vec<u8>, Denied> {
        self.deployed(service)?
            .ui_file(name)
            .map_err(|e| deny(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such ui view"))
    }

    /// `service` as anyone it is visible to sees it.
    pub async fn listing(&self, service: &str) -> Result<Listing, Denied> {
        let idl = self.idl(service)?;
        let (scope, name) = host::split(service);
        let served = meter::served(
            &self.store,
            scope,
            Some(name),
            self.today(),
            self.meters.days_of(scope, Some(name), i32::MIN),
        )
        .await?
        .remove(name)
        .unwrap_or_default();
        let row = service::row(&self.store, scope, name).await?;
        Ok(Listing {
            service: idl,
            served,
            stopped: self.stops.stopped(service),
            reference: row.as_ref().and_then(service::Row::registry),
            project: row.and_then(|row| row.project),
        })
    }

    /// `service`'s runtime, for its owners, with what it declares that nothing
    /// answers to: secrets not granted it. Secrets that cannot be read grant nothing.
    pub async fn runtime(&self, service: &str) -> Result<berm_api::Runtime, Denied> {
        let deployed = self.deployed(service)?;
        let scope = host::split(service).0;
        let deps = &deployed.manifest.deps;
        let granted = self.granted(service, deps).await.unwrap_or_default();
        let project = service::row(&self.store, scope, host::split(service).1)
            .await?
            .and_then(|row| row.project);
        Ok(berm_api::Runtime {
            unresolved: Deps {
                secret_resources: false,
                http: Default::default(),
                credentials: Default::default(),
                vars: Default::default(),
                secrets: deps
                    .secrets
                    .iter()
                    .filter(|name| !granted.contains(name))
                    .cloned()
                    .collect(),
            },
            project,
            ..deployed.runtime()
        })
    }

    /// Every service in `scope` this host runs, as anyone it is visible to
    /// sees it.
    pub async fn listings(&self, scope: &str) -> Result<Vec<Listing>, Denied> {
        let mut served = meter::served(
            &self.store,
            scope,
            None,
            self.today(),
            self.meters.days_of(scope, None, i32::MIN),
        )
        .await?;
        let mut rows = service::scoped(&self.store, scope).await?;
        Ok(self
            .list(scope)
            .into_iter()
            .map(|(name, deployed)| {
                let row = rows.remove(&name);
                Listing {
                    service: deployed.idl(&name),
                    served: served.remove(&name).unwrap_or_default(),
                    stopped: self.stops.stopped(&deployed.name),
                    reference: row.as_ref().and_then(service::Row::registry),
                    project: row.and_then(|row| row.project),
                }
            })
            .collect())
    }

    /// `service`'s terms: each public tool's budget, and this host's
    /// deadline.
    pub fn terms(&self, service: &str) -> Result<Terms, Denied> {
        let deployed = self.deployed(service)?;
        let tools = deployed
            .manifest
            .tools
            .iter()
            .filter(|tool| tool.public)
            .filter_map(|tool| {
                let budget = deployed.budget(&tool.name)?;
                Some((tool.name.clone(), ToolTerms { budget }))
            })
            .collect();
        Ok(Terms {
            tools,
            deadline: self.deadline.as_millis() as u64,
        })
    }

    /// Each var of `service`'s `[vars]`, with the value its remix sets.
    pub async fn vars(&self, service: &str) -> Result<Vec<Setting>, Denied> {
        let deployed = self.deployed(service)?;
        let (scope, name) = host::split(service);
        let mut set = service::row(&self.store, scope, name)
            .await?
            .map(|row| row.vars)
            .unwrap_or_default();
        Ok(deployed
            .manifest
            .deps
            .vars
            .iter()
            .map(|(var, declared)| Setting {
                name: var.clone(),
                declared: declared.clone(),
                value: set.remove(var),
            })
            .collect())
    }

    /// `service`'s commit count.
    pub async fn commits(&self, service: &str) -> Result<i64, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        Revision::read(&self.store, scope, name)
            .await?
            .map(|revision| revision.commits)
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such service"))
    }

    /// Set or clear a deprecated tool's sunset.
    pub async fn sunset(&self, service: &str, tool: &str, at: Option<i64>) -> Result<(), Denied> {
        let (scope, name) = host::split(service);
        if !usage::sunset(&self.store, scope, name, tool, at).await? {
            return Err(deny(
                StatusCode::CONFLICT,
                format!("{tool} is not a deprecated tool of this service"),
            ));
        }
        Ok(())
    }

    /// Who uses `service` on `days`, counted from the Unix epoch, or over the
    /// last [`usage::WINDOW`] days without them.
    pub async fn usage(
        &self,
        service: &str,
        days: Option<Range<i32>>,
    ) -> Result<Vec<Usage>, Denied> {
        let (scope, name) = host::split(service);
        let mut used = usage::read(
            &self.store,
            scope,
            name,
            None,
            days.unwrap_or_else(|| usage::window(usage::seconds(&self.now))),
            self.usage.unsaved(service),
        )
        .await?;
        if let Some(deployed) = self.get(service) {
            for row in used.iter_mut().filter(|row| row.kind == Kind::Tool) {
                row.public = Some(deployed.public(&row.item));
            }
        }
        Ok(used)
    }

    /// `service`'s logs on `page`, oldest first, and its `Link` header. At
    /// most `page.limit`, held to [`MAX_PAGE`].
    pub async fn logs(
        &self,
        service: &str,
        mut page: wire::Page,
    ) -> Result<(Vec<Logged>, Option<String>), Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        page.limit = page.limit.clamp(1, MAX_PAGE);
        let logs = logs::read(
            &self.store,
            scope,
            name,
            page.clone(),
            self.logs.unsaved(service),
        )
        .await?;
        let link = logs
            .last()
            .filter(|_| logs.len() as i64 == page.limit)
            .map(|last| page.next(last.seq as i64));
        Ok((logs, link))
    }

    /// `service`'s cron tools.
    pub async fn crons(&self, service: &str) -> Result<wire::Crons, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        Ok(wire::Crons {
            crons: table::crons(&self.store, scope, name, self.unsaved(service)).await?,
            held: self.holds.holds_wakes(service),
        })
    }

    /// The wakes armed to call `service`'s tools that have not run.
    pub async fn armed(&self, service: &str) -> Result<wire::Wakes, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        Ok(wire::Wakes {
            wakes: table::armed(&self.store, scope, name, self.unsaved(service)).await?,
            held: self.holds.holds_wakes(service),
        })
    }

    /// The written calls and logs past `page`'s cursors, oldest first, those
    /// up to them deleted first.
    ///
    /// A call is answered only once every run with a smaller id is written,
    /// and a log is deleted only with the call it was emitted in. A failed
    /// call's input and tape stay unless `page.replays` opts in to pulling them.
    pub async fn records(&self, page: wire::RecordsPage) -> anyhow::Result<wire::Records> {
        records::page(&self.store, page, self.calls.floor()).await
    }

    /// `service`'s runs on `page`, newest first, and its `Link` header. At
    /// most `page.limit`, held to [`MAX_PAGE`].
    pub async fn calls(
        &self,
        service: &str,
        mut page: wire::CallPage,
    ) -> Result<(Vec<wire::Call>, Option<String>), Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        page.limit = page.limit.clamp(1, MAX_PAGE);
        let calls: Vec<wire::Call> = calls::read(
            &self.store,
            scope,
            Some(name),
            page.clone(),
            self.unsaved(service),
        )
        .await?
        .into_iter()
        .map(|ran| ran.call)
        .collect();
        let link = calls
            .last()
            .filter(|_| calls.len() as i64 == page.limit)
            .map(|last| page.next(last.id));
        Ok((calls, link))
    }

    /// The runs of `scope`'s services, of `page.service` alone when it names
    /// one, newest first, below the id `before`, a page at a time, with the
    /// next page's `Link`.
    pub async fn scope_calls(
        &self,
        scope: &str,
        mut page: wire::CallPage,
    ) -> Result<(Vec<wire::ServiceCall>, Option<String>), Denied> {
        page.limit = page.limit.clamp(1, MAX_PAGE);
        let unsaved = calls::Unsaved {
            ran: self.calls.unsaved_in(scope),
            emitted: self.logs.unsaved_in(scope),
        };
        let service = page.service.clone();
        let calls = calls::read(
            &self.store,
            scope,
            service.as_deref(),
            page.clone(),
            unsaved,
        )
        .await?;
        let link = calls
            .last()
            .filter(|_| calls.len() as i64 == page.limit)
            .map(|last| page.next(last.call.id));
        Ok((calls, link))
    }

    /// What `service`'s calls on `page` count to, by time and by facet, in
    /// [`wire::CallStats::bucket`]s of the range it asks for, its last 30
    /// days through now without one.
    pub async fn call_stats(
        &self,
        service: &str,
        page: wire::CallPage,
    ) -> Result<wire::CallStats, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        let (page, bucket) = self.ranged(page);
        Ok(calls::stats(
            &self.store,
            scope,
            Some(name),
            page,
            bucket,
            self.unsaved(service),
        )
        .await?)
    }

    /// [`Host::call_stats`] of every service in `scope`, of `page.service`
    /// alone when it names one.
    pub async fn scope_call_stats(
        &self,
        scope: &str,
        page: wire::CallPage,
    ) -> Result<wire::CallStats, Denied> {
        let (page, bucket) = self.ranged(page);
        let unsaved = calls::Unsaved {
            ran: self.calls.unsaved_in(scope),
            emitted: self.logs.unsaved_in(scope),
        };
        Ok(calls::stats(&self.store, scope, None, page, bucket, unsaved).await?)
    }

    /// `page` with its range set, the last 30 days through now where it
    /// names none, and the bucket length that range is counted in.
    fn ranged(&self, mut page: wire::CallPage) -> (wire::CallPage, u64) {
        let now = (self.now)();
        // `until` is excluded, so a call begun now is in the range.
        let until = page.until.unwrap_or(now + 1);
        let since = page
            .since
            .unwrap_or(until.saturating_sub(usage::WINDOW as u64 * 86_400_000));
        (page.since, page.until) = (Some(since), Some(until));
        (page, wire::CallStats::bucket(since, until))
    }

    /// What `service`'s call `id` ran with. Only a call that failed keeps it.
    /// The calls `service`'s run `id` made past its first.
    pub async fn call_nested(
        &self,
        service: &str,
        id: u64,
    ) -> Result<Vec<wire::NestedCall>, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        calls::nested(&self.store, scope, name, id, self.calls.unsaved(service))
            .await?
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such call"))
    }

    pub async fn call_input(&self, service: &str, id: u64) -> Result<wire::CallInput, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        match calls::input(&self.store, scope, name, id, self.calls.unsaved(service)).await? {
            Some(Some(input)) => Ok(input),
            Some(None) => Err(deny(
                StatusCode::NOT_FOUND,
                "the call kept no input; only a call that failed does",
            )),
            None => Err(deny(StatusCode::NOT_FOUND, "no such call")),
        }
    }

    /// The image `service`'s call `id` ran, pulled as the service's images
    /// are: from the registry it is deployed from when this is read, or kept
    /// here for an uploaded one. Only a call that failed names one.
    pub async fn call_image(&self, service: &str, id: u64) -> Result<Vec<u8>, Denied> {
        let input = self.call_input(service, id).await?;
        let (scope, name) = host::split(service);
        let row = service::row(&self.store, scope, name)
            .await?
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such service"))?;
        let reference = match Stored::uploaded(&row.reference, &row.digest) {
            true => &input.digest,
            false => &row.reference,
        };
        self.images
            .pull(reference, &input.digest)
            .await
            .map_err(|e| deny(StatusCode::BAD_GATEWAY, format!("{e:#}")))
    }

    /// `service`'s call `id`'s tape, encoded. Only a call that failed keeps
    /// one.
    pub async fn call_tape(&self, service: &str, id: u64) -> Result<Vec<u8>, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        match calls::tape(&self.store, scope, name, id, self.calls.unsaved(service)).await? {
            Some(Some(tape)) => Ok(tape),
            Some(None) => Err(deny(
                StatusCode::NOT_FOUND,
                "the call kept no tape; only a call that failed does",
            )),
            None => Err(deny(StatusCode::NOT_FOUND, "no such call")),
        }
    }

    /// A call from a service on a peer, run as `link` and committed here. A
    /// refusal is `403` with its reason.
    pub async fn link(
        &self,
        service: &str,
        tool: &str,
        args: Vec<u8>,
        link: Link,
    ) -> Result<Reply, Denied> {
        let meters = Arc::new(Meters::default());
        let mut launched = false;
        let mut spent = Share::default();
        let result = async {
            let deployed = self.get(service).ok_or_else(|| {
                deny(
                    StatusCode::NOT_FOUND,
                    format!("no service named {service:?} is deployed"),
                )
            })?;
            let refused = |message: String| {
                self.usage.record(
                    service,
                    Kind::Tool,
                    tool,
                    Source::Service,
                    &link.from,
                    Outcome::Refused,
                );
                Err(deny(StatusCode::FORBIDDEN, message))
            };
            if self.holds.holds(service) {
                return refused(format!("{service} is held"));
            }
            if self.stops.stopped(service) {
                return refused(format!("{service} is stopped"));
            }
            if !deployed.public(tool) {
                return refused(format!("{service} has no public tool named {tool:?}"));
            }
            if let Err(message) = deployed.check(tool, &args) {
                return refused(message);
            }
            let _slot = self.gate.acquire().await.map_err(anyhow::Error::from)?;
            let invoke = deployed.link(
                berm::Link {
                    caller: link
                        .caller
                        .as_ref()
                        .map(|_| berm::Caller::Service(link.from.as_str().into())),
                    key: link.key.as_deref().map(Into::into),
                    user: link.user.as_ref().map(host::user),
                    client: Client {
                        key: link.client.as_deref().map(Into::into),
                        ip: link.client_ip,
                    },
                    depth: link.depth,
                    query: link.query,
                    deadline: Instant::now() + Duration::from_millis(link.timeout),
                    stack: link
                        .stack
                        .iter()
                        .map(|service| Arc::from(service.as_str()))
                        .collect(),
                    left: link.left,
                },
                tool,
                args,
                meters.clone(),
            );
            let outcome = crate::state::caller::ACCOUNT
                .scope(
                    link.account,
                    crate::state::caller::SCHEDULED.scope(link.scheduled, invoke),
                )
                .await;
            let used = meters.take();
            launched = used.values().any(|used| used.calls > 0);
            spent = used
                .values()
                .fold(Meter::default(), |mut sum, used| {
                    sum += *used;
                    sum
                })
                .into();
            self.metered(&used);
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) if error.is::<Failure>() => return Err(error.into()),
                Err(error) => match error.downcast::<Refused>() {
                    Ok(Refused(message)) => return refused(message),
                    Err(error) => return Err(error.into()),
                },
            };
            let outcome = self.commit_outcome(outcome).await?;
            let ended = Outcome::of(&outcome.result, outcome.denied);
            self.usage.record(
                service,
                Kind::Tool,
                tool,
                Source::Service,
                &link.from,
                ended,
            );
            Ok(Reply {
                launched: Some(launched),
                result: outcome.result,
                denied: outcome.denied,
                spent,
                meters: used.into_iter().fold(
                    BTreeMap::new(),
                    |mut meters: BTreeMap<String, BTreeMap<String, Meter>>,
                     ((service, tool), used)| {
                        meters
                            .entry(service.to_string())
                            .or_default()
                            .insert(tool.to_string(), used);
                        meters
                    },
                ),
            })
        }
        .await;
        result.map_err(|denied: Denied| {
            let mut failure = Failure::from(&denied);
            failure
                .headers
                .insert(wire::LAUNCHED.into(), launched.to_string());
            failure.headers.insert(
                wire::SPENT.into(),
                serde_json::to_string(&spent).expect("a share is JSON"),
            );
            failure.into()
        })
    }

    /// Call `service`'s `#[tool(webhook)]` tool `tool` with `event`, a webhook's
    /// body as its daemon verified it.
    pub async fn webhook(&self, service: &str, tool: &str, event: Bytes) -> Result<(), Denied> {
        let deployed = self.deployed(service)?;
        if !deployed
            .manifest
            .tools
            .iter()
            .any(|spec| spec.webhook.is_some() && spec.name == tool)
        {
            return Err(deny(
                StatusCode::NOT_FOUND,
                format!("the service has no webhook tool {tool:?}"),
            )
            .explained(NO_WEBHOOK_TOOL));
        }
        self.deliver(service, deployed, tool.to_owned(), Source::Webhook, event)
            .await
    }

    /// Run `tool` with `event` as its daemon took it, with no caller, and commit
    /// what it did. The host reads none of the event; the daemon verifies it. A
    /// held scope's services take none, and a tool's failure is a `500` carrying
    /// its message.
    async fn deliver(
        &self,
        service: &str,
        deployed: Arc<Service>,
        tool: String,
        source: Source,
        event: Bytes,
    ) -> Result<(), Denied> {
        let paused = match () {
            _ if self.holds.holds(service) => Some("held"),
            _ if self.stops.stopped(service) => Some("stopped"),
            _ => None,
        };
        if let Some(paused) = paused {
            self.usage
                .record(service, Kind::Tool, &tool, source, "", Outcome::Refused);
            return Err(deny(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("{service} is {paused}"),
            )
            .explained(Denied::PAUSED));
        }
        if self.pools.pool(host::split(service).0).full() {
            return Err(Denied::memory());
        }
        let _slot = self.gate.acquire().await.map_err(anyhow::Error::from)?;
        let started = self.calls.start();
        let recorder = Recorder::default();
        let kept = event.clone();
        let invoked = self
            .invoke(
                &deployed,
                started.id,
                None,
                None,
                None,
                Client::default(),
                &tool,
                event.into(),
                Taping::Record(recorder.clone()),
                true,
            )
            .await;
        let outcome = match &invoked {
            Ok(invoked) => Outcome::of(&invoked.result, invoked.denied),
            Err(_) => Outcome::Failed,
        };
        self.usage
            .record(service, Kind::Tool, &tool, source, "", outcome);
        self.calls.record(
            service,
            started,
            &tool,
            source,
            "",
            outcome,
            invoked.as_ref().map_err(InRunLogs::reason),
            (outcome == Outcome::Failed)
                .then(|| calls::ran_with(&deployed, &tool, &kept, None, None)),
            (outcome == Outcome::Failed)
                .then(|| recorder.tape())
                .as_ref(),
        );
        let invoked = invoked?;
        match invoked.result {
            Output::Done(_) => Ok(()),
            Output::Failed(failure) => Err(deny(StatusCode::INTERNAL_SERVER_ERROR, failure)),
        }
    }

    /// Every service's meters on yesterday and today.
    pub async fn recent(&self) -> Result<Vec<(String, Metered)>, Denied> {
        let since = self.today() - 1;
        Ok(meter::since(&self.store, since, self.meters.days(since)).await?)
    }

    /// `service`'s meters over the last 30 days, oldest first.
    pub async fn meters(&self, service: &str) -> Result<Vec<Metered>, Denied> {
        self.deployed(service)?;
        let (scope, name) = host::split(service);
        let today = self.today();
        let unsaved = self
            .meters
            .days_of(scope, Some(name), today - usage::WINDOW);
        Ok(meter::read(&self.store, scope, name, today, unsaved).await?)
    }

    pub(crate) async fn sample(&self, service: &str) -> Result<(), Denied> {
        let deployed = self.deployed(service)?;
        let database = self.database_usage(service).await?;
        Ok(meter::sample(
            &self.store,
            service,
            &self.databases,
            deployed.bytes,
            database,
            self.today(),
        )
        .await?)
    }

    pub(crate) async fn database_usage(
        &self,
        service: &str,
    ) -> Result<Option<wire::DatabaseUsage>, Denied> {
        let Some(database) = self.kept(service) else {
            return Ok(None);
        };
        Ok(Some(database?.usage(usage::seconds(&self.now)).await?))
    }

    /// What `service` is using now.
    pub async fn live(&self, service: &str) -> Result<wire::Live, Denied> {
        let deployed = self.deployed(service)?;
        let (scope, name) = host::split(service);
        let now = usage::seconds(&self.now);
        let day = now.div_euclid(86_400) as i32;
        let unsaved = self.meters.days_of(scope, Some(name), i32::MIN);
        let used = meter::used(&self.store, scope, name, day, unsaved).await?;
        let elapsed = (now - day as i64 * 86_400).max(1) as f64;
        let count = |total: u64, on: u64| wire::Count {
            total,
            per_second: on as f64 / elapsed,
        };
        let (running, memory) = deployed.running.now();
        Ok(wire::Live {
            database: self.database_usage(service).await?,
            running,
            memory,
            stored: meter::stored(&self.store, service, &self.databases, deployed.bytes)
                .await?
                .stored,
            cpu: count(used.all.cpu, used.on.cpu),
            read: count(used.all.read, used.on.read),
            written: count(used.all.written, used.on.written),
            proxied: count(used.all.proxied, used.on.proxied),
            logged: count(used.all.logged, used.on.logged),
        })
    }

    /// Hold `routes` in place of the routes held.
    pub async fn route(&self, routes: Vec<Route>) -> Result<(), Denied> {
        Ok(self.routes.replace(routes).await?)
    }

    /// Limit each of `limits`, by scope, to that many bytes of memory held at
    /// once, and every other scope to `Config::held`. A scope at its limit is
    /// refused a chain from outside or a Stripe event with `429`, and a wake
    /// fires again later; an invocation growing past it traps, and a deploy
    /// whose images would hold more is refused.
    pub fn limit(&self, limits: HashMap<String, u64>) {
        self.pools.replace(limits);
    }

    /// Hold each call to a scope's services to its allowance in `allowances`,
    /// in place of those set before. A scope with none is held to its tools'
    /// budgets alone.
    pub fn allow(&self, allowances: HashMap<String, Allowance>) {
        *self.allowances.write() = allowances;
    }

    /// Tell services of each other, and of themselves, by the handle `handles`
    /// gives their scope, in place of those set before. A scope with none goes
    /// by its own name.
    pub fn name(&self, handles: HashMap<String, String>) {
        *self.handles.write() = handles;
    }

    /// Hold `scopes` together to `percent` of the memory this host's
    /// invocations may reserve, beside each one's own limit, in place of the
    /// scopes held so before. Their retained code counts too, and idle code is
    /// dropped first. A call past it is refused with `503`, and the rest of the
    /// host's memory stays for the other scopes.
    pub fn share(&self, scopes: HashSet<String>, percent: u8) {
        // A limit of `0` is none, as on a host that sets none.
        let bytes = match self.reserve.now().limit {
            0 => 0,
            reserved => (reserved / 100 * u64::from(percent)).max(1),
        };
        self.pools.share(scopes, bytes);
    }

    /// The memory `scope`'s services hold now, each and together, and its
    /// limit.
    pub fn memory(&self, scope: &str) -> wire::Memory {
        let services = self
            .list(scope)
            .into_iter()
            .map(|(name, deployed)| {
                let (_, running) = deployed.running.now();
                let held = wire::Held {
                    loaded: deployed.running.loaded.load(Ordering::Relaxed),
                    running,
                };
                (name, held)
            })
            .collect();
        wire::Memory {
            services,
            ..self.pools.pool(scope).now()
        }
    }

    /// Hold `scopes`, each a scope or one service as `scope/name`, in place of
    /// what was held. A held service fires no wakes and takes no calls from
    /// services or peers; what it stored and what was due stays, and runs once
    /// released. Calls from outside are the daemon's to refuse. Each of `wakes`
    /// fires no wakes and still takes calls.
    pub async fn hold(&self, scopes: Vec<String>, wakes: Vec<String>) -> Result<(), Denied> {
        let wakes = wakes.into_iter().map(|scope| (scope, false));
        let scopes = scopes.into_iter().map(|scope| (scope, true));
        self.holds.replace(wakes.chain(scopes).collect()).await?;
        self.waking.notify_one();
        Ok(())
    }

    /// The scopes and services held.
    pub fn held(&self) -> Vec<String> {
        self.holds.list()
    }

    /// Add uses a peer counted of services this host runs.
    pub async fn record(&self, used: Vec<Used>) -> Result<(), Denied> {
        Ok(usage::record(&self.store, used).await?)
    }

    /// The service `service` runs now.
    pub(crate) fn deployed(&self, service: &str) -> Result<Arc<Service>, Denied> {
        self.get(service)
            .ok_or_else(|| deny(StatusCode::NOT_FOUND, "no such service"))
    }
}
