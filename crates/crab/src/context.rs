//! Where `crab` sends its calls: a named host, and for Cloud, the token and
//! the person it belongs to. Kept in `~/.crab/contexts.toml`, or given by
//! [`TOKEN`], as CI does. The context [`NODE`] is
//! built in and never kept.

use crate::{cmd::login, node, runtime};
use anyhow::{Context as _, Result, bail};
use crabtalk_sdk::{
    account::{auth::Status, request::DeviceAuthorization},
    client::{Client, Error, Owner},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, fs, io::Write, path::PathBuf};
use tempfile::NamedTempFile;

/// The built-in context: the local node at the address `node.toml` gives.
/// In use when no other is, and no stored context may take its name.
pub const NODE: &str = "node";

/// The file, under `~/.crab`.
const FILE: &str = "contexts.toml";

/// The environment variable naming the directory in place of `~/.crab`.
pub const CONFIG: &str = "CRAB_CONFIG";

/// The environment variable holding a Cloud API key. Set, it is the context in
/// use, on [`HOST`] or [`login::CLOUD`], unless `--context` names another or a
/// local node was chosen.
pub const TOKEN: &str = "CRAB_TOKEN";
/// The Cloud a [`TOKEN`] context talks to.
pub const HOST: &str = "CRAB_HOST";

/// One target.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Context {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The account a Cloud context acts for; a deploy goes to the account its
    /// `[image] name` names. A context without one is a local node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
}

impl Context {
    /// The Cloud context `token` opens on `host`, acting for the person whose
    /// key it is.
    pub fn signed(host: String, token: String) -> Result<Self> {
        let client = Client::new(&host).token(&token);
        let person = runtime::wait(async {
            let id = match client.auth_status().await? {
                Status::ApiKey { key } => key.owner_id,
                Status::Session { account, .. } => account,
                Status::Local { .. } => return Err(Error::Host("a local node takes no key")),
            };
            client.user(&id).await
        })
        .with_context(|| format!("cannot tell whose key this is on {host}"))?;
        Ok(Self {
            host,
            token: Some(token),
            owner: Some(Owner::User(
                person.handle.unwrap_or_else(|| person.id.clone()),
            )),
            account_id: Some(person.id),
        })
    }

    /// The Cloud account `owner` names, a handle or id from an image name:
    /// this context's own account when it is that one, else an org.
    pub fn account(&self, owner: &str) -> Owner {
        self.owner
            .as_ref()
            .filter(|own| own.name() == owner || self.account_id.as_deref() == Some(owner))
            .cloned()
            .unwrap_or_else(|| Owner::Org(owner.to_owned()))
    }

    /// The Cloud whose rates price this context's calls: its host for a Cloud
    /// context, [`login::CLOUD`] for a local node.
    pub fn cloud(&self) -> Client {
        Client::new(match self.owner {
            Some(_) => self.host.clone(),
            None => login::CLOUD.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub host: String,
    pub key: String,
    pub expires_at: i64,
    pub asked: DeviceAuthorization,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mailbox {
    pub host: String,
    pub email: String,
}

/// Every context, and which one is in use.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Contexts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub contexts: BTreeMap<String, Context>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending: BTreeMap<String, Pending>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Mailbox>,
}

impl Contexts {
    /// What the file holds, or nothing when there is none.
    pub fn load() -> Result<Self> {
        let path = path()?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let contexts: Self =
            toml::from_str(&text).with_context(|| format!("{} is not valid", path.display()))?;
        if contexts.contexts.contains_key(NODE) {
            bail!(
                "{} keeps a context named {NODE:?}, a name only the built-in context takes; rename it there",
                path.display()
            );
        }
        Ok(contexts)
    }

    /// Keep `context` as `name`, in place of one already named so.
    pub fn insert(&mut self, name: &str, context: Context) -> Result<()> {
        reserved(name)?;
        self.contexts.insert(name.to_owned(), context);
        Ok(())
    }

    /// Forget context `name`, and stop using it when it was in use.
    pub fn remove(&mut self, name: &str) -> Result<()> {
        reserved(name)?;
        if self.contexts.remove(name).is_none() {
            bail!("no context named {name:?}");
        }
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        Ok(())
    }

    /// Write the file, readable by its owner alone from before it holds a
    /// token.
    pub fn save(&self) -> Result<()> {
        let dir = dir()?;
        let path = dir.join(FILE);
        fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let mut partial = NamedTempFile::new_in(&dir)
            .with_context(|| format!("cannot write {}", path.display()))?;
        partial.write_all(toml::to_string(self)?.as_bytes())?;
        partial
            .persist(&path)
            .with_context(|| format!("cannot write {}", path.display()))?;
        Ok(())
    }

    /// The context `name` names, or the one in use when `name` is `None`.
    pub fn get(&self, name: Option<&str>) -> Result<Context> {
        self.get_from(name, |key| env::var(key).ok())
    }

    /// The name of the context [`Contexts::get`] answers, or `None` when it is
    /// the one [`TOKEN`] holds.
    pub fn chosen<'a>(&'a self, name: Option<&'a str>) -> Option<&'a str> {
        self.chosen_from(name, |key| env::var(key).ok())
    }

    /// [`Contexts::chosen`], reading the environment through `var`.
    pub fn chosen_from<'a>(
        &'a self,
        name: Option<&'a str>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Option<&'a str> {
        if name.is_some() {
            return name;
        }
        let current = self.current.as_deref();
        let local = current.is_some_and(|name| {
            name == NODE || self.contexts.get(name).is_some_and(|at| at.owner.is_none())
        });
        if !local && var(TOKEN).is_some_and(|token| !token.trim().is_empty()) {
            return None;
        }
        Some(current.unwrap_or(NODE))
    }

    /// [`Contexts::get`], reading the environment through `var`.
    pub fn get_from(
        &self,
        name: Option<&str>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Context> {
        let Some(name) = self.chosen_from(name, &var) else {
            let token = var(TOKEN).unwrap_or_default();
            return Context::signed(host(&var), token.trim().to_owned());
        };
        if name == NODE {
            return Ok(Context {
                host: node::Config::load()?.url(),
                token: None,
                account_id: None,
                owner: None,
            });
        }
        match self.contexts.get(name) {
            Some(context) => Ok(context.clone()),
            None => bail!("no context named {name:?}; `crab context ls` lists them"),
        }
    }

    /// The Cloud that prices the calls of context `name`, or of the one in
    /// use, and explains error codes: [`Context::cloud`].
    pub fn cloud(&self, name: Option<&str>) -> Result<Client> {
        if self.chosen(name).is_none() {
            return Ok(Client::new(host(|key| env::var(key).ok())));
        }
        Ok(self.get(name)?.cloud())
    }

    /// Every context by name, the built-in [`NODE`] first, and the name of
    /// the one in use.
    pub fn all(&self) -> Result<(Vec<(String, Context)>, &str)> {
        let mut all = vec![(NODE.to_owned(), self.get(Some(NODE))?)];
        all.extend(
            self.contexts
                .iter()
                .map(|(name, at)| (name.clone(), at.clone())),
        );
        Ok((all, self.current.as_deref().unwrap_or(NODE)))
    }

    /// Name context `old` `new`, keeping it in use when it was.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        reserved(old)?;
        reserved(new)?;
        if self.contexts.contains_key(new) {
            bail!("a context named {new:?} already exists");
        }
        let Some(context) = self.contexts.remove(old) else {
            bail!("no context named {old:?}; `crab context ls` lists them");
        };
        self.contexts.insert(new.to_owned(), context);
        if self.current.as_deref() == Some(old) {
            self.current = Some(new.to_owned());
        }
        Ok(())
    }
}

fn host(var: impl Fn(&str) -> Option<String>) -> String {
    var(HOST).unwrap_or_else(|| login::CLOUD.to_owned())
}

/// Refuse `name` when it is the built-in context's.
pub fn reserved(name: &str) -> Result<()> {
    if name == NODE {
        bail!(
            "{NODE:?} is the built-in context, the local node; it cannot be added, renamed or removed"
        );
    }
    Ok(())
}

/// `~/.crab`, where `crab` keeps its contexts, or the directory [`CONFIG`]
/// names.
pub fn dir() -> Result<PathBuf> {
    if let Some(dir) = env::var_os(CONFIG).filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    Ok(env::home_dir()
        .context("cannot find the home directory")?
        .join(".crab"))
}

fn path() -> Result<PathBuf> {
    Ok(dir()?.join(FILE))
}

impl From<Context> for Client {
    fn from(context: Context) -> Self {
        let client = Client::new(context.host);
        let client = match context.token {
            Some(token) => client.token(token),
            None => client,
        };
        match context.owner {
            Some(owner) => client.owner(owner),
            None => client,
        }
    }
}
