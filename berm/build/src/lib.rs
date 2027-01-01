//! Build a berm service's image.
//!
//! cargo builds the service's `cdylib` for [`TARGET`]. Its `.berm.abi` section
//! holds what the compiler wrote: a record per `#[tool]` and per `#[event]`.
//! The build appends a `.berm.service` section, from the service's package and
//! its `crab.toml`, and a
//! `.berm.kits` section, from each kit it links: each crate cargo compiled for
//! [`TARGET`] in that build, other than the service, with a `crab.toml` beside
//! its `Cargo.toml`. The finished image is written to `<target directory>/berm/<lib name>.wasm`;
//! cargo's own `.wasm` is left as cargo wrote it.

use crate::{
    artifact::Artifact,
    metadata::{ManifestPath, Metadata},
    toolchain::Toolchain,
};
use anyhow::{Context, Result, bail};
use berm_abi::{KITS_SECTION, LOGO_SECTION, SERVICE_SECTION, SKILLS_SECTION, UI_SECTION};
use berm_api::{
    Database, Image, Kit, Manifest, Migration, ServiceRecord,
    logo::Picture,
    project::{self, Project},
    skill::Skills,
    ui,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process,
};

pub use workspace::Workspace;

pub mod fixture;
pub mod source;

mod artifact;
mod metadata;
mod toolchain;
mod workspace;

/// What a service is built for.
pub const TARGET: &str = "wasm32-unknown-unknown";

/// The directory under cargo's target directory the finished images are
/// written to.
const OUT: &str = "berm";

/// Build the service `package` of the workspace `dir` is in, or, without
/// one, the service whose `Cargo.toml` is in `dir`, and answer the path of
/// its finished image.
///
/// One build at a time across processes, on a lock in the target directory.
pub fn build(dir: &Path, package: Option<&str>) -> Result<PathBuf> {
    Builder::new(dir)?.build(package)
}

/// The build tools and packages of the workspace a directory is in, read once
/// for every service built from it.
pub struct Builder {
    dir: PathBuf,
    toolchain: Toolchain,
    metadata: Metadata,
    /// Whether a build runs `[ui] build`; set by default. Unset, it packs the
    /// pages `dist` holds as they are.
    pub ui_build: bool,
}

impl Builder {
    pub fn new(dir: &Path) -> Result<Self> {
        let mut toolchain = Toolchain::new(dir)?;
        toolchain.target(dir)?;
        let metadata = Metadata::read(&toolchain, dir)?;
        Ok(Self {
            dir: dir.to_owned(),
            toolchain,
            metadata,
            ui_build: true,
        })
    }

    /// [`build`] `package`, from the directory the builder was made in.
    pub fn build(&self, package: Option<&str>) -> Result<PathBuf> {
        let Self {
            dir,
            toolchain,
            metadata,
            ui_build,
        } = self;
        let service = metadata.package(dir, package)?;
        let project = Project::read(&service.manifest_path.dir().join(project::FILE))?;
        project.check_service(service.manifest_path.dir())?;
        if !service
            .targets
            .iter()
            .any(|target| target.crate_types.iter().any(|kind| kind == "cdylib"))
        {
            bail!(
                "{} builds no cdylib; a service's Cargo.toml has `[lib] crate-type = [\"cdylib\", \"rlib\"]`",
                service.name
            );
        }
        let skills = project
            .skills(service.manifest_path.dir())
            .map(|dir| Skills::read(&dir))
            .transpose()?
            .unwrap_or_default();
        let named = project.image.as_ref().and_then(|image| image.logo.clone());
        let picture = match named {
            Some(_) => None,
            None => Picture::beside(service.manifest_path.dir())?,
        };
        let mut record = ServiceRecord {
            public: project.image.as_ref().is_some_and(|image| image.public),
            remix: project.image.as_ref().is_some_and(|image| image.remix),
            name: service.name.clone(),
            version: service.version.clone(),
            lang: String::new(),
            description: service.description.clone().unwrap_or_default(),
            homepage: service.homepage.clone().unwrap_or_default(),
            repository: service.repository.clone().unwrap_or_default(),
            readme: match &service.readme {
                Some(readme) => {
                    let path = service.manifest_path.dir().join(readme);
                    fs::read_to_string(&path)
                        .with_context(|| format!("cannot read {}", path.display()))?
                }
                None => String::new(),
            },
            logo: match &picture {
                Some(picture) => Some(picture.logo()?),
                None => named,
            },
            skills: skills.index,
            ui: Vec::new(),
            buffer: project.buffer(),
            deps: project.deps(),
            database: project
                .storage
                .migrations
                .service(service.manifest_path.dir())
                .map(|dir| migrations(&dir))
                .transpose()?,
            caller_storage: project
                .storage
                .migrations
                .caller(service.manifest_path.dir())
                .map(|dir| migrations(&dir))
                .transpose()?,
            database_size: project.storage.size(),
            crons: Default::default(),
            credential_hosts: project.credential_hosts(),
        };

        let out = metadata.target_directory.join(OUT);
        fs::create_dir_all(&out).with_context(|| format!("cannot create {}", out.display()))?;
        let lock = fs::File::create(out.join("build.lock"))?;
        lock.lock()?;

        let spec = format!("{}@{}", service.name, service.version);
        let artifacts = Artifact::build(
            toolchain,
            dir,
            &["--release", "--target", TARGET, "--lib", "-p", &spec],
        )
        .with_context(|| format!("building {}", service.name))?;
        let guest = metadata.target_directory.join(TARGET);
        let built = artifacts
            .iter()
            .filter(|artifact| artifact.manifest_path == service.manifest_path)
            .flat_map(|artifact| &artifact.filenames)
            .find(|file| {
                file.extension()
                    .is_some_and(|extension| extension == "wasm")
            })
            .with_context(|| format!("cargo built no image of {}", service.name))?;
        let bytes = fs::read(built).with_context(|| format!("cannot read {}", built.display()))?;
        let kits = kits(&artifacts, &service.manifest_path, &guest)?;
        record.lang = artifacts
            .iter()
            .filter_map(|artifact| artifact.package().ok())
            .find(|(name, _)| name == "berm-lang")
            .map(|(_, version)| version)
            .unwrap_or_default();

        project.check_credentials(&kits)?;
        let bytes = match skills.content.is_empty() {
            true => bytes,
            false => Image(&bytes).with_section(SKILLS_SECTION, &skills.content)?,
        };
        let bytes = match &picture {
            Some(picture) => Image(&bytes).with_section(LOGO_SECTION, &picture.bytes)?,
            None => bytes,
        };
        let ui = pages(
            &project,
            service.manifest_path.dir(),
            *ui_build,
            &Image(&bytes).with_section(SERVICE_SECTION, &serde_json::to_vec(&record)?)?,
        )?;
        record.ui = ui.index;
        let bytes = match ui.content.is_empty() {
            true => bytes,
            false => Image(&bytes).with_section(UI_SECTION, &ui.content)?,
        };
        let kits = serde_json::to_vec(&kits)?;
        let declared_record = serde_json::to_vec(&record)?;
        let bare = Image(&bytes).with_section(SERVICE_SECTION, &declared_record)?;
        let bare = Image(&bare).with_section(KITS_SECTION, &kits)?;
        let declared = Manifest::try_from(bare.as_slice())
            .with_context(|| format!("{} is not a service", service.name))?;
        if project.storage.size.is_none()
            && project.storage.seed.is_none()
            && declared.accepts_database_size(0)
        {
            record.database_size = 0;
        }
        for (name, cron) in &project.schedules {
            let Some(tool) = declared.tools.iter().find(|tool| tool.name == *name) else {
                bail!("[schedules] names missing tool {name}");
            };
            if !tool.cron {
                bail!("[schedules] names {name}, which is not a cron tool");
            }
            record.crons.insert(name.clone(), cron.clone());
        }
        for tool in declared.tools.iter().filter(|tool| tool.cron) {
            if !record.crons.contains_key(&tool.name) {
                bail!("cron tool {} needs a schedule in [schedules]", tool.name);
            }
        }
        let finished = serde_json::to_vec(&record)?;
        let (bytes, manifest) = match finished == declared_record {
            true => (bare, declared),
            false => {
                let bytes = Image(&bytes).with_section(SERVICE_SECTION, &finished)?;
                let bytes = Image(&bytes).with_section(KITS_SECTION, &kits)?;
                let manifest = Manifest::try_from(bytes.as_slice())
                    .with_context(|| format!("{} is not a service", service.name))?;
                (bytes, manifest)
            }
        };
        crabtalk_sdk::catalog::Catalog::listed()
            .check_manifest(&manifest)
            .map_err(anyhow::Error::msg)?;

        let file = built
            .file_name()
            .context("cargo built an image with no name")?;
        let image = out.join(file);
        let partial = out.join(format!("{}.{}", file.to_string_lossy(), process::id()));
        fs::write(&partial, &bytes)
            .with_context(|| format!("cannot write {}", partial.display()))?;
        fs::rename(&partial, &image)
            .with_context(|| format!("cannot write {}", image.display()))?;
        Ok(image)
    }
}

/// The MCP App pages of the service whose `crab.toml` is in `root`, for its
/// `image` built without them: `crab.d.ts` written in its web project, then
/// `[ui] build` run there when `ui_build`, then every page in its `dist` read.
fn pages(project: &Project, root: &Path, ui_build: bool, image: &[u8]) -> Result<ui::Bundle> {
    let tools = Manifest::accepted(image)?.tools;
    let dir = project.ui.dir(root);
    if dir.is_dir() {
        let path = dir.join(ui::typescript::FILE);
        let declarations = ui::typescript::declarations(&tools);
        if fs::read_to_string(&path).ok().as_deref() != Some(declarations.as_str()) {
            fs::write(&path, declarations)
                .with_context(|| format!("cannot write {}", path.display()))?;
        }
    }
    if let Some(script) = project.ui.build.as_ref().filter(|_| ui_build) {
        if !dir.is_dir() {
            bail!("[ui] build runs in {}, which does not exist", dir.display());
        }
        let status = project
            .ui
            .command(root, script)
            .stdout(io::stderr())
            .status()
            .with_context(|| format!("cannot run `{script}` in {}", dir.display()))?;
        if !status.success() {
            bail!("`{script}` in {} failed: {status}", dir.display());
        }
    }
    let dist = project.ui.dist(root);
    for tool in &tools {
        if let Some(page) = &tool.ui {
            let file = dist.join(format!("{page}.html"));
            if !file.is_file() {
                bail!(
                    "tool {} names ui {page:?}, but {} does not exist",
                    tool.name,
                    file.display()
                );
            }
        }
    }
    match dist.is_dir() {
        true => ui::Bundle::read(&dist, &project.ui.pages),
        false => ui::Bundle::new([], &project.ui.pages),
    }
}

/// Linked packages contribute requirements and migrations, not their deployment settings.
/// Refuse two versions of the same package.
fn kits(artifacts: &[Artifact], service: &ManifestPath, guest: &Path) -> Result<Vec<Kit>> {
    let mut kits: Vec<(&Artifact, String, String)> = Vec::new();
    for artifact in artifacts {
        if &artifact.manifest_path == service
            || !artifact
                .filenames
                .iter()
                .any(|file| file.starts_with(guest))
            || !artifact.manifest_path.dir().join(project::FILE).is_file()
            || kits
                .iter()
                .any(|(seen, ..)| seen.package_id == artifact.package_id)
        {
            continue;
        }
        let (name, version) = artifact.package()?;
        kits.push((artifact, name, version));
    }
    kits.sort_by(|a, b| a.1.cmp(&b.1));
    if let Some(twice) = kits.windows(2).find(|pair| pair[0].1 == pair[1].1) {
        bail!(
            "the service links the kit {} at two versions, {} and {}",
            twice[0].1,
            twice[0].2,
            twice[1].2
        );
    }
    kits.into_iter()
        .map(|(artifact, name, version)| {
            let project = Project::read(&artifact.manifest_path.dir().join(project::FILE))?;
            project.check_credentials(&[])?;
            if artifact
                .target
                .crate_types
                .iter()
                .any(|kind| kind == "cdylib")
            {
                project.check_dependency(artifact.manifest_path.dir())
            } else {
                project.check_kit(artifact.manifest_path.dir())
            }
            .with_context(|| format!("the kit {name}"))?;
            Ok(Kit {
                database: project
                    .storage
                    .migrations
                    .service(artifact.manifest_path.dir())
                    .map(|dir| migrations(&dir))
                    .transpose()?,
                deps: project.deps(),
                id: project.id.clone(),
                name,
                version,
            })
        })
        .collect()
}

/// Read the migrations in `path` in filename order.
fn migrations(path: &Path) -> Result<Database> {
    let unreadable = |e| anyhow::Error::new(e).context(format!("cannot read {}", path.display()));
    let mut read = Vec::new();
    for entry in fs::read_dir(path).map_err(unreadable)? {
        let file = entry.map_err(unreadable)?.path();
        if file.extension().is_none_or(|extension| extension != "sql") {
            continue;
        }
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .with_context(|| format!("{} is not a UTF-8 name", file.display()))?
            .to_owned();
        let sql =
            fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
        read.push(Migration { name, sql });
    }
    read.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Database { migrations: read })
}
