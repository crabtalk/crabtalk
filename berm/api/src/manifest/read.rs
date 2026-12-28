//! A manifest read from an image's [`ABI_SECTION`], [`SERVICE_SECTION`] and
//! [`KITS_SECTION`], or from its JSON, and checked.

use crate::{
    Image, ToolSpec,
    credential::Credential,
    events::Source,
    manifest::{EventSpec, Kit, Manifest, ServiceRecord, ToolRecord, UnknownPart, UnspokenAbi},
    ui,
};
use anyhow::{Context, Result, bail};
use berm_abi::{
    ABI_SECTION, ABI_VERSION, KITS_SECTION, MIN_ABI_VERSION, SERVICE_SECTION, SKILLS_SECTION,
    UI_SECTION,
};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeSet, str::FromStr};

impl ToolRecord {
    /// The tool as an accepted image declared it, checked by its deploy.
    fn accepted(self) -> ToolSpec {
        let mut tool = self.spec;
        tool.set_access(self.access);
        tool
    }
}

/// What an image claims to be, read without compiling or running it.
///
/// Tool declarations come from the ABI records.
/// Refused when the image has no [`SERVICE_SECTION`], which a bare
/// `cargo build` leaves out; when it declares no tools; when a tool record was
/// compiled in a crate other than the service's; when the service record
/// names a tool the image lacks, or gives a cron or webhook tool
/// access; and
/// when it names a kit twice.
impl TryFrom<&[u8]> for Manifest {
    type Error = anyhow::Error;

    fn try_from(image: &[u8]) -> Result<Self> {
        Self::read(image, true)
    }
}

impl Manifest {
    /// An image a host already accepted, read to run it. A record kind or
    /// field this host doesn't know is skipped, and nothing a deploy checks
    /// is checked again.
    pub fn accepted(image: &[u8]) -> Result<Self> {
        Self::read(image, false)
    }

    /// An image a host deployed before, read to deploy again: as
    /// [`Manifest::accepted`] reads it, refused unless its ABI version is one
    /// from [`MIN_ABI_VERSION`] to [`ABI_VERSION`].
    pub fn retained(image: &[u8]) -> Result<Self> {
        let manifest = Self::accepted(image)?;
        spoken(manifest.abi_version)?;
        Ok(manifest)
    }

    /// `image`'s manifest, with every check a deploy makes when `deploying`.
    fn read(image: &[u8], deploying: bool) -> Result<Self> {
        let image = Image(image);
        let [abi, service, kits, content, ui_content] = image.sections([
            ABI_SECTION,
            SERVICE_SECTION,
            KITS_SECTION,
            SKILLS_SECTION,
            UI_SECTION,
        ])?;
        let abi = abi.unwrap_or_default();
        let abi =
            str::from_utf8(abi).with_context(|| format!("service's {ABI_SECTION} is not UTF-8"))?;
        let mut tools = Vec::new();
        let mut events = Vec::new();
        let mut abi_version = None;
        for record in serde_json::Deserializer::from_str(abi).into_iter::<serde_json::Value>() {
            let record =
                record.with_context(|| format!("service's {ABI_SECTION} is not valid JSON"))?;
            abi_version = abi_version.or_else(|| version_of(&record));
            let kind = |key: &str| record.get(key).is_some();
            if deploying && (kind("tool") || kind("abi_version")) {
                spoken(version_of(&record))?;
            }
            if kind("tool") {
                let ToolEntry { tool, krate, .. } = match decode(record, deploying, ABI_SECTION) {
                    Ok(entry) => entry,
                    Err(error) if deploying => return Err(error),
                    Err(_) => continue,
                };
                if deploying {
                    tools.push((ToolSpec::try_from(*tool)?, krate));
                } else {
                    tools.push((tool.accepted(), krate));
                }
            } else if kind("event") {
                match decode::<EventEntry>(record, deploying, ABI_SECTION) {
                    Ok(EventEntry { event }) => events.push(event),
                    Err(error) if deploying => return Err(error),
                    Err(_) => {}
                }
            } else if deploying {
                let kind = record
                    .as_object()
                    .and_then(|record| record.keys().find(|key| !SHARED.contains(&key.as_str())));
                return Err(UnknownPart {
                    section: ABI_SECTION,
                    name: kind.cloned().unwrap_or_default(),
                }
                .into());
            }
        }

        let service = service.with_context(|| {
            format!("service has no {SERVICE_SECTION} section, which `crab build` appends")
        })?;
        let service: serde_json::Value = serde_json::from_slice(service)
            .with_context(|| format!("service's {SERVICE_SECTION} is not valid"))?;
        let service: ServiceRecord = decode(service, deploying, SERVICE_SECTION)?;
        let kits: Vec<Kit> = match kits {
            Some(kits) => serde_json::from_slice(kits)
                .with_context(|| format!("service's {KITS_SECTION} is not valid"))?,
            None => Vec::new(),
        };

        let tools = tools.into_iter().map(|(tool, krate)| {
            if deploying && krate != service.name { bail!("tool {:?} was compiled in {krate}, not in the service {}; a kit carries no tools", tool.name, service.name); }
            Ok(tool)
        }).collect::<Result<Vec<_>>>()?;

        let ServiceRecord {
            public,
            remix,
            name,
            version,
            lang,
            description,
            homepage,
            repository,
            readme,
            logo,
            skills,
            ui,
            buffer,
            mut deps,
            credential_hosts,
            database,
            caller_storage,
            database_size,
            crons,
        } = service;
        let content = content.map_or(0, <[u8]>::len) as u64;
        let indexed: u64 = skills
            .iter()
            .flat_map(|skill| &skill.files)
            .map(|file| file.size)
            .sum();
        if deploying && content != indexed {
            bail!("service's {SKILLS_SECTION} holds {content} bytes; its skills list {indexed}");
        }
        let ui_bytes = ui_content.map_or(0, <[u8]>::len) as u64;
        let ui_indexed: u64 = ui.iter().map(|entry| entry.size).sum();
        if deploying && ui_bytes != ui_indexed {
            bail!("service's {UI_SECTION} holds {ui_bytes} bytes; its ui list {ui_indexed}");
        }
        for tool in tools
            .iter()
            .filter(|tool| deploying && tool.webhook.is_some())
        {
            for name in deps
                .credentials
                .keys()
                .chain(deps.secrets.iter())
                .chain(credential_hosts.keys())
                .chain(
                    kits.iter()
                        .flat_map(|kit| kit.deps.credentials.keys().chain(kit.deps.secrets.iter())),
                )
            {
                tool.check_signing_name(name)?;
            }
        }
        let own_credentials = deps.credentials.keys().cloned().collect::<Vec<_>>();
        for kit in &kits {
            for (id, credential) in kit.deps.credentials.iter().filter(|_| deploying) {
                if own_credentials.contains(id) {
                    bail!(
                        "credential `{id}` is declared by kit `{}`; set only `hosts`.",
                        kit.name
                    );
                }
                if credential.hosts.is_empty() && credential_hosts.get(id).is_none_or(Vec::is_empty)
                {
                    bail!(
                        "credential `{id}` from kit `{}` needs `hosts`; add `[credentials.{id}] hosts = [...]` to your crab.toml.",
                        kit.name
                    );
                }
            }
            let merged = deps
                .merge(&kit.deps, &credential_hosts)
                .with_context(|| format!("linking kit {}", kit.name));
            if deploying {
                merged?;
            }
        }
        for id in credential_hosts.keys().filter(|_| deploying) {
            if !kits.iter().any(|kit| kit.deps.credentials.contains_key(id)) {
                bail!("credential `{id}` has no title or secrets, and no linked kit declares it.");
            }
        }
        let signing = deps.add_signing(&tools);
        if deploying {
            signing?;
        }
        let mut manifest = Manifest {
            public,
            remix,
            name,
            version,
            lang,
            imports: image.imports()?,
            abi_version,
            description,
            homepage,
            repository,
            readme,
            logo,
            skills,
            ui,
            tools,
            crons,
            buffer,
            deps,
            events,
            database,
            caller_storage,
            database_size,
            kits,
        };
        manifest.tools.sort_by(|a, b| a.name.cmp(&b.name));
        manifest.events.sort_by(|a, b| a.name.cmp(&b.name));
        if deploying {
            manifest.checked()
        } else {
            Ok(manifest)
        }
    }

    /// Refuse a manifest with no tools, naming a kit twice,
    /// with a kit keeping tables and declaring no id, or
    /// with an id empty or named twice.
    fn checked(self) -> Result<Self> {
        if self.tools.is_empty() {
            bail!("service declares no tools");
        }
        if !self.accepts_database_size(self.database_size) {
            bail!("default database size is outside the host limits");
        }
        for tool in &self.tools {
            tool.check_declaration()?;
            tool.validator()
                .transpose()
                .with_context(|| format!("tool {}'s parameters", tool.name))?;
        }
        anyhow::ensure!(
            self.ui.len() <= ui::MAX_FILES,
            "service carries {} ui views, more than {}",
            self.ui.len(),
            ui::MAX_FILES
        );
        let mut ui_names = BTreeSet::new();
        let mut ui_total = 0u64;
        for entry in &self.ui {
            ui::check_name(&entry.name)?;
            anyhow::ensure!(
                ui_names.insert(entry.name.as_str()),
                "service manifest lists ui {:?} twice",
                entry.name
            );
            anyhow::ensure!(
                entry.size <= ui::MAX_FILE_BYTES,
                "ui/{}.html is {} bytes, past the {}-byte limit",
                entry.name,
                entry.size,
                ui::MAX_FILE_BYTES
            );
            ui_total = ui_total.saturating_add(entry.size);
            anyhow::ensure!(
                ui_total <= ui::MAX_TOTAL_BYTES,
                "ui files total {ui_total} bytes, past the {}-byte limit",
                ui::MAX_TOTAL_BYTES
            );
            entry
                .csp
                .check()
                .with_context(|| format!("ui.pages.{}", entry.name))?;
            anyhow::ensure!(
                self.tools
                    .iter()
                    .any(|tool| tool.ui.as_ref() == Some(&entry.name)),
                "ui page {:?} is named by no tool's `ui`",
                entry.name
            );
        }
        for tool in &self.tools {
            if let Some(page) = &tool.ui {
                anyhow::ensure!(
                    ui_names.contains(page.as_str()),
                    "tool {} names ui {page:?}, a page the image does not carry",
                    tool.name
                );
            }
        }
        self.deps.check_secret_declarations()?;
        for (id, credential) in &self.deps.credentials {
            if credential.hosts.is_empty()
                && !self.tools.iter().any(|tool| {
                    tool.webhook.is_some()
                        && ToolSpec::signing_credential(&tool.name) == *id
                        && self.deps.credentials[id] == tool.webhook.unwrap().credential(&tool.name)
                })
            {
                bail!("credential `{id}` needs `hosts`: the hosts its secrets are sent to.");
            }
            Credential::check_hosts(&credential.hosts)
                .and_then(|()| credential.check_oauth())
                .map_err(|why| anyhow::anyhow!("credential `{id}`: {why}"))?;
        }
        let mut event_names = BTreeSet::new();
        for tool in self.tools.iter().filter(|tool| tool.events.is_some()) {
            let source =
                Source::try_from(tool).with_context(|| format!("event source {}", tool.name))?;
            if !event_names.insert(source.definition.name) {
                bail!("event sources must have distinct names");
            }
        }
        for name in self.crons.keys() {
            if !self
                .tools
                .iter()
                .any(|tool| tool.name == *name && tool.cron)
            {
                bail!("crons names {name}, which is not a cron tool");
            }
        }
        for (at, kit) in self.kits.iter().enumerate() {
            if self.kits[..at].iter().any(|seen| seen.name == kit.name) {
                bail!("service manifest names kit {} twice", kit.name);
            }
            if kit.database.is_some() && kit.id.is_none() {
                bail!("kit {} keeps tables and declares no id", kit.name);
            }
            if let Some(id) = &kit.id {
                if id.is_empty() {
                    bail!("kit {} has an empty migration id", kit.name);
                }
                if self.kits[..at]
                    .iter()
                    .any(|seen| seen.id.as_ref() == Some(id))
                {
                    bail!("kits {} and another keep migrations under {id}", kit.name);
                }
            }
        }
        Ok(self)
    }
}

/// A manifest as JSON, as [`Manifest`] serializes it: what a registry carries
/// beside the image.
impl FromStr for Manifest {
    type Err = anyhow::Error;

    fn from_str(json: &str) -> Result<Self> {
        let manifest: Manifest =
            serde_json::from_str(json).context("service manifest is not valid JSON")?;
        manifest.checked()
    }
}

/// The keys any [`ABI_SECTION`] record may carry beside the one naming its kind.
const SHARED: &[&str] = &["abi_version", "crate"];

/// Refuse a version outside [`MIN_ABI_VERSION`] to [`ABI_VERSION`], or none.
fn spoken(version: Option<u32>) -> Result<()> {
    match version {
        Some(MIN_ABI_VERSION..=ABI_VERSION) => Ok(()),
        version => Err(UnspokenAbi(version).into()),
    }
}

/// The `abi_version` a record names.
fn version_of(record: &serde_json::Value) -> Option<u32> {
    record
        .get("abi_version")
        .and_then(serde_json::Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
}

/// A tool's record in the [`ABI_SECTION`], naming the package it was
/// compiled in.
#[derive(Deserialize)]
struct ToolEntry {
    tool: Box<ToolRecord>,
    /// Checked by [`spoken`] on the raw record, before decoding.
    #[serde(default, rename = "abi_version")]
    _abi_version: Option<u32>,
    #[serde(rename = "crate")]
    krate: String,
}

/// An event's record in the [`ABI_SECTION`].
#[derive(Deserialize)]
struct EventEntry {
    event: EventSpec,
}

/// `value` read as `T`, refused when `deploying` and it holds a field `T`
/// doesn't know, which an image built by a newer crab carries.
fn decode<T: DeserializeOwned>(
    value: serde_json::Value,
    deploying: bool,
    section: &'static str,
) -> Result<T> {
    let mut unknown = None;
    let decoded: T = serde_ignored::deserialize(value, |path| {
        unknown.get_or_insert_with(|| path.to_string());
    })
    .with_context(|| format!("service's {section} is not valid"))?;
    if deploying && let Some(name) = unknown {
        return Err(UnknownPart { section, name }.into());
    }
    Ok(decoded)
}
