//! The services this host runs: one [`Berm`] holding every deployed service,
//! under the name its daemon gave it. A name's part before its last `/` is its
//! scope. Qualified calls cross scopes through the daemon's account gateway.

use crate::{
    api::outside::{Bottom, Outside},
    config::Config,
    env::{Clock, Edges, Env, Images, Peers},
    host::fetch::Door,
    record::{
        calls,
        flight::Table,
        logs,
        meter::{self, Meters as Pending},
        usage::{self, Counts},
    },
    socket::{self, Sockets},
    state::{
        self, caller, commit::Commits, hold::Holds, pool::Pools, routes::Routes, service, sql,
        stop::Stops, store::Store, watch::Watches,
    },
    wake,
};
use anyhow::{Context, Result};
use berm::{
    Berm, Engine, Now, Pool, Service, User,
    database::{Database, Databases},
};
use berm_api::{
    digest,
    host::{self, Allowance, Used},
};
use parking_lot::{Mutex, RwLock};
use std::{
    collections::{HashMap, HashSet},
    ops::Deref,
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    sync::{self, Notify, Semaphore},
    task, time,
};
use tower::Layer;

pub use deploy::Installed;
pub use restore::{Restoring, discard};

mod deploy;
mod export;
mod fetch;
mod nest;
mod restore;
mod secrets;
mod set;

/// Every service, compiled and callable.
#[derive(Clone)]
pub struct Host<E: Env>(pub(crate) Arc<Inner<E>>);

impl<E: Env> Deref for Host<E> {
    type Target = Inner<E>;

    fn deref(&self) -> &Inner<E> {
        &self.0
    }
}

/// What a [`Host`] holds. The syscalls it serves hold it as a [`Weak`].
pub struct Inner<E: Env> {
    /// Where the host keeps its state. A daemon may keep tables of its own
    /// here, named apart from the host's.
    pub store: Store,
    pub(crate) berm: Arc<Berm>,
    /// Chains in flight. Each holds up to `depth + 1` guests, and a guest past
    /// `Config::instances` fails to instantiate.
    pub(crate) gate: Semaphore,
    /// Chains the host may run at once: the permits [`Self::gate`] was made
    /// with.
    pub chains: usize,
    /// The memory each scope's services hold.
    pub(crate) pools: Arc<Pools>,
    /// What one call to each scope's services may use.
    pub(crate) allowances: Arc<RwLock<HashMap<String, Allowance>>>,
    /// What each scope's owner is known by.
    pub(crate) handles: Arc<RwLock<HashMap<String, String>>>,
    /// The memory budgets its invocations running now reserve.
    pub(crate) reserve: Arc<Pool>,
    /// Wakes the timer.
    pub(crate) waking: Arc<Notify>,
    /// Uses not yet written.
    pub(crate) usage: Counts,
    /// Runs not yet written.
    pub(crate) calls: calls::Pending,
    /// Logs not yet written.
    pub(crate) logs: Arc<logs::Pending>,
    /// Meters not yet written.
    pub(crate) meters: Pending,
    /// Held by a flush.
    flushing: sync::Mutex<()>,
    /// Held by a flush from writing what it took to dropping it from memory.
    #[cfg(feature = "test")]
    pub(crate) landing: sync::Mutex<()>,
    /// The databases of the services that keep one.
    pub databases: Arc<Databases>,
    /// Where a chain's changes are committed.
    pub(crate) commits: Commits,
    pub(crate) caller_storage: Arc<caller::Storage>,
    /// Where the services this host does not run live.
    pub(crate) routes: Routes,
    /// The scopes held.
    pub(crate) holds: Holds,
    /// The services stopped.
    pub(crate) stops: Stops,
    pub(crate) peers: Arc<E::Peers>,
    pub(crate) images: E::Images,
    pub(crate) secrets: E::Secrets,
    /// [`Edges::layers`] around the host's own service.
    pub(crate) outside: Outside,
    /// The WebSocket connections it holds open.
    pub(crate) sockets: Sockets,
    /// How long a chain of calls runs before it is stopped.
    pub(crate) deadline: Duration,
    /// Held by a deploy of the service keyed by its key.
    deploying: DeployLocks,
    /// The cron tools running now, each as its service's key and its name.
    pub(crate) firing: Mutex<HashSet<(String, String)>>,
    /// [`Edges::clock`].
    pub(crate) now: Now,
}

impl<E: Env> Inner<E> {
    /// Chains in flight now, out of [`Self::chains`].
    pub fn running(&self) -> usize {
        self.chains - self.gate.available_permits()
    }

    /// The database of `service`, when it is deployed and keeps one.
    pub(crate) fn kept(&self, service: &str) -> Option<Result<Arc<Database>>> {
        self.berm
            .get(service)
            .filter(|service| keeps(service))
            .map(|_| self.databases.get(service))
    }
}

impl<E: Env> Host<E> {
    /// A host with nothing deployed, keeping its state in `state` and sized by
    /// `config`. It serves `berm.get` and `berm.set` over `service_state` or
    /// the service's own database, `berm.call.after` over `service_wakes`,
    /// `berm.sql` over the databases kept under `config.databases`,
    /// and outbound HTTP through `edges.fetch` with `edges.secrets`.
    /// Images come from `edges.images`, a service it does not run is reached
    /// through `edges.peers`, a call from outside goes through `edges.layers`,
    /// and `edges.observe` is told of each invocation.
    pub async fn open(state: &Path, config: &Config, edges: Edges<E>) -> Result<Self> {
        let Edges {
            fetch,
            images,
            peers,
            secrets,
            layers,
            enter,
            observe,
            clock,
        } = edges;
        let now: Now = Arc::new(move || clock.now());
        let store = Store::open(state)?;
        let routes = Routes::open(store.clone()).await?;
        let holds = Holds::open(store.clone()).await?;
        let stops = Stops::open(store.clone()).await?;
        let engine = Engine::new(&berm::Config {
            cache_dir: Some(
                config
                    .cache_dir
                    .clone()
                    .unwrap_or_else(|| state.parent().unwrap_or(Path::new(".")).join("cache")),
            ),
            code_cache: config.code_cache,
            code_idle: config.code_idle,
            instances: config.instances,
            memory: config.memory,
            reserved: config.reserved,
            cpu: config.cpu,
            read: config.read,
            written: config.written,
            budget: config.budget,
            deadline: config.deadline,
        })?;
        let mut databases = Databases::new(config.databases.clone());
        databases.commit_hook = config.commit_hook.clone();
        let databases = Arc::new(databases);

        let ran = calls::Pending::new(
            now.clone(),
            calls::newest(&store).await?,
            Table::Calls.last(&store).await?,
        );
        let used = Counts::new(now.clone(), Table::Usage.last(&store).await?);
        let emitted = Arc::new(logs::Pending::new(
            now.clone(),
            Table::Logs.last(&store).await?,
        ));
        let peers = Arc::new(peers);
        let caller_storage = Arc::new(caller::Storage::new(
            databases.clone(),
            store.clone(),
            emitted.clone(),
            now.clone(),
            peers.clone(),
        ));
        let waking = Arc::new(Notify::new());
        let commits = Commits::new(
            store.clone(),
            databases.clone(),
            caller_storage.clone(),
            Watches::open(store.clone()).await?,
            waking.clone(),
        );
        let metered = Pending::new(now.clone(), Table::Meters.last(&store).await?);
        let chains = (config.instances / (config.depth + 1)).max(1);
        let pools = Arc::new(Pools::new(config.held));
        let allowances = Arc::<RwLock<HashMap<_, _>>>::default();
        let handles = Arc::<RwLock<HashMap<_, _>>>::default();
        Ok(Self(Arc::new_cyclic(|host: &Weak<Inner<E>>| {
            let mut syscalls = vec![
                fetch::syscall(host, fetch.clone(), Door::Fetch),
                fetch::syscall(host, fetch.clone(), Door::Rotating),
                fetch::syscall(host, fetch.clone(), Door::FetchAll),
                fetch::syscall(host, fetch.clone(), Door::FetchAllLiteralBody),
                fetch::syscall(host, fetch.clone(), Door::FetchAllAws),
                fetch::syscall(host, fetch, Door::SignUrlAws),
            ];
            syscalls.extend(state::syscalls(host));
            syscalls.extend(caller::call::syscalls(host));
            syscalls.push(logs::syscall(host));
            syscalls.push(sql::syscall(host));
            syscalls.extend(secrets::syscalls(host));
            syscalls.push(wake::syscall(host));
            syscalls.extend(socket::syscalls(host));
            let calls = nest::calls(
                host,
                config.depth,
                commits.clone(),
                enter,
                observe,
                now.clone(),
                pools.clone(),
                allowances.clone(),
                handles.clone(),
            );
            let berm = Berm::new(&engine, calls, syscalls);
            Inner {
                store,
                berm,
                gate: Semaphore::new(chains as usize),
                chains: chains as usize,
                pools,
                allowances,
                handles,
                reserve: engine.reserve.clone(),
                waking,
                usage: used,
                calls: ran,
                logs: emitted,
                meters: metered,
                flushing: sync::Mutex::default(),
                #[cfg(feature = "test")]
                landing: sync::Mutex::default(),
                databases,
                commits,
                caller_storage,
                routes,
                holds,
                stops,
                peers,
                images,
                secrets,
                outside: layers.layer(Outside::new(Bottom(host.clone()))),
                sockets: Sockets::default(),
                deadline: config.deadline,
                deploying: DeployLocks::default(),
                firing: Mutex::default(),
                now,
            }
        })))
    }

    /// Fire due wakes, tell of saves to watched data and write counted uses. [`Host::reconcile`] restores
    /// the deployments first.
    pub fn boot(&self) {
        let flushing = self.clone();
        tokio::spawn(async move {
            let mut interval = time::interval_at(time::Instant::now() + FLUSH, FLUSH);
            interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = flushing.calls.batch_ready.notified() => {}
                }
                if let Err(error) = flushing.flush_records().await {
                    tracing::error!(%error, "writing local service records failed");
                }
            }
        });
        let maintaining = self.clone();
        tokio::spawn(async move {
            loop {
                time::sleep(MAINTENANCE).await;
                if let Err(error) = maintaining.maintain().await {
                    tracing::error!(%error, "maintaining service records failed");
                }
            }
        });
        let waking = self.clone();
        tokio::spawn(async move { waking.wakes().await });
        let telling = self.clone();
        tokio::spawn(async move { telling.tell_saves().await });
    }

    /// Load every service as `services` names it. Rows without a recorded code
    /// footprint compile once.
    pub async fn reconcile(&self) {
        let rows = match service::all(&self.store).await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::error!("reading services failed: {e:#}");
                return;
            }
        };
        for row in rows {
            let key = join(&row.scope, &row.name);
            let _deploying = self.deploying.hold(&key).await;
            let row = match service::row(&self.store, &row.scope, &row.name).await {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(error) => {
                    tracing::error!(service = key, %error, "reading deployment failed");
                    continue;
                }
            };
            let size = row.size;
            match self.load(row).await {
                Ok(service) => {
                    tracing::debug!(service = key, digest = %service.digest, "loaded");
                    if keeps(&service)
                        && let Err(e) = async { self.databases.get(&key)?.limit(size).await }.await
                    {
                        tracing::error!(service = key, "limiting its database failed: {e:#}");
                    }
                }
                Err(e) => tracing::error!(service = key, "loading failed: {e:#}"),
            }
        }
    }

    /// Restore one deployment, compiling only legacy rows without a footprint.
    async fn load(&self, row: service::Row) -> Result<Arc<Service>> {
        let key = join(&row.scope, &row.name);
        if let Some(service) = self.berm.get(&key)
            && row.digest.strip_prefix(digest::PREFIX) == Some(service.digest.as_str())
        {
            return Ok(service);
        }
        let image = self.images.pull(&row.reference, &row.digest).await?;
        let berm = self.berm.clone();
        let restored = task::spawn_blocking(move || berm.restore(&key, &image, row.code_bytes))
            .await
            .context("restoring a deployment panicked")??;
        let _ = restored.storage_id.set(row.storage_id);
        if let Some(text) = row.text {
            let _ = restored.text.set(text);
        }
        if row.code_bytes.is_none() {
            service::footprint(&self.store, &row.scope, &row.name, restored.bytes).await?;
        }
        Ok(restored)
    }

    #[cfg(feature = "test")]
    pub(crate) async fn flush(&self) -> Result<()> {
        self.flush_records().await?;
        self.maintain().await
    }

    async fn flush_records(&self) -> Result<()> {
        let _flushing = self.flushing.lock().await;
        let used = self
            .usage
            .take_local(|service| self.berm.get(service).is_some());
        // Every log of a run taken is taken after it, and written before.
        let ran = self.calls.take();
        let emitted = self.logs.take_all();
        let metered = self.meters.take();
        let generations = (
            used.generation,
            ran.generation,
            emitted.generation,
            metered.generation,
        );
        let written = self
            .store
            .run(move |conn| {
                let tx = conn.transaction()?;
                usage::write(&tx, &used)?;
                logs::write(&tx, &emitted)?;
                calls::write(&tx, &ran)?;
                meter::write(&tx, &metered)?;
                tx.commit()
            })
            .await;
        #[cfg(feature = "test")]
        let _landing = self.landing.lock().await;
        let landed = written.is_ok();
        self.usage.land(generations.0, landed);
        self.calls.land(generations.1, landed);
        self.logs.land(generations.2, landed);
        self.meters.land(generations.3, landed);
        written
    }

    async fn maintain(&self) -> Result<()> {
        let now = (self.now)();
        logs::prune(&self.store, now).await?;
        calls::prune(&self.store, now).await?;
        let mut remote: HashMap<String, Vec<Used>> = HashMap::new();
        for used in self
            .usage
            .take_remote(|service| self.berm.get(service).is_some())
        {
            if let Some(peer) = self.routes.peer(&used.service) {
                remote.entry(peer).or_default().push(used);
            }
        }
        for (peer, used) in remote {
            if let Err(e) = self.peers.ship(&peer, &used).await {
                tracing::warn!(peer, "handing over service usage failed: {e:#}");
            }
        }
        let reports = self.caller_storage.pending().await?;
        for batch in reports.chunks(128) {
            let reports = batch
                .iter()
                .map(|pending| pending.report.clone())
                .collect::<Vec<_>>();
            match self.peers.caller_usage(&reports).await {
                Ok(grants) => self.caller_storage.reported(batch, grants).await?,
                Err(error) => {
                    tracing::warn!(%error, "reporting caller storage usage failed");
                    break;
                }
            }
        }
        for service in self.berm.list() {
            match self.sample(&service.name).await {
                Err(_) if self.berm.get(&service.name).is_none() => continue,
                sampled => sampled?,
            }
        }
        Ok(())
    }

    /// `service`'s runs and logs not yet written.
    pub(crate) fn unsaved(&self, service: &str) -> calls::Unsaved {
        calls::Unsaved {
            ran: self.calls.unsaved(service),
            emitted: self.logs.unsaved(service),
        }
    }

    /// The service `service` runs.
    pub fn get(&self, service: &str) -> Option<Arc<Service>> {
        self.berm.get(service)
    }

    /// The relative names and storage UUIDs of shared and caller databases.
    /// A retained caller database keeps its UUID when its relative name changes.
    pub async fn database_inventory(&self) -> Result<Vec<(String, String)>> {
        let mut databases: Vec<_> = service::all(&self.store)
            .await?
            .into_iter()
            .map(|row| (join(&row.scope, &row.name), row.storage_id))
            .collect();
        databases.extend(self.caller_storage.inventory().await?);
        Ok(databases)
    }

    /// Every service in `scope` this host runs, by its name within it.
    pub fn list(&self, scope: &str) -> Vec<(String, Arc<Service>)> {
        self.berm
            .list()
            .into_iter()
            .filter_map(|service| {
                let (within, name) = split(&service.name);
                (within == scope).then(|| (name.to_owned(), service.clone()))
            })
            .collect()
    }

    /// Remove the service and its shared state. Its caller files remain
    /// available for caller export and deletion.
    pub async fn remove(&self, service: &str) -> Result<bool> {
        let _deploying = self.deploying.hold(service).await;
        let (scope, name) = split(service);
        self.berm.remove(service);
        let (databases, key) = (self.databases.clone(), service.to_owned());
        task::spawn_blocking(move || databases.remove(&key)).await??;
        if let Some(row) = service::row(&self.store, scope, name).await? {
            self.caller_storage.retain(&row.storage_id).await?;
        }
        let removed = service::remove(&self.store, scope, name).await?;
        self.stops.mark(service, false);
        Ok(removed)
    }

    /// Stop `service`: it takes no calls and fires no wakes until
    /// [`Self::start`], and calls in flight finish. What it stored and what
    /// comes due stays. `false` when it is not deployed.
    pub async fn stop(&self, service: &str) -> Result<bool> {
        self.switch(service, false).await
    }

    /// Whether `service` is stopped.
    pub fn stopped(&self, service: &str) -> bool {
        self.stops.stopped(service)
    }

    pub(crate) async fn switch(&self, service: &str, running: bool) -> Result<bool> {
        let _deploying = self.deploying.hold(service).await;
        let set = self.stops.set(service, !running).await?;
        if set && running {
            self.waking.notify_one();
        }
        Ok(set)
    }

    /// Days since the Unix epoch, as the clock tells it.
    pub(crate) fn today(&self) -> i32 {
        (usage::seconds(&self.now) / 86_400) as i32
    }

    /// Compile an image into the runtime, off the async workers.
    async fn compile(&self, key: String, image: Vec<u8>) -> Result<Arc<Service>> {
        let berm = self.berm.clone();
        task::spawn_blocking(move || berm.deploy(&key, &image))
            .await
            .context("compilation panicked")?
    }
}

/// Each service's deploy lock, by its key, kept while a task holds or waits
/// on it.
#[derive(Default)]
struct DeployLocks(Mutex<HashMap<String, Arc<sync::Mutex<()>>>>);

impl DeployLocks {
    /// Hold `service`'s deploy lock.
    async fn hold(&self, service: &str) -> Deploying<'_> {
        let lock = self.0.lock().entry(service.to_owned()).or_default().clone();
        Deploying {
            locks: self,
            service: service.to_owned(),
            held: lock.lock_owned().await,
        }
    }
}

/// A service's deploy lock, held until dropped.
struct Deploying<'a> {
    locks: &'a DeployLocks,
    service: String,
    held: sync::OwnedMutexGuard<()>,
}

impl Drop for Deploying<'_> {
    fn drop(&mut self) {
        let mut locks = self.locks.0.lock();
        // Only the map and this guard reference the lock: no task waits on it.
        if Arc::strong_count(sync::OwnedMutexGuard::mutex(&self.held)) == 2 {
            locks.remove(&self.service);
        }
    }
}

/// The host `host` points at, while it is open.
pub(crate) fn alive<E: Env>(host: &Weak<Inner<E>>) -> Result<Arc<Inner<E>>> {
    host.upgrade().context("the host is closed")
}

/// Whether `service` keeps a database.
pub(crate) fn keeps(service: &Service) -> bool {
    service.manifest.keeps_database()
}

const FLUSH: Duration = Duration::from_secs(1);
const MAINTENANCE: Duration = Duration::from_secs(60);

/// The service named `name` in `scope`.
pub(crate) fn join(scope: &str, name: &str) -> String {
    match scope {
        "" => name.to_owned(),
        scope => format!("{scope}/{name}"),
    }
}

/// The scope `service` is in, and its name within it: `a/b` is `b` in `a`,
/// and `b` is `b` in the empty scope.
pub(crate) use berm_api::host::split;

/// The runtime's user for one the daemon handed in.
pub(crate) fn user(user: &host::User) -> User {
    User {
        issuer: user.issuer.as_str().into(),
        subject: user.subject.as_str().into(),
    }
}
