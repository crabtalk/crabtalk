# berm-lang

Write MCP tools in Rust and run them on [CrabTalk](https://crabtalk.ai), on your machine or online. Each `#[tool]` function is a tool an AI can call, with SQLite storage, HTTP, secrets and schedules to use.

Start one with `crab new`, from the [`crab` command](https://crabtalk.ai/docs/platform/quickstart). The [development docs](https://crabtalk.ai/docs/development/introduction) cover each capability.

The tools of one crate make a service. A service is one WebAssembly module, confined to its own memory, reaching the world only through the host calls it was given. This crate owns the ABI, so you never see a call number or a pointer pair.

```rust
#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

use alloc::string::String;
use berm_lang::{Result, Schema, tool};

/// Echo the query back
#[tool(access = "public")]
pub fn echo(
    /// The text to echo back.
    query: String,
    /// Page number, zero-indexed.
    page: Option<u32>,
) -> Result<Echo> {
    Ok(Echo { query, page })
}

/// What `echo` answers.
#[derive(Schema)]
pub struct Echo {
    pub query: String,
    pub page: Option<u32>,
}
```

A function marked `#[tool(...)]`, in any module of the service's crate, is a tool, and its doc comment is what the model reads when deciding to call it. Its parameters are its arguments — their types, their doc comments, and `Option` for the ones the model may omit — and the `Ok` of its `Result` is its reply. An `Option<T>` result permits `null`, represented by `anyOf` in its JSON Schema. `#[tool]` takes `query`, `cron`, `webhook` and `events = "name"`. `#[derive(Schema)]` gives a type its JSON Schema and its serde impls, in any module or crate.

Enums with payloads use external snake-case tags: `Platform::Grok(Connection { … })` is `{"grok":{…}}`. Payload variants accept one unnamed field or named fields. Enums containing only unit variants remain strings.

A tool without `access` is private: the account running the service calls it, its members and keys included, but no app or other service does, and everyone else gets a 404. `#[tool(access = "public")]` takes every signed-in caller, services included; `access = "anonymous"` also takes calls with no sign-in. Who else a tool admits is its own check on `caller()`. Cron and webhook handlers take no calls: the host alone runs them. A public deployment's `public` tools take service callers from other accounts. The first doc-comment line is the title, at most 60 characters and without a final period. The remaining comment is its description. Price, catalog, `budget(...)`, idempotency and prompts are attributes on `#[tool]`; all travel in the built image.

Off the guest's target this is an ordinary library, which is why the `cfg_attr` above is worth copying: tools then run under `cargo nextest run` with no wasm toolchain and no daemon. See `berm_lang::test`.

## Durable event sources

`berm_lang::key::id()` returns the API key ID authenticated by the host, or `None` when no key was supplied. It persists across nested calls and never contains a token. `caller()` identifies the immediate caller, whether it stands in the deployment's own account, and the verified end user an app call or a service carries.

`service()?` reads the deployment address, the ID of the account that owns it and the image digest, `deadline()` reads the milliseconds remaining in the chain, `cpu_left()` reads the microseconds of CPU the call has left of its budget, work inside host calls and its SQL counted, and `call_id()?` reads the call record ID (with the span for nested calls) or the process-local ID of an unrecorded call. These calls are available to tools.

`#[tool(events = "message.created")]` marks a read-only history source. It takes `cursor: Option<String>` alongside its filters and returns `berm_lang::abi::events::Page<T>`, where `T: Schema` is the event payload. Declare its caller access on `#[tool]`; each read runs under that authorization.

With no cursor, return an empty page at the current head. With a cursor, return committed events strictly after it, in order. Every event carries a stable `id`, its own resume `cursor`, creation time `at` in epoch milliseconds, and typed `data`. The page cursor equals its last event's cursor; an empty page preserves or advances the checkpoint. Cursors must survive restarts. Report expired history as an error. Persist history in the same transaction as the application change. Diagnostic `emit` logs remain available after failed calls and cannot serve this contract.

The host can read these sources through `Host::event_page`. On Cloud, MCP clients subscribe to them, and a save to the data a source read is what has it read again.

## Standard-library dependencies

Services using standard-library dependencies enable `berm-lang = { workspace = true, features = ["std"] }` and omit `#![no_std]`. This selects Rust’s standard panic handler and allocator. The default remains `no_std`. HTTP and other host operations still use the berm ABI.

## Building

A service is a library crate with `[lib] crate-type = ["cdylib", "rlib"]` and a `crab.toml` beside its `Cargo.toml`; it has no bin target and no `fn main`. [Writing a Service](https://crabtalk.ai/docs/development/complete-service#the-files) has the layout.

```sh
crab build
```

`crab build` adds the `wasm32-unknown-unknown` target through rustup when the toolchain lacks it, and prints the path of the finished image, `berm/<crate>.wasm` under cargo's target directory. A bare `cargo build` writes an image without the sections the build appends, which a host refuses.

Leaving `[build] target` unset keeps the host build, and therefore `cargo nextest run`, working without a flag.

The resulting `.wasm` is the whole artifact: one file, every platform.

## Rotating egress

Use `http::Request::new(method, url, headers, body).rotating().send()` to request rotating egress. The destination needs `[http] fetch` permission. Hosted availability depends on the deployment. A local node fetches directly and logs a warning.

`http::Aws` signs requests to AWS with Signature Version 4. It names the two secrets that hold the access key, the region and the service's signing name, and the host signs each request as it leaves:

```rust
const SES: http::Aws = http::Aws {
    key_id: "AWS_ACCESS_KEY_ID",
    secret_key: "AWS_SECRET_ACCESS_KEY",
    region: "us-east-1",
    service: "ses",
};

let sent = SES.fetch(
    "POST",
    "https://email.us-east-1.amazonaws.com/v2/email/outbound-emails",
    &[("Content-Type", "application/json")],
    &body,
)?;
```

`Aws::fetch_all` signs and sends a batch. Both secrets must be granted for the request's host. Body bytes are sent literally, and the host sets `Authorization`, `X-Amz-Date` and `X-Amz-Content-Sha256`. Temporary keys add their token as the header `X-Amz-Security-Token: {secret:NAME}`.

`Aws::sign_url` answers a URL that a browser or an app uses itself, so a file in an S3 or R2 bucket never passes through the service:

```rust
let upload = BUCKET.sign_url("PUT", &file, Some(size), Duration::from_secs(300))?;
let read = BUCKET.sign_url("GET", &file, None, Duration::from_secs(300))?;
```

A URL works for at most an hour and cannot be cancelled. An upload with a size takes exactly that many bytes. The URL shows the access key ID, so its secret is declared with `masked = false`; a runtime secret's ID is refused there. Temporary keys are not supported.

## Runtime secret resources

Declare `secret_resources = true` and the destination under `[http]` to use separately provisioned secret resources. On Cloud, an account owner grants a resource ID to a service for exact hosts. An authenticated call can use a resource owned by its account. Register a granted resource for schedules with `berm_lang::secret::bind(id, host)` in an authenticated write call. Scheduled calls require the binding and an active grant at the exact destination. Use `{secret:ID}` in HTTP headers or bodies; the host substitutes the value only when the grant and HTTP permission allow it. An absent or revoked grant refuses dispatch. Creating or rotating resources does not rebuild the service.

A service can also save a secret one of its own users types, whether or not that user has a CrabTalk account:

```rust
#[tool]
fn connect(shop: String, token: Secret) -> Result<()> {
    let host = format!("{shop}.myshopify.com");
    let id = secret::put(&shop, &token, &[&host])?;
    Ok(set(&format!("shop/{shop}"), &id)?)
}
```

`berm_lang::secret::put(name, value, hosts)` answers the ID for `{secret:ID}`. Each host is exact and must be within the `[http] fetch` permission. Any call of the service may use the secret, scheduled calls included, without `bind`; the service decides which user each ID belongs to. The secret is saved at once and stays when the call fails. `secret::remove(id)` deletes it, and a query can do neither. Take the value as `berm_lang::secret::Secret`: the input kept of a failed call then holds `[secret]` in its place, and so does a replay of that call. A `String` argument is kept as typed.

HTTP credentials are substituted by the host at dispatch. Service code receives upstream response data, which can include credentials and can be retained on a replay tape.

## Stored values

`get` and `set` store any serde type as JSON, `get_raw` and `set_raw` store bytes as given, and `delete` removes a key. `get` fails with the key name when the stored value does not parse as the requested type. `caller_storage` has the same five functions over the verified caller's storage.

`http::Response::read_raw` consumes a provider's JSON body as `Box<RawValue>` without building a value tree. Empty responses become `null`; invalid JSON fails with the provider's unreadable-response error. Generated OpenAPI operations use it unless they declare a response handler or request the HTTP response itself.

## Storage transactions

Reads within a tool call see its earlier writes, including pending changes from `set`, `set_raw` and `delete`. Storage changes commit only when the tool succeeds with `Ok`; `Err`, a trap or an exceeded deadline discards its pending changes. Independent calls cannot read uncommitted changes. SQL statements and key/value writes share a transaction when SQL storage is declared. HTTP actions and changes already committed by other services are outside that transaction. See [Transactions](https://crabtalk.ai/docs/development/data#transactions).

## Reaching a runtime

Past its arguments, a service reaches who called, its own state, a database, its vars, logs, HTTP, other services, wakes and the clock, each through a syscall its host serves. [The Guest API](https://crabtalk.ai/docs/development/api) covers each.

`CallError::Refused` reports host policy. `CallError::explanation()` returns the explanation code when the host supplies one. `CallError::Failed` reports an operation or transport failure and can occur before dispatch. Establish delivery status before retrying a call with side effects.

`berm_lang::secret::owner(id, host)` reads ownership metadata for a resource granted to the deployment at that host, never its value. `http::fetch_all_literal_body` sends body bytes unchanged and substitutes secrets only in header values. Use it for user-supplied message content.

Repeat `prompt = "find recent Rust releases"` on `#[tool]` or an OpenAPI operation entry for up to three prompts, at most 120 characters each. The built image stores them in `prompts`, and `crab inspect` lists them.

## License

Apache-2.0
