//! Service wire types.

use crate::{account::request::RequestStatus, error::RequestLink, services::price::Price};
use berm_abi::secrets::Id;
use berm_api::{
    Meter, Service,
    host::{self, Call, ServedDay},
    remix::Text,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

/// What a service runs next: a published Cloud image, or one
/// uploaded through `POST /services/{owner}/{name}/image`, named by its digest,
/// `sha256:` and its SHA-256 in hex.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeployRequest {
    pub reference: String,
    #[serde(flatten)]
    pub overrides: Overrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_upgrade: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create: bool,
    /// Deploy even when it breaks a tool or event used in the last 30 days.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
    /// Bytes the service's database may hold, from
    /// [`MIN_DATABASE_SIZE`](berm_api::host::MIN_DATABASE_SIZE) to
    /// [`MAX_DATABASE_SIZE`](berm_api::host::MAX_DATABASE_SIZE). Absent, a
    /// service keeps its reservation; a new deployment uses the image
    /// default, or [`DATABASE_SIZE`](berm_api::host::DATABASE_SIZE) for an
    /// image built without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The SHA-256, in hex, of a seed uploaded through
    /// `POST /services/{owner}/{name}/seed`: a SQLite file the service's
    /// data starts from. SQL seeds must match the image's migrations; services
    /// without SQL accept only exported key-value state. Refused for an
    /// existing service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// Install it stopped: it takes no calls and fires no wakes until
    /// started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// The project it is deployed in: the workspace it came from. Absent, it
    /// stays in the project it was in. Refused, unless `force`, when it is in
    /// another project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// Milliseconds since the Unix epoch, up to 7 days ago; absent for the data as it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    /// Milliseconds since the Unix epoch, up to 7 days ago.
    pub at: i64,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryState {
    Working,
    Done,
    Failed,
}

/// An export or a restore of a service's storage, kept for an hour.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovery {
    pub id: String,
    pub state: RecoveryState,
    /// The time of the last change the data holds, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// Where an export downloads from without a token, for an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The time to restore to undo a restore, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<i64>,
    /// The migrations a restore applied to the older data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageSummary {
    pub available: bool,
    pub owner: String,
    pub name: String,
    pub digest: String,
    pub version: String,
    pub description: String,
    pub logo: Option<String>,
    pub remix: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Image {
    pub owner: String,
    pub name: String,
    pub digest: String,
    pub manifest: berm_api::Manifest,
    pub deployments: Vec<ImageDeployment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageDeployment {
    pub owner: String,
    pub name: String,
    pub version: String,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prices: BTreeMap<String, u64>,
    /// A remix's own text; sent, it replaces the whole of the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Text>,
    /// A remix's cron expression for each cron tool it reschedules; sent, it
    /// replaces the whole of the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedules: Option<BTreeMap<String, String>>,
    /// A remix's value for each var, by name; sent, it replaces the whole of
    /// the one before. Refused when one names a var its image does not
    /// declare, or a value past 4096 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vars: Option<BTreeMap<String, String>>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.public.is_none()
            && self.prices.is_empty()
            && self.text.is_none()
            && self.schedules.is_none()
            && self.vars.is_none()
    }

    pub fn apply(&self, manifest: &mut berm_api::Manifest) -> Result<(), String> {
        self.apply_tools(&mut manifest.tools)?;
        if let Some(public) = self.public {
            manifest.public = public;
        }
        if let Some(text) = &self.text {
            text.apply(manifest)?;
        }
        for (tool, cron) in self.schedules.iter().flatten() {
            let scheduled = manifest
                .crons
                .get_mut(tool)
                .ok_or_else(|| format!("{tool}: the image has no such cron tool"))?;
            scheduled.clone_from(cron);
        }
        for (var, value) in self.vars.iter().flatten() {
            manifest
                .deps
                .settable(var, value)
                .map_err(|error| format!("{error:#}"))?;
            manifest.deps.vars.insert(var.clone(), value.clone());
        }
        Ok(())
    }

    pub fn extend(&mut self, other: &Self) {
        if other.public.is_some() {
            self.public = other.public;
        }
        self.prices.extend(other.prices.clone());
        if other.text.is_some() {
            self.text = other.text.clone();
        }
        if other.schedules.is_some() {
            self.schedules = other.schedules.clone();
        }
        if other.vars.is_some() {
            self.vars = other.vars.clone();
        }
    }

    pub fn apply_tools(&self, tools: &mut [berm_api::ToolSpec]) -> Result<(), String> {
        for (name, price) in &self.prices {
            let tool = tools
                .iter_mut()
                .find(|tool| tool.name == *name && tool.public)
                .ok_or_else(|| {
                    format!(
                        "{name}: only a tool admitting outside callers can have a price override"
                    )
                })?;
            if *price != 0 {
                Price::try_from(*price)?;
            }
            tool.price = (*price != 0).then_some(*price);
        }
        Ok(())
    }
}

/// What calling a service is held to and costs: each public tool's terms, by
/// name.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Terms {
    pub tools: BTreeMap<String, ToolTerms>,
    /// Milliseconds a chain of calls runs before the host stops it.
    pub deadline: u64,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpgradePolicy {
    pub enabled: bool,
    pub last_attempt: Option<i64>,
    pub target: Option<String>,
    pub last_error: Option<String>,
    pub explain: Option<String>,
}

impl UpgradePolicy {
    pub fn accepts(&self, current: &str, next: &str) -> bool {
        let (Ok(next), Ok(current)) = (
            next.parse::<semver::Version>(),
            current.parse::<semver::Version>(),
        ) else {
            return false;
        };
        self.enabled
            && next.pre.is_empty()
            && current.pre.is_empty()
            && next.major == current.major
            && next.minor == current.minor
            && next.patch > current.patch
    }
}

/// What one call of a tool is held to, and what it costs its caller.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTerms {
    #[serde(flatten)]
    pub held: berm_api::ToolTerms,
    /// Its price a call, set by the service's last deploy; none for a tool
    /// that is free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
    /// What its runs use; none before its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<Estimate>,
}

/// What a tool's runs that ended `done` in the last 30 days used, from the
/// call log: each run summed over every service it reached, and each measure's
/// median and 99th percentile taken on its own.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    /// Runs measured.
    pub runs: u64,
    /// Each measure's median.
    pub typical: Measured,
    /// Each measure's 99th percentile, which below [`Estimate::P99`] runs is
    /// its largest.
    pub slow: Measured,
}

impl Estimate {
    /// The fewest runs whose 99th percentile is not their largest.
    pub const P99: u64 = 100;
}

/// One measure of a run: wall time in milliseconds, CPU time in microseconds,
/// rows read and written, memory held in MiB-microseconds, and its cost at the
/// fleet's rates as a decimal of USD micros.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measured {
    pub ms: u64,
    pub cpu: u64,
    pub read: u64,
    pub written: u64,
    #[serde(default)]
    pub held: u64,
    pub cost_micros_decimal: String,
}

/// A project's services deployed together, each by its name in the account:
/// every one is checked before any switches, and one refused refuses them all.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploySetRequest {
    pub services: BTreeMap<String, DeployRequest>,
    /// Keep successful services live when another fails.
    #[serde(default)]
    pub partial: bool,
}

/// One service's deploy result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeployResult {
    Live(Box<berm_api::Deployed>),
    Failed {
        failure: String,
        explain: Option<String>,
        /// What callers used that it breaks, when that is why it was refused.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        breaks: Vec<berm_api::host::Broken>,
    },
}

impl From<berm_api::Deployed> for DeployResult {
    fn from(deployed: berm_api::Deployed) -> Self {
        Self::Live(Box::new(deployed))
    }
}

/// A file to upload, a seed or an image: its SHA-256 in hex, and its size in
/// bytes.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadRequest {
    pub sha256: String,
    pub size: u64,
}

/// Where a file's bytes go.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Upload {
    /// A URL to `PUT` the bytes to, with their `Content-Length`, within an
    /// hour; none when Cloud holds that file already.
    pub upload: Option<String>,
}

/// One day of a service's meter, with what Cloud charges past each run's
/// included CPU time.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeteredDay {
    #[serde(flatten)]
    pub used: berm_api::host::Metered,
    /// The CPU microseconds each run spent in the service past the run's first
    /// [`Metering::included_cpu`](crate::system::meta::Metering::included_cpu), summed.
    #[serde(default)]
    pub overage: u64,
}

impl std::ops::AddAssign for MeteredDay {
    fn add_assign(&mut self, other: Self) {
        self.used.stored = self.used.stored.max(other.used.stored);
        self.used.logs = self.used.logs.max(other.used.logs);
        if let Some(sample) = other.used.database
            && self.used.database.is_none_or(|kept| sample.at > kept.at)
        {
            self.used.database = Some(sample);
        }
        self.used += Meter::from(other.used);
        self.overage += other.overage;
    }
}

/// One of a service's secrets, by name. Its value is never read back.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    /// The hosts its value is sent to, each named in full. A secret with none
    /// is never sent.
    #[serde(default)]
    pub hosts: Vec<String>,
    pub created_at: i64,
}

impl Secret {
    /// Whether its value is sent anywhere: it has hosts.
    pub fn sent(&self) -> bool {
        !self.hosts.is_empty()
    }

    /// The longest name a secret may have.
    pub const NAME_MAX: usize = 128;

    /// Whether `name` may name a secret: up to [`Self::NAME_MAX`] ASCII
    /// letters, digits and `_`, not starting with a digit.
    pub fn valid(name: &str) -> bool {
        let mut chars = name.chars();
        Id::try_from(name).is_err()
            && name.len() <= Self::NAME_MAX
            && chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }
    pub fn check_name(name: &str) -> Result<(), String> {
        if Id::try_from(name).is_ok() {
            return Err("Use secret resource operations for a secret resource ID".into());
        }
        if !Self::valid(name) {
            return Err(format!(
                "a secret's name is up to {} ASCII letters, digits and `_`, not starting with a digit",
                Self::NAME_MAX
            ));
        }
        Ok(())
    }
}

/// The body of `PUT …/secrets/{name}`.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSecret {
    pub value: String,
}

// The value is a credential, and a derived `Debug` would print it.
impl fmt::Debug for SetSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetSecret").field("value", &"…").finish()
    }
}

impl SetSecret {
    /// The most bytes a secret's value may hold.
    pub const VALUE_MAX: usize = 8 * 1024;

    /// Whether `value` may be a secret's: 1 to [`Self::VALUE_MAX`] bytes on
    /// one line.
    pub fn valid(value: &str) -> bool {
        !value.is_empty() && value.len() <= Self::VALUE_MAX && !value.chars().any(char::is_control)
    }

    pub fn check_value(value: &str) -> Result<(), String> {
        if !Self::valid(value) {
            return Err(format!(
                "A secret value must contain 1–{} bytes on one line",
                Self::VALUE_MAX
            ));
        }
        Ok(())
    }

    /// Refused, with why, when it may not be set as secret `name`.
    pub fn check(&self, name: &str) -> Result<(), String> {
        Secret::check_name(name)?;
        Self::check_value(&self.value).map_err(|why| format!("{name}: {why}"))
    }
}

/// One of an account's services, as its owners list them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Owned {
    #[serde(flatten)]
    pub service: Service,
    pub private: bool,
    pub served: host::Served,
    /// The project it was last deployed in.
    pub project: Option<String>,
    /// Its Cloud image reference; none for an uploaded image.
    pub reference: Option<String>,
    pub status: Status,
}

/// Whether a service is serving, and how its runs are ending.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Serving, its newest run done or none failed.
    Running,
    /// Stopped by its owners, or deployed stopped: it takes no calls and
    /// fires no wakes.
    Stopped,
    /// Serving, and its runs have failed since the last one that was done.
    Failing,
}

/// One day of a service's meters, with what it cost.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostedDay {
    #[serde(flatten)]
    pub used: MeteredDay,
    /// What the day's meters cost, in USD micros.
    pub cost_micros: i64,
}

/// A call, with what its meter costs its service's owner.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Costed {
    #[serde(flatten)]
    pub call: Call,
    /// What the call's meter costs at the fleet's rates, exactly, as a decimal
    /// of USD micros. Its day's storage is charged with the day. `None` for a
    /// call the host refused.
    pub cost_micros_decimal: Option<String>,
    /// What its caller paid for it, in USD micros; `None` when its tool is
    /// unpriced or the price was released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_micros: Option<i64>,
    /// The version it ran, for a call that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// What one tool's invocations used over the last 30 days, as its service's
/// meters count them, with what that use costs its service's owner.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCosted {
    /// Its meters summed.
    pub meter: Meter,
    /// Each day it ran, oldest first.
    pub days: Vec<ServedDay>,
    /// What its meters cost at the fleet's rates, in USD micros: each day's
    /// [`CostedDay::cost_micros`], summed.
    pub cost_micros: i64,
    /// What its runs use; none before one ended `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<Estimate>,
    /// Suggested budget: 1.5× each CPU and row measure in `estimate.slow`
    /// (nested calls included), and 1.5× its own peak linear memory in MiB,
    /// rounded up. Host ceilings are not checked; none before memory was
    /// recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fits: Option<berm_api::Limits>,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentStatus {
    pub approvals: Vec<DeploymentApproval>,
    pub deploys: Vec<Deployment>,
}

#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentApproval {
    pub request: RequestLink,
    pub status: RequestStatus,
    pub version: String,
    pub reference: String,
    pub at: i64,
    pub expires_at: i64,
}

/// One deploy of a service, refused and failed ones included.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployment {
    #[serde(default)]
    pub overrides: Overrides,
    pub id: i64,
    /// The service it deployed, by its name in the account.
    pub name: String,
    pub outcome: DeployOutcome,
    /// The version it went live on; none for one that did not.
    pub version: Option<String>,
    /// `sha256:` and the hex SHA-256 of the image; none when the deploy ended
    /// before its reference was resolved.
    pub digest: Option<String>,
    /// What it was deployed from: a Cloud image reference, or `sha256:` and an
    /// upload's SHA-256.
    pub reference: String,
    /// Why it was refused or failed, as the deploy answered.
    pub reason: Option<String>,
    /// The migrations it applied, a kit's as `{kit}/{name}`.
    pub migrations: Vec<String>,
    /// Its database started from a seed.
    pub seeded: bool,
    /// The node it was placed on; none when it ended before placement.
    pub node: Option<String>,
    /// Its image is retained in the account’s image storage.
    pub redeployable: bool,
    /// The project it was deployed in.
    pub project: Option<String>,
    /// Who deployed it, by handle, or by id when they have none.
    pub by: String,
    /// When, in epoch seconds.
    pub at: i64,
}

/// The remixable image a deployment follows.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Origin {
    /// Its owner, by handle, or by id when they have none.
    pub owner: String,
    pub name: String,
    /// Its Cloud image reference.
    pub reference: String,
    /// The latest version published.
    pub version: String,
}

/// How a deploy ended.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeployOutcome {
    /// What the service runs now.
    Live,
    /// Went live, and a later deploy replaced it.
    Replaced,
    /// Refused: the service runs what it ran before.
    Refused,
    /// Did not finish: Cloud or the node did not answer.
    Failed,
}

berm_api::text_enum!(DeployOutcome);

/// Deploy a past deploy's image again.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RedeployRequest {
    /// Deploy even when it breaks a tool or event used in the last 30 days.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
}

/// A call of one of an account's services, with what its meter costs.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountCall {
    /// The service's name in the account.
    pub service: String,
    #[serde(flatten)]
    pub call: Costed,
}

/// How long a service's calls took in one UTC calendar month, from their
/// hourly counts.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CallMonth {
    /// Each day of the month with calls, oldest first.
    pub days: Vec<CallDay>,
    /// Each tool called in the month, by name.
    pub tools: Vec<CallTool>,
}

/// One UTC day of a [`CallMonth`].
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallDay {
    /// Counted from the Unix epoch.
    pub day: i32,
    pub calls: u64,
    /// `None` when none of the day's calls was timed into a bucket.
    pub durations: Option<Durations>,
}

/// One tool's part of a [`CallMonth`].
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallTool {
    pub tool: String,
    pub calls: u64,
    /// Calls that ended `failed`.
    pub failed: u64,
    pub durations: Option<Durations>,
}

/// Call durations at three percentiles, in milliseconds: each the upper bound
/// of the duration bucket holding it, or the slowest call for the last bucket.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Durations {
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
}

/// A service's billing in one UTC calendar month.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Billing {
    /// The month, `YYYY-MM`.
    pub month: String,
    /// Each day of the month it used anything, oldest first.
    pub days: Vec<CostedDay>,
    /// Each charged resource over the month.
    pub resources: Vec<Resource>,
    /// What its owner owes past what its credit covered, in USD micros, over
    /// every period: drawn once the owner's credit covers it.
    pub owed_micros: i64,
    /// When its meters were last read, in epoch seconds; `null` before the
    /// first read. Each day's `cost_micros` is as of then.
    pub updated_at: Option<i64>,
    /// Its first metered day, counted from the Unix epoch; `null` before the
    /// first read.
    pub since: Option<i32>,
}

/// One charged resource of a service over a month.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resource {
    /// As its rate is named in `GET /meta/rates`.
    pub resource: String,
    pub units: u64,
    /// USD micros per billion units.
    pub rate: u64,
    /// What the units cost at the rate, exactly, as a decimal of USD micros.
    pub cost_micros_decimal: String,
}
