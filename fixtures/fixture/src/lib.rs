//! The reference guest: the smallest real service, and what berm is measured
//! and tested against.
//!
//! Each tool prices or proves one thing. `berm/berm/examples/measure.rs` and
//! `load.rs` read the numbers off them, and `tests/tools.rs` is the only
//! exercise the SDK's host-side `test::call` gets.

// Off a guest target `cargo test` runs the tools below natively.
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use berm_lang::{Caller, Result, Schema, event, key, secret::Secret, tool};
use core::time::Duration;

berm_lang::declare_service!(fixture);

/// Answers its arguments back
///
/// Answers its arguments back.
#[tool(
    access = "public",
    budget(cpu = 10000, read = 10, written = 10, memory = 16)
)]
pub fn echo(
    /// The text to echo back.
    query: String,
    /// Page number, zero-indexed.
    page: Option<u32>,
) -> Result<Echo> {
    Ok(Echo { query, page })
}

/// Carry
///
/// Takes its arguments without reading them, to price the parse `echo`
/// makes of the same payload.
#[tool(access = "public")]
pub fn carry() -> Result<()> {
    Ok(())
}

/// Spin
///
/// Loops `rounds` times, to run a call past the CPU time it includes.
#[tool(access = "public")]
pub fn spin(rounds: u64) -> Result<u64> {
    let mut acc = 0u64;
    for round in 0..rounds {
        acc = core::hint::black_box(acc.wrapping_mul(31).wrapping_add(round));
    }
    Ok(acc)
}

/// Spent
///
/// Loops `rounds` times, answering the CPU left before and after.
#[tool(access = "public")]
pub fn spent(rounds: u64) -> Result<Vec<u64>> {
    let before = berm_lang::cpu_left();
    let mut acc = 0u64;
    for round in 0..rounds {
        acc = core::hint::black_box(acc.wrapping_mul(31).wrapping_add(round));
    }
    core::hint::black_box(acc);
    Ok(alloc::vec![before, berm_lang::cpu_left()])
}

/// Lowered
///
/// Lowers this call's memory budget to `memory` bytes, `0` keeping it, then
/// loops `rounds` times, answering whether lowering it again was refused.
#[tool(access = "public")]
pub fn lowered(memory: u64, rounds: u64) -> Result<bool> {
    berm_lang::limit(0, 0, 0, memory)?;
    let refused = berm_lang::limit(0, 0, 0, memory).is_err();
    core::hint::black_box(spin(rounds)?);
    Ok(refused)
}

/// Makes 100 host calls, to price one
///
/// Makes 100 host calls, to price one.
#[tool(access = "public")]
pub fn chatty() -> Result<()> {
    let mut total = 0;
    for _ in 0..100 {
        total += berm_lang::args_len();
    }
    if total == usize::MAX {
        return Err("impossible".into());
    }
    Ok(())
}

/// Allocates, to prove the heap arrives without a second entry
///
/// Allocates, to prove the heap arrives without a second entry.
#[tool(access = "public")]
pub fn probe() -> Result<Vec<u8>> {
    let v = alloc::vec![7u8; 4096];
    Ok(v[..2].to_vec())
}

/// Reads one stored key and answers whether it was set. Under
///
/// Reads one stored key and answers whether it was set. Under
/// `examples/load.rs` the read stands in for a host call that waits on
/// I/O.
#[tool(access = "public")]
pub fn wait() -> Result<Wait> {
    Ok(match berm_lang::get_raw("wait")? {
        Some(_) => Wait::Set,
        None => Wait::Unset,
    })
}

/// Fetch
///
/// Fetches `url`, posting `body` when there is one, and answers the status
/// and the body's length.
#[tool(access = "public")]
pub fn fetch(
    url: String,
    /// One `Name: Value` header, which may name `{secret:fixture}` or
    /// `{secret:spare}`.
    header: Option<String>,
    /// What to post, which may name `{secret:fixture}` or `{secret:spare}`.
    body: Option<String>,
) -> Result<Fetched> {
    let header = header.as_deref().and_then(|header| {
        header
            .split_once(':')
            .map(|(name, value)| (name.trim(), value.trim()))
    });
    let response = match &body {
        Some(body) => berm_lang::http::fetch("POST", &url, header.as_slice(), body.as_bytes())?,
        None => berm_lang::http::fetch("GET", &url, header.as_slice(), b"")?,
    };
    Ok(Fetched {
        status: response.status,
        bytes: response.body.len() as u64,
    })
}

/// Answers 32 bytes from the host's random source, as hex
///
/// Answers 32 bytes from the host's random source, as hex.
#[tool(access = "public")]
pub fn random() -> Result<String> {
    let mut bytes = [0; 32];
    berm_lang::random(&mut bytes);
    Ok(hex::encode(bytes))
}

/// Answers its copy's `greeting` var
///
/// Answers its copy's `greeting` var.
#[tool(access = "public")]
pub fn greet() -> Result<String> {
    Ok(berm_lang::var("greeting")?)
}

/// Reads a var `[vars]` does not declare
///
/// Reads a var `[vars]` does not declare.
#[tool(access = "public")]
pub fn undeclared() -> Result<String> {
    Ok(berm_lang::var("missing")?)
}

/// Whoami
///
/// Says who called: `account ID`, `app ID ACCOUNT`, `service ADDRESS`,
/// `anonymous` or `itself`, then ` owner` when the caller stands in the
/// deployment's own account, and ` user ISSUER SUBJECT` when the chain runs
/// for a user.
#[tool(access = "public")]
pub fn whoami() -> Result<String> {
    let (mut said, owner, user) = match berm_lang::caller()? {
        Caller::Itself => (String::from("itself"), false, None),
        Caller::Anonymous => (String::from("anonymous"), false, None),
        Caller::Account { id, owner } => (format!("account {id}"), owner, None),
        Caller::App {
            id,
            account,
            owner,
            user,
        } => (format!("app {id} {account}"), owner, user),
        Caller::Service {
            address,
            owner,
            user,
            ..
        } => (format!("service {address}"), owner, user),
    };
    if owner {
        said.push_str(" owner");
    }
    if let Some(user) = user {
        said.push_str(&format!(" user {} {}", user.issuer, user.subject));
    }
    if let Some(key) = key::id()? {
        said.push_str(&format!(" key {key}"));
    }
    Ok(said)
}

/// Calling service
///
/// The address of the service that called and the account that owns it.
#[tool(access = "public")]
pub fn calling() -> Result<Vec<String>> {
    match berm_lang::caller()? {
        Caller::Service {
            address, account, ..
        } => Ok([address, account].into()),
        _ => Err(berm_lang::deny("services only")),
    }
}

/// Answers `ok` to a service, and denies any other caller
///
/// Answers `ok` to a service, and denies any other caller.
#[tool(access = "public")]
pub fn guarded() -> Result<String> {
    match berm_lang::caller()? {
        Caller::Service { .. } => Ok("ok".into()),
        _ => Err(berm_lang::deny("services only")),
    }
}

/// Askguarded
///
/// Calls `guarded` on `fixture`, and answers what it said.
#[tool(access = "public")]
pub fn askguarded() -> Result<String> {
    Ok(crate::fixture::calls::guarded()?)
}

/// Calls `whoami` on `fixture`, and answers what it said
///
/// Calls `whoami` on `fixture`, and answers what it said.
#[tool(access = "public")]
pub fn askwho() -> Result<String> {
    Ok(crate::fixture::calls::whoami()?)
}

/// Vouched
///
/// Vouches for `subject`, then calls `whoami` on `fixture`, and answers
/// what it said.
#[tool(access = "public")]
pub fn vouched(
    /// Who the chain runs for from here on.
    subject: String,
) -> Result<String> {
    berm_lang::vouch(&subject)?;
    Ok(crate::fixture::calls::whoami()?)
}

/// HTTP batch probe
///
/// Sends requests to `urls`, with a header on the first request.
#[tool(access = "public")]
pub fn http_batch_probe(
    urls: Vec<String>,
    header: Option<String>,
    body: Option<String>,
    literal: Option<bool>,
    aws: Option<bool>,
    fail: Option<bool>,
) -> Result<Vec<u16>> {
    let header = header
        .as_deref()
        .and_then(|header| header.split_once(':'))
        .map(|(name, value)| (name, value.trim()));
    let requests: Vec<_> = urls
        .iter()
        .enumerate()
        .map(|(index, url)| berm_lang::http::Request {
            method: if body.is_some() { "POST" } else { "GET" },
            url,
            headers: if index == 0 { header.as_slice() } else { &[] },
            body: body.as_deref().unwrap_or_default().as_bytes(),
            timeout: None,
            limit: None,
        })
        .collect();
    let replies = if aws == Some(true) {
        let key = berm_lang::http::Aws {
            key_id: "fixture",
            secret_key: "spare",
            region: "us-east-1",
            service: "ses",
        };
        key.fetch_all(&requests)?
    } else if literal == Some(true) {
        berm_lang::http::fetch_all_literal_body(&requests)?
    } else {
        berm_lang::http::fetch_all(&requests)?
    };
    if fail == Some(true) {
        return Err("probe failed after the requests".into());
    }
    Ok(replies
        .into_iter()
        .map(|reply| reply.map_or(0, |r| r.status))
        .collect())
}

/// Sign a URL
///
/// Signs an upload to `url` for `seconds` with the key whose ID is `key_id`,
/// stores the address and answers it, or fails once it is stored.
#[tool(access = "public")]
pub fn sign_url_probe(
    url: String,
    key_id: String,
    seconds: u64,
    fail: Option<bool>,
) -> Result<String> {
    let key = berm_lang::http::Aws {
        key_id: &key_id,
        secret_key: "bucket_key",
        region: "us-east-1",
        service: "s3",
    };
    let signed = key.sign_url("PUT", &url, Some(5), Duration::from_secs(seconds))?;
    berm_lang::set("signed", &signed)?;
    if fail == Some(true) {
        return Err("failed after signing".into());
    }
    Ok(signed)
}

/// Inspect HTTP replies
#[tool(access = "public")]
pub fn http_reply_probe(urls: Vec<String>) -> Result<Vec<HttpReply>> {
    let requests: Vec<_> = urls
        .iter()
        .map(|url| berm_lang::http::Request {
            method: "GET",
            url,
            headers: &[],
            body: b"",
            timeout: None,
            limit: None,
        })
        .collect();
    let replies = match requests.as_slice() {
        [one] => alloc::vec![berm_lang::http::fetch(
            one.method,
            one.url,
            one.headers,
            one.body
        )],
        _ => berm_lang::http::fetch_all(&requests)?,
    };
    Ok(replies
        .into_iter()
        .map(|reply| match reply {
            Ok(response) => HttpReply::Response {
                status: response.status,
                body: String::from_utf8_lossy(&response.body).into_owned(),
            },
            Err(error) if error.refused() => HttpReply::Refused {
                explanation: error.explanation().map(String::from),
            },
            Err(error) => HttpReply::Failed {
                message: error.message().into(),
            },
        })
        .collect())
}

#[derive(Schema)]
pub enum HttpReply {
    Response { status: u16, body: String },
    Refused { explanation: Option<String> },
    Failed { message: String },
}

/// Runtime secret owner
#[tool(access = "public")]
pub fn secret_owner(id: String, host: String) -> Result<Option<String>> {
    Ok(berm_lang::secret::owner(&id, &host)?)
}

/// Bind a runtime secret
#[tool(access = "public")]
pub fn bind_secret(id: String, host: String) -> Result<bool> {
    Ok(berm_lang::secret::bind(&id, &host)?)
}

/// Save a runtime secret
#[tool(access = "public")]
pub fn save_secret(value: Secret, host: String, fail: Option<bool>) -> Result<String> {
    let id = berm_lang::secret::put("Fixture", &value, &[host.as_str()])?;
    if fail == Some(true) {
        return Err(id.into());
    }
    Ok(id)
}

/// Remove a runtime secret this service saved
#[tool(access = "public")]
pub fn remove_secret(id: String) -> Result<bool> {
    Ok(berm_lang::secret::remove(&id)?)
}

/// Call a peer's note tool
#[tool(access = "public")]
pub fn ask_note(target: String, word: String) -> Result<String> {
    let args = format!(r#"{{"word":{}}}"#, berm_lang::json::to(&word)?);
    Ok(berm_lang::call(&target, "note", &args)?)
}

/// Reach
///
/// Makes the host calls no other tool here makes, whatever each answers, so
/// this image imports them. Answers `url`'s fetch status, when it had one.
#[tool(access = "public")]
pub fn reach(url: String) -> Result<Option<u16>> {
    let request = berm_lang::http::Request {
        method: "GET",
        url: &url,
        headers: &[],
        body: b"",
        timeout: Some(1_000),
        limit: None,
    };
    let _ = berm_lang::client();
    let fetched = berm_lang::http::fetch_all(core::slice::from_ref(&request))?;
    Ok(fetched
        .into_iter()
        .next()
        .and_then(|fetched| fetched.ok())
        .map(|response| response.status))
}

/// Client context
///
/// Read the chain's daily client key and IP, optionally through another service.
#[tool(access = "public")]
pub fn client_context(target: Option<String>) -> Result<Vec<Option<String>>> {
    if let Some(target) = target {
        return Ok(berm_lang::json::from(&berm_lang::call(
            &target,
            "client_context",
            "{}",
        )?)?);
    }
    Ok(alloc::vec![
        berm_lang::client()?,
        berm_lang::client_ip()?.map(|ip| ip.to_string())
    ])
}

/// Always fails, to exercise the error path
///
/// Always fails, to exercise the error path.
#[tool(access = "public")]
pub fn boom() -> Result<()> {
    Err("boom, as requested".into())
}

/// Flaky
///
/// Fetches `url`, draws 4 random bytes, then fails with the body it got and
/// the bytes, to exercise a tape. Its budget holds a 3 MiB body.
#[tool(access = "public", budget(memory = 32))]
pub fn flaky(url: String) -> Result<()> {
    let response = berm_lang::http::fetch("GET", &url, &[], b"")?;
    let mut bytes = [0; 4];
    berm_lang::random(&mut bytes);
    Err(format!(
        "upstream said {} ({})",
        String::from_utf8_lossy(&response.body),
        hex::encode(bytes)
    )
    .into())
}

/// Nest
///
/// Calls `echo` on whatever is deployed as `inner`, and says which kind of
/// failure came back.
#[tool(access = "public")]
pub fn nest(query: String, page: Option<u32>) -> Result<Echo> {
    let args = berm_lang::json::to(&Echo { query, page })?;
    match berm_lang::call("inner", "echo", &args) {
        Ok(result) => Ok(berm_lang::json::from(&result)?),
        Err(error) if error.refused() => Err(format!("refused: {}", error.message()).into()),
        Err(error) => Err(error.into()),
    }
}

/// Tick
///
/// Counts how many times it has run, arming itself to run again in `delay`
/// milliseconds until it has run three times. Proves an invocation can
/// outlive the one that asked for it, and that what crosses the gap is the
/// service's own keys.
#[tool(access = "private")]
pub fn tick(delay: u64) -> Result<Round> {
    let round = berm_lang::get::<u64>("ticks").ok().flatten().unwrap_or(0) + 1;
    berm_lang::set("ticks", &round)?;

    // The delay rides along, so each round arms the next on the same one.
    if round < 3 {
        berm_lang::after(delay, "fixture", "tick", &format!(r#"{{"delay":{delay}}}"#))?;
    }
    Ok(Round {
        round,
        at: berm_lang::now(),
    })
}

/// Arm
///
/// Arms `note` with `word` to run at once, then fetches `url`, and fails
/// unless it answers `200`.
#[tool(access = "public")]
pub fn arm(word: String, url: String) -> Result<()> {
    let args = format!(r#"{{"word":{}}}"#, berm_lang::json::to(&word)?);
    berm_lang::after(0, "", "note", &args)?;
    match berm_lang::http::fetch("GET", &url, &[], b"")?.status {
        200 => Ok(()),
        status => Err(format!("upstream said {status}").into()),
    }
}

/// Note
///
/// Writes `word` under `note`, emits it as a `Noted` event, answers what it
/// reads back, and fails when `word` is `fail`.
#[tool(access = "public")]
pub fn note(word: String) -> Result<String> {
    berm_lang::set_raw("note", word.as_bytes())?;
    berm_lang::emit!(Noted {
        bytes: word.len() as u64,
        word: word.clone(),
    })?;
    if word == "fail" {
        return Err("failed, as requested".into());
    }
    let seen = berm_lang::get_raw("note")?.ok_or("note was not kept")?;
    Ok(String::from_utf8_lossy(&seen).into_owned())
}

/// Relay
///
/// Calls `note` on `inner` with `word`, carries on whether or not that
/// failed, emits `word` under the topic `relay`, and answers what this
/// service reads back under `note`.
#[tool(access = "public")]
pub fn relay(word: String) -> Result<String> {
    let args = format!(r#"{{"word":{}}}"#, berm_lang::json::to(&word)?);
    let _ = berm_lang::call("inner", "note", &args);
    berm_lang::emit(&["relay"], &word)?;
    Ok(match berm_lang::get_raw("note")? {
        Some(seen) => String::from_utf8_lossy(&seen).into_owned(),
        None => String::from("unset"),
    })
}

/// Ask
///
/// Calls `peek` on `fixture`, then `echo` on `fixture` with the note it
/// read, and answers the query `echo` answered.
#[tool(access = "public")]
pub fn ask() -> Result<String> {
    use crate::fixture::calls;

    let peek = calls::peek()?;
    let echoed = calls::echo(None, peek.note.unwrap_or_default())?;
    Ok(echoed.query)
}

/// Peek
///
/// Reads `note`, then tries to write it, emit under `note`, arm `tick`,
/// call `note` on `inner` and save a secret, and answers what it read and
/// what each attempt was told.
#[tool(access = "public", query)]
pub fn peek() -> Result<Peek> {
    let told = |attempt: core::result::Result<(), berm_lang::CallError>| match attempt {
        Ok(()) => String::from("allowed"),
        Err(error) => error.message().into(),
    };
    let note = berm_lang::get_raw("note")
        .ok()
        .flatten()
        .map(|value| String::from_utf8_lossy(&value).into_owned());
    Ok(Peek {
        note,
        attempts: Attempts {
            set: told(berm_lang::set_raw("note", b"peeked")),
            emit: told(berm_lang::emit(&["note"], "peeked")),
            after: told(berm_lang::after(0, "fixture", "tick", r#"{"delay":0}"#)),
            call: told(berm_lang::call("inner", "note", r#"{"word":"peeked"}"#).map(|_| ())),
            secret: told(berm_lang::secret::put("Peeked", "key", &["127.0.0.1"]).map(|_| ())),
        },
    })
}

/// Recurse
///
/// Calls itself on `inner` one level deeper, which is this same service
/// when deployed under that name — the runaway a depth limit exists to
/// stop. Answers how many levels got through before the host refused.
#[tool(access = "public")]
pub fn recurse(depth: u32) -> Result<u32> {
    let deeper = depth + 1;
    match berm_lang::call("inner", "recurse", &format!(r#"{{"depth":{deeper}}}"#)) {
        Ok(reached) => Ok(berm_lang::json::from(&reached)?),
        // The bottom of the chain: the host refused to go further, and the
        // depth reached rides back up as the result.
        Err(error) if error.refused() => Ok(deeper),
        Err(error) => Err(error.into()),
    }
}

/// What `echo` answers.
#[derive(Schema)]
pub struct Echo {
    pub query: String,
    pub page: Option<u32>,
}

/// What `wait` answers.
#[derive(Schema)]
pub enum Wait {
    Set,
    Unset,
}

/// What `fetch` answers.
#[derive(Schema)]
pub struct Fetched {
    pub status: u16,
    /// The body's length.
    pub bytes: u64,
}

/// What `tick` answers.
#[derive(Schema)]
pub struct Round {
    /// How many times it has run, this time included.
    pub round: u64,
    /// When, in Unix milliseconds.
    pub at: u64,
}

/// A word `note` wrote.
#[event]
pub struct Noted {
    pub word: String,
    /// Its length in bytes.
    pub bytes: u64,
}

/// What `peek` answers.
#[derive(Schema)]
pub struct Peek {
    /// What `note` held, if anything.
    pub note: Option<String>,
    pub attempts: Attempts,
}

/// What each of `peek`'s attempts was told.
#[derive(Schema)]
pub struct Attempts {
    pub set: String,
    pub emit: String,
    pub after: String,
    pub call: String,
    pub secret: String,
}

/// Calls or schedules a tool at a deployment address
///
/// Calls or schedules a tool at a deployment address.
#[tool(access = "public")]
pub fn invoke(service: String, tool: String, args: String, delay: Option<u64>) -> Result<String> {
    if let Some(delay) = delay {
        berm_lang::after(delay, &service, &tool, &args)?;
        return Ok(String::new());
    }
    Ok(berm_lang::call(&service, &tool, &args)?)
}

#[derive(Schema)]
pub struct StoredText {
    pub text: Option<String>,
    pub bytes: Option<Vec<u8>>,
}

/// Stored text
#[tool(access = "public")]
pub fn stored_text(
    key: String,
    text: Option<String>,
    bytes: Option<Vec<u8>>,
) -> Result<StoredText> {
    if let Some(text) = text {
        berm_lang::set_raw(&key, text.as_bytes())?;
    }
    if let Some(bytes) = bytes {
        berm_lang::set_raw(&key, &bytes)?;
    }
    let bytes = berm_lang::get_raw(&key)?;
    let text = bytes
        .clone()
        .map(|bytes| {
            String::from_utf8(bytes).map_err(|_| format!("{key} holds a value that isn't UTF-8"))
        })
        .transpose()?;
    Ok(StoredText { text, bytes })
}

#[derive(Schema)]
pub struct Forgot {
    pub before: bool,
    pub after: bool,
}

/// Forget
///
/// Removes `key`, answering whether it held a value before and after.
#[tool(access = "public")]
pub fn forget(key: String) -> Result<Forgot> {
    let before = berm_lang::get_raw(&key)?.is_some();
    berm_lang::delete(&key)?;
    let after = berm_lang::get_raw(&key)?.is_some();
    Ok(Forgot { before, after })
}

/// Read call context
///
/// Can fail with the same context so the host keeps a replay tape.
#[tool(access = "public")]
fn call_context(fail: Option<bool>) -> Result<berm_lang::serde_json::Value> {
    let service = berm_lang::service()?;
    let context = berm_lang::serde_json::json!({
        "address": service.address,
        "account": service.account,
        "digest": service.digest,
        "deadline": berm_lang::deadline(),
        "id": berm_lang::call_id()?,
    });
    if fail == Some(true) {
        return Err(berm_lang::json::to(&context)?.into());
    }
    Ok(context)
}
