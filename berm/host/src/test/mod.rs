//! A host for tests: a service's built image runs under the real engine,
//! against edges the test holds. Fetches answer what the test arranged, images
//! are bytes it handed in, there are no peers, secrets are what it granted,
//! each service signs with a key generated on first use, and the clock stands
//! where it set it. Wakes are fired by the test.
//!
//! ```ignore
//! let host = TestHost::open(0).await?;
//! host.arrange("GET", "https://example.com/feed", 200, feed);
//! host.deploy("feeds", &berm_host::test::build("feeds")?).await?;
//! host.call("feeds", "start", b"{}").await?;
//! for (wake, ran) in host.fire().await? { /* … */ }
//! let logs = host.logs("feeds", Some("Item")).await?;
//! ```

pub use berm::User;

use crate::{
    Installed,
    api::outside::Layers,
    env::{Alone, Clock, Edges, Holder},
    fixture::Http,
    host::{self, Host},
    state::service,
    wake::table,
};
use anyhow::{Context, Result, bail};
use berm::{
    Client, Enter, Meter, Service,
    syscall::{
        http::{Request, Response},
        sql::Statement,
    },
};
use berm_api::{
    Logged, Manifest, Output, digest,
    host::{DATABASE_SIZE, Deploy, Page, Watch},
};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::MutexGuard;

/// Compiled code every test host shares, under the system temp directory;
/// Wasmtime keys entries by content.
pub const CACHE: &str = "berm-test-cache";

mod clock;
mod env;
pub mod image;
mod images;
mod secrets;

/// The edges of a [`TestHost`].
#[derive(Clone)]
pub struct Test;

/// A host whose state lives in a directory of its own, removed when it drops.
pub struct TestHost {
    /// The host itself, for what this does not wrap.
    pub host: Host<Test>,
    pub fetch: Http,
    images: Given,
    secrets: Granted,
    clock: Manual,
    dir: PathBuf,
    config: crate::Config,
    enter: Option<Enter>,
    layers: Layers,
}

/// A test host's edges.
fn edges(
    fetch: &Http,
    images: &Given,
    secrets: &Granted,
    clock: &Manual,
    enter: Option<Enter>,
    layers: Layers,
) -> Edges<Test> {
    Edges {
        fetch: fetch.clone(),
        images: images.clone(),
        peers: Alone,
        secrets: secrets.clone(),
        layers,
        enter,
        observe: (),
        clock: clock.clone(),
    }
}

/// A host over the state in `dir`, sized by `config`.
async fn opened(dir: &Path, config: &crate::Config, edges: Edges<Test>) -> Result<Host<Test>> {
    let config = crate::Config {
        databases: dir.join("databases"),
        cache_dir: config
            .cache_dir
            .clone()
            .or_else(|| Some(std::env::temp_dir().join(CACHE))),
        ..config.clone()
    };
    Host::open(&dir.join("host.db"), &config, edges).await
}

/// How one call ended.
#[derive(Debug)]
pub struct Ran {
    /// What the tool answered, or the failure it reported.
    pub result: Output,
    /// The tool refused the call; `result` is then [`Output::Failed`].
    pub denied: bool,
    /// What the chain used, over every service it reached.
    pub meter: Meter,
}

/// A wake the service armed.
#[derive(Debug, Clone)]
pub struct Wake {
    /// The service that armed it.
    pub service: String,
    /// The service it calls, by name in the arming one's scope.
    pub calls: String,
    pub tool: String,
    pub args: String,
}

impl TestHost {
    /// A host with nothing deployed, its clock at `now` in milliseconds since
    /// the Unix epoch.
    pub async fn open(now: u64) -> Result<Self> {
        Self::open_with(now, crate::Config::default()).await
    }

    /// [`TestHost::open`], sized by `config`.
    pub async fn open_with(now: u64, config: crate::Config) -> Result<Self> {
        Self::open_with_scope(now, config, None).await
    }

    /// Open with an additional invocation scope.
    pub async fn open_with_scope(
        now: u64,
        config: crate::Config,
        enter: Option<Enter>,
    ) -> Result<Self> {
        let layers = Layers::new(tower::layer::util::Identity::new());
        Self::open_using(now, config, enter, layers).await
    }

    /// Open with layers around outside calls.
    pub async fn open_with_layers(now: u64, layers: Layers) -> Result<Self> {
        Self::open_using(now, crate::Config::default(), None, layers).await
    }

    async fn open_using(
        now: u64,
        config: crate::Config,
        enter: Option<Enter>,
        layers: Layers,
    ) -> Result<Self> {
        static OPENED: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "berm-test-{}-{}",
            std::process::id(),
            OPENED.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let (fetch, images, secrets) = (Http::default(), Given::default(), Granted::default());
        let clock = Manual(Arc::new(AtomicU64::new(now)));
        let host = opened(
            &dir,
            &config,
            edges(
                &fetch,
                &images,
                &secrets,
                &clock,
                enter.clone(),
                layers.clone(),
            ),
        )
        .await?;
        Ok(Self {
            host,
            fetch,
            images,
            secrets,
            clock,
            dir,
            config,
            enter,
            layers,
        })
    }

    /// Open the host again over the state it kept and load its services, as a
    /// restart does: what it held in memory is gone.
    pub async fn reopen(&mut self) -> Result<()> {
        self.host = opened(
            &self.dir,
            &self.config,
            edges(
                &self.fetch,
                &self.images,
                &self.secrets,
                &self.clock,
                self.enter.clone(),
                self.layers.clone(),
            ),
        )
        .await?;
        self.host.reconcile().await;
        Ok(())
    }

    /// Answer `method` on `url` with `status` and `body`, from now on.
    pub fn arrange(&self, method: &str, url: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.arrange_after(method, url, status, body, Duration::ZERO);
    }

    /// Answer `method` on `url` with `status` and `body` after `delay`, from
    /// now on.
    pub fn arrange_after(
        &self,
        method: &str,
        url: &str,
        status: u16,
        body: impl Into<Vec<u8>>,
        delay: Duration,
    ) {
        self.fetch.respond(
            method,
            url,
            Response {
                status,
                headers: Vec::new(),
                body: body.into(),
            },
            delay,
        );
    }

    /// Every request sent so far, in order, with its secrets substituted.
    pub fn fetched(&self) -> Vec<Request> {
        self.fetch.fetched()
    }

    /// Grant `service` the secret `secret` for `host`.
    pub fn grant(&self, service: &str, secret: &str, host: &str, value: &str) {
        self.secrets.values.lock().insert(
            (service.to_owned(), secret.to_owned(), host.to_owned()),
            value.to_owned(),
        );
    }

    pub fn grant_resource(&self, service: &str, id: &str, host: &str, owner: &str, value: &str) {
        self.grant(service, id, host, value);
        self.secrets.holders.lock().insert(
            (service.into(), id.into(), host.into()),
            Holder::Account(owner.into()),
        );
    }

    pub fn revoke_resource(&self, service: &str, id: &str, host: &str) {
        let grant = (service.into(), id.into(), host.into());
        self.secrets.values.lock().remove(&grant);
        self.secrets.holders.lock().remove(&grant);
    }

    /// Milliseconds since the Unix epoch, as the clock stands.
    pub fn now(&self) -> u64 {
        self.clock.now()
    }

    /// Stand the clock at `now`.
    pub fn set_now(&self, now: u64) {
        self.clock.0.store(now, Ordering::Relaxed);
    }

    /// Move the clock `by` milliseconds on.
    pub fn advance(&self, by: u64) {
        self.clock.0.fetch_add(by, Ordering::Relaxed);
    }

    /// Deploy `image` as `service`, confirming every public tool.
    pub async fn deploy(&self, service: &str, image: &[u8]) -> Result<Arc<Service>> {
        self.seeded(service, image, None).await
    }

    /// Hold `image` as `service` the way an earlier host's deploy left it,
    /// its database migrated, then load every service as a restart does.
    /// Nothing a deploy checks is checked: the host that deployed it did.
    pub async fn restored(&self, service: &str, image: &[u8]) -> Result<()> {
        let manifest = Manifest::accepted(image)?;
        let digest = digest::of(image);
        self.images.0.lock().insert(digest.clone(), image.to_vec());
        if manifest.keeps_database() {
            self.host
                .databases
                .get(service)?
                .migrate(manifest.migrations())
                .await?;
        }
        let (scope, name) = host::split(service);
        let crons = manifest
            .tools
            .iter()
            .filter(|tool| tool.cron)
            .map(|tool| tool.name.clone())
            .collect();
        service::install(
            &self.host.store,
            scope,
            name,
            &format!("test/{service}"),
            &digest,
            &manifest.version,
            DATABASE_SIZE,
            0,
            &uuid::Uuid::new_v4().to_string(),
            Vec::new(),
            crons,
            manifest.crons.clone(),
            false,
            None,
            &BTreeMap::new(),
            None,
            &BTreeMap::new(),
            self.now() as i64,
            None,
        )
        .await?;
        self.host.reconcile().await;
        Ok(())
    }

    /// [`TestHost::deploy`], its database started from the SQLite file at
    /// `seed`, which is moved.
    pub async fn seeded(
        &self,
        service: &str,
        image: &[u8],
        seed: Option<&Path>,
    ) -> Result<Arc<Service>> {
        self.installed(service, image, seed, DATABASE_SIZE, false)
            .await
    }

    /// [`TestHost::deploy`] as a remix setting each of `vars`.
    pub async fn deploy_with_vars(
        &self,
        service: &str,
        image: &[u8],
        vars: &[(&str, &str)],
    ) -> Result<Installed> {
        let vars = vars
            .iter()
            .map(|(var, value)| (var.to_string(), value.to_string()))
            .collect();
        let deploy = Deploy {
            vars,
            ..self.held(service, image, DATABASE_SIZE)
        };
        Ok(self.host.deploy(service, deploy, None).await?)
    }

    /// [`TestHost::deploy`], its database held to `size` bytes.
    pub async fn sized(&self, service: &str, image: &[u8], size: u64) -> Result<Arc<Service>> {
        self.installed(service, image, None, size, false).await
    }

    /// [`TestHost::deploy`] as a rollback: `image` may be of any ABI version
    /// a host runs.
    pub async fn rolled_back(&self, service: &str, image: &[u8]) -> Result<Arc<Service>> {
        let deploy = Deploy {
            rollback: true,
            ..self.held(service, image, DATABASE_SIZE)
        };
        Ok(self.host.deploy(service, deploy, None).await?.service)
    }

    /// [`TestHost::deploy`], installed stopped.
    pub async fn pushed(&self, service: &str, image: &[u8]) -> Result<Arc<Service>> {
        self.installed(service, image, None, DATABASE_SIZE, true)
            .await
    }

    /// Deploy each of `set`, a service, its image and the bytes its database
    /// may hold, together in `project`, as [`Host::deploy_set`] does, every public tool
    /// confirmed but none forced.
    pub async fn deploy_set(
        &self,
        project: &str,
        set: &[(&str, &[u8], u64)],
    ) -> Result<Vec<String>> {
        let mut members = Vec::new();
        for (service, image, size) in set {
            let digest = digest::of(image);
            let reference = format!("test/{service}");
            self.images.0.lock().insert(digest.clone(), image.to_vec());
            members.push((
                (*service).to_owned(),
                Deploy {
                    storage_id: None,
                    reference,
                    digest,
                    force: false,
                    size: *size,
                    stopped: false,
                    check_secrets: false,
                    project: Some(project.to_owned()),
                    exempt: Vec::new(),
                    vars: Default::default(),
                    text: None,
                    schedules: Default::default(),
                    rollback: false,
                },
            ));
        }
        let installed = self.host.deploy_set(members).await?;
        Ok(installed.into_iter().map(|(service, _)| service).collect())
    }

    async fn installed(
        &self,
        service: &str,
        image: &[u8],
        seed: Option<&Path>,
        size: u64,
        stopped: bool,
    ) -> Result<Arc<Service>> {
        let deploy = Deploy {
            stopped,
            ..self.held(service, image, size)
        };
        Ok(self.host.deploy(service, deploy, seed).await?.service)
    }

    /// Deploy a set independently; test images are held before checking.
    pub async fn deploy_partial(
        &self,
        set: &[(&str, &[u8], u64)],
    ) -> Result<Vec<(String, Result<Installed, crate::Denied>)>> {
        let mut members = Vec::new();
        for (service, image, size) in set {
            let digest = digest::of(image);
            self.images.0.lock().insert(digest.clone(), image.to_vec());
            members.push((
                (*service).to_owned(),
                Deploy {
                    storage_id: None,
                    reference: format!("test/{service}"),
                    digest,
                    force: false,
                    size: *size,
                    stopped: false,
                    check_secrets: false,
                    project: None,
                    exempt: Vec::new(),
                    vars: Default::default(),
                    text: None,
                    schedules: Default::default(),
                    rollback: false,
                },
            ));
        }
        Ok(self.host.deploy_partial(members).await?)
    }

    /// Deploy `image` as `service`, refusing missing required secrets.
    pub async fn deploy_checked(&self, service: &str, image: &[u8]) -> Result<Installed> {
        let deploy = Deploy {
            check_secrets: true,
            ..self.held(service, image, DATABASE_SIZE)
        };
        Ok(self.host.deploy(service, deploy, None).await?)
    }

    /// A forced deploy of `image` as `service`, its database held to `size`
    /// bytes, the image held for the host to pull.
    fn held(&self, service: &str, image: &[u8], size: u64) -> Deploy {
        let digest = digest::of(image);
        self.images.0.lock().insert(digest.clone(), image.to_vec());
        Deploy {
            storage_id: None,
            reference: format!("test/{service}"),
            digest,
            force: true,
            size,
            stopped: false,
            check_secrets: false,
            project: None,
            exempt: Vec::new(),
            vars: BTreeMap::new(),
            text: None,
            schedules: Default::default(),
            rollback: false,
        }
    }

    /// Run `tool` of `service` with no caller, as a wake does, public or not,
    /// and commit what it did.
    pub async fn call(&self, service: &str, tool: &str, args: &[u8]) -> Result<Ran> {
        self.run(service, tool, args, None, Client::default()).await
    }

    /// [`TestHost::call`], for `user`.
    pub async fn call_for(
        &self,
        service: &str,
        tool: &str,
        args: &[u8],
        user: User,
    ) -> Result<Ran> {
        self.run(service, tool, args, Some(user), Client::default())
            .await
    }

    /// [`TestHost::call`], with host-provided client metadata.
    pub async fn call_with_client(
        &self,
        service: &str,
        tool: &str,
        args: &[u8],
        client: Client,
    ) -> Result<Ran> {
        self.run(service, tool, args, None, client).await
    }

    /// [`TestHost::call`] with `args` as JSON, answering its result as JSON:
    /// null when it is empty. Refused when the tool did not finish.
    pub async fn call_json(
        &self,
        service: &str,
        tool: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let ran = self
            .call(service, tool, &serde_json::to_vec(&args)?)
            .await?;
        let Output::Done(result) = ran.result else {
            bail!("{tool} runs: {:?}", ran.result);
        };
        Ok(match result.as_str() {
            "" => serde_json::Value::Null,
            result => serde_json::from_str(result)?,
        })
    }

    async fn run(
        &self,
        service: &str,
        tool: &str,
        args: &[u8],
        user: Option<User>,
        client: Client,
    ) -> Result<Ran> {
        let invoked = self
            .host
            .execute(
                service,
                tool,
                args.to_vec(),
                user.as_ref().map(|_| berm::Caller::App {
                    id: "app".into(),
                    account: "local".into(),
                    owner: true,
                }),
                user,
                client,
            )
            .await?;
        Ok(Ran {
            result: invoked.result,
            denied: invoked.denied,
            meter: invoked.meter,
        })
    }

    /// Write the calls and logs held in memory, as the host's timer does.
    pub async fn flush(&self) -> Result<()> {
        flush(&self.host).await
    }

    /// While held, a flush that wrote what it took keeps it in memory too.
    pub async fn landing(&self) -> MutexGuard<'_, ()> {
        self.host.landing.lock().await
    }

    /// Every pending wake beside when it is due, in milliseconds since the
    /// Unix epoch, soonest first.
    pub async fn wakes(&self) -> Result<Vec<(Wake, u64)>> {
        Ok(table::wakes(&self.host.store)
            .await?
            .into_iter()
            .map(|(wake, due)| (Wake::from(&wake), due as u64))
            .collect())
    }

    /// Tell the daemon of the watched data saved since it was last told, and
    /// answer it.
    pub async fn saved(&self) -> Result<Vec<Watch>> {
        self.host.tell_saved().await
    }

    /// Fire every wake due as the clock stands, one at a time, and answer each
    /// beside how its call ended. A wake whose call fails stays armed, due
    /// again a minute on.
    pub async fn fire(&self) -> Result<Vec<(Wake, Ran)>> {
        let mut fired = Vec::new();
        for wake in self.host.due().await? {
            let woken = Wake::from(&wake);
            let Some(invoked) = self.host.fire(wake).await else {
                bail!("{}.{} did not run", woken.calls, woken.tool);
            };
            fired.push((
                woken,
                Ran {
                    result: invoked.result,
                    denied: invoked.denied,
                    meter: invoked.meter,
                },
            ));
        }
        Ok(fired)
    }

    /// Every log `service` committed, oldest first, those carrying `topic`
    /// when one is given.
    pub async fn logs(&self, service: &str, topic: Option<&str>) -> Result<Vec<Logged>> {
        let mut logs: Vec<Logged> = Vec::new();
        loop {
            let after = logs.last().map_or(0, |log| log.seq as i64);
            let page = self
                .host
                .logs(
                    service,
                    Page {
                        topic: topic.map(str::to_owned),
                        call: None,
                        after,
                        limit: i64::MAX,
                    },
                )
                .await?
                .0;
            if page.is_empty() {
                return Ok(logs);
            }
            logs.extend(page);
        }
    }

    /// What `service` last committed under `key`.
    pub async fn state(&self, service: &str, key: &str) -> Result<Option<Vec<u8>>> {
        let deployed = self
            .host
            .get(service)
            .with_context(|| format!("no service named {service:?} is deployed"))?;
        if host::keeps(&deployed) {
            return self
                .host
                .databases
                .get(service)?
                .get(0, key.to_owned())
                .await;
        }
        let (scope, name) = host::split(service);
        service::read(&self.host.store, scope, name, key.to_owned()).await
    }

    /// Run `sql`, which may only read, against `service`'s database as last
    /// committed, with `params` bound to its placeholders. Answers the rows as
    /// `berm.sql` does.
    pub async fn sql(
        &self,
        service: &str,
        sql: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let answer = self
            .host
            .databases
            .get(service)?
            .read(
                0,
                Statement::new(
                    sql,
                    params.to_string(),
                    Instant::now() + self.config.deadline,
                ),
            )
            .await?;
        Ok(serde_json::from_str(&answer.json)?)
    }
}

impl From<&table::Wake> for Wake {
    fn from(wake: &table::Wake) -> Self {
        Self {
            service: host::join(&wake.scope, &wake.name),
            calls: wake.service.clone(),
            tool: wake.tool.clone(),
            args: wake.args.clone(),
        }
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Build the service `package` of the workspace the current directory is in
/// as `crab build` does, and answer its finished image.
pub fn build(package: &str) -> Result<Vec<u8>> {
    let image = berm_build::build(&std::env::current_dir()?, Some(package))?;
    std::fs::read(&image).with_context(|| format!("reading {}", image.display()))
}

/// The images the test deployed, by digest.
#[derive(Clone, Default)]
pub struct Given(Arc<Mutex<HashMap<String, Vec<u8>>>>);

/// The secrets the test granted, by service, secret and host.
#[derive(Clone, Default)]
pub struct Granted {
    values: Arc<Mutex<HashMap<Grant, String>>>,
    holders: Arc<Mutex<HashMap<Grant, Holder>>>,
}

/// A service, a secret and a host.
type Grant = (String, String, String);

/// A clock that stands where the test set it.
#[derive(Clone)]
pub struct Manual(Arc<AtomicU64>);

pub async fn flush<E: crate::env::Env>(host: &Host<E>) -> Result<()> {
    host.flush().await
}
