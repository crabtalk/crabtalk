//! What a host's daemons and peers send it, and what it answers with.

use crate::{Access, Budget, Logged, Meter, Output};
use http::{HeaderName, HeaderValue, Response, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    error::Error as StdError,
    fmt::{self, Display, Error as FmtError, Formatter, Result as FmtResult},
    net::IpAddr,
    str::FromStr,
};

pub const EXPORT: &str = "/export";
pub const SQLITE: &str = "application/vnd.sqlite3";

/// Header carrying a tool call's [`Meter`], summed over every
/// service the call reached, as JSON.
pub const METER: &str = "berm-meter";
/// Header on a refused call: whether its tool had begun to run.
pub const LAUNCHED: &str = "berm-launched";
/// Header on a refused call between hosts: what it used of [`Link::left`], as
/// a JSON [`Share`].
pub const SPENT: &str = "berm-spent";

/// Header on the answer of an event tool's call: the data it read on this
/// host, as JSON [`Watch`]es.
pub const READS: &str = "berm-reads";

/// Explanation for a runtime secret binding or account refusal.
pub const SECRET_ACCESS: &str = "E0089";
/// Explanation for a runtime secret at a host the service may not send it to.
pub const SECRET_GRANT: &str = "E0050";
/// Explanation for a refused outbound HTTP destination.
pub const HTTP_DESTINATION: &str = "E0091";

/// The node cannot admit a call until it has capacity again.
#[derive(Clone, Copy, Debug)]
pub enum Busy {
    Memory,
    /// The memory the caller's group of scopes shares is taken.
    Shared,
    Calls,
}

impl Busy {
    pub const EXPLANATION: &str = "E0098";
    pub const SHARED: &str = "E0127";

    pub fn explain(self) -> &'static str {
        match self {
            Self::Shared => Self::SHARED,
            Self::Memory | Self::Calls => Self::EXPLANATION,
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Memory => "the host holds as much memory as it may; retry",
            Self::Shared => "the memory these services share is taken; retry",
            Self::Calls => "every call slot is taken; retry",
        }
    }
}

impl From<Busy> for Failure {
    fn from(busy: Busy) -> Self {
        Self {
            status: 503,
            headers: BTreeMap::new(),
            body: serde_json::json!({"error":busy.message(), "explain":busy.explain()}),
        }
    }
}

/// Response header set to `1` when a tool refused the call.
pub const DENIED: &str = "berm-denied";

/// Header carrying the [`Caller`] a call to the local host is made as, as
/// JSON. The local host verifies none of it.
pub const CALLER: &str = "x-berm-caller";

/// Bytes a service's database may hold when its deploy sets none.
pub const DATABASE_SIZE: u64 = 1 << 30;

/// The fewest bytes a deploy may let a service's database hold.
pub const MIN_DATABASE_SIZE: u64 = 64 << 10;

/// The most bytes a deploy may let a service's database hold.
pub const MAX_DATABASE_SIZE: u64 = 10 << 30;

/// Who called from outside, as the daemon hands them to the host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Caller {
    /// The account billed for the call, when it differs from `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The account calling, or for an app's call, the account owning the app.
    pub id: String,
    /// The authenticated API key ID; never its token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The app a browser called through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// The end user the call is made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<User>,
    /// For an app's call, the client's IP address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// For an app's call, the client's user agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// A member of the org owning the service called, as the daemon vouched.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub member: bool,
}

impl Caller {
    pub fn account(&self) -> &str {
        self.account.as_deref().unwrap_or(&self.id)
    }

    pub fn client_ip(&self) -> Option<IpAddr> {
        self.client.as_deref()?.parse().ok()
    }

    pub fn owns(&self, scope: &str) -> bool {
        scope.is_empty()
            || match self.app {
                Some(_) => self.id == scope,
                None => self.account() == scope || self.member,
            }
    }

    pub fn standing(caller: Option<&Self>, scope: &str) -> Access {
        match caller {
            None => Access::Anonymous,
            Some(caller) if caller.app.is_none() && caller.owns(scope) => Access::Private,
            Some(_) => Access::Public,
        }
    }

    /// Whether it names one party: an account, or an app's verified end user.
    /// An app's call with no user is every visitor of its site.
    pub fn identified(&self) -> bool {
        self.app.is_none() || self.user.is_some()
    }
}

/// `service` as its owner and its name; a local host's service has no owner.
pub fn split(service: &str) -> (&str, &str) {
    service.rsplit_once('/').unwrap_or(("", service))
}

/// An end user, as an app's identity provider named them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct User {
    pub issuer: String,
    pub subject: String,
}

/// A deploy: the image `digest` names, published as `reference`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deploy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_id: Option<String>,
    pub reference: String,
    pub digest: String,
    /// Deploy even when it breaks what callers used.
    #[serde(default)]
    pub force: bool,
    /// Bytes the service's database may hold, from [`MIN_DATABASE_SIZE`] to
    /// [`MAX_DATABASE_SIZE`].
    #[serde(default = "database_size")]
    pub size: u64,
    /// Install it stopped, to serve once started.
    #[serde(default)]
    pub stopped: bool,
    /// Check required secrets here; Fleet checks its own secret store.
    #[serde(default)]
    pub check_secrets: bool,
    /// The project it is deployed in: the workspace it came from. `None`
    /// keeps the project it was in. Refused, unless `force`, when the service
    /// is in another project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Service caller addresses excluded from compatibility checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exempt: Vec<String>,
    /// A remix's value for each var it sets, in place of its image's, as
    /// [`Deps::settable`](crate::Deps::settable) holds it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    /// A remix's text in place of its image's; absent, the image's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<crate::remix::Text>,
    /// A remix's cron expression for each cron tool it reschedules, in place of
    /// its image's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub schedules: BTreeMap<String, String>,
    /// A retained image deployed again: its ABI version may be any from
    /// [`MIN_ABI_VERSION`](berm_abi::MIN_ABI_VERSION) to
    /// [`ABI_VERSION`](berm_abi::ABI_VERSION).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rollback: bool,
}

/// The days back a deploy's breaks check counts what callers used.
pub const USED_DAYS: i32 = 30;

/// What a deploy would do, checked without installing it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checked {
    /// The version it would go live on.
    pub version: String,
    /// The migrations it would apply, a kit's as `{kit}/{name}`; none for a
    /// service with no database yet.
    #[serde(default)]
    pub migrations: Vec<String>,
    /// How it breaks what callers of the running version used in the last
    /// [`USED_DAYS`] days, the callers `exempt` names left out.
    pub breaks: Vec<Broken>,
    /// The secrets it names, its kits' included.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Required secret names, including those in no credential.
    #[serde(default)]
    pub required: Vec<String>,
}

/// A break of what callers used, and who used it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Broken {
    /// The break, as [`Break`](crate::Break) words it.
    pub broken: String,
    pub by: Vec<LastUse>,
}

/// A caller of a broken tool or event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastUse {
    pub source: Source,
    /// A service by its name, the rest as the host names them.
    pub caller: String,
    /// The UTC day of its last call, `YYYY-MM-DD`.
    pub last: String,
}

/// A deploy refused for what it breaks: the message the refusal carries.
pub struct Breaking<'a>(pub &'a [Broken]);

impl fmt::Display for Breaking<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "this deploy breaks what callers used in the last {USED_DAYS} days: "
        )?;
        for (i, broken) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" / ")?;
            }
            write!(f, "{} (used by ", broken.broken)?;
            for (j, by) in broken.by.iter().enumerate() {
                if j > 0 {
                    f.write_str("; ")?;
                }
                write!(f, "{} {}, last {}", by.source, by.caller, by.last)?;
            }
            f.write_str(")")?;
        }
        f.write_str(". Deploy with `force` to override")
    }
}

impl Broken {
    /// `breaks` without the calls of the services `exempt` names, and without
    /// a break no caller is left using.
    pub fn exempted(breaks: Vec<Self>, exempt: &[String]) -> Vec<Self> {
        breaks
            .into_iter()
            .filter_map(|mut broken| {
                broken
                    .by
                    .retain(|by| !(by.source == Source::Service && exempt.contains(&by.caller)));
                (!broken.by.is_empty()).then_some(broken)
            })
            .collect()
    }
}

/// Deployment checks for services switched together, in name order.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub order: Vec<String>,
    pub breaks: BTreeMap<String, Vec<Broken>>,
}

impl Plan {
    pub fn new(checked: &BTreeMap<String, Checked>) -> Self {
        Self {
            order: checked.keys().cloned().collect(),
            breaks: checked
                .iter()
                .map(|(name, check)| (name.clone(), check.breaks.clone()))
                .collect(),
        }
    }
}

/// A set refused for what each of `refused`, by name, was refused for: the
/// message the refusal carries.
pub struct SetRefused<'a>(pub &'a BTreeMap<String, String>);

impl fmt::Display for SetRefused<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the set is refused, and nothing in it switched: ")?;
        for (i, (name, reason)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" | ")?;
            }
            write!(f, "{name}: {reason}")?;
        }
        Ok(())
    }
}

/// A set whose service `name` failed to switch for `reason`, the services
/// switched before it put back: the message the failure carries.
pub struct SetFailed<'a> {
    pub name: &'a str,
    pub reason: &'a str,
}

impl fmt::Display for SetFailed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failed to switch, and the set was put back on what it ran: {}",
            self.name, self.reason
        )
    }
}

/// [`DATABASE_SIZE`], for `#[serde(default = "...")]`.
pub fn database_size() -> u64 {
    DATABASE_SIZE
}

/// A change to one of a service's tools.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolUpdate {
    /// When a deprecated tool stops being served, in epoch seconds; `null`
    /// clears it.
    pub sunset: Option<i64>,
}

/// Where a service this host does not run lives: the peer it runs on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Route {
    pub service: String,
    pub peer: String,
}

/// A call from a service on one host to a service on another, as the link of
/// the chain it runs as.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    /// The authenticated outside account, if this chain has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scheduled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<String>,
    /// What the called service is told called it: a service's name, or
    /// nothing for a wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    /// The key of the service the call is counted against.
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<User>,
    /// The outside client's per-day key, as the chain's first host supplied it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_ip: Option<IpAddr>,
    pub depth: u32,
    pub query: bool,
    /// Milliseconds left before the chain's deadline.
    pub timeout: u64,
    /// The services the call sits under, outermost first, the called one last.
    pub stack: Vec<String>,
    /// What the chain has left to use. `None` for a chain's first call, which
    /// has its tool's budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Share>,
}

/// CPU microseconds, rows read and rows written of the budget a chain shares.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub cpu: u64,
    pub read: u64,
    pub written: u64,
}

impl Share {
    /// Each held to at most `most`'s.
    pub fn under(self, most: Self) -> Self {
        Self {
            cpu: self.cpu.min(most.cpu),
            read: self.read.min(most.read),
            written: self.written.min(most.written),
        }
    }

    /// What it is past `within`.
    pub fn past(self, within: Self) -> Self {
        Self {
            cpu: self.cpu.saturating_sub(within.cpu),
            read: self.read.saturating_sub(within.read),
            written: self.written.saturating_sub(within.written),
        }
    }
}

/// What one call to an account's services may use, together with the calls
/// inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    /// The budget of a tool for each of these it declares none of.
    pub included: Share,
    /// The most a call uses, whatever its tool declares.
    pub most: Share,
}

impl From<Meter> for Share {
    fn from(used: Meter) -> Self {
        Self {
            cpu: used.cpu,
            read: used.read,
            written: used.written,
        }
    }
}

impl From<Budget> for Share {
    fn from(budget: Budget) -> Self {
        Self {
            cpu: budget.cpu,
            read: budget.read,
            written: budget.written,
        }
    }
}

/// How a call between hosts ended, when the called service ran.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched: Option<bool>,
    pub result: Output,
    /// The service refused the call, through `berm.deny`.
    pub denied: bool,
    /// What the call used, by each service it reached and the tool of it
    /// that ran.
    #[serde(default)]
    pub meters: BTreeMap<String, BTreeMap<String, Meter>>,
    /// What the call used of [`Link::left`].
    #[serde(default)]
    pub spent: Share,
}

/// What was used. Variants are in the order SQLite sorts their names.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Event,
    Tool,
}

/// Who used it.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A calling deployment, identified by its address.
    Service,
    Account,
    /// An app a browser called through.
    App,
    /// A call from outside without a caller.
    Anonymous,
    /// A Stripe event its daemon took for the service.
    Stripe,
    /// A webhook its daemon verified for the service.
    Webhook,
}

/// How a use ended.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Done,
    /// The host answered that nothing changed since the caller's `ETag`,
    /// without running the tool.
    Unchanged,
    Failed,
    /// The tool refused the call: its caller, or what it asked.
    Denied,
    /// The host refused it before the tool ran.
    Refused,
}

impl Outcome {
    /// How a call that ran ended: `denied` is whether the tool refused the
    /// call.
    pub fn of(result: &Output, denied: bool) -> Self {
        match (result, denied) {
            (Output::Done(_), _) => Self::Done,
            (Output::Failed(_), true) => Self::Denied,
            (Output::Failed(_), false) => Self::Failed,
        }
    }

    /// Whether the caller got what it asked for.
    pub fn answered(self) -> bool {
        matches!(self, Self::Done | Self::Unchanged)
    }
}

crate::text_enum!(Kind, Source, Outcome);

/// Uses of a service counted on another host, for the host it runs on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Used {
    pub service: String,
    pub kind: Kind,
    pub item: String,
    pub source: Source,
    pub caller: String,
    pub outcome: Outcome,
    pub day: i32,
    pub calls: i64,
    pub last: i64,
}

/// A service's runs, as anyone it is visible to sees them: the [`Metered`]
/// counts that say how it ran, and nothing it cost.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Served {
    /// Each of the last 30 days with any, oldest first.
    pub days: Vec<ServedDay>,
    /// Runs since the service was first deployed.
    pub runs: u64,
}

/// One day of [`Served`], counted as [`Metered`] counts it.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServedDay {
    /// Days since the Unix epoch.
    pub day: i32,
    pub runs: u64,
    pub calls: u64,
    pub failed: u64,
}

/// One caller of one of a service's tools or events over the last 30 days.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub kind: Kind,
    pub item: String,
    pub source: Source,
    /// The service's deployment address, or the account or app.
    pub caller: String,
    pub outcome: Outcome,
    pub calls: i64,
    /// The last call, in epoch seconds.
    pub last: i64,
    /// For a tool, whether the deployed version makes it public.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public: Option<bool>,
}

/// `?topic=&call=&after=&limit=` on a service's logs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    /// Only logs carrying this topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Only logs emitted in this call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<i64>,
    /// Only logs after this sequence number.
    #[serde(default)]
    pub after: i64,
    #[serde(default = "limit")]
    pub limit: i64,
}

fn limit() -> i64 {
    100
}

impl Page {
    /// The `Link` header naming the logs after `seq` as `next`.
    pub fn next(&self, seq: i64) -> String {
        rel(
            serde_urlencoded::to_string(Page {
                after: seq,
                ..self.clone()
            }),
            "next",
        )
    }
}

/// `?service=&project=&tool=&event=&q=&outcome=&since=&until=&before=&limit=`
/// on a service's calls, or a scope's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallPage {
    /// Only calls of this service, on a scope's calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// Only calls of the services deployed in this project, on a scope's
    /// calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Only calls of this tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Only calls that emitted a log carrying this topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// Only calls that emitted a log whose data or a topic holds this text,
    /// its ASCII letters in either case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    /// Only calls that ended so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// Only calls begun at or after this, in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// Only calls begun before this, in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// Only calls numbered below this id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    #[serde(default = "limit")]
    pub limit: i64,
}

impl CallPage {
    /// The `Link` header naming the calls below `id` as `next`.
    pub fn next(&self, id: u64) -> String {
        rel(
            serde_urlencoded::to_string(CallPage {
                before: Some(id),
                ..self.clone()
            }),
            "next",
        )
    }
}

/// One `Link` entry: a reference relative to the request, with `query`.
fn rel(query: Result<String, serde_urlencoded::ser::Error>, name: &str) -> String {
    format!("<?{}>; rel=\"{name}\"", query.unwrap_or_default())
}

/// A service's cron tools.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Crons {
    pub crons: Vec<CronJob>,
    /// Its scope is held: none runs until it is let go.
    pub held: bool,
}

/// A cron tool: one its manifest marks `#[tool(cron)]`.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronJob {
    pub tool: String,
    /// Its expression, in UTC; `None` while it has none and is not called.
    pub cron: Option<String>,
    /// The expression its image's `[schedules]` sets; `cron` differs while
    /// its owners set another.
    #[serde(default)]
    pub default: Option<String>,
    /// When it next runs, in epoch milliseconds; `None` while it has no
    /// expression.
    pub due: Option<u64>,
    /// Times it failed in a row.
    pub failures: u64,
    /// Its last run, in the last 30 days.
    pub last: Option<Call>,
}

impl CronJob {
    /// The explanation of a run asked for while the tool is running.
    pub const RUNNING: &'static str = "E0116";
}

/// The wakes armed to call a service's tools that have not run.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wakes {
    /// Soonest first.
    pub wakes: Vec<Wake>,
    /// Its scope is held: none runs until it is let go.
    pub held: bool,
}

/// A service's data an event subscription reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Watch {
    /// The service, as its host names it.
    pub service: String,
    /// The account whose caller storage it is; `None` is the service's own data.
    #[serde(default)]
    pub whose: Option<String>,
}

/// A wake armed with `berm.call.after`.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Wake {
    /// The tool it calls.
    pub tool: String,
    /// The arguments it calls the tool with, as JSON text.
    pub args: String,
    /// When it fires, in epoch milliseconds.
    pub due: u64,
    /// The service that armed it, by its name.
    pub by: String,
    /// Times it failed in a row since it was last armed.
    pub failures: u64,
    /// The last time a wake armed by the same service ran this tool, in the
    /// last 30 days.
    pub last: Option<Call>,
}

/// One run of a service: a call from outside or a wake.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Call {
    /// Its position among the service's calls; newer calls have larger ids.
    pub id: u64,
    /// When it began, in epoch milliseconds.
    pub at: u64,
    pub tool: String,
    pub source: Source,
    /// As [`Usage::caller`] names it.
    pub caller: String,
    pub outcome: Outcome,
    /// How long it ran, in milliseconds.
    pub ms: u64,
    /// What it used, summed over every service it reached. `None` for a call
    /// the host refused.
    pub meter: Option<Meter>,
    /// How many logs it emitted.
    pub logs: u64,
    /// What a call that failed, was denied or was refused was told, or the
    /// host's own failure, cut at [`REASON_MAX`] characters. `None` for a call
    /// that worked, or one recorded before hosts kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The most characters of a call's reason a host keeps.
pub const REASON_MAX: usize = 1000;

/// One nested invocation on the host the run ran on.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NestedCall {
    /// Its number in the run, in the order the run's calls began; the run's
    /// first call is 0.
    pub id: u32,
    /// The number of the call that made it.
    pub parent: u32,
    /// The service's deployment address.
    pub service: String,
    pub tool: String,
    /// When it began, in epoch milliseconds.
    pub at: u64,
    pub ms: u64,
    pub outcome: Outcome,
    /// CPU microseconds it spent itself, the calls it made excluded.
    pub cpu: u64,
    pub read: u64,
    pub written: u64,
}

/// What a page of calls matches, counted: by time and by what it can be
/// narrowed to.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CallStats {
    /// Each bucket's length, in milliseconds.
    pub bucket: u64,
    /// Each bucket with a call, oldest first.
    pub buckets: Vec<Bucket>,
    /// The calls of each tool, every filter but `tool` applied.
    pub tools: BTreeMap<String, u64>,
    /// The calls that ended each way, every filter but `outcome` applied.
    pub outcomes: BTreeMap<Outcome, u64>,
    /// The calls of each service, every filter but `service` applied; empty
    /// for one service's calls.
    pub services: BTreeMap<String, u64>,
}

/// The calls begun in one bucket of time, by how they ended.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bucket {
    /// Its start, in epoch milliseconds.
    pub at: u64,
    pub outcomes: BTreeMap<Outcome, u64>,
}

impl CallStats {
    /// The bucket length, in milliseconds, that cuts `since..until` into at
    /// most 60: a minute, 5 or 15 minutes, an hour, 3 or 6 hours, or a day.
    pub fn bucket(since: u64, until: u64) -> u64 {
        const STEPS: [u64; 7] = [
            60_000, 300_000, 900_000, 3_600_000, 10_800_000, 21_600_000, 86_400_000,
        ];
        let span = until.saturating_sub(since);
        STEPS
            .into_iter()
            .find(|step| span / step <= 60)
            .unwrap_or(86_400_000)
    }

    /// Add `other`, read over the same range and buckets.
    pub fn merge(&mut self, other: CallStats) {
        self.bucket = other.bucket;
        for bucket in other.buckets {
            match self.buckets.iter_mut().find(|mine| mine.at == bucket.at) {
                Some(mine) => {
                    for (outcome, calls) in bucket.outcomes {
                        *mine.outcomes.entry(outcome).or_default() += calls;
                    }
                }
                None => self.buckets.push(bucket),
            }
        }
        self.buckets.sort_by_key(|bucket| bucket.at);
        for (tool, calls) in other.tools {
            *self.tools.entry(tool).or_default() += calls;
        }
        for (outcome, calls) in other.outcomes {
            *self.outcomes.entry(outcome).or_default() += calls;
        }
        for (service, calls) in other.services {
            *self.services.entry(service).or_default() += calls;
        }
    }
}

/// One run of one of a scope's services.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceCall {
    /// The service's name in its scope.
    pub service: String,
    #[serde(flatten)]
    pub call: Call,
}

/// What a host is asked for of its written calls and logs: those past the
/// cursors its fleet stored, which the host deletes before it answers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecordsPage {
    /// The last call id stored; `0` before any.
    #[serde(default)]
    pub calls: u64,
    /// The last [`RecordedLog::id`] stored; `0` before any.
    #[serde(default)]
    pub logs: u64,
    /// At most this many of each.
    pub limit: u32,
    /// Include replay artifacts and delete them up to the acknowledged call cursor.
    #[serde(default)]
    pub replays: bool,
}

/// A host's written calls and logs past a [`RecordsPage`]'s cursors, each
/// oldest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Records {
    pub calls: Vec<RecordedCall>,
    pub logs: Vec<RecordedLog>,
    /// A replay size limit cut the page before its call limit.
    #[serde(default)]
    pub more: bool,
}

/// One written call, with the calls it made.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedCall {
    pub scope: String,
    /// The service's name in its scope.
    pub service: String,
    #[serde(flatten)]
    pub call: Call,
    pub nested: Vec<NestedCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<CallInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tape: Option<Vec<u8>>,
}

/// One written log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedLog {
    /// Its position among every log the host wrote; never reused.
    pub id: u64,
    pub scope: String,
    /// The service's name in its scope.
    pub service: String,
    #[serde(flatten)]
    pub log: Logged,
}

/// What a call that failed ran with, kept so it can be run again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallInput {
    pub tool: String,
    /// Its arguments as sent: JSON, or a Stripe event's or a webhook's body.
    pub args: String,
    /// The host-supplied caller context, including anonymous browser apps.
    pub caller: Option<Caller>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key: Option<String>,
    /// The image it ran, as `sha256:` and hex.
    pub digest: String,
}

/// Committed SQLite allocation and the writer's enforced capacity, in bytes.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseUsage {
    pub used: u64,
    pub limit: u64,
    /// Epoch seconds when measured.
    pub at: i64,
}

/// What a service is using now.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Live {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<DatabaseUsage>,
    /// Its invocations running now.
    pub running: u64,
    /// Bytes of linear memory they hold.
    pub memory: u64,
    /// Bytes it keeps: its database file, its write-ahead log, its state, its
    /// logs kept, and its image and compiled code.
    pub stored: u64,
    /// CPU time spent, in microseconds.
    pub cpu: Count,
    /// Rows read and written in its database and state.
    pub read: Count,
    pub written: Count,
    /// Request and response bytes through hosted rotating egress.
    #[serde(default)]
    pub proxied: Count,
    /// Bytes of the logs it emitted.
    pub logged: Count,
}

/// The memory a scope's services hold now, and the most they may.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Memory {
    /// Bytes; `0` is no limit.
    pub limit: u64,
    /// Accounted image and compiled-code bytes retained by cached or active
    /// generations, including calls finishing after removal. Not process RSS.
    pub loaded: u64,
    /// Bytes of linear memory its invocations running now hold.
    pub running: u64,
    /// What each of its services holds, by its name within the scope.
    #[serde(default)]
    pub services: BTreeMap<String, Held>,
}

/// The memory one service holds now.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Held {
    /// Accounted image and compiled-code bytes retained across its generations.
    /// Zero when its code is cold; not process RSS.
    pub loaded: u64,
    /// Bytes of linear memory its invocations running now hold.
    pub running: u64,
}

/// One of a [`Live`]'s counts.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Count {
    /// Since its first deploy.
    pub total: u64,
    /// Per second over the UTC day so far.
    pub per_second: f64,
}

/// One day of a service's meter, of one of its tools.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metered {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<DatabaseUsage>,
    /// Days since the Unix epoch.
    pub day: i32,
    /// The tool whose invocations these are. Empty for what the service
    /// holds itself, `stored`, and for a day summed over its tools.
    #[serde(default)]
    pub tool: String,
    /// Chains whose first link the service was: a call from outside, a wake
    /// or a Stripe event.
    #[serde(default)]
    pub runs: u64,
    /// Invocations of the service: from outside, from other services, and
    /// wakes.
    pub calls: u64,
    /// CPU time those invocations spent, in microseconds.
    pub cpu: u64,
    /// The largest linear memory one of them reached, in bytes.
    pub memory: u64,
    /// Their budgets of memory, each held from its start to its return, in
    /// MiB-microseconds. While one waits on a fetch or another service, it
    /// holds only the memory it has grown to.
    #[serde(default)]
    pub held: u64,
    /// Rows read and written in the service's database and state.
    pub read: u64,
    pub written: u64,
    /// CPU time the service's SQL statements spent on its database's threads,
    /// in microseconds; not part of `cpu`.
    #[serde(default)]
    pub sql_cpu: u64,
    /// Request and response bytes through hosted rotating egress.
    #[serde(default)]
    pub proxied: u64,
    /// Bytes of the logs those invocations emitted.
    #[serde(default)]
    pub logged: u64,
    /// Of `calls`, those that trapped or failed, but not those the tool
    /// refused through `berm.deny`.
    #[serde(default)]
    pub failed: u64,
    /// Bytes sent off the host: the bodies of answers to outside callers, and
    /// each outbound HTTP request sent.
    #[serde(default)]
    pub sent: u64,
    /// Bytes the service kept when the day was sampled: its database file,
    /// its write-ahead log, its state, its logs kept, and its image and
    /// compiled code.
    pub stored: u64,
    /// Of `stored`, the bytes of its logs kept.
    #[serde(default)]
    pub logs: u64,
}

impl std::ops::AddAssign<Meter> for Metered {
    /// Sums every count but `memory`, which keeps the larger.
    fn add_assign(&mut self, used: Meter) {
        self.runs += used.runs;
        self.calls += used.calls;
        self.cpu += used.cpu;
        self.memory = self.memory.max(used.memory);
        self.held += used.held;
        self.read += used.read;
        self.written += used.written;
        self.sql_cpu += used.sql_cpu;
        self.proxied += used.proxied;
        self.logged += used.logged;
        self.failed += used.failed;
        self.sent += used.sent;
    }
}

impl std::ops::SubAssign<Meter> for Metered {
    fn sub_assign(&mut self, used: Meter) {
        self.runs = self.runs.saturating_sub(used.runs);
        self.calls = self.calls.saturating_sub(used.calls);
        self.cpu = self.cpu.saturating_sub(used.cpu);
        self.held = self.held.saturating_sub(used.held);
        self.read = self.read.saturating_sub(used.read);
        self.written = self.written.saturating_sub(used.written);
        self.sql_cpu = self.sql_cpu.saturating_sub(used.sql_cpu);
        self.proxied = self.proxied.saturating_sub(used.proxied);
        self.logged = self.logged.saturating_sub(used.logged);
        self.failed = self.failed.saturating_sub(used.failed);
        self.sent = self.sent.saturating_sub(used.sent);
    }
}

impl From<Metered> for Meter {
    fn from(used: Metered) -> Self {
        Self {
            runs: used.runs,
            calls: used.calls,
            cpu: used.cpu,
            memory: used.memory,
            held: used.held,
            read: used.read,
            written: used.written,
            sql_cpu: used.sql_cpu,
            proxied: used.proxied,
            logged: used.logged,
            failed: used.failed,
            sent: used.sent,
        }
    }
}

/// Preserve the complete response body, including explanation and recovery fields.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

impl Failure {
    pub fn launched(&self) -> Option<bool> {
        self.header(LAUNCHED)?.parse().ok()
    }

    /// What the call used before it failed.
    pub fn spent(&self) -> Option<Share> {
        serde_json::from_str(self.header(SPENT)?).ok()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(held, _)| held.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

impl Display for Failure {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        let mut wire = serde_json::to_value(self).map_err(|_| FmtError)?;
        if let (Some(wire), Some(body)) = (wire.as_object_mut(), self.body.as_object()) {
            for (key, value) in body {
                wire.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        f.write_str(&wire.to_string())
    }
}
impl StdError for Failure {}

impl TryFrom<Failure> for Response<Vec<u8>> {
    type Error = anyhow::Error;

    fn try_from(failure: Failure) -> Result<Self, Self::Error> {
        let connection = failure
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("connection"))
            .flat_map(|(_, value)| {
                value
                    .split(',')
                    .map(|name| name.trim().to_ascii_lowercase())
            })
            .collect::<Vec<_>>();
        let mut response = Response::builder()
            .status(failure.status)
            .body(serde_json::to_vec(&failure.body)?)?;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        for (name, value) in failure.headers {
            let name = HeaderName::try_from(name)?;
            if connection.iter().any(|token| token == name.as_str())
                || matches!(
                    name.as_str(),
                    "content-type"
                        | "connection"
                        | "content-length"
                        | "content-encoding"
                        | "transfer-encoding"
                        | "keep-alive"
                        | "proxy-authenticate"
                        | "proxy-authorization"
                        | "te"
                        | "trailer"
                        | "upgrade"
                )
            {
                continue;
            }
            response
                .headers_mut()
                .insert(name, HeaderValue::try_from(value)?);
        }
        Ok(response)
    }
}

impl FromStr for Failure {
    type Err = serde_json::Error;

    fn from_str(message: &str) -> Result<Self, Self::Err> {
        let body: Value = serde_json::from_str(message)?;
        if let Ok(failure) = serde_json::from_value(body.clone()) {
            return Ok(failure);
        }
        if body.get("error").is_none() {
            return Err(serde::de::Error::custom("no error envelope"));
        }
        let status = body
            .get("status")
            .and_then(Value::as_u64)
            .filter(|status| (400..600).contains(status))
            .unwrap_or(422) as u16;
        Ok(Self {
            status,
            headers: BTreeMap::new(),
            body,
        })
    }
}
