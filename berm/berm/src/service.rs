//! One deployment and the state of one invocation of it.

use crate::{
    Caller, Callsite, Client, Deps, Meter, Meters, Syscall, User, abi,
    bound::cpu::Clock,
    chain,
    code::Source,
    engine::{self, Engine, Image},
    journal::{Changes, Journal, Mark},
    meter::{Chain, Held, Own, Pool, Running},
    syscall::{
        self,
        call::{Allowed, Calls, Enter, Invoked, Now, Ran, Scope},
    },
    tape::{Deck, Taping},
};
use anyhow::{Context, Result, bail};
use berm_api::{
    Budget, Limits, Manifest, Output, Runtime, ToolSpec,
    host::{self, Allowance, Share},
    schema::Validator,
    skill::Skill,
};
use std::{
    collections::BTreeMap,
    error, fmt,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use wasmparser::{ExternalKind, Parser, Payload};
use wasmtime::Memory;

/// One deployment's metadata, source image and host bindings.
/// Executable code may be cold; no guest state crosses between calls.
pub struct Service {
    /// What this service was deployed as, as every syscall reports it.
    pub name: Arc<str>,
    /// sha256 of the image; different bytes deployed under one name differ here.
    pub digest: String,
    image: Arc<Source>,
    /// Where its image's [`abi::SKILLS_SECTION`] data starts.
    skills: usize,
    /// Where its image's [`abi::UI_SECTION`] data starts.
    ui: usize,
    reserve: Arc<Pool>,
    /// Image length plus compiled image range recorded at deployment.
    pub bytes: u64,
    /// Read from the image at load, without running anything.
    pub manifest: Manifest,
    pub storage_id: std::sync::OnceLock<String>,
    /// A remix's text in place of its image's, set once it is deployed or
    /// restored as one.
    pub text: std::sync::OnceLock<berm_api::remix::Text>,
    /// [`Service::text`]'s skills index, `None` when it refuses them; read
    /// on first use.
    text_skills: std::sync::OnceLock<Option<Vec<Skill>>>,
    /// The manifest's deps, as every invocation's [`Callsite`] carries them.
    deps: Arc<Deps>,
    /// Tool metadata, independent of executable residency.
    tools: BTreeMap<Arc<str>, Tool>,
    /// What each invocation runs inside.
    enter: Enter,
    /// What `berm.now` answers.
    now: Now,
    /// What the services it calls are told it is named: the issuer of a user
    /// it vouches for.
    issuer: Arc<str>,
    /// Told of each invocation once it ran.
    invoked: Invoked,
    /// Retained code and active invocations across deployment generations.
    pub running: Arc<Running>,
    /// What it draws its memory from, its image counted in it while it is
    /// loaded.
    pub pool: Arc<Pool>,
    /// How long a chain it starts runs, [`crate::Config::deadline`].
    deadline: Duration,
    /// [`crate::Config::budget`].
    default: Budget,
    /// The most one invocation may use, whatever its tool declares.
    most: Budget,
    allowed: Allowed,
}

struct Tool {
    /// Its export, [`abi::TOOL_PREFIX`] and its name.
    export: String,
    query: bool,
    /// The budget its image declares.
    budget: Limits,
    /// Its parameters' schema, for a public tool that declares parameters.
    parameters: Option<Validator>,
}

pub(crate) enum Load {
    Deploy,
    Restore(u64),
    Legacy,
}

impl Service {
    /// Load `image`, whose sha256 is `digest`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load(
        engine: &Engine,
        image: &[u8],
        digest: String,
        name: impl Into<Arc<str>>,
        syscalls: &[Syscall],
        calls: &Calls,
        load: Load,
        running: Arc<Running>,
    ) -> Result<Self> {
        let table = syscall::table(syscalls)?;
        let restoring = !matches!(load, Load::Deploy);
        let mut exported = Vec::new();
        // Where the last skills/ui sections' data start, and the first's length.
        let (mut skills, mut skilled) = (0, None);
        let (mut ui, mut ui_bytes) = (0, None);
        for payload in Parser::new(0).parse_all(image) {
            let exports = match payload? {
                Payload::ExportSection(exports) => exports,
                Payload::CustomSection(section) if section.name() == abi::SKILLS_SECTION => {
                    skills = section.data_offset();
                    skilled.get_or_insert(section.data().len());
                    continue;
                }
                Payload::CustomSection(section) if section.name() == abi::UI_SECTION => {
                    ui = section.data_offset();
                    ui_bytes.get_or_insert(section.data().len());
                    continue;
                }
                _ => continue,
            };
            for export in exports {
                let export = export?;
                if export.kind != ExternalKind::Func {
                    continue;
                }
                if let Some(name) = export.name.strip_prefix(abi::TOOL_PREFIX) {
                    exported.push(name);
                }
            }
        }
        let assets = skilled.unwrap_or_default() + ui_bytes.unwrap_or_default();
        let (compiled, bytes) = match load {
            Load::Restore(bytes) => (None, bytes),
            load => {
                let (compiled, bytes) = Image::compile(engine, image, table.clone(), assets)
                    .context("failed to compile service")?;
                (matches!(load, Load::Deploy).then_some(compiled), bytes)
            }
        };

        let manifest = Manifest::accepted(image)?;
        // A restored image compiles on its first call; its imports are checked at load.
        if let Some(import) = manifest
            .imports
            .iter()
            .find(|import| !table.contains_key(*import))
        {
            bail!("service imports {import:?}, which this host does not link");
        }
        let mut tools: BTreeMap<Arc<str>, Tool> = BTreeMap::new();
        for name in exported {
            let spec = manifest.tools.iter().find(|spec| spec.name == name);
            tools.insert(
                name.into(),
                Tool {
                    export: format!("{}{name}", abi::TOOL_PREFIX),
                    query: spec.is_some_and(|spec| spec.query),
                    budget: spec.and_then(|spec| spec.budget).unwrap_or_default(),
                    parameters: spec.and_then(ToolSpec::validator).and_then(|validator| {
                        validator
                            .inspect_err(|error| {
                                tracing::warn!(
                                    tool = %name,
                                    %error,
                                    "a tool's parameters do not compile; its arguments go unchecked"
                                )
                            })
                            .ok()
                    }),
                },
            );
        }
        if tools.is_empty() {
            bail!("service exports no tools");
        }

        for (name, tool) in &tools {
            let Some(key) = tool.budget.over(engine.budget).past(&engine.most) else {
                continue;
            };
            if !restoring {
                return Err(engine::PastMost {
                    tool: name.to_string(),
                    key,
                }
                .into());
            }
            tracing::warn!(tool = %name, key, "a restored tool's budget is past this host's most; holding it to the most");
        }
        // Deploys only: a restore runs what was deployed.
        for tool in manifest.tools.iter().filter(|_| !restoring) {
            if !tools.contains_key(tool.name.as_str()) {
                bail!(
                    "service manifest declares tool {:?}, which it does not export",
                    tool.name
                );
            }
            if tool.cron && tool.public {
                bail!("tool {:?} is a cron tool, and cannot be public", tool.name);
            }
            if tool.webhook.is_some() && tool.public {
                bail!(
                    "tool {:?} is a webhook tool, and cannot be public",
                    tool.name
                );
            }
            if tool.anonymous && !tool.public {
                bail!(
                    "tool {:?} takes anonymous calls, and must be public to callers from outside",
                    tool.name
                );
            }
        }

        let name: Arc<str> = name.into();
        let pool = (calls.pool)(&name);
        let source = Source::new(
            engine,
            image,
            assets,
            table,
            pool.clone(),
            running.clone(),
            compiled,
        )?;
        Ok(Self {
            issuer: (calls.named)(&name).into(),
            name,
            digest,
            storage_id: Default::default(),
            text: Default::default(),
            text_skills: Default::default(),
            image: source,
            skills,
            ui,
            reserve: engine.reserve.clone(),
            bytes,
            deps: Arc::new(manifest.deps.clone()),
            manifest,
            tools,
            enter: calls.enter.clone(),
            now: calls.now.clone(),
            invoked: calls.invoked.clone(),
            running,
            pool,
            deadline: engine.deadline,
            default: engine.budget,
            most: engine.most,
            allowed: calls.allowed.clone(),
        })
    }

    /// The bytes of its skill `skill`'s file `path`, read from its staged
    /// image; `None` for a file it carries none of.
    pub fn skill_file(&self, skill: &str, path: &str) -> Result<Option<Vec<u8>>> {
        if let Some(file) = self
            .text
            .get()
            .and_then(|text| text.skill_file(skill, path))
        {
            return Ok(file);
        }
        let Some(range) = berm_api::skill::range(&self.manifest.skills, skill, path) else {
            return Ok(None);
        };
        let at = (self.skills + range.start) as u64;
        self.image.read(at, range.len()).map(Some)
    }

    /// The bytes of its bundled UI view `name`, read from its staged image;
    /// `None` when it carries no such view.
    pub fn ui_file(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(range) = berm_api::ui::range(&self.manifest.ui, name) else {
            return Ok(None);
        };
        let at = (self.ui + range.start) as u64;
        self.image.read(at, range.len()).map(Some)
    }

    /// What one invocation of `tool` is held to; `None` for a tool it does
    /// not export.
    pub fn budget(&self, tool: &str) -> Option<Budget> {
        let tool = self.tools.get(tool)?;
        Some(self.held_to(&tool.budget, (self.allowed)(&self.name)))
    }

    /// What one invocation of a tool declaring `declared` may use, its account
    /// allowed `allowance`.
    fn held_to(&self, declared: &Limits, allowance: Option<Allowance>) -> Budget {
        let default = match allowance {
            Some(Allowance { included, .. }) => Budget {
                cpu: included.cpu,
                read: included.read,
                written: included.written,
                ..self.default
            },
            None => self.default,
        };
        declared.over(default).under(&self.most)
    }

    /// The tools this service exports, as its export table reports them.
    pub fn tools(&self) -> impl Iterator<Item = &str> {
        self.tools.keys().map(AsRef::as_ref)
    }

    /// Whether `tool` is one any caller may reach.
    pub fn public(&self, tool: &str) -> bool {
        self.manifest
            .tools
            .iter()
            .any(|spec| spec.name == tool && spec.public)
    }

    /// Refuse `args` for `tool` before it runs: not JSON, or not what its
    /// parameters' schema takes. A property given `null` counts as left out,
    /// as the tool reads it, and no arguments as `{}`.
    pub fn check(&self, tool: &str, args: &[u8]) -> Result<(), String> {
        let Some(parameters) = self
            .tools
            .get(tool)
            .and_then(|tool| tool.parameters.as_ref())
        else {
            return Ok(());
        };
        let mut args = match args {
            [] => serde_json::Value::Object(Default::default()),
            args => serde_json::from_slice(args)
                .map_err(|error| format!("invalid arguments: not JSON: {error}"))?,
        };
        unset_nulls(&mut args);
        parameters
            .validate(&args)
            .map_err(|error| format!("invalid arguments: {error}"))
    }

    /// Whether `tool` takes a call from outside with no caller.
    pub fn reached_anonymously(&self, tool: &str) -> bool {
        self.manifest
            .tools
            .iter()
            .any(|spec| spec.name == tool && spec.anonymous)
    }

    /// Whether `tool` is in its IDL; the tools that are not are its runtime's.
    pub fn listed(&self, tool: &ToolSpec) -> bool {
        !tool.hosted() || self.manifest.remix
    }

    /// Its IDL, deployed as `name`: the JSON a host serves for it.
    pub fn idl(&self, name: &str) -> berm_api::Service {
        let Manifest {
            public: _,
            remix: _,
            crons: _,
            name: _,
            lang: _,
            imports: _,
            abi_version: _,
            buffer: _,
            database: _,
            caller_storage: _,
            database_size: _,
            kits: _,
            deps,
            events: _,
            version,
            description,
            homepage,
            repository,
            readme,
            logo,
            skills,
            ui,
            tools,
        } = &self.manifest;
        let mut idl = berm_api::Service {
            name: name.to_owned(),
            version: version.clone(),
            description: description.clone(),
            homepage: homepage.clone(),
            repository: repository.clone(),
            readme: readme.clone(),
            logo: logo.clone(),
            skills: skills.clone(),
            ui: ui.clone(),
            digest: self.digest.clone(),
            tools: tools
                .iter()
                .filter(|tool| self.listed(tool))
                .cloned()
                .collect(),
            vars: deps.vars.clone(),
        };
        if let Some(text) = self.text.get() {
            let skills = self
                .text_skills
                .get_or_init(|| text.skills().ok().map(|skills| skills.index));
            text.serve(&mut idl, skills.as_deref());
        }
        idl
    }

    /// How it runs, for its owners; `unresolved` and `project` are the host's
    /// to fill.
    pub fn runtime(&self) -> Runtime {
        Runtime {
            tools: self
                .manifest
                .tools
                .iter()
                .filter(|tool| !self.listed(tool))
                .cloned()
                .collect(),
            deps: self.manifest.deps.clone(),
            events: self.manifest.events.clone(),
            lang: self.manifest.lang.clone(),
            imports: self.manifest.imports.clone(),
            unresolved: Default::default(),
            project: None,
        }
    }

    /// Run one tool by name, as the first link of a chain.
    ///
    /// `Err` is the host's — a missing tool, a trap, a broken image. The
    /// service's own reported failure is [`Outcome::result`].
    ///
    /// `caller` is who is calling, as the embedder names them, `None` for the
    /// service itself; a syscall reads it off its [`Callsite`]. Any tool may
    /// be called this way; the embedder decides which tools an outside caller
    /// reaches.
    pub async fn call(
        &self,
        caller: Option<Caller>,
        tool: &str,
        args: impl Into<Vec<u8>>,
    ) -> Result<Outcome> {
        self.call_as(
            caller,
            None,
            None,
            Client::default(),
            tool,
            args,
            Arc::default(),
            chain::next(),
            Taping::Off,
            true,
        )
        .await
    }

    /// [`Service::call`] on behalf of `user` and `client`, which every call in
    /// the chain reads off its [`Callsite`], metered in `meters`. `chain`, from
    /// [`chain::next`], is the chain's [`Callsite::chain`]. `run` is whether it
    /// counts a run: an event on a WebSocket connection after its opening does
    /// not.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_as(
        &self,
        caller: Option<Caller>,
        key: Option<Arc<str>>,
        user: Option<User>,
        client: Client,
        tool: &str,
        args: impl Into<Vec<u8>>,
        meters: Arc<Meters>,
        chain: impl Into<chain::Id>,
        taping: Taping,
        run: bool,
    ) -> Result<Outcome> {
        let journal = Arc::new(Journal::default());
        let Ended { result, denied } = self
            .invoke(
                tool,
                args.into(),
                caller,
                key,
                user,
                client,
                1,
                false,
                run,
                Instant::now() + self.deadline,
                chain.into(),
                journal.clone(),
                meters,
                Arc::from([self.name.clone()]),
                None,
                taping.deck(),
                None,
            )
            .await?;
        let changes = match result {
            Output::Done(_) => journal.take(),
            Output::Failed(_) => Changes::default(),
        };
        Ok(Outcome {
            result,
            denied,
            changes,
        })
    }

    /// Run one tool as `link`, a link of a chain another runtime holds,
    /// metered in `meters`. The chain's journal starts here, and what this link
    /// changes is handed back as [`Outcome::changes`] like a first call's.
    /// Refused when `link`'s stack is empty.
    pub async fn link(
        &self,
        link: Link,
        tool: &str,
        args: impl Into<Vec<u8>>,
        meters: Arc<Meters>,
    ) -> Result<Outcome> {
        let Link {
            caller,
            key,
            user,
            client,
            depth,
            query,
            deadline,
            stack,
            left,
        } = link;
        if stack.is_empty() {
            return Err(Refused("the link names no service in its stack".to_owned()).into());
        }
        let journal = Arc::new(Journal::default());
        let Ended { result, denied } = self
            .invoke(
                tool,
                args.into(),
                caller,
                key,
                user,
                client,
                depth,
                query,
                true,
                deadline,
                chain::next().into(),
                journal.clone(),
                meters,
                stack,
                left,
                None,
                None,
            )
            .await?;
        let changes = match result {
            Output::Done(_) => journal.take(),
            Output::Failed(_) => Changes::default(),
        };
        Ok(Outcome {
            result,
            denied,
            changes,
        })
    }

    /// Run one tool as link `depth` of chain `chain`, called by `caller`, that
    /// has to be done by `deadline`, under the services in `stack`. `query` is
    /// whether a link above it is a query. What it keeps lands in `journal`,
    /// and a failure takes it back out; what it uses lands in `meters`, failed
    /// or not. `parent` is the invocation that called it on this runtime, whose
    /// chain it shares; without one the chain has `left`, or the tool's budget.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn invoke(
        &self,
        tool: &str,
        args: Vec<u8>,
        caller: Option<Caller>,
        key: Option<Arc<str>>,
        user: Option<User>,
        client: Client,
        depth: u32,
        query: bool,
        run: bool,
        deadline: Instant,
        chain: chain::Id,
        journal: Arc<Journal>,
        meters: Arc<Meters>,
        stack: Arc<[Arc<str>]>,
        left: Option<Share>,
        tape: Option<Deck>,
        parent: Option<&Callsite>,
    ) -> Result<Ended> {
        let (at_ms, began) = ((self.now)(), Instant::now());
        let Some((
            name,
            Tool {
                export,
                query: declared,
                budget,
                ..
            },
        )) = self.tools.get_key_value(tool)
        else {
            bail!("service exports no tool named {tool:?}");
        };
        let allowance = (self.allowed)(&self.name);
        let (declared, budget) = (*declared, self.held_to(budget, allowance));
        let shared = match parent {
            Some(parent) => parent.own.chain.clone(),
            None => Arc::new(Chain::new(
                left.unwrap_or_else(|| budget.into()),
                allowance
                    .filter(|_| left.is_none())
                    .map(|allowed| allowed.most),
            )),
        };
        let mut at = Callsite {
            service: self.name.clone(),
            storage_id: self.storage_id.get().map(|id| Arc::from(id.as_str())),
            tool: name.clone(),
            budget,
            allowance,
            digest: self.digest.as_str().into(),
            deps: self.deps.clone(),
            caller,
            key,
            user,
            client,
            depth,
            stack,
            query: query || declared,
            deadline,
            chain: chain.number,
            record: parent.and_then(|at| at.record).or(chain.record),
            span: parent.map_or(0, |parent| parent.spans.fetch_add(1, Ordering::Relaxed)),
            parent: parent.map(|parent| parent.span),
            spans: parent.map_or_else(
                || Arc::new(AtomicU32::new(1)),
                |parent| parent.spans.clone(),
            ),
            journal: journal.clone(),
            meters,
            own: Arc::new(Own::new(budget.read, budget.written, shared.clone())),
            clock: Arc::new(Clock::new(budget.cpu, shared)),
            #[cfg(feature = "sqlite")]
            database: Arc::default(),
        };
        at.meter(Meter {
            runs: u64::from(run && depth == 1),
            calls: 1,
            ..Meter::default()
        });
        let mut scope = (self.enter)(self, &at).await?;
        let prepared: Result<_> = async {
            let image = if args.len() <= self.manifest.buffer {
                Some(self.image.executable(deadline).await?)
            } else {
                None
            };
            let reserved = Held::new(
                self.running.clone(),
                self.pool.clone(),
                self.reserve.clone(),
                budget.memory,
            )?;
            Ok((image, reserved))
        }
        .await;
        let (image, reserved) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                (self.invoked)(
                    &at,
                    tool,
                    Meter::default(),
                    Ran {
                        at: at_ms,
                        ms: began.elapsed().as_millis() as u64,
                        outcome: host::Outcome::Refused,
                    },
                );
                scope.complete().await?;
                return Err(error);
            }
        };
        let own = scope.own();
        if own {
            at.journal = Arc::new(Journal::default());
        }
        let held = own.then(|| at.journal.clone());
        let mark = journal.mark();
        let site = at.clone();
        let buffer = self.manifest.buffer;
        let invocation = Invocation {
            limited: false,
            held: reserved,
            at,
            now: self.now.clone(),
            issuer: self.issuer.clone(),
            args,
            staged: Vec::new(),
            outcome: None,
            denied: false,
            tape,
            memory: None,
        };
        let ended = match invocation.args.len() > buffer {
            true => Ok(Ended {
                result: Output::Failed("arguments exceeded the input buffer".to_owned()),
                denied: false,
            }),
            false => image
                .as_ref()
                .expect("input fits the buffer")
                .call(export, invocation)
                .await
                .with_context(|| format!("service trapped in {tool}"))
                .and_then(|finished| ended(finished, buffer)),
        };
        self.ran(
            &site,
            tool,
            &ended,
            Ran {
                at: at_ms,
                ms: began.elapsed().as_millis() as u64,
                outcome: match &ended {
                    Ok(ended) => host::Outcome::of(&ended.result, ended.denied),
                    Err(_) => host::Outcome::Failed,
                },
            },
        );
        scope.complete().await?;
        settle(&ended, scope, held, &journal, mark).await?;
        ended
    }

    /// Count a failed invocation at `site` and report what it used itself.
    fn ran(&self, site: &Callsite, tool: &str, ended: &Result<Ended>, ran: Ran) {
        if matches!(
            ended,
            Err(_)
                | Ok(Ended {
                    result: Output::Failed(_),
                    denied: false
                })
        ) {
            site.meter(Meter {
                failed: 1,
                ..Meter::default()
            });
        }
        (self.invoked)(site, tool, site.own.take(), ran);
    }
}

/// Drop every object property set to `null`, at any depth.
fn unset_nulls(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            object.retain(|_, value| !value.is_null());
            object.values_mut().for_each(unset_nulls);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(unset_nulls),
        _ => {}
    }
}

/// Close `scope` over what a done invocation kept on `held`, its own journal
/// when it has one, or take back what it wrote to `journal` past `mark`.
async fn settle(
    ended: &Result<Ended>,
    scope: Box<dyn Scope>,
    held: Option<Arc<Journal>>,
    journal: &Journal,
    mark: Mark,
) -> Result<()> {
    let Ok(Ended {
        result: Output::Done(_),
        ..
    }) = ended
    else {
        journal.revert(mark);
        return Ok(());
    };
    let changes = held.map_or_else(Changes::default, |held| held.take());
    let kept = scope
        .close(changes)
        .await
        .and_then(|left| journal.extend(left));
    if kept.is_err() {
        journal.revert(mark);
    }
    kept
}

/// How a finished invocation ended. A tool that returned without answering
/// wrote nothing, which is an empty result; one that answered more than
/// `buffer` bytes failed.
fn ended(finished: Invocation, buffer: usize) -> Result<Ended> {
    let result = match finished.outcome {
        Some(Err(failure)) => Output::Failed(failure),
        Some(Ok(result)) if result.len() > buffer => {
            Output::Failed("result exceeded the output buffer".to_owned())
        }
        Some(Ok(result)) => {
            Output::Done(String::from_utf8(result).context("service returned invalid UTF-8")?)
        }
        None => Output::Done(String::new()),
    };
    Ok(Ended {
        denied: finished.denied && matches!(result, Output::Failed(_)),
        result,
    })
}

/// Where an invocation sits in a chain that reached it from outside this
/// runtime. `stack` ends with the service being invoked.
#[derive(Clone, Debug)]
pub struct Link {
    pub caller: Option<Caller>,
    pub key: Option<Arc<str>>,
    pub user: Option<User>,
    pub client: Client,
    pub depth: u32,
    pub query: bool,
    pub deadline: Instant,
    pub stack: Arc<[Arc<str>]>,
    /// What the chain has left to use; `None` gives it the tool's budget.
    pub left: Option<Share>,
}

/// How one invocation ended.
#[derive(Debug)]
pub struct Ended {
    pub result: Output,
    /// The service failed the call through `berm.deny`.
    pub denied: bool,
}

/// What one chain answered with, and what it left for the host to commit.
#[derive(Debug)]
pub struct Outcome {
    /// [`Output::Failed`] is the service's own reported failure.
    pub result: Output,
    /// The service refused the call through `berm.deny`; `result` is then
    /// [`Output::Failed`].
    pub denied: bool,
    /// Empty when `result` is [`Output::Failed`].
    pub changes: Changes,
}

/// Guest state for one invocation. Memory is per-invocation.
pub struct Invocation {
    /// The service this invocation is of, and the chain it sits in.
    pub(crate) at: Callsite,
    /// What `berm.now` answers.
    pub(crate) now: Now,
    /// Its service's [`Service::issuer`].
    pub(crate) issuer: Arc<str>,
    pub(crate) args: Vec<u8>,
    /// The last syscall's reply, waiting for the guest to pull it.
    pub(crate) staged: Vec<u8>,
    /// What the tool answered with, once it has. `Err` is the service's own
    /// reported failure.
    pub(crate) outcome: Option<Result<Vec<u8>, String>>,
    /// Set by `berm.deny`.
    pub(crate) denied: bool,
    /// Set once `berm.limit` lowered its budget.
    pub(crate) limited: bool,
    /// Its part of its service's [`Running`].
    pub(crate) held: Held,
    /// The tape it records or answers from; only a chain's first link has one.
    pub(crate) tape: Option<Deck>,
    /// Its instance's linear memory, once instantiated.
    pub(crate) memory: Option<Memory>,
}

/// A syscall's answer when it refused the call and nothing ran.
///
/// Returned in an `Err` — on its own or as the source of a richer one — it
/// reaches the guest with [`abi::REFUSED`] set. Anything else is the other
/// kind of failure: whatever the syscall reached did run, and said no.
#[derive(Debug)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl error::Error for Refused {}
