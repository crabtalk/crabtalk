//! What a service says it is.

use crate::{
    Access, DEFAULT_BUFFER, Http, ToolSpec,
    credential::{Credential, CredentialSecret},
    host,
    logo::Logo,
    skill::Skill,
    ui,
};
use anyhow::{Result, bail};
use berm_abi::{self as abi, ABI_VERSION, MIN_ABI_VERSION, secrets::Id};
use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::{collections::BTreeMap, fmt};

#[cfg(feature = "image")]
mod read;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub remix: bool,
    /// The package it was built from.
    #[serde(default)]
    pub name: String,
    /// The package's version when it was built.
    #[serde(default)]
    pub version: String,
    /// The `berm-lang` version it was built with.
    #[serde(default)]
    pub lang: String,
    /// The host calls its image imports, sorted.
    #[serde(default)]
    pub imports: Vec<String>,
    /// The ABI version its records name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi_version: Option<u32>,
    /// The package's `description`, `homepage` and `repository` from its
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
    /// The skills its [`berm_abi::SKILLS_SECTION`] holds the files of, by
    /// name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<Skill>,
    /// The static HTML MCP App UIs its [`berm_abi::UI_SECTION`] holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ui: Vec<ui::Entry>,
    /// By name.
    pub tools: Vec<ToolSpec>,
    #[serde(default)]
    pub crons: BTreeMap<String, String>,
    /// The most bytes a call's arguments, and a tool's result, may hold. The
    /// host refuses arguments past it and fails a result past it.
    #[serde(default = "default_buffer")]
    pub buffer: usize,
    /// What this service reaches for once it runs, its kits' declarations
    /// included.
    ///
    /// Resolved wherever the image lands; nothing here is fetched or
    /// installed, and a name nothing answers to is reported, not refused.
    #[serde(default, deserialize_with = "Deps::deserialize")]
    pub deps: Deps,
    /// The typed logs it emits, by name.
    #[serde(default)]
    pub events: Vec<EventSpec>,
    /// The SQLite database it keeps, when it keeps one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<Database>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_storage: Option<Database>,
    /// Default reservation for a new deployment, in bytes.
    #[serde(default = "host::database_size")]
    pub database_size: u64,
    /// The kits it links, by name.
    #[serde(default)]
    pub kits: Vec<Kit>,
}

/// The [`berm_abi::SERVICE_SECTION`] the build appends: the service's own
/// declarations, from its package and its `crab.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceRecord {
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub remix: bool,
    /// The package it was built from. Each tool record names it.
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// The `berm-lang` version it was built with.
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub readme: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Logo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<Skill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ui: Vec<ui::Entry>,
    pub buffer: usize,
    #[serde(default, deserialize_with = "Deps::deserialize")]
    pub deps: Deps,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub credential_hosts: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<Database>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_storage: Option<Database>,
    /// Default reservation for a new deployment, in bytes.
    #[serde(default = "host::database_size")]
    pub database_size: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub crons: BTreeMap<String, String>,
}

/// A tool's compiled declaration in the ABI section.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolRecord {
    #[serde(flatten)]
    pub spec: ToolSpec,
    #[serde(default)]
    pub access: Access,
}

impl TryFrom<ToolRecord> for ToolSpec {
    type Error = anyhow::Error;
    fn try_from(record: ToolRecord) -> Result<Self> {
        let mut tool = record.spec;
        if tool.cron || tool.webhook.is_some() {
            anyhow::ensure!(
                record.access == Access::Private,
                "host-triggered tool {} must be private",
                tool.name
            );
        }
        tool.set_access(record.access);
        tool.check_declaration()?;
        Ok(tool)
    }
}

/// A library crate a service links that has a `crab.toml` of its own: its
/// declarations, as one entry of the [`berm_abi::KITS_SECTION`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kit {
    /// The kit's package.
    pub name: String,
    /// The kit's ID from its `crab.toml`, which its applied migrations are kept
    /// under. Present on a kit with a `database`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The package's version when the service was built.
    #[serde(default)]
    pub version: String,
    #[serde(default, deserialize_with = "Deps::deserialize")]
    pub deps: Deps,
    /// The tables it keeps in the service's database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<Database>,
}

/// A service's own SQLite database: the migrations that build it, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Database {
    pub migrations: Vec<Migration>,
}

/// One sequence of migrations a database is built by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    /// What its applied migrations are kept under: a kit's id, or `""` for
    /// the service's own.
    pub kit: String,
    pub migrations: Vec<Migration>,
}

/// One migration. A host applies each once, in order, and refuses a service
/// whose migrations no longer begin with the ones it applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Migration {
    pub name: String,
    pub sql: String,
}

/// One typed log a service emits, from an `#[event]` struct. Emitted under the
/// topic `name`, its data the JSON `fields` describes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema for the log's data.
    pub fields: serde_json::Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
}

/// What a service reaches for once it runs, by kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deps {
    #[serde(default)]
    pub http: Http,
    /// Secrets it names in `{secret:NAME}`, which the host substitutes and
    /// the guest never holds. Every credential's secrets are among them.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Whether host-granted secret resources may be used in HTTP requests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret_resources: bool,
    /// How a person gets its secrets, grouped by what they set up, by id. A
    /// secret is in one credential at most.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub credentials: BTreeMap<String, Credential>,
    /// Each var's value, read through `berm.var`, by name; an empty one a
    /// remix must set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

impl Deps {
    /// The most vars one service declares.
    pub const VARS: usize = 32;
    /// The most bytes a var's value holds.
    pub const VAR_BYTES: usize = 4096;

    /// Whether `name` names a var: 1 to 64 ASCII letters, digits and `_`.
    pub fn var_name(name: &str) -> bool {
        (1..=64).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }

    pub fn check_secret_declarations(&self) -> Result<()> {
        if self
            .secrets
            .iter()
            .any(|name| Id::try_from(name.as_str()).is_ok())
        {
            bail!("Secret resource IDs cannot be declared as fixed secret names");
        }
        Ok(())
    }

    // Stored metadata may contain retired fields or pre-[http] syscall names.
    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct StoredHttp {
            fetch: Vec<String>,
        }

        #[derive(Deserialize)]
        struct Stored {
            #[serde(flatten)]
            deps: Deps,
            #[serde(default)]
            http: StoredHttp,
            #[serde(default)]
            syscalls: BTreeMap<String, Vec<String>>,
        }
        let Stored {
            mut deps,
            http,
            mut syscalls,
        } = Stored::deserialize(deserializer)?;
        deps.http.fetch = http.fetch;
        let legacy = Deps {
            http: Http {
                fetch: syscalls.remove(abi::HTTP_FETCH).unwrap_or_default(),
            },
            ..Deps::default()
        };
        deps.merge(&legacy, &BTreeMap::new())
            .map_err(Error::custom)?;
        Ok(deps)
    }

    /// Required secrets absent from `set`.
    pub fn unset(&self, set: &[String]) -> Vec<String> {
        self.grouped()
            .into_iter()
            .filter(|(_, credential)| !credential.optional)
            .flat_map(|(_, credential)| credential.secrets)
            .map(|secret| secret.name)
            .filter(|name| !set.contains(name))
            .collect()
    }

    /// Refuse setting `var` to `value`: a var `[vars]` does not declare, or
    /// a value past [`Deps::VAR_BYTES`].
    pub fn settable(&self, var: &str, value: &str) -> Result<()> {
        if !self.vars.contains_key(var) {
            bail!("{var} is not declared in [vars]");
        }
        if value.len() > Self::VAR_BYTES {
            bail!(
                "a var holds at most {} bytes, and {var}'s value is {}",
                Self::VAR_BYTES,
                value.len()
            );
        }
        Ok(())
    }

    /// The vars left empty, which a remix must set.
    pub fn unset_vars(&self) -> Vec<&str> {
        self.vars
            .iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.http.is_empty()
            && self.secrets.is_empty()
            && !self.secret_resources
            && self.vars.is_empty()
    }

    /// Add what `other` reaches that this does not. Refused when both declare
    /// a credential of one id, or one secret in two credentials.
    pub fn merge(&mut self, other: &Deps, hosts: &BTreeMap<String, Vec<String>>) -> Result<()> {
        let missing = |into: &mut Vec<String>, from: &[String]| {
            for item in from {
                if !into.contains(item) {
                    into.push(item.clone());
                }
            }
        };
        self.secret_resources |= other.secret_resources;
        missing(&mut self.secrets, &other.secrets);
        missing(&mut self.http.fetch, &other.http.fetch);
        for (id, credential) in &other.credentials {
            if self.credentials.contains_key(id) {
                bail!("credential {id} is declared twice");
            }
            if let Some(secret) = credential
                .secrets
                .iter()
                .find(|secret| self.credential_of(&secret.name).is_some())
            {
                bail!("secret {} is in two credentials", secret.name);
            }
            let mut credential = credential.clone();
            if let Some(hosts) = hosts.get(id) {
                if !credential.hosts.is_empty() {
                    bail!("credential {id} is declared twice");
                }
                credential.hosts.clone_from(hosts);
                missing(&mut self.http.fetch, hosts);
            }
            self.credentials.insert(id.clone(), credential);
        }
        Ok(())
    }

    /// Every credential, then each secret in none as a credential of its
    /// own, by the secret's name, with no title or guide.
    pub fn grouped(&self) -> Vec<(String, Credential)> {
        let alone = self
            .secrets
            .iter()
            .filter(|name| self.credential_of(name).is_none())
            .map(|name| {
                let credential = Credential {
                    title: String::new(),
                    guide: String::new(),
                    copy: BTreeMap::new(),
                    hosts: Vec::new(),
                    optional: false,
                    secrets: vec![CredentialSecret {
                        name: name.clone(),
                        label: String::new(),
                        masked: true,
                        pattern: None,
                    }],
                    google: Vec::new(),
                    oauth: None,
                };
                (name.clone(), credential)
            });
        self.credentials
            .iter()
            .map(|(id, credential)| (id.clone(), credential.clone()))
            .chain(alone)
            .collect()
    }

    /// Refused when `value` does not match the pattern a credential declares
    /// for `secret`. A secret no pattern covers takes any value.
    pub fn admits(&self, secret: &str, value: &str) -> Result<(), String> {
        if !self.secrets.iter().any(|name| name == secret) {
            return Err(format!("the manifest does not declare secret {secret}"));
        }
        let Some(declared) = self.declared(secret) else {
            return Ok(());
        };
        let Some(pattern) = &declared.pattern else {
            return Ok(());
        };
        let compiled =
            Regex::new(pattern).map_err(|e| format!("{secret}'s pattern is not one: {e}"))?;
        match compiled.is_match(value) {
            true => Ok(()),
            false => {
                let label = match declared.label.is_empty() {
                    true => secret,
                    false => &declared.label,
                };
                Err(format!("{label} does not match {pattern}"))
            }
        }
    }

    fn declared(&self, secret: &str) -> Option<&CredentialSecret> {
        self.credentials
            .values()
            .flat_map(|credential| &credential.secrets)
            .find(|declared| declared.name == secret)
    }

    /// Whether `secret` is declared with `masked = false`.
    pub fn unmasked(&self, secret: &str) -> bool {
        self.declared(secret)
            .is_some_and(|declared| !declared.masked)
    }

    /// The id of the credential `secret` is in, when it is in one.
    pub fn credential_of(&self, secret: &str) -> Option<&str> {
        self.credentials
            .iter()
            .find(|(_, credential)| credential.secrets.iter().any(|s| s.name == secret))
            .map(|(id, _)| id.as_str())
    }

    pub fn secret_hosts(&self, secret: &str) -> &[String] {
        self.credential_of(secret)
            .map_or(&[], |id| self.credentials[id].hosts.as_slice())
    }

    /// The secret of the OAuth credential sent to `host`, when one is.
    pub fn oauth_secret(&self, host: &str) -> Option<&str> {
        self.credentials
            .values()
            .find(|credential| {
                credential.is_oauth() && credential.hosts.iter().any(|to| to == host)
            })
            .and_then(|credential| credential.secrets.first())
            .map(|secret| secret.name.as_str())
    }

    /// Alias kept for callers checking OAuth-backed hosts.
    pub fn google_secret(&self, host: &str) -> Option<&str> {
        self.oauth_secret(host)
    }

    /// Whether `secret` is in an optional credential.
    pub fn optional(&self, secret: &str) -> bool {
        self.credential_of(secret)
            .is_some_and(|id| self.credentials[id].optional)
    }
}

impl fmt::Display for Deps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut items = Vec::new();
        if !self.http.fetch.is_empty() {
            items.push(format!("http fetch ({})", self.http.fetch.join(", ")));
        }
        items.extend(self.secrets.iter().map(|name| format!("secret {name}")));
        if self.secret_resources {
            items.push("runtime secret resources".into());
        }
        f.write_str(&items.join(", "))
    }
}

impl Manifest {
    /// Whether it keeps a database: its own, or a kit's tables.
    pub fn keeps_database(&self) -> bool {
        self.database.is_some() || self.kits.iter().any(|kit| kit.database.is_some())
    }

    pub fn accepts_database_size(&self, size: u64) -> bool {
        (host::MIN_DATABASE_SIZE..=host::MAX_DATABASE_SIZE).contains(&size)
            || (size == 0
                && self.caller_storage.is_some()
                && !self.keeps_database()
                && !self
                    .imports
                    .iter()
                    .any(|name| matches!(name.as_str(), abi::GET | abi::SET | abi::DELETE)))
    }

    /// Each sequence of migrations its database is built by, under the name
    /// its applied migrations are kept by: each kit's under the kit's, in
    /// name order, then its own under `""`.
    pub fn migrations(&self) -> Vec<Sequence> {
        let kits = self.kits.iter().filter_map(|kit| {
            let database = kit.database.as_ref()?;
            Some(Sequence {
                kit: kit.id.clone()?,
                migrations: database.migrations.clone(),
            })
        });
        let own = self.database.iter().map(|database| Sequence {
            kit: String::new(),
            migrations: database.migrations.clone(),
        });
        kits.chain(own).collect()
    }
}

/// An image refused at deploy for an ABI version outside [`MIN_ABI_VERSION`]
/// to [`ABI_VERSION`], or for carrying none.
#[derive(Debug)]
pub struct UnspokenAbi(pub Option<u32>);

impl fmt::Display for UnspokenAbi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(version) => write!(
                f,
                "service was built against ABI version {version}, and this host deploys versions {MIN_ABI_VERSION} to {ABI_VERSION}; build it with this host's crab"
            ),
            None => write!(
                f,
                "service was built with no ABI version; build it with this host's crab"
            ),
        }
    }
}

impl std::error::Error for UnspokenAbi {}

/// An image refused at deploy for a record or a field this host doesn't know:
/// one a later crab writes, or one this host's no longer does.
#[derive(Debug)]
pub struct UnknownPart {
    pub section: &'static str,
    pub name: String,
}

impl fmt::Display for UnknownPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "service's {} declares `{}`, which this host doesn't know; build it with this host's crab",
            self.section, self.name
        )
    }
}

impl std::error::Error for UnknownPart {}

fn default_buffer() -> usize {
    DEFAULT_BUFFER
}
