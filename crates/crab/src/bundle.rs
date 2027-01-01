//! A service's plugin bundle: the directory the plugin marketplaces take,
//! written by `crab build` beside the image when `crab.toml` has `[listing]`.
//!
//! One directory carries every format: Agent Plugins 1.1.0 (`plugin.json`,
//! `mcp.json`) with ChatGPT's listing under `extensions["com.openai"]`, Claude
//! Code (`.claude-plugin/plugin.json`, `.mcp.json`), which Grok Build also
//! reads, and Antigravity (`.antigravity-plugin/plugin.json`,
//! `mcp_config.json`).

use crate::runtime;
use anyhow::{Context, Result, bail};
use berm_api::{
    Manifest, ToolSpec, logo::Picture, project::Listing, reference::Reference, skill::Skills,
};
use serde_json::{Map, Value, json};
use std::{fs, path::Path};

/// The directory beside the image that holds each service's bundle, by name.
pub const DIR: &str = "bundle";

/// The domain each service's own MCP server is under, at `{owner}.{APPS}/{name}`.
const APPS: &str = "crabtalk.app";

/// Cloud's OAuth authorization server for every service's MCP server.
const AUTH: &str = "https://mcp.crabtalk.ai";

const AGENT_PLUGINS: &str = "https://agent-plugins.org/schemas/1.1.0";
const ANTIGRAVITY: &str = "https://antigravity.google/schemas/v1/plugin.json";

/// ChatGPT reviews this many positive and negative cases.
const POSITIVE: usize = 5;
const NEGATIVE: usize = 3;

/// The most suggested prompts ChatGPT and Antigravity show.
const PROMPTS: usize = 3;

/// ChatGPT's longest display name.
const DISPLAY_NAME: usize = 30;

/// The fewest words Claude's plugin directory takes in a README.
const README: usize = 40;

/// The terms a package's `Cargo.toml` puts it under.
pub enum License {
    /// `license`, an SPDX expression.
    Spdx(String),
    /// What `license-file` holds.
    File(Vec<u8>),
}

pub struct Bundle<'a> {
    pub reference: &'a Reference,
    pub manifest: &'a Manifest,
    pub listing: &'a Listing,
    pub license: Option<License>,
    pub skills: Skills,
    /// The logo's bytes and file extension.
    pub logo: Option<(Vec<u8>, &'static str)>,
}

impl<'a> Bundle<'a> {
    /// The bundle of the image `bytes`, its logo the one the image carries,
    /// else fetched from `[image] logo`. A logo that cannot be fetched is left
    /// out, and reported as missing.
    pub fn new(
        reference: &'a Reference,
        manifest: &'a Manifest,
        listing: &'a Listing,
        license: Option<License>,
        bytes: &[u8],
    ) -> Result<Self> {
        let logo = match Picture::from_image(bytes)? {
            Some(picture) => Some((picture.bytes, picture.kind.extension())),
            None => manifest.logo.as_ref().and_then(|url| {
                fetch(url.as_str())
                    .inspect_err(|e| eprintln!("cannot fetch the logo {url}: {e:#}"))
                    .ok()
            }),
        };
        Ok(Self {
            reference,
            manifest,
            listing,
            license,
            skills: Skills::from_image(manifest, bytes)?,
            logo,
        })
    }

    /// The service's own MCP server.
    pub fn endpoint(&self) -> String {
        format!(
            "https://{}.{APPS}/{}",
            self.reference.owner, self.reference.name
        )
    }

    /// Replace `dir` with the bundle.
    pub fn write(&self, dir: &Path) -> Result<()> {
        if dir.exists() {
            fs::remove_dir_all(dir).with_context(|| format!("cannot clear {}", dir.display()))?;
        }
        let name = &self.reference.name;
        let endpoint = self.endpoint();
        let logo = self
            .logo
            .as_ref()
            .map(|(_, ext)| format!("assets/logo.{ext}"));
        let local = logo.as_ref().map(|path| format!("./{path}"));
        let author = json!({ "name": self.reference.owner });
        let homepage = text(&self.manifest.homepage);
        let repository = text(&self.manifest.repository);
        let description = text(&self.manifest.description);
        let privacy = self.listing.privacy.as_ref().map(|url| url.as_str());
        let terms = self.listing.terms.as_ref().map(|url| url.as_str());
        let support = self.listing.support.as_ref().map(|url| url.as_str());
        let prompts = self.prompts();
        let license = match &self.license {
            Some(License::Spdx(expression)) => Some(expression),
            _ => None,
        };

        let positive: Vec<Value> = self
            .tools()
            .flat_map(|tool| tool.prompts.iter().map(move |prompt| (tool, prompt)))
            .take(POSITIVE)
            .map(|(tool, prompt)| {
                json!({
                    "description": tool.title.as_deref().unwrap_or(&tool.name),
                    "prompt": prompt,
                    "tools_triggered": [tool.name],
                    "expected_behavior": tool.description,
                })
            })
            .collect();
        let negative: Vec<Value> = self
            .listing
            .declines
            .iter()
            .take(NEGATIVE)
            .map(|prompt| json!({ "description": prompt, "prompt": prompt }))
            .collect();
        let capabilities: Vec<&str> = self
            .tools()
            .filter_map(|tool| tool.title.as_deref())
            .collect();

        let files = [
            (
                "plugin.json",
                json!({
                    "$schema": format!("{AGENT_PLUGINS}/plugin.schema.json"),
                    "name": name,
                    "version": self.manifest.version,
                    "displayName": name,
                    "description": description,
                    "homepage": homepage,
                    "repository": repository,
                    "privacyPolicyUrl": privacy,
                    "termsOfServiceUrl": terms,
                    "author": author,
                    "extensions": { "com.openai": {
                        "interface": {
                            "displayName": name,
                            "shortDescription": self.tagline(),
                            "longDescription": description,
                            "developerName": self.reference.owner,
                            "category": self.listing.category,
                            "capabilities": capabilities,
                            "websiteURL": homepage,
                            "supportURL": support,
                            "privacyPolicyURL": privacy,
                            "termsOfServiceURL": terms,
                            "defaultPrompt": prompts,
                            "logo": local,
                            "composerIcon": local,
                        },
                        "review": {
                            "test_cases": { "positive": positive, "negative": negative },
                        },
                    }},
                }),
            ),
            (
                "mcp.json",
                json!({
                    "$schema": format!("{AGENT_PLUGINS}/mcp.schema.json"),
                    "mcpServers": { name: {
                        "type": "streamable-http",
                        "url": endpoint,
                        "extensions": { "com.openai": { "auth": self.auth() } },
                    }},
                }),
            ),
            (
                ".claude-plugin/plugin.json",
                json!({
                    "name": name,
                    "displayName": name,
                    "version": self.manifest.version,
                    "description": description,
                    "homepage": homepage,
                    "repository": repository,
                    "author": author,
                    "icon": local,
                    "license": license,
                    "documentationUrl": homepage,
                    "supportUrl": support,
                    "privacyPolicyUrl": privacy,
                    "termsOfServiceUrl": terms,
                }),
            ),
            (
                ".mcp.json",
                json!({ "mcpServers": { name: { "type": "streamable-http", "url": endpoint } } }),
            ),
            (
                ".antigravity-plugin/plugin.json",
                json!({
                    "$schema": ANTIGRAVITY,
                    "name": name,
                    "displayName": name,
                    "description": description,
                    "version": self.manifest.version,
                    "logo": logo,
                    "suggestedPrompts": prompts,
                    "author": author,
                    "homepage": homepage,
                    "repository": repository,
                }),
            ),
            (
                "mcp_config.json",
                json!({ "mcpServers": { name: { "url": endpoint } } }),
            ),
        ];
        for (path, value) in files {
            let path = dir.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut text = serde_json::to_string_pretty(&prune(value))?;
            text.push('\n');
            fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
        }
        if let (Some((bytes, _)), Some(path)) = (&self.logo, &logo) {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().context("logo path has a parent")?)?;
            fs::write(path, bytes)?;
        }
        if let Some(License::File(text)) = &self.license {
            fs::write(dir.join("LICENSE"), text)?;
        }
        if !self.manifest.readme.is_empty() {
            fs::write(dir.join("README.md"), &self.manifest.readme)?;
        }
        self.skills.write(&dir.join("skills"))?;
        Ok(())
    }

    /// What each marketplace still needs before a submission, by marketplace.
    /// An empty list is ready.
    pub fn missing(&self) -> Vec<(&'static str, Vec<String>)> {
        let name = &self.reference.name;
        let logo = self
            .logo
            .is_none()
            .then(|| "a logo (logo.svg beside crab.toml)".to_owned());
        let homepage = self
            .manifest
            .homepage
            .is_empty()
            .then(|| "a homepage (Cargo.toml)".to_owned());
        let description = self
            .manifest
            .description
            .is_empty()
            .then(|| "a description (Cargo.toml)".to_owned());
        let privacy = self
            .listing
            .privacy
            .is_none()
            .then(|| "listing.privacy".to_owned());
        let terms = self
            .listing
            .terms
            .is_none()
            .then(|| "listing.terms".to_owned());
        let support = self
            .listing
            .support
            .is_none()
            .then(|| "listing.support".to_owned());
        let prompts = self.tools().map(|tool| tool.prompts.len()).sum::<usize>();
        let kebab = name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });

        let chatgpt = [
            logo.clone(),
            homepage.clone(),
            description.clone(),
            privacy.clone(),
            terms.clone(),
            support.clone(),
            self.listing
                .category
                .is_none()
                .then(|| "listing.category".to_owned()),
            self.tagline().is_none().then(|| {
                format!(
                    "listing.tagline (the description is past {} characters)",
                    Listing::TAGLINE
                )
            }),
            (name.chars().count() > DISPLAY_NAME)
                .then(|| format!("a name of at most {DISPLAY_NAME} characters")),
            (prompts < POSITIVE).then(|| format!("{} more tool prompts", POSITIVE - prompts)),
            (self.listing.declines.len() < NEGATIVE).then(|| {
                format!(
                    "{} more listing.declines",
                    NEGATIVE - self.listing.declines.len()
                )
            }),
        ];
        let words = self
            .manifest
            .readme
            .split_whitespace()
            .filter(|word| word.contains(char::is_alphanumeric))
            .count();
        let claude = [
            logo.clone(),
            homepage,
            self.license
                .is_none()
                .then(|| "a license (Cargo.toml)".to_owned()),
            (words < README).then(|| format!("a README of at least {README} words")),
            privacy,
            terms,
            support,
            ["claude", "anthropic"]
                .iter()
                .any(|reserved| name == reserved || name.starts_with(&format!("{reserved}-")))
                .then(|| "a name not starting with claude or anthropic".to_owned()),
        ];
        let antigravity = [
            logo,
            description,
            (prompts == 0).then(|| "a tool prompt".to_owned()),
            (!kebab).then(|| "a name of lowercase words joined by `-`".to_owned()),
        ];
        let grok = [(!kebab).then(|| "a name of lowercase words joined by `-`".to_owned())];
        vec![
            ("ChatGPT", chatgpt.into_iter().flatten().collect()),
            ("Claude", claude.into_iter().flatten().collect()),
            ("Antigravity", antigravity.into_iter().flatten().collect()),
            ("Grok", grok.into_iter().flatten().collect()),
        ]
    }

    /// The tools a caller reaches.
    fn tools(&self) -> impl Iterator<Item = &ToolSpec> {
        self.manifest
            .tools
            .iter()
            .filter(|tool| tool.public && !tool.deprecated && !tool.socket)
    }

    /// The suggested prompts: the tools' first ones a marketplace takes.
    fn prompts(&self) -> Vec<&str> {
        self.tools()
            .flat_map(|tool| &tool.prompts)
            .map(String::as_str)
            .take(PROMPTS)
            .collect()
    }

    /// `[listing] tagline`, else a description short enough to stand for it.
    fn tagline(&self) -> Option<&str> {
        self.listing.tagline.as_deref().or_else(|| {
            let description = &self.manifest.description;
            (!description.is_empty() && description.chars().count() <= Listing::TAGLINE)
                .then_some(description.as_str())
        })
    }

    /// ChatGPT's auth declaration: none when every tool is anonymous, OAuth
    /// through Cloud when none is, mixed otherwise.
    fn auth(&self) -> Value {
        let (anonymous, signed): (Vec<_>, Vec<_>) = self.tools().partition(|tool| tool.anonymous);
        let kind = match (anonymous.is_empty(), signed.is_empty()) {
            (_, true) => return json!({ "type": "none" }),
            (true, false) => "oauth",
            (false, false) => "mixed",
        };
        json!({
            "type": kind,
            "authorizationUrl": format!("{AUTH}/auth/authorize"),
            "tokenUrl": format!("{AUTH}/auth/token"),
            "registrationUrl": format!("{AUTH}/auth/register"),
            "client": { "mode": "dcr" },
        })
    }
}

/// `value`, unless empty.
fn text(value: &str) -> Option<&str> {
    (!value.is_empty()).then_some(value)
}

/// `value` without its nulls, empty arrays and empty objects, at any depth.
fn prune(value: Value) -> Value {
    let empty = |value: &Value| match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    };
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, prune(value)))
                .filter(|(_, value)| !empty(value))
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(prune)
                .filter(|value| !empty(value))
                .collect(),
        ),
        value => value,
    }
}

/// The image at `url` and the extension its type is saved under.
fn fetch(url: &str) -> Result<(Vec<u8>, &'static str)> {
    let response = runtime::wait(reqwest::get(url))?.error_for_status()?;
    let kind = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let ext = match kind.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        other => bail!("it is {other:?}, not PNG, JPEG, WebP or SVG"),
    };
    let bytes = runtime::wait(response.bytes())?;
    Ok((bytes.to_vec(), ext))
}
