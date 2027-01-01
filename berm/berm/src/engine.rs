//! wasmtime — where a service's bytes become code that runs.
//!
//! Every syscall is its own import from the `berm` module, by name.
//!
//! A guest runs on a fiber: a hosted syscall suspends it, and the thread is
//! free until the reply resolves.

use crate::{
    Budget, Invocation, Meter, Pool, abi,
    bound::watchdog,
    code::{Code, Resident},
    syscall::{self, Abort, Door, Table},
    tape::{self, Answer},
};
use anyhow::{Context, Result, bail};
use std::{
    path::{self, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use wasmtime::{
    Caller, Extern, InstanceAllocationStrategy, InstancePre, Linker, Memory, Module, ModuleExport,
    PoolingAllocationConfig, Store, ToWasmtimeResult, Trap, UpdateDeadline,
};

/// The export a guest's linear memory is reached through.
const MEMORY: &str = "memory";

/// Host calls that wait on the network or on another service. While a guest
/// waits on one, its call holds only the memory it has grown to.
const WAITS: &[&str] = &[
    abi::CALL,
    abi::HTTP_FETCH,
    abi::HTTP_FETCH_ROTATING,
    abi::HTTP_FETCH_ALL,
    abi::HTTP_FETCH_ALL_LITERAL_BODY,
    abi::HTTP_FETCH_ALL_AWS,
];

/// How often the engine's epoch advances, and so how often a running guest's
/// deadline and CPU time are checked.
const TICK: Duration = Duration::from_millis(100);

/// How a runtime compiles and holds code.
#[derive(Clone, Debug)]
pub struct Config {
    /// Where compiled code is cached, if anywhere.
    /// Relative paths resolve against the current working directory.
    ///
    /// Entries are keyed on contents: a stale directory yields misses, and it
    /// is safe to share between processes.
    pub cache_dir: Option<PathBuf>,
    /// Accounted bytes of cached executable images; `0` disables retention.
    pub code_cache: u64,
    /// Time without a call before cached executable code expires.
    pub code_idle: Duration,
    /// How many guests may be live at once, across every service and nested
    /// calls included. Slots are reserved when the engine is built; a call
    /// past the last one fails.
    pub instances: u32,
    /// The largest linear memory one guest may grow to, in bytes.
    pub memory: usize,
    /// Bytes the invocations running at once may reserve between them, each
    /// its tool's budget of memory; `0` is no limit.
    pub reserved: u64,
    /// The most CPU time one invocation may spend, nested calls excluded.
    pub cpu: Duration,
    /// The most rows one invocation may read. A row syscall made once its
    /// rows read or its rows written are used is refused; the statement that
    /// crosses either runs to its end.
    pub read: u64,
    /// The most rows one invocation may write.
    pub written: u64,
    /// What one invocation of a tool with no declared budget is held
    /// to, key by key, each at most the most above.
    pub budget: Budget,
    /// How long a chain of invocations runs before it is stopped.
    pub deadline: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cache_dir: None,
            code_cache: 64 << 20,
            code_idle: Duration::from_secs(300),
            instances: 1_000,
            memory: 128 << 20,
            reserved: 0,
            cpu: Duration::from_secs(300),
            read: 1_000_000,
            written: 1_000_000,
            budget: Budget::DEFAULT,
            deadline: watchdog::TIMEOUT,
        }
    }
}

impl Config {
    pub fn most(&self) -> Budget {
        Budget {
            cpu: self.cpu.as_micros() as u64,
            read: self.read,
            written: self.written,
            memory: self.memory as u64,
        }
    }
}

/// A compilation target, shared by every service a runtime holds.
///
/// Cheap to clone; each compiled image keeps its own handle.
#[derive(Clone)]
pub struct Engine {
    wasmtime: wasmtime::Engine,
    pub(crate) code: Arc<Code>,
    /// What its invocations reserve, held to [`Config::reserved`].
    pub reserve: Arc<Pool>,
    /// [`Config::cpu`], [`Config::read`], [`Config::written`] and
    /// [`Config::memory`].
    pub(crate) most: Budget,
    /// [`Config::budget`].
    pub(crate) budget: Budget,
    /// [`Config::deadline`].
    pub(crate) deadline: Duration,
}

impl Engine {
    pub fn new(config: &Config) -> Result<Self> {
        let mut wasmtime = wasmtime::Config::new();
        // Without this the compiled code has no checks to notice a deadline
        // or a spent CPU budget, and a guest that loops forever holds the
        // calling thread forever.
        wasmtime.epoch_interruption(true);
        if let Some(dir) = &config.cache_dir {
            let mut cache = wasmtime::CacheConfig::new();
            cache.with_directory(path::absolute(dir)?.join("wasm"));
            wasmtime.cache(Some(wasmtime::Cache::new(cache)?));
        }

        // An instance, its memory, its table and the fiber it runs on are
        // taken from slots reserved here. One of each per guest: a guest asking
        // for a second memory or table fails to instantiate.
        let mut pool = PoolingAllocationConfig::new();
        pool.total_core_instances(config.instances)
            .total_memories(config.instances)
            .total_tables(config.instances)
            .total_stacks(config.instances)
            .max_memory_size(config.memory);
        wasmtime.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        let engine = wasmtime::Engine::new(&wasmtime)?;
        tick(&engine);
        let reserve = Arc::new(Pool::default());
        reserve.limit(config.reserved);
        let most = config.most();
        if let Some(key) = config.budget.past(&most) {
            bail!("the default budget's {key} is past the most one invocation may use");
        }
        Ok(Self {
            wasmtime: engine,
            code: Code::new(config.code_cache, config.code_idle),
            reserve,
            most,
            budget: config.budget,
            deadline: config.deadline,
        })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Engine::new(&Config::default()).expect("the host target is supported")
    }
}

/// Advance `engine`'s epoch until it is dropped.
///
/// One thread for every guest the engine runs: a deadline is a countdown each
/// store holds, so nothing here has to know which of them are running.
fn tick(engine: &wasmtime::Engine) {
    let engine = engine.weak();
    thread::Builder::new()
        .name("berm-epoch".to_owned())
        .spawn(move || {
            loop {
                thread::sleep(TICK);
                let Some(engine) = engine.upgrade() else {
                    return;
                };
                engine.increment_epoch();
            }
        })
        .expect("spawn the berm epoch ticker");
}

/// An image was refused for importing a host call this runtime does not serve.
#[derive(Debug)]
pub struct MissingHostCall(pub String);

impl std::fmt::Display for MissingHostCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the image uses the host call {}, which this host does not serve",
            self.0
        )
    }
}

impl std::error::Error for MissingHostCall {}

/// One compiled service, ready to instantiate.
pub(crate) struct Image {
    engine: wasmtime::Engine,
    /// Imports resolved once, at deploy and at load.
    pre: InstancePre<Invocation>,
    exports: Vec<(String, ModuleExport)>,
    /// Its [`MEMORY`] export.
    memory: Option<ModuleExport>,
    pub(crate) resident: Option<Resident>,
    pub(crate) bytes: u64,
}

impl Image {
    /// Compile `image` against `table`, beside the bytes the image and its
    /// compiled code take. The image's `skills` bytes of
    /// [`abi::SKILLS_SECTION`] are left out: skill files are read from the
    /// staged image, never loaded.
    pub(crate) fn compile(
        engine: &Engine,
        image: &[u8],
        table: Table,
        skills: usize,
    ) -> Result<(Self, u64)> {
        let engine = engine.wasmtime.clone();
        let module = Module::new(&engine, image)?;

        if let Some(import) = module
            .imports()
            .find(|import| import.module() == abi::MODULE && !table.contains_key(import.name()))
        {
            return Err(MissingHostCall(import.name().to_owned()).into());
        }

        let mut linker: Linker<Invocation> = Linker::new(&engine);
        for (name, door) in table {
            let call = match door {
                Door::Builtin(call) => {
                    linker.func_wrap(
                        abi::MODULE,
                        &name,
                        move |mut caller: Caller<'_, Invocation>, ptr: u32, len: u32| {
                            call(&mut caller, ptr as u64, len as u64).to_wasmtime_result()
                        },
                    )?;
                    continue;
                }
                Door::Hosted(call) => call,
            };
            let waits = WAITS.contains(&name.as_str());
            let syscall: Arc<str> = name.as_str().into();
            linker.func_wrap_async(
                abi::MODULE,
                &name,
                move |mut caller: Caller<'_, Invocation>, (ptr, len): (u32, u32)| {
                    let (call, syscall) = (call.clone(), syscall.clone());
                    Box::new(async move {
                        let (ptr, len) = (ptr as u64, len as u64);
                        let answer = match syscall::request(&mut caller, ptr, len) {
                            Ok((at, request)) => {
                                let deadline = at.deadline;
                                let deck = caller.data().tape.clone();
                                let asked = deck.as_ref().map(|_| tape::asked(&request));
                                let replayed = deck
                                    .as_ref()
                                    .zip(asked)
                                    .and_then(|(deck, asked)| deck.lock().replay(&syscall, asked));
                                match replayed {
                                    Some(Err(diverged)) => Err(diverged),
                                    Some(Ok(answer)) => {
                                        let through =
                                            deck.is_some_and(|deck| deck.lock().through(&syscall));
                                        if through {
                                            if waits {
                                                caller.data_mut().held.wait();
                                            }
                                            let _ = call(at, request).await;
                                            if waits
                                                && let Err(error) =
                                                    caller.data_mut().held.resume(deadline).await
                                            {
                                                return Err(error).to_wasmtime_result();
                                            }
                                        }
                                        Ok(syscall::stage(&mut caller, answer.reply()))
                                    }
                                    None => {
                                        if waits {
                                            caller.data_mut().held.wait();
                                        }
                                        let reply = call(at, request).await;
                                        if waits
                                            && let Err(error) =
                                                caller.data_mut().held.resume(deadline).await
                                        {
                                            return Err(error).to_wasmtime_result();
                                        }
                                        if let Some((deck, asked)) = deck.zip(asked) {
                                            deck.lock().record(&syscall, asked, Answer::of(&reply));
                                        }
                                        match reply {
                                            Err(error) if error.is::<Abort>() => Err(error),
                                            reply => Ok(syscall::stage(&mut caller, reply)),
                                        }
                                    }
                                }
                            }
                            Err(error) => Err(error),
                        };
                        answer.to_wasmtime_result()
                    })
                },
            )?;
        }

        let compiled = module.image_range();
        let bytes = (image.len() - skills) as u64
            + (compiled.end as usize - compiled.start as usize) as u64;
        let image = Self {
            exports: module
                .exports()
                .filter_map(|export| {
                    let name = export.name();
                    Some((name.to_owned(), module.get_export_index(name)?))
                })
                .collect(),
            memory: module.get_export_index(MEMORY),
            pre: linker.instantiate_pre(&module)?,
            resident: None,
            bytes,
            engine,
        };
        Ok((image, bytes))
    }

    /// Instantiate and run one tool, spending at most its invocation's budget
    /// of CPU, and meter the CPU it spent, the linear memory it reached and its
    /// budget of memory over its wall-clock time against its service, trapped
    /// or not.
    ///
    /// The invocation goes in carrying the arguments and comes back carrying
    /// whatever the tool answered with. Nothing else survives: the instance is
    /// built for this call and dropped with it.
    pub(crate) async fn call(&self, export: &str, invocation: Invocation) -> Result<Invocation> {
        let export = self
            .exports
            .iter()
            .find(|(name, _)| name == export)
            .map(|(_, export)| export)
            .with_context(|| format!("service exports no entry named {export:?}"))?;
        let deadline = invocation.at.deadline;
        let clock = invocation.at.clock.clone();
        let own = invocation.at.own.clone();
        let mut store = Store::new(&self.engine, invocation);
        store.limiter(|invocation| &mut invocation.held);

        // Checked at every tick: a guest past its deadline traps as interrupted,
        // one past its budget of CPU or rows is stopped and marked so, and any other
        // yields its thread to the calls waiting for one.
        let over = Arc::new(AtomicBool::new(false));
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback({
            let (clock, own, over) = (clock.clone(), own.clone(), over.clone());
            move |_| {
                if Instant::now() >= deadline {
                    return Err(Trap::Interrupt.into());
                }
                if clock.left() == 0 || own.overrun().is_some() {
                    over.store(true, Ordering::Relaxed);
                    return Err(Trap::Interrupt.into());
                }
                Ok(UpdateDeadline::Yield(1))
            }
        });

        // Instantiating runs the guest's own start-up, which is counted with
        // its call.
        let (instance, called) = clock
            .time(async {
                let instance = self.pre.instantiate_async(&mut store).await;
                let called = match &instance {
                    Ok(instance) => {
                        store.data_mut().memory = self
                            .memory
                            .and_then(|memory| instance.get_module_export(&mut store, &memory))
                            .and_then(Extern::into_memory);
                        match instance
                            .get_module_export(&mut store, export)
                            .and_then(Extern::into_func)
                            .ok_or_else(|| wasmtime::Error::msg("tool export is not a function"))
                            .and_then(|func| func.typed::<(), ()>(&store))
                        {
                            Ok(tool) => tool.call_async(&mut store, ()).await,
                            Err(error) => Err(error),
                        }
                    }
                    Err(_) => Ok(()),
                };
                (instance, called)
            })
            .await;
        let memory = store
            .data()
            .memory
            .map_or(0, |memory| memory.data_size(&store) as u64);
        store.data().at.meter(Meter {
            cpu: clock.spent() / 1_000,
            sql_cpu: clock.sql() / 1_000,
            memory,
            held: store.data().held.held(),
            ..Meter::default()
        });
        if let Some(overrun) = own.overrun() {
            bail!(overrun);
        }
        if over.load(Ordering::Relaxed) || clock.left() == 0 {
            bail!(clock.overrun());
        }
        if Instant::now() >= deadline {
            bail!(watchdog::Expired);
        }
        if let Err(error) = instance.and(called) {
            return Err(match error.downcast::<Abort>() {
                Ok(abort) => abort.0.into(),
                Err(error) => error.into(),
            });
        }
        Ok(store.into_data())
    }
}

/// Copy `len` bytes of guest memory at `addr`.
pub(crate) fn read(caller: &mut Caller<'_, Invocation>, addr: u64, len: u64) -> Result<Vec<u8>> {
    Ok(slice_mut(caller, addr, len)?.to_vec())
}

/// The `len` bytes of guest memory at `addr`, refused when any lies outside
/// it.
pub(crate) fn slice_mut<'a>(
    caller: &'a mut Caller<'_, Invocation>,
    addr: u64,
    len: u64,
) -> Result<&'a mut [u8]> {
    let memory = memory(caller)?;
    let size = memory.data_size(&*caller) as u64;
    let end = addr
        .checked_add(len)
        .filter(|end| *end <= size)
        .with_context(|| format!("{len} bytes at {addr} lie outside guest memory"))?;
    Ok(&mut memory.data_mut(caller)[addr as usize..end as usize])
}

/// Copy `bytes` into guest memory at `addr`.
pub(crate) fn write(caller: &mut Caller<'_, Invocation>, addr: u64, bytes: &[u8]) -> Result<()> {
    let memory = memory(caller)?;
    Ok(memory.write(&mut *caller, addr as usize, bytes)?)
}

/// The guest's memory, looked up by name only for a syscall made while it
/// starts up, before [`Image::call`] has set [`Invocation::memory`].
fn memory(caller: &mut Caller<'_, Invocation>) -> Result<Memory> {
    if let Some(memory) = caller.data().memory {
        return Ok(memory);
    }
    let memory = caller
        .get_export(MEMORY)
        .and_then(Extern::into_memory)
        .context("service exports no memory")?;
    caller.data_mut().memory = Some(memory);
    Ok(memory)
}

/// A deploy refused for a tool whose budget sets `key` past the most one
/// invocation may use.
#[derive(Debug)]
pub struct PastMost {
    pub tool: String,
    pub key: &'static str,
}

impl std::fmt::Display for PastMost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "tool {:?}'s budget sets {} past this host's most",
            self.tool, self.key
        )
    }
}

impl std::error::Error for PastMost {}
