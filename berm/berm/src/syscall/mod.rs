//! What a guest can reach.
//!
//! A syscall is native host code behind a name. berm serves `berm.call`
//! itself. The standard calls — [`store`], [`emit`], [`after`], [`http`],
//! [`sql`], [`var`] — are read and checked here and handed as typed values to closures
//! the embedder registers; anything else is a [`crate::Syscall`] the embedder
//! writes whole. Each one is its own import.

use crate::{
    Call, Caller as Asking, Callsite, Invocation, Refused, Syscall, User, abi, engine, tape::Answer,
};
use anyhow::{Result, anyhow, bail};
use berm_api::host::{Failure, Share, split};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
    time::Instant,
};
use wasmtime::Caller;

pub mod after;
pub mod aws;
pub(crate) mod call;
pub mod emit;
pub mod http;
pub mod sql;
pub mod store;
pub mod var;

/// One of the ABI's own doors: request bytes at `(ptr, len)` in, a staged
/// length out, answered before the guest resumes.
///
/// A call that takes no arguments is handed a pair it ignores.
pub(crate) type Handler =
    Arc<dyn Fn(&mut Caller<'_, Invocation>, u64, u64) -> Result<u64> + Send + Sync>;

/// What answers one syscall.
#[derive(Clone)]
pub(crate) enum Door {
    /// The ABI's own, which touch nothing but the guest.
    Builtin(Handler),
    /// An embedder's, handed the request and awaited.
    Hosted(Call),
}

/// Every syscall one service can reach, by name.
pub(crate) type Table = HashMap<String, Door>;

/// Assemble what a service is instantiated with: the ABI's own doors, then
/// whatever the embedder registered.
///
/// A name already spoken for, berm's own included, is refused.
pub(crate) fn table(syscalls: &[Syscall]) -> Result<Table> {
    let mut table = BUILTINS.clone();
    for syscall in syscalls {
        if table.contains_key(&syscall.name) {
            bail!("syscall {:?} is already served", syscall.name);
        }
        table.insert(syscall.name.clone(), Door::Hosted(syscall.call.clone()));
    }
    Ok(table)
}

/// A syscall that is refused when reached.
pub(crate) fn refused(name: String) -> Syscall {
    let refusal = format!("{name} is not served here");
    refusing(name, refusal)
}

/// A retired host call: refused when reached.
pub(crate) fn retired(name: &str) -> Syscall {
    refusing(name.to_owned(), format!("{name} is retired"))
}

fn refusing(name: String, refusal: String) -> Syscall {
    Syscall {
        name,
        call: Arc::new(move |_, _| {
            let refusal = refusal.clone();
            Box::pin(async move { Err(Refused(refusal).into()) })
        }),
    }
}

/// Whether `name` is one of the ABI's own doors.
pub(crate) fn is_builtin(name: &str) -> bool {
    BUILTINS.contains_key(name)
}

/// Copy a hosted syscall's request out of the guest, beside the callsite it
/// came from.
pub(crate) fn request(
    guest: &mut Caller<'_, Invocation>,
    ptr: u64,
    len: u64,
) -> Result<(Callsite, Vec<u8>)> {
    let request = engine::read(guest, ptr, len)?;
    Ok((guest.data().at.clone(), request))
}

/// Leave a syscall's bytes for the guest to pull, and answer with their length.
///
/// The [`abi::ERROR`] bit says the staged bytes are a failure message. A
/// [`Refused`] also sets [`abi::REFUSED`]: the call never ran.
pub(crate) fn stage(guest: &mut Caller<'_, Invocation>, answer: Result<Vec<u8>>) -> u64 {
    let (staged, outcome) = match answer {
        Ok(result) => (result, 0),
        Err(error) => {
            let refused = error
                .chain()
                .any(|cause| cause.downcast_ref::<Refused>().is_some());
            let outcome = match refused {
                true => abi::ERROR | abi::REFUSED,
                false => abi::ERROR,
            };
            (error.to_string().into_bytes(), outcome)
        }
    };
    let length = staged.len() as u64;
    guest.data_mut().staged = staged;
    length | outcome
}

/// The doors the ABI itself owns: the argument blob in, the result out, and
/// the few things a guest cannot learn any other way.
static BUILTINS: LazyLock<Table> = LazyLock::new(builtins);

fn builtins() -> Table {
    let mut table = Table::new();

    table.insert(
        abi::TRACE.to_owned(),
        handler(|guest, ptr, len| {
            let message = engine::read(guest, ptr, len)?;
            tracing::info!(target: "service", "{}", String::from_utf8_lossy(&message));
            Ok(0)
        }),
    );

    table.insert(abi::CALLER.to_owned(), caller(false));
    table.insert(abi::CALLER_V2.to_owned(), caller(true));

    table.insert(
        abi::KEY_ID.to_owned(),
        handler(|guest, _, _| {
            let reply = match &guest.data().at.key {
                Some(id) => abi::wire::request(&[id.as_bytes()]),
                None => Vec::new(),
            };
            Ok(stage(guest, Ok(reply)))
        }),
    );

    table.insert(
        abi::VOUCH.to_owned(),
        handler(|guest, ptr, len| {
            let subject = engine::read(guest, ptr, len)?;
            let answer = vouch(guest.data_mut(), subject);
            Ok(stage(guest, answer))
        }),
    );

    table.insert(
        abi::CLIENT.to_owned(),
        handler(|guest, _, _| {
            let reply = match &guest.data().at.client.key {
                Some(client) => abi::wire::request(&[client.as_bytes()]),
                None => Vec::new(),
            };
            Ok(stage(guest, Ok(reply)))
        }),
    );

    table.insert(
        abi::CLIENT_IP.to_owned(),
        handler(|guest, _, _| {
            let at = &guest.data().at;
            let reply = match at.client.ip {
                Some(ip) => abi::wire::request(&[ip.to_string().as_bytes()]),
                None => Vec::new(),
            };
            Ok(stage(guest, Ok(reply)))
        }),
    );

    table.insert(
        abi::SERVICE.to_owned(),
        taped_reading(abi::SERVICE, |guest| {
            let Invocation { at, identify, .. } = guest.data();
            let told = identify(&at.service);
            Ok(Answer::Done(abi::wire::request(&[
                told.address.as_bytes(),
                at.digest.as_bytes(),
            ])))
        }),
    );

    table.insert(
        abi::SERVICE_V2.to_owned(),
        taped_reading(abi::SERVICE_V2, |guest| {
            let Invocation { at, identify, .. } = guest.data();
            let told = identify(&at.service);
            Ok(Answer::Done(abi::wire::request(&[
                told.address.as_bytes(),
                at.digest.as_bytes(),
                told.account.as_bytes(),
            ])))
        }),
    );

    table.insert(
        abi::DEADLINE.to_owned(),
        reading(abi::DEADLINE, |at| {
            let left = at.deadline.saturating_duration_since(Instant::now());
            Ok(Answer::Number(
                u64::try_from(left.as_millis()).unwrap_or(u64::MAX),
            ))
        }),
    );

    table.insert(
        abi::CPU_LEFT.to_owned(),
        taped_reading(abi::CPU_LEFT, |guest| {
            Ok(Answer::Number(guest.data().at.clock.left() / 1_000))
        }),
    );

    table.insert(
        abi::CALL_ID.to_owned(),
        reading(abi::CALL_ID, |at| {
            let id = match (at.record, at.span) {
                (Some(call), 0) => call.to_string(),
                (Some(call), span) => format!("{call}.{span}"),
                (None, span) => format!("local:{}.{}", at.chain, span),
            };
            Ok(Answer::Done(abi::wire::request(&[id.as_bytes()])))
        }),
    );

    table.insert(
        abi::DENY.to_owned(),
        handler(|guest, _, _| {
            guest.data_mut().denied = true;
            Ok(0)
        }),
    );

    table.insert(
        abi::LIMIT.to_owned(),
        handler(|guest, ptr, len| {
            let bytes = engine::read(guest, ptr, len)?;
            let answer = limit(guest.data_mut(), &bytes);
            Ok(stage(guest, answer))
        }),
    );

    table.insert(
        abi::ARG_LEN.to_owned(),
        handler(|guest, _, _| Ok(guest.data().args.len() as u64)),
    );

    // Answers with the blob's full length, which exceeds `capacity` when the
    // copy was truncated.
    table.insert(
        abi::ARG_READ.to_owned(),
        handler(|guest, ptr, capacity| {
            let args = std::mem::take(&mut guest.data_mut().args);
            let length = args.len();
            let written = engine::write(guest, ptr, &args[..length.min(capacity as usize)]);
            guest.data_mut().args = args;
            written?;
            Ok(length as u64)
        }),
    );

    // Registered for every service, including one given no syscalls.
    table.insert(
        abi::RESULT_READ.to_owned(),
        handler(|guest, ptr, capacity| {
            let staged = std::mem::take(&mut guest.data_mut().staged);
            let length = staged.len();
            let written = engine::write(guest, ptr, &staged[..length.min(capacity as usize)]);
            guest.data_mut().staged = staged;
            written?;
            Ok(length as u64)
        }),
    );

    table.insert(
        abi::DONE.to_owned(),
        handler(|guest, ptr, len| {
            let result = engine::read(guest, ptr, len)?;
            guest.data_mut().outcome = Some(Ok(result));
            Ok(0)
        }),
    );

    table.insert(
        abi::FAIL.to_owned(),
        handler(|guest, ptr, len| {
            let message = engine::read(guest, ptr, len)?;
            let message = String::from_utf8_lossy(&message).into_owned();
            guest.data_mut().outcome = Some(Err(message));
            Ok(0)
        }),
    );

    table.insert(
        abi::NOW.to_owned(),
        taped_reading(abi::NOW, |guest| Ok(Answer::Number((guest.data().now)()))),
    );

    table.insert(
        abi::RANDOM.to_owned(),
        handler(|guest, ptr, len| {
            let deck = guest.data().tape.clone();
            let replayed = deck
                .as_ref()
                .and_then(|deck| deck.lock().replay(abi::RANDOM, [0; 32]));
            let filled = engine::slice_mut(guest, ptr, len)?;
            match replayed {
                Some(Ok(Answer::Done(bytes))) if bytes.len() == filled.len() => {
                    filled.copy_from_slice(&bytes)
                }
                Some(Ok(_)) => bail!("the tape answered berm.random with another length"),
                Some(Err(diverged)) => return Err(diverged),
                None => {
                    getrandom::fill(filled)
                        .map_err(|_| anyhow!("the system's random source failed"))?;
                    if let Some(deck) = deck {
                        let bytes = filled.to_vec();
                        deck.lock()
                            .record(abi::RANDOM, [0; 32], Answer::Done(bytes));
                    }
                }
            }
            Ok(0)
        }),
    );

    table
}

/// [`abi::CALLER`], or [`abi::CALLER_V2`] with a calling service's `account`.
fn caller(account: bool) -> Door {
    handler(move |guest, _, _| {
        let Invocation { at, identify, .. } = guest.data();
        let flag = |owner: bool| if owner { &b"1"[..] } else { &b"0"[..] };
        let user = || {
            at.user
                .iter()
                .flat_map(|user| [user.issuer.as_bytes(), user.subject.as_bytes()])
        };
        let told = match &at.caller {
            Some(Asking::Service(service)) => Some(identify(service)),
            _ => None,
        };
        let fields: Vec<&[u8]> = match (&at.caller, &told) {
            (Some(Asking::Service(service)), Some(told)) => {
                let owner = split(service).0 == split(&at.service).0;
                [&b"service"[..], told.address.as_bytes()]
                    .into_iter()
                    .chain(account.then_some(told.account.as_bytes()))
                    .chain([flag(owner)])
                    .chain(user())
                    .collect()
            }
            (Some(Asking::Anonymous), _) => vec![b"anonymous"],
            (Some(Asking::Account { id, owner }), _) => {
                vec![b"account", id.as_bytes(), flag(*owner)]
            }
            (Some(Asking::App { id, account, owner }), _) => {
                [&b"app"[..], id.as_bytes(), account.as_bytes(), flag(*owner)]
                    .into_iter()
                    .chain(user())
                    .collect()
            }
            _ => Vec::new(),
        };
        let reply = if fields.is_empty() {
            Vec::new()
        } else {
            abi::wire::request(&fields)
        };
        Ok(stage(guest, Ok(reply)))
    })
}

fn reading(name: &'static str, read: fn(&Callsite) -> Result<Answer>) -> Door {
    taped_reading(name, move |guest| read(&guest.data().at))
}

fn taped_reading(
    name: &'static str,
    read: impl Fn(&Caller<'_, Invocation>) -> Result<Answer> + Send + Sync + 'static,
) -> Door {
    handler(move |guest, _, _| {
        let deck = guest.data().tape.clone();
        let replayed = deck
            .as_ref()
            .and_then(|deck| deck.lock().replay(name, [0; 32]));
        let answer = match replayed {
            Some(answer) => answer?,
            None => {
                let answer = read(guest)?;
                if let Some(deck) = deck {
                    deck.lock().record(name, [0; 32], answer.clone());
                }
                answer
            }
        };
        match (name, answer) {
            (abi::NOW | abi::DEADLINE | abi::CPU_LEFT, Answer::Number(number)) => Ok(number),
            (abi::NOW | abi::DEADLINE | abi::CPU_LEFT, _) | (_, Answer::Number(_)) => {
                bail!("the tape answered {name} with the wrong kind of reading")
            }
            (_, answer) => Ok(stage(guest, answer.reply())),
        }
    })
}

/// Lower `invocation`'s budget to what `bytes` holds, as [`abi::LIMIT`]
/// reads it.
fn limit(invocation: &mut Invocation, bytes: &[u8]) -> Result<Vec<u8>> {
    let [cpu, read, written, memory]: [u64; 4] = match bytes.len() {
        32 => std::array::from_fn(|i| {
            u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().expect("eight bytes"))
        }),
        _ => return Err(Refused(String::from("a limit is four u64s")).into()),
    };
    if invocation.limited {
        return Err(Refused(String::from("a call lowers its budget once")).into());
    }
    let own = invocation.at.own.clone();
    let clock = invocation.at.clock.clone();
    let held_cpu = clock.budget();
    let (held_read, held_written) = own.budget();
    if cpu > held_cpu || read > held_read || written > held_written {
        return Err(Refused(format!(
            "a call lowers its budget of {held_cpu}µs of CPU, {held_read} rows read and \
             {held_written} rows written, never raises it"
        ))
        .into());
    }
    if memory != 0 {
        invocation.held.lower(memory)?;
    }
    if cpu != 0 {
        clock.lower(cpu);
    }
    own.lower(read, written);
    if invocation.at.parent.is_none() {
        own.chain.lower(Share { cpu, read, written });
    }
    invocation.limited = true;
    Ok(Vec::new())
}

/// Have the rest of `invocation`'s chain run for `subject`, vouched for by its
/// service.
fn vouch(invocation: &mut Invocation, subject: Vec<u8>) -> Result<Vec<u8>> {
    let issuer = invocation.at.service.clone();
    let at = &mut invocation.at;
    if at.user.is_some() {
        return Err(Refused(String::from("the chain already runs for a user")).into());
    }
    let subject =
        String::from_utf8(subject).map_err(|_| Refused(String::from("a subject is UTF-8 text")))?;
    if subject.is_empty() {
        return Err(Refused(String::from("a subject names someone")).into());
    }
    at.user = Some(User {
        issuer,
        subject: subject.into(),
    });
    Ok(Vec::new())
}

fn handler(
    call: impl Fn(&mut Caller<'_, Invocation>, u64, u64) -> Result<u64> + Send + Sync + 'static,
) -> Door {
    Door::Builtin(Arc::new(call))
}

/// A host policy refusal that ends the invocation and reaches its caller.
#[derive(Debug)]
pub struct Abort(pub Failure);

impl std::fmt::Display for Abort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Abort {}
