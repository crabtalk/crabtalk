//! What a service says it is, and what the local host's control API speaks.
//!
//! Links no compiler: a client reads an image and talks to the API with this
//! crate alone.

use crate::logo::Logo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use compat::{Break, Surface};
pub use credential::{Credential, CredentialSecret, OAuth, OAuthProvider};
pub use http::{Http, Reach};
#[cfg(feature = "image")]
pub use image::Image;
pub use manifest::{
    Database, Deps, EventSpec, Kit, Manifest, Migration, Sequence, ServiceRecord, ToolRecord,
    UnknownPart, UnspokenAbi,
};

pub mod address;
mod compat;
pub mod credential;
pub mod digest;
pub mod events;
pub mod host;
mod http;
#[cfg(feature = "image")]
mod image;
pub mod logo;
mod manifest;
#[cfg(feature = "toml")]
pub mod project;
pub mod reference;
pub mod remix;
pub mod schedule;
pub mod schema;
pub mod skill;
#[cfg(feature = "rusqlite")]
mod sql;
pub mod storage;
pub mod text;
pub mod ui;
pub mod webhook;

/// The default argument and result buffer size in bytes.
pub const DEFAULT_BUFFER: usize = 1024 * 1024;

/// One log a service emitted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Logged {
    /// Its position in the service's logs, counting from 1.
    pub seq: u64,
    /// The call it was emitted in, as the host's call log numbers it. `None`
    /// for a log emitted in a call into the service from another host.
    pub call: Option<u64>,
    /// When it was emitted, in epoch milliseconds.
    pub at: u64,
    pub topics: Vec<String>,
    pub data: String,
}

/// A deployed service as its callers see it: the IDL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Service {
    pub name: String,
    /// The crate's version when it was built.
    #[serde(default)]
    pub version: String,
    /// The crate's `description`, `homepage` and `repository` from its
    /// `Cargo.toml`.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub repository: String,
    /// The Markdown file `readme` names in its `crab.toml`.
    #[serde(default)]
    pub readme: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Logo>,
    /// The skills it carries, by name; each file's bytes are its host's to
    /// serve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<skill::Skill>,
    /// The static HTML MCP App UIs it carries; each file's bytes are its
    /// host's to serve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ui: Vec<ui::Entry>,
    /// sha256 of the image.
    pub digest: String,
    /// Its public tools.
    pub tools: Vec<ToolSpec>,
    /// Each var's value its image declares, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

/// What a README writes for the address of the deployment serving it, as
/// `crab call {{service}} search`.
pub const ADDRESS: &str = "{{service}}";

impl Service {
    /// Its README with each [`ADDRESS`] written as `address`.
    pub fn addressed(&mut self, address: &str) {
        self.readme = self.readme.replace(ADDRESS, address);
    }
}

/// How a deployed service runs, for its owners: what [`Service`] leaves out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Runtime {
    /// Its tools that are not public.
    pub tools: Vec<ToolSpec>,
    #[serde(deserialize_with = "Deps::deserialize")]
    pub deps: Deps,
    pub events: Vec<EventSpec>,
    /// The `berm-lang` version its image was built with.
    #[serde(default)]
    pub lang: String,
    /// The host calls its image imports.
    #[serde(default)]
    pub imports: Vec<String>,
    /// The part of `deps` this host answers to nothing for.
    #[serde(
        default,
        deserialize_with = "Deps::deserialize",
        skip_serializing_if = "Deps::is_empty"
    )]
    pub unresolved: Deps,
    /// The project it was last deployed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// A deploy's answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployed {
    pub service: Service,
    /// How it broke callers of the service it replaced, as
    /// [`Manifest::breaks`] words it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breaks: Vec<String>,
    /// The migrations it applied, a kit's as `{kit}/{name}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<String>,
    /// The service's web page, on Cloud; none on the local host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// A deployed service as anyone it is visible to sees it: its IDL and what it
/// served.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listing {
    pub service: Service,
    pub served: host::Served,
    /// Stopped by its owners, or deployed stopped: it takes no calls and fires
    /// no wakes.
    #[serde(default)]
    pub stopped: bool,
    /// The project it was last deployed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The registry reference it runs, which another account can deploy as
    /// its own; none for an uploaded image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// What a service's owner set for calling it, as the host answering holds it.
/// Changes live, from the next call.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Terms {
    /// Each public tool's, by name.
    pub tools: BTreeMap<String, ToolTerms>,
    /// Milliseconds a chain of calls runs before the host stops it.
    pub deadline: u64,
}

/// What one call of a tool is held to.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTerms {
    pub budget: Budget,
}

/// One var of a service's `[vars]`, as its owners read it.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub name: String,
    /// The value its image declares.
    pub declared: String,
    /// A remix's value in place of `declared`.
    pub value: Option<String>,
}

/// The most one invocation may use: CPU time in microseconds, rows read and
/// rows written, each with the calls it makes, and bytes of its own linear
/// memory.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub cpu: u64,
    pub read: u64,
    pub written: u64,
    /// Held from the invocation's start to its return, and reserved from the
    /// host's memory for that long.
    pub memory: u64,
}

impl Budget {
    /// The budget of a tool that declares none.
    pub const DEFAULT: Self = Self {
        cpu: 100_000,
        read: 1_000_000,
        written: 10_000,
        memory: 8 << 20,
    };

    pub fn maximum(&self, deadline_ms: u64) -> Meter {
        Meter {
            runs: 1,
            calls: 1,
            cpu: self.cpu,
            read: self.read,
            written: self.written,
            memory: self.memory,
            held: (self.memory >> 20) * deadline_ms * 1000,
            ..Meter::default()
        }
    }

    /// Each key held to at most `most`'s.
    pub fn under(&self, most: &Self) -> Self {
        Self {
            cpu: self.cpu.min(most.cpu),
            read: self.read.min(most.read),
            written: self.written.min(most.written),
            memory: self.memory.min(most.memory),
        }
    }

    pub fn past(&self, most: &Self) -> Option<&'static str> {
        [
            ("cpu", self.cpu, most.cpu),
            ("read", self.read, most.read),
            ("written", self.written, most.written),
            ("memory", self.memory, most.memory),
        ]
        .into_iter()
        .find_map(|(key, value, most)| (value > most).then_some(key))
    }
}

/// A tool's declared budget: CPU time in microseconds, rows read,
/// rows written, and memory in MiB. A key left out takes the host's.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
}

impl Limits {
    /// Memory is measured in bytes and returned in MiB. Host ceilings are not applied.
    pub fn for_usage(
        cpu: Option<u64>,
        read: Option<u64>,
        written: Option<u64>,
        memory: u64,
    ) -> Self {
        let fit = |value: u64| value.saturating_add(value.div_ceil(2)).max(1);
        Self {
            cpu: cpu.map(fit),
            read: read.map(fit),
            written: written.map(fit),
            memory: Some(((u128::from(memory) * 3).div_ceil(2 << 20) as u64).max(1)),
        }
    }

    /// `budget` with each key this sets in its place.
    pub fn over(&self, budget: Budget) -> Budget {
        Budget {
            cpu: self.cpu.unwrap_or(budget.cpu),
            read: self.read.unwrap_or(budget.read),
            written: self.written.unwrap_or(budget.written),
            memory: self
                .memory
                .map_or(budget.memory, |mib| mib.saturating_mul(1 << 20)),
        }
    }

    /// Each key it sets, by name, memory in MiB.
    pub fn keys(&self) -> impl Iterator<Item = (&'static str, u64)> {
        [
            ("cpu", self.cpu),
            ("read", self.read),
            ("written", self.written),
            ("memory", self.memory),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
    }
}

impl std::fmt::Display for Limits {
    /// As `crab.toml` writes it: `{ cpu = 5000, written = 100 }`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<String> = self
            .keys()
            .map(|(key, value)| format!("{key} = {value}"))
            .collect();
        write!(f, "{{ {} }}", keys.join(", "))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<String>,
    pub name: String,
    pub description: String,
    /// JSON Schema for the tool's arguments, as the model receives it.
    pub parameters: serde_json::Value,
    /// JSON Schema for the tool's result. `None` declares no shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns: Option<serde_json::Value>,
    /// Read-only: a call to it, and every call it makes, is refused
    /// `berm.set`, `berm.emit` and `berm.call.after`, so it commits nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub query: bool,
    /// Reusing an unchanged key and payload cannot repeat effects within this window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_ms: Option<u64>,
    /// Named durable event history exposed by this read-only tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<String>,
    /// Produces a service-defined review for the host request flow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub request: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
    /// Callable by every account and other services. A tool that is not is
    /// private: the account running the service calls it, its members included.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    /// Callable from outside with no sign-in. A public tool that is not is
    /// refused such a call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anonymous: bool,
    /// Its short display name, at most [`ToolSpec::TITLE`] characters on one
    /// line: MCP's tool `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The catalog job it does, such as `company.enrich`: a listed platform,
    /// `.`, then the owner's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// The compiled overrides for one call's budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Limits>,
    /// Called by its host on the manifest's schedule. A cron tool is not public.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cron: bool,
    /// Called with a body verified using this tool's signature scheme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<webhook::Scheme>,
    /// Takes the events of the WebSocket connections opened on it, and no
    /// calls.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub socket: bool,
    /// The MCP App page its calls open, by the name of the page its image
    /// carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<String>,
}

impl ToolSpec {
    /// The most characters a title holds.
    pub const TITLE: usize = 60;
    pub const MIN_PRICE: u64 = 100;
    pub const PROMPTS: usize = 3;
    pub const PROMPT_CHARS: usize = 120;

    pub fn check_title(title: &str) -> anyhow::Result<()> {
        anyhow::ensure!(!title.trim().is_empty(), "a title needs an action");
        anyhow::ensure!(
            title.chars().count() <= Self::TITLE && !title.contains(['\n', '\r']),
            "a title is one line of at most {} characters",
            Self::TITLE
        );
        anyhow::ensure!(!title.ends_with('.'), "a title does not end in a period");
        Ok(())
    }

    /// What a call's arguments are checked against: the `parameters` of a
    /// tool callers reach whose schema declares `properties`.
    #[cfg(feature = "jsonschema")]
    pub fn validator(&self) -> Option<anyhow::Result<schema::Validator>> {
        (!self.hosted() && self.parameters.get("properties").is_some())
            .then(|| schema::Validator::try_from(&self.parameters))
    }

    pub fn check_declaration(&self) -> anyhow::Result<()> {
        let tool = self;
        if tool.webhook.is_some() {
            anyhow::ensure!(
                Self::signing_secret(&tool.name).len() <= 64,
                "webhook tool {} has a signing secret name past 64 characters",
                tool.name
            );
        }
        anyhow::ensure!(
            tool.prompts.len() <= Self::PROMPTS,
            "a tool has at most {} prompts",
            Self::PROMPTS
        );
        for prompt in &tool.prompts {
            anyhow::ensure!(!prompt.trim().is_empty(), "a prompt cannot be empty");
            anyhow::ensure!(
                prompt.chars().count() <= Self::PROMPT_CHARS,
                "a prompt has at most {} characters",
                Self::PROMPT_CHARS
            );
        }
        if let Some(title) = &tool.title {
            ToolSpec::check_title(title)?;
        }
        if let Some(price) = tool.price {
            anyhow::ensure!(
                tool.public && price >= ToolSpec::MIN_PRICE,
                "a priced tool must be public and have a price of at least 100 USD micros"
            );
        }
        if let Some(budget) = tool.budget {
            anyhow::ensure!(
                budget.keys().all(|(_, value)| value > 0),
                "tool budgets must be positive"
            );
        }
        anyhow::ensure!(
            tool.idempotency_ms != Some(0),
            "idempotency must be at least one millisecond"
        );
        anyhow::ensure!(
            tool.public || tool.catalog.is_none(),
            "a private tool has no catalog job"
        );
        if let Some(page) = &tool.ui {
            ui::check_name(page)?;
            anyhow::ensure!(
                !tool.socket && !tool.hosted(),
                "tool {} names ui {page:?} and must take calls",
                tool.name
            );
        }
        Ok(())
    }

    /// Whether an MCP host may open its page with no conversation behind it:
    /// a query naming a `ui` that requires no argument.
    pub fn entrypoint(&self) -> bool {
        self.ui.is_some()
            && self.query
            && self.parameters["required"]
                .as_array()
                .is_none_or(Vec::is_empty)
    }

    /// Who may call it, as `access` in its declaration says it.
    pub fn access(&self) -> Access {
        match (self.public, self.anonymous) {
            (false, _) => Access::Private,
            (true, true) => Access::Anonymous,
            (true, false) => Access::Public,
        }
    }

    pub fn hosted(&self) -> bool {
        self.cron || self.webhook.is_some()
    }

    pub fn visible_to(&self, standing: Access) -> bool {
        self.public || (standing == Access::Private && !self.hosted())
    }

    /// Whether a caller of `standing` may call it. A socket tool takes no
    /// calls.
    pub fn callable_by(&self, standing: Access) -> bool {
        !self.socket && !self.hosted() && self.access() >= standing
    }

    pub fn set_access(&mut self, access: Access) {
        self.public = access != Access::Private;
        self.anonymous = access == Access::Anonymous;
    }
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
/// Which callers the compiled tool declaration permits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    #[serde(alias = "internal")]
    Private,
    /// Every caller an account stands behind: a session, a key, an app, or
    /// another service.
    Public,
    /// Every caller, and a call from outside with no sign-in.
    Anonymous,
}

/// `private`, `public` or `anonymous`, as `#[tool]` spells it.
impl std::fmt::Display for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Private => "private",
            Self::Public => "public",
            Self::Anonymous => "anonymous",
        })
    }
}

/// What running a tool produced.
///
/// [`Self::Failed`] is the service's own report, and it arrives with the same
/// `200` a result does: the call was fine and the tool said no. A refusal — no
/// such service, no such tool, a trap — is a [`Failed`] with a status to match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    Done(String),
    Failed(String),
}

impl From<Result<String, String>> for Output {
    fn from(outcome: Result<String, String>) -> Self {
        match outcome {
            Ok(result) => Self::Done(result),
            Err(failure) => Self::Failed(failure),
        }
    }
}

impl From<Output> for Result<String, String> {
    fn from(output: Output) -> Self {
        match output {
            Output::Done(result) => Ok(result),
            Output::Failed(failure) => Err(failure),
        }
    }
}

/// The most bytes one log may hold, its data and topics together.
pub const MAX_LOG: usize = 4096;

/// What a call used of one service: its runs, the chains it was the first link
/// of; its invocations, the CPU time they spent in microseconds, their SQL
/// included and nested calls excluded, the largest linear memory one
/// reached, in bytes, their budgets of memory held over their wall-clock time
/// in MiB-microseconds, the rows they read and wrote, the part of the CPU time
/// their SQL statements spent, in microseconds, the bytes they logged, and the
/// bytes they sent off the host.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meter {
    #[serde(default)]
    pub runs: u64,
    pub calls: u64,
    pub cpu: u64,
    pub memory: u64,
    #[serde(default)]
    pub held: u64,
    pub read: u64,
    pub written: u64,
    #[serde(default)]
    pub sql_cpu: u64,
    /// Request and response bytes through hosted rotating egress.
    #[serde(default)]
    pub proxied: u64,
    #[serde(default)]
    pub logged: u64,
    #[serde(default)]
    pub failed: u64,
    #[serde(default)]
    pub sent: u64,
}

impl std::ops::AddAssign for Meter {
    /// Sums every count but `memory`, which keeps the larger.
    fn add_assign(&mut self, other: Meter) {
        self.runs += other.runs;
        self.calls += other.calls;
        self.cpu += other.cpu;
        self.memory = self.memory.max(other.memory);
        self.held += other.held;
        self.read += other.read;
        self.written += other.written;
        self.sql_cpu += other.sql_cpu;
        self.proxied += other.proxied;
        self.logged += other.logged;
        self.failed += other.failed;
        self.sent += other.sent;
    }
}

/// What the control API returns instead of a resource when it refuses one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failed {
    pub error: String,
    /// The error code explaining it, as `E0013`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<String>,
}
