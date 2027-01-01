//! A service's or a kit's project file, [`FILE`], beside its `Cargo.toml`.

use crate::{
    DEFAULT_BUFFER, Deps, Http, Kit, host, logo::Logo, project::credential::Declaration,
    reference::Reference, ui,
};
use anyhow::{Context, Result, bail};
use bytesize::ByteSize;
use regex::Regex;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
};
use url::Url;

pub mod credential;

/// What the project file is called.
pub const FILE: &str = "crab.toml";

/// A key [`FILE`] holds that this crab doesn't know.
#[derive(Debug)]
pub struct UnknownKey(pub String);

impl fmt::Display for UnknownKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown key `{}`", self.0)
    }
}

impl std::error::Error for UnknownKey {}

/// A service image's declarations. A library declares only `id`,
/// `[credentials]`, `[http]` and
/// `[storage] migrations`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// A linked package's migration ID, 32 lowercase hex digits. A reusable
    /// stateful service declares one alongside its deployment name.
    #[serde(default)]
    pub id: Option<String>,
    /// Whether `crab deploy` over a directory holding it deploys it; naming
    /// it, by its own directory or `-p`, deploys it either way.
    #[serde(default = "Project::deployed")]
    pub deploy: bool,
    #[serde(default)]
    pub image: Option<Image>,
    #[serde(default)]
    pub schedules: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_resources: bool,
    /// Secrets it names in `{secret:NAME}`, grouped by what a person sets up
    /// to get them, by id.
    #[serde(default)]
    pub credentials: BTreeMap<String, Declaration>,
    /// The most bytes a call's arguments, and a tool's result, may hold;
    /// [`DEFAULT_BUFFER`] when absent.
    #[serde(default)]
    pub buffer: Option<usize>,
    #[serde(default)]
    pub http: Http,
    /// Each var's value, by name; an empty one a remix must set.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub storage: Storage,
    #[serde(default)]
    pub ui: Ui,
    /// What plugin marketplaces list; `crab build` writes the service's plugin
    /// bundle only when it is present.
    #[serde(default)]
    pub listing: Option<Listing>,
}

/// `[listing]` of `crab.toml`: what a plugin marketplace lists beside the
/// package's name, description and homepage and the image's logo and skills.
/// Each URL is HTTPS.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Listing {
    /// A one-line description, at most [`Listing::TAGLINE`] characters.
    pub tagline: Option<String>,
    /// The marketplace category, such as `"Productivity"`.
    pub category: Option<String>,
    pub privacy: Option<Url>,
    pub terms: Option<Url>,
    pub support: Option<Url>,
    /// Requests the service should decline: a marketplace's negative review
    /// cases.
    pub declines: Vec<String>,
}

impl Listing {
    /// The most characters [`Listing::tagline`] holds, ChatGPT's short
    /// description limit.
    pub const TAGLINE: usize = 30;
}

/// `[ui]` of `crab.toml`: the web project its MCP App pages are built in.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
    /// The web project, relative to `crab.toml`; [`UI`] when absent.
    pub dir: Option<PathBuf>,
    /// The built pages, relative to `dir`; [`UI_DIST`] when absent. Every
    /// `{page}.html` directly in it is packed.
    pub dist: Option<PathBuf>,
    /// Run in `dir` by `crab build` before the pages are packed.
    pub build: Option<String>,
    /// Run in `dir` beside the node by `crab node start --ui-dir`, rewriting `dist`
    /// as sources change.
    pub watch: Option<String>,
    /// Each page's metadata and CSP allowlists, by page name.
    pub pages: BTreeMap<String, ui::Meta>,
}

/// A service's web project, beside its `crab.toml`, unless `[ui] dir` names
/// another.
pub const UI: &str = "ui";

/// A service's built pages, in its web project, unless `[ui] dist` names
/// another.
pub const UI_DIST: &str = "dist";

impl Ui {
    /// The web project of the service whose `crab.toml` is in `root`.
    pub fn dir(&self, root: &Path) -> PathBuf {
        root.join(self.dir.as_deref().unwrap_or(Path::new(UI)))
    }

    /// The built pages of the service whose `crab.toml` is in `root`.
    pub fn dist(&self, root: &Path) -> PathBuf {
        self.dir(root)
            .join(self.dist.as_deref().unwrap_or(Path::new(UI_DIST)))
    }

    /// `script`, as `[ui] build` or `watch` holds it, run by the platform's
    /// shell in [`Ui::dir`].
    pub fn command(&self, root: &Path, script: &str) -> Command {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd");
            command.args(["/C", script]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        };
        command.current_dir(self.dir(root));
        command
    }
}

/// `[storage]` of `crab.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Storage {
    /// What the service's database may hold, such as `"2GiB"`, from
    /// [`host::MIN_DATABASE_SIZE`] to [`host::MAX_DATABASE_SIZE`] bytes;
    /// [`host::DATABASE_SIZE`] when absent.
    pub size: Option<ByteSize>,
    /// A SQLite database, relative to `crab.toml`, a service on Cloud with no
    /// database yet starts from, such as one the local host filled.
    pub seed: Option<PathBuf>,
    pub migrations: Migrations,
}

/// `[storage.migrations]`: directories of `*.sql` migrations, relative to
/// `crab.toml`, each applied in name order.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Migrations {
    /// The service's own database; [`SERVICE_MIGRATIONS`] when absent.
    pub service: Option<PathBuf>,
    /// Each caller's database; [`CALLER_MIGRATIONS`] when absent.
    pub caller: Option<PathBuf>,
}

/// Where a service's own database migrations are unless `[storage.migrations]`
/// names another directory.
pub const SERVICE_MIGRATIONS: &str = "migrations/service";

/// Where a service's caller database migrations are unless
/// `[storage.migrations]` names another directory.
pub const CALLER_MIGRATIONS: &str = "migrations/caller";

impl Migrations {
    /// The directory of the service database's migrations for the `crab.toml`
    /// in `dir`: the one named, or [`SERVICE_MIGRATIONS`] when that is a
    /// directory. `None` means it keeps no tables.
    pub fn service(&self, dir: &Path) -> Option<PathBuf> {
        at(dir, self.service.as_deref(), SERVICE_MIGRATIONS)
    }

    /// The directory of each caller database's migrations for the `crab.toml`
    /// in `dir`: the one named, or [`CALLER_MIGRATIONS`] when that is a
    /// directory. `None` means it has no caller storage.
    pub fn caller(&self, dir: &Path) -> Option<PathBuf> {
        at(dir, self.caller.as_deref(), CALLER_MIGRATIONS)
    }
}

/// `named` under `dir`, or `default` under `dir` when that is a directory.
fn at(dir: &Path, named: Option<&Path>, default: &str) -> Option<PathBuf> {
    match named {
        Some(path) => Some(dir.join(path)),
        None => Some(dir.join(default)).filter(|path| path.is_dir()),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub name: Reference,
    /// Its logo's address, in place of a [`crate::logo::Picture`] beside
    /// `crab.toml`.
    #[serde(default)]
    pub logo: Option<Logo>,
    #[serde(default)]
    pub public: bool,
    /// Whether other accounts may remix it.
    #[serde(default)]
    pub remix: bool,
    /// The directory of its skills, relative to `crab.toml`; [`SKILLS`] when
    /// absent.
    #[serde(default)]
    pub skills: Option<PathBuf>,
}

/// The directory of a service's skills, beside its `crab.toml`, unless
/// `[image] skills` names another.
pub const SKILLS: &str = "skills";

impl Project {
    fn deployed() -> bool {
        true
    }

    /// The project file at `path`.
    pub fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("no {}", path.display()))?;
        let parsed = || format!("cannot parse {}", path.display());
        let mut unknown = None;
        let toml = toml::Deserializer::parse(&text).with_context(parsed)?;
        let project: Self = serde_ignored::deserialize(toml, |key| {
            unknown.get_or_insert_with(|| key.to_string());
        })
        .with_context(parsed)?;
        if let Some(key) = unknown {
            return Err(UnknownKey(key)).with_context(parsed);
        }
        if let Some(image) = &project.image
            && image.remix
            && !image.public
        {
            bail!("{}: image.remix needs image.public", path.display());
        }
        if let Some(listing) = &project.listing {
            if project.image.is_none() {
                bail!("{}: [listing] needs [image] name", path.display());
            }
            for (key, url) in [
                ("privacy", &listing.privacy),
                ("terms", &listing.terms),
                ("support", &listing.support),
            ] {
                if url.as_ref().is_some_and(|url| url.scheme() != "https") {
                    bail!("{}: listing.{key} must be an HTTPS URL", path.display());
                }
            }
            if listing
                .tagline
                .as_ref()
                .is_some_and(|tagline| tagline.chars().count() > Listing::TAGLINE)
            {
                bail!(
                    "{}: listing.tagline is past {} characters",
                    path.display(),
                    Listing::TAGLINE
                );
            }
        }
        let deps = project.deps();
        let secrets = &deps.secrets;
        if let Some((_, name)) = secrets
            .iter()
            .enumerate()
            .find(|(at, name)| secrets[..*at].contains(name))
        {
            bail!("{} declares the secret {name} twice", path.display());
        }
        if project.vars.len() > Deps::VARS {
            bail!(
                "{} declares {} vars, past the {}",
                path.display(),
                project.vars.len(),
                Deps::VARS
            );
        }
        for (name, value) in &project.vars {
            if !Deps::var_name(name) {
                bail!(
                    "{}: vars.{name} is not 1 to 64 ASCII letters, digits or `_`",
                    path.display()
                );
            }
            if value.len() > Deps::VAR_BYTES {
                bail!(
                    "{}: vars.{name}'s value is past {} bytes",
                    path.display(),
                    Deps::VAR_BYTES
                );
            }
        }
        for (id, credential) in &project.credentials {
            for secret in credential.secrets.iter().flatten() {
                if let Some(pattern) = &secret.pattern
                    && let Err(e) = Regex::new(pattern)
                {
                    bail!(
                        "{}: credentials.{id}: {}'s pattern is not a regular expression: {e}",
                        path.display(),
                        secret.name
                    );
                }
            }
            if let Err(why) =
                crate::Credential::check_hosts(credential.hosts.as_deref().unwrap_or_default())
                    .and_then(|()| credential.check_oauth())
                    .and_then(|()| credential.credential(id).check_oauth())
            {
                bail!("{}: credentials.{id}: {why}", path.display());
            }
        }
        for (id, credential) in &project.credentials {
            for host in credential.hosts.iter().flatten() {
                if project.http.fetch.contains(host) {
                    bail!(
                        "`{host}` is already allowed by credential `{id}`; remove it from `[http] fetch`."
                    );
                }
            }
        }
        for schedule in project.schedules.values() {
            crate::schedule::parse(schedule)?;
        }
        for (page, meta) in &project.ui.pages {
            let at = || format!("{}: ui.pages.{page}", path.display());
            ui::check_name(page).with_context(at)?;
            meta.csp.check().with_context(at)?;
        }
        deps.check_secret_declarations()?;
        Ok(project)
    }

    pub fn instance<'a>(&'a self, package: &'a str) -> &'a str {
        self.image
            .as_ref()
            .map_or(package, |image| image.name.name.as_str())
    }

    /// The directory of the skills of the service whose `crab.toml` is in
    /// `dir`: the one `[image] skills` names, or [`SKILLS`] when that is a
    /// directory. `None` means it carries none.
    pub fn skills(&self, dir: &Path) -> Option<PathBuf> {
        match self.image.as_ref().and_then(|image| image.skills.as_ref()) {
            Some(path) => Some(dir.join(path)),
            None => Some(dir.join(SKILLS)).filter(|path| path.is_dir()),
        }
    }

    /// Validate a service's `crab.toml`, in `dir`.
    pub fn check_service(&self, dir: &Path) -> Result<()> {
        if self.id.is_some() {
            self.check_dependency(dir)?;
        }
        Ok(())
    }

    pub fn deps(&self) -> Deps {
        let mut http = self.http.clone();
        for host in self
            .credentials
            .values()
            .flat_map(|credential| credential.hosts.iter().flatten())
        {
            if !http.fetch.contains(host) {
                http.fetch.push(host.clone());
            }
        }
        let credentials: BTreeMap<_, _> = self
            .credentials
            .iter()
            .filter(|(_, credential)| !credential.hosts_only())
            .map(|(id, credential)| (id.clone(), credential.credential(id)))
            .collect();
        Deps {
            http,
            secret_resources: self.secret_resources,
            secrets: credentials
                .values()
                .flat_map(|credential: &crate::Credential| {
                    credential.secrets.iter().map(|secret| secret.name.clone())
                })
                .collect(),
            credentials,
            vars: self.vars.clone(),
        }
    }

    pub fn credential_hosts(&self) -> BTreeMap<String, Vec<String>> {
        self.credentials
            .iter()
            .filter(|(_, credential)| credential.hosts_only())
            .map(|(id, credential)| (id.clone(), credential.hosts.clone().unwrap_or_default()))
            .collect()
    }

    pub fn check_credentials(&self, kits: &[Kit]) -> Result<()> {
        for (id, declaration) in &self.credentials {
            if let Some(kit) = kits
                .iter()
                .find(|kit| kit.deps.credentials.contains_key(id))
            {
                if !declaration.hosts_only() {
                    bail!(
                        "credential `{id}` is declared by kit `{}`; set only `hosts`.",
                        kit.name
                    );
                }
            } else if declaration.title.is_none()
                || (declaration.secrets.is_none()
                    && declaration.google.is_none()
                    && declaration.oauth.is_none())
            {
                bail!("credential `{id}` has no title or secrets, and no linked kit declares it.");
            }
        }
        Ok(())
    }

    /// The most bytes a call's arguments, and a tool's result, may hold.
    pub fn buffer(&self) -> usize {
        self.buffer.unwrap_or(DEFAULT_BUFFER)
    }

    /// Refuse what only a service declares, for a kit's `crab.toml`, in `dir`.
    pub fn check_kit(&self, dir: &Path) -> Result<()> {
        let service_only = [
            ("image", self.image.is_some()),
            ("schedules", !self.schedules.is_empty()),
            ("buffer", self.buffer.is_some()),
            ("vars", !self.vars.is_empty()),
            ("ui", self.ui != Ui::default()),
            ("storage.size", self.storage.size.is_some()),
            ("storage.seed", self.storage.seed.is_some()),
            (
                "caller migrations",
                self.storage.migrations.caller(dir).is_some(),
            ),
        ];
        let declared: Vec<&str> = service_only
            .iter()
            .filter(|(_, set)| *set)
            .map(|(key, _)| *key)
            .collect();
        if !declared.is_empty() {
            bail!(
                "a kit declares only id, [credentials], [http] and its service migrations, not {}",
                declared.join(", ")
            );
        }
        self.check_dependency(dir)
    }

    /// Validate a linked package's migration identity, its `crab.toml` in
    /// `dir`. Deployment settings stay with its own image.
    pub fn check_dependency(&self, dir: &Path) -> Result<()> {
        match &self.id {
            None if self.storage.migrations.service(dir).is_some() => {
                bail!("a kit keeping tables declares its id")
            }
            Some(id)
                if id.len() != 32
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                bail!("a kit's id is 32 lowercase hex digits, not {id}")
            }
            _ => Ok(()),
        }
    }
}

impl Storage {
    /// What the service's database may hold, in bytes.
    pub fn size(&self) -> u64 {
        self.size.map_or(host::DATABASE_SIZE, |size| size.0)
    }
}
