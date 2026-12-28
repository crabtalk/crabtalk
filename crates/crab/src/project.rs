//! A service's or kit's `crab.toml`: reading it, and writing it with its
//! layout kept as written.

use crate::{node, watch::Watch};
use anyhow::{Context, Result, bail};
use berm_api::project::Project;
use berm_build::{Builder, Workspace};
use cargo_toml::{Manifest, Package};
use crabtalk_sdk::client::Client;
use std::path::{self, Path, PathBuf};

/// What the project file beside a service's or kit's `Cargo.toml` is called.
pub const FILE: &str = berm_api::project::FILE;

/// Build the service in `dir` and answer the path of its image. While the
/// local node runs its `[ui] watch`, its pages are packed as that keeps them,
/// with no `[ui] build`.
pub fn build(dir: &Path) -> Result<PathBuf> {
    let mut builder = Builder::new(dir)?;
    let exec_root = node::Config::load()?.exec_root()?;
    if let Some(pid) = Watch::running(&exec_root, dir) {
        eprintln!(
            "ui pages come from the node's `[ui] watch` (pid {pid}); not running `[ui] build`"
        );
        builder.ui_build = false;
    }
    builder.build(None)
}

/// Read the service runtime settings in `dir`.
pub fn read(dir: &Path) -> Result<Project> {
    let path = dir.join(FILE);
    let project = Project::read(&path)?;
    Ok(project)
}

/// Explicit names, or the current directory's services selected as by
/// `crab deploy`: on Cloud as `account/service`, as `[image] name` names them.
/// Fails when none are selected.
pub fn selected(client: &Client, names: &[String]) -> Result<Vec<String>> {
    if !names.is_empty() {
        return Ok(names.to_vec());
    }
    let selected = Selection::read(Path::new("."), &[], false)?;
    let names = selected
        .services
        .iter()
        .map(|service| {
            let name = service.name()?;
            Ok(match client.owner {
                Some(_) => format!("{}/{name}", service.account()?),
                None => name.to_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if names.is_empty() {
        bail!("no service here; name one");
    }
    Ok(names)
}

pub struct Service {
    pub dir: PathBuf,
    pub project: Project,
    pub package: Option<Package>,
}

impl Service {
    pub fn read(dir: &Path) -> Result<Self> {
        let project = read(dir)?;
        project.check_service(dir)?;
        let manifest = dir.join("Cargo.toml");
        let package = if manifest.is_file() {
            Manifest::from_path(path::absolute(&manifest)?)
                .with_context(|| format!("cannot read {}", manifest.display()))?
                .package
        } else {
            None
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            project,
            package,
        })
    }

    pub fn name(&self) -> Result<&str> {
        let package = self
            .package
            .as_ref()
            .map_or("", |package| package.name.as_str());
        let name = self.project.instance(package);
        if name.is_empty() {
            bail!(
                "{} has neither an image address nor a Cargo package",
                self.dir.display()
            );
        }
        Ok(name)
    }

    /// The Cloud account `[image] name` names.
    pub fn account(&self) -> Result<&str> {
        let Some(image) = &self.project.image else {
            bail!(
                "{}: on Cloud a service belongs to the account its [image] name names, as name = \"account/service\"",
                self.dir.display()
            );
        };
        Ok(&image.name.owner)
    }

    pub fn version(&self) -> Result<String> {
        if let Some(version) = self
            .project
            .image
            .as_ref()
            .and_then(|image| image.name.version.as_ref())
        {
            return Ok(version.to_string());
        }
        self.package
            .as_ref()
            .map(|package| package.version().to_string())
            .with_context(|| {
                format!(
                    "{}: image needs an exact :version without Cargo.toml",
                    self.dir.display()
                )
            })
    }

    pub fn source_version(&self) -> Result<String> {
        let package = self
            .package
            .as_ref()
            .context("a source build needs Cargo.toml")?;
        let version = package.version().to_string();
        if let Some(pinned) = self
            .project
            .image
            .as_ref()
            .and_then(|image| image.name.version.as_ref())
            && pinned.to_string() != version
        {
            bail!("image version {pinned} differs from Cargo package version {version}");
        }
        Ok(version)
    }
}

pub struct Selection {
    pub project: Option<String>,
    pub services: Vec<Service>,
}

impl Selection {
    pub fn read(dir: &Path, named: &[String], building: bool) -> Result<Self> {
        let mut here = None;
        if named.is_empty() && dir.join(FILE).is_file() {
            let service = Service::read(dir)?;
            if !building && service.project.image.is_some() {
                return Ok(Self {
                    project: None,
                    services: vec![service],
                });
            }
            if service.package.is_none() {
                bail!("a source build needs Cargo.toml in {}", dir.display());
            }
            here = dir.canonicalize().ok().map(|at| (at, service));
        }
        let workspace = Workspace::read(dir, named)?;
        let project = workspace
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .with_context(|| format!("{} names no project", workspace.root.display()))?
            .to_owned();
        let services = workspace
            .services
            .iter()
            .map(|dir| {
                match here.take_if(|(at, _)| dir.canonicalize().is_ok_and(|dir| dir == *at)) {
                    Some((_, service)) => Ok(Service {
                        dir: dir.clone(),
                        ..service
                    }),
                    None => Service::read(dir),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            project: Some(project),
            services,
        })
    }
}
