//! Calling a tool on another service.
//!
//! Qualified targets identify running deployments as `owner/service`.

use crate::{abi::wire, host, sys};
use alloc::string::String;
use core::net::IpAddr;

pub use host::CallError;

/// Run `tool` on the service deployed as `service`, with `args` as its argument
/// blob — the same JSON a model would have sent it.
///
/// ```ignore
/// let result = berm_lang::call("alice/weather", "forecast", r#"{"city":"Oslo"}"#)?;
/// ```
///
/// `Err` says which kind of failure it was. [`CallError::Refused`] means
/// nothing ran — no such service, or the chain is already as deep as the host
/// allows — and [`CallError::Failed`] means the tool ran and reported failure.
pub fn call(service: &str, tool: &str, args: &str) -> Result<String, CallError> {
    let request = wire::request(&[service.as_bytes(), tool.as_bytes(), args.as_bytes()]);
    let result = host::call(sys::CALL, &request)?;
    Ok(String::from_utf8(result)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

/// Have `tool` on `service` run in `delay` milliseconds, and return now.
/// An empty `service` targets the deployment scheduling the wake.
///
/// ```ignore
/// berm_lang::after(300, "weather", "poll", "{}")?;
/// ```
///
/// It is armed once this invocation returns ok, with what the invocation
/// wrote: one that fails arms nothing. One wake per service: arming again drops
/// whatever this one had pending. The invocation it starts carries nothing from
/// this one; what the woken tool needs goes in [`crate::set`]. Its failure is
/// logged by the host and reaches no one; the service and tool are checked by
/// this call.
pub fn after(delay: u64, service: &str, tool: &str, args: &str) -> Result<(), CallError> {
    let request = wire::request(&[
        itoa::Buffer::new().format(delay).as_bytes(),
        service.as_bytes(),
        tool.as_bytes(),
        args.as_bytes(),
    ]);
    host::call(sys::CALL_AFTER, &request)?;
    Ok(())
}

/// Who made a call, as the platform verified it. `owner` is whether the
/// caller stands in the account owning this deployment: the account itself, a
/// key bound to it, a member of the org it is, an app it registered, or one of
/// its services. On a local host every caller does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// This service's own cron or wake.
    Itself,
    /// A call from outside with no sign-in.
    Anonymous,
    /// A CLI session or an API key. `id` is the account billed: the org for a
    /// key bound to one, else the person.
    Account { id: String, owner: bool },
    /// A browser's call through app `id`, which `account` registered and pays
    /// for. `user` is the end user the app's identity provider verified.
    App {
        id: String,
        account: String,
        owner: bool,
        user: Option<User>,
    },
    /// Another service through [`call`]. `address` is its `owner/name`, to show:
    /// an owner's handle can change, and another account can then take it.
    /// `account` is the id of the account that owns it, to store and compare.
    /// `user` is the end user carried down the chain.
    Service {
        address: String,
        account: String,
        owner: bool,
        user: Option<User>,
    },
}

/// Who made this call, as the host says; never what the caller claims.
///
/// ```ignore
/// if !matches!(berm_lang::caller()?, Caller::Account { owner: true, .. }) {
///     return Err(berm_lang::deny("only the owner reads this"));
/// }
/// ```
pub fn caller() -> Result<Caller, CallError> {
    let reply = host::call(sys::CALLER_V2, &[])?;
    let unreadable =
        || CallError::Failed(String::from("host framed a reply this guest cannot read"));
    if reply.is_empty() {
        return Ok(Caller::Itself);
    }
    let fields = wire::fields(&reply).map_err(|_| unreadable())?;
    let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
    let user = |rest: &[&[u8]]| match rest {
        [] => Ok(None),
        [issuer, subject] => Ok(Some(User {
            issuer: text(issuer),
            subject: text(subject),
        })),
        _ => Err(unreadable()),
    };
    let owner = |flag: &[u8]| flag == b"1";
    match fields.as_slice() {
        [kind] if *kind == b"anonymous" => Ok(Caller::Anonymous),
        [kind, id, flag] if *kind == b"account" => Ok(Caller::Account {
            id: text(id),
            owner: owner(flag),
        }),
        [kind, id, account, flag, rest @ ..] if *kind == b"app" => Ok(Caller::App {
            id: text(id),
            account: text(account),
            owner: owner(flag),
            user: user(rest)?,
        }),
        [kind, address, account, flag, rest @ ..] if *kind == b"service" => Ok(Caller::Service {
            address: text(address),
            account: text(account),
            owner: owner(flag),
            user: user(rest)?,
        }),
        _ => Err(unreadable()),
    }
}

/// An end user as the host verified them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// The identity provider or service that vouched for the user.
    pub issuer: String,
    /// Who they are to that issuer.
    pub subject: String,
}

/// The service executing this invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// Its `owner/name`, to show and link: an owner's handle can change, and
    /// another account can then take it. Its name alone on a local node.
    pub address: String,
    pub digest: String,
    /// The id of the account that owns it, to store and compare: the `id` of
    /// [`Caller::Account`] when that account calls.
    pub account: String,
}

/// The deployment running this tool.
pub fn service() -> Result<Service, CallError> {
    let reply = host::call(sys::SERVICE_V2, &[])?;
    let unreadable =
        || CallError::Failed(String::from("host framed a reply this guest cannot read"));
    match wire::fields(&reply).map_err(|_| unreadable())?.as_slice() {
        [address, digest, account] => Ok(Service {
            address: String::from_utf8_lossy(address).into_owned(),
            digest: String::from_utf8_lossy(digest).into_owned(),
            account: String::from_utf8_lossy(account).into_owned(),
        }),
        _ => Err(unreadable()),
    }
}

/// The call record ID, with a `.span` suffix for nested calls. An unrecorded
/// invocation has a process-local `local:chain.span` ID.
pub fn call_id() -> Result<String, CallError> {
    let reply = host::call(sys::CALL_ID, &[])?;
    let unreadable =
        || CallError::Failed(String::from("host framed a reply this guest cannot read"));
    match wire::fields(&reply).map_err(|_| unreadable())?.as_slice() {
        [id] => Ok(String::from_utf8_lossy(id).into_owned()),
        _ => Err(unreadable()),
    }
}

/// Run the rest of this invocation, and every call it makes after, for the end
/// user `subject`, with this service as the issuer nested calls see.
///
/// ```ignore
/// let account = verified_session(&token)?;
/// berm_lang::vouch(&account)?;
/// let plan = berm_lang::call("billing", "plan", "{}")?;
/// ```
///
/// [`CallError::Refused`] in a chain that already runs for a user, and for
/// an empty subject.
pub fn vouch(subject: &str) -> Result<(), CallError> {
    host::call(sys::VOUCH, subject.as_bytes())?;
    Ok(())
}

/// Lower this call's budget for this call alone, once, from now on: `cpu` in
/// microseconds, rows `read`, rows `written`, `memory` in bytes, `0` keeping
/// each. Memory is billed at the budget it holds:
///
/// ```ignore
/// berm_lang::limit(0, 0, 0, 4 << 20)?;
/// ```
///
/// [`CallError::Refused`] a second time in one call, past the budget, and
/// below the memory the call holds already.
pub fn limit(cpu: u64, read: u64, written: u64, memory: u64) -> Result<(), CallError> {
    let mut bytes = [0u8; 32];
    for (slot, value) in bytes
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip([cpu, read, written, memory])
    {
        *slot = value.to_le_bytes();
    }
    host::call(sys::LIMIT, &bytes)?;
    Ok(())
}

/// The outside client this chain runs for, as an opaque key that names it for
/// one day, carried into every nested call. `None` when the host supplied none.
pub fn client() -> Result<Option<String>, CallError> {
    let reply = host::call(sys::CLIENT, &[])?;
    let unreadable =
        || CallError::Failed(String::from("host framed a reply this guest cannot read"));
    match wire::fields(&reply).map_err(|_| unreadable())?.as_slice() {
        [] => Ok(None),
        [key] => Ok(Some(String::from_utf8_lossy(key).into_owned())),
        _ => Err(unreadable()),
    }
}

/// The outside client's IP address, carried into every nested call. `None`
/// when the host supplied none.
pub fn client_ip() -> Result<Option<IpAddr>, CallError> {
    let reply = host::call(sys::CLIENT_IP, &[])?;
    let unreadable = || CallError::Failed(String::from("host framed an invalid client IP"));
    match wire::fields(&reply).map_err(|_| unreadable())?.as_slice() {
        [] => Ok(None),
        [ip] => core::str::from_utf8(ip)
            .ok()
            .and_then(|ip| ip.parse().ok())
            .map(Some)
            .ok_or_else(unreadable),
        _ => Err(unreadable()),
    }
}

/// Refuse this call, for who made it or for what it asked, with `message`: the
/// tool fails, and the host counts the call as denied.
pub fn deny(message: &str) -> crate::Error {
    host::deny();
    message.into()
}
