//! The contract between a berm service and its host: host calls, request
//! framing, export names and image sections.
//!
//! A host call is one wasm import from the `berm` module, named as
//! [`host_calls!`] lists it. Every one takes a request at `(ptr, len)` and
//! answers with a single word: a call that needs no request is handed a pair it
//! ignores, and one whose answer is longer than a word stages it for the guest
//! to pull.
//!
//! An image built against any earlier `berm-lang` keeps running: a host call's
//! meaning never changes, a changed one gets a new name such as
//! `berm.http.fetch.v2`, a retired one stays in [`RETIRED`], and manifest
//! records only gain fields with defaults.

#![no_std]

extern crate alloc;

pub mod events;
pub mod requests;
pub mod secrets;
pub mod wire;

/// The version of the image format a service is built against, written into
/// each tool record.
pub const ABI_VERSION: u32 = 9;

/// The oldest image format a host deploys. Every version from it to
/// [`ABI_VERSION`] deploys and runs; loading refuses none. It rises only when no
/// deployment runs an image of its version.
pub const MIN_ABI_VERSION: u32 = 8;

/// The module every host call is imported from.
pub const MODULE: &str = "berm";

/// The section of what the compiler wrote of a service. A wasm custom
/// section, which is what `#[link_section]` emits on `wasm32`. It holds JSON
/// records back to back, in the order the linker joined them: one
/// `{"tool": …, "abi_version": …, "crate": …}` per `#[tool]` and one
/// `{"event": …}` per `#[event]`.
pub const ABI_SECTION: &str = ".berm.abi";

/// The section the build appends for the service: one service record.
pub const SERVICE_SECTION: &str = ".berm.service";

/// The section the build appends for the service's kits: a JSON array of kits,
/// by name.
pub const KITS_SECTION: &str = ".berm.kits";

/// The section the build appends for the service's skills: every file's bytes
/// back to back, in the order the service record's `skills` lists them.
pub const SKILLS_SECTION: &str = ".berm.skills";

/// The section the build appends for the service's MCP App UIs: every HTML
/// file's bytes back to back, in the order the service record's `ui` lists
/// them.
pub const UI_SECTION: &str = ".berm.ui";

/// The section the build appends for a logo kept beside `crab.toml`: the
/// picture's bytes.
pub const LOGO_SECTION: &str = ".berm.logo";

/// Set on a staged length when the bytes are an error message. A length never
/// reaches this bit on its own.
pub const ERROR: u64 = 1 << 63;

/// Set beside [`ERROR`] when the host refused the call outright — nothing ran
/// on the other side of it.
pub const REFUSED: u64 = 1 << 62;

/// Hands `$then!` every host call this ABI defines, each as its doc comments,
/// its constant and its name.
#[macro_export]
macro_rules! host_calls {
    ($then:ident) => {
        $then! {
            /// Write a UTF-8 message to the host's trace. `(ptr, len) -> 0`
            TRACE = "berm.trace";
            /// Byte length of this invocation's argument blob. `() -> len`
            ARG_LEN = "berm.args.len";
            /// Copy the argument blob into guest memory. `(ptr, cap) -> full length`
            ARG_READ = "berm.args.read";
            /// Finish this invocation with a result. `(ptr, len) -> 0`
            DONE = "berm.done";
            /// Fail this invocation with a message. `(ptr, len) -> 0`
            ///
            /// The other half of [`DONE`]. A tool's export takes nothing and returns
            /// nothing; its answer travels through these two.
            FAIL = "berm.fail";
            /// Copy the staged syscall result into guest memory. `(ptr, cap) -> full length`
            RESULT_READ = "berm.result.read";

            /// Call a tool on another service. `(ptr, len) -> staged length`
            ///
            /// Request fields are the service, the tool, and the argument blob; the reply
            /// is the tool's result, staged like any other. The runtime serves this one
            /// itself.
            CALL = "berm.call";

            /// Call a tool later, replacing whatever this service had pending.
            /// `(ptr, len) -> staged length`
            ///
            /// Request fields are the delay in milliseconds, the service, the tool and the
            /// argument blob; the reply is empty. One wake per service that arms it.
            CALL_AFTER = "berm.call.after";

            /// Make one HTTP request. `(ptr, len) -> staged length`
            ///
            /// Request fields are the method, the URL, the body, the milliseconds to
            /// wait for an answer as decimal text, empty for the call's deadline alone,
            /// and the most bytes of the answer's body the guest takes as decimal text,
            /// empty for all of it, then header names and values in turn. The reply is
            /// the status as decimal text and the body, then header names and values in
            /// turn. A header value or the body may carry `{secret:NAME}`, which the host
            /// substitutes; the guest never holds the value.
            HTTP_FETCH = "berm.http.fetch";

            /// A fetch through the host's rotating egress pool. Uses the
            /// same request and reply fields and permission as HTTP_FETCH.
            HTTP_FETCH_ROTATING = "berm.http.fetch.rotating";

            /// Resource ID and destination host in; the granted resource's owner out,
            /// or no fields if no grant exists. Never returns a value.
            SECRET_RESOURCE = "berm.secret.resource";
            SECRET_BIND = "berm.secret.bind";

            /// Save a runtime secret this service holds itself. `(ptr, len) -> staged length`
            ///
            /// Request fields are its name, its value, then each host it may be sent to;
            /// the reply is its resource ID. It takes effect at once, whatever the call
            /// returns. Refused in a query, and for a host the manifest does not declare
            /// under [`HTTP_FETCH`].
            SECRET_PUT = "berm.secret.put";

            /// Delete a secret this service saved with [`SECRET_PUT`]. `(ptr, len) ->
            /// staged length`
            ///
            /// The request is its resource ID. The reply is one empty field when it was
            /// deleted, and no fields when this service holds none by that ID. It takes
            /// effect at once. Refused in a query.
            SECRET_REMOVE = "berm.secret.remove";

            /// Make a batch of HTTP requests at once, each to a host the manifest
            /// declares under [`HTTP_FETCH`]. `(ptr, len) -> staged length`
            ///
            /// Each request field is one [`HTTP_FETCH`] request, framed. Each reply
            /// field answers the request in its place, framed: `ok`, then
            /// [`HTTP_FETCH`]'s reply fields; or `refused` or `failed`, then why.
            /// A refused item may append an explanation code.
            HTTP_FETCH_ALL = "berm.http.fetch_all";

            /// [`HTTP_FETCH_ALL`] with body bytes sent literally. Only header values
            /// undergo secret substitution. The request and reply framing are unchanged.
            HTTP_FETCH_ALL_LITERAL_BODY = "berm.http.fetch_all.literal_body";

            /// [`HTTP_FETCH_ALL_LITERAL_BODY`] with each request signed by the host
            /// with AWS Signature Version 4.
            ///
            /// Request fields are the names or resource IDs of the secrets holding the
            /// access key ID and the secret access key, the region and the AWS
            /// service's signing name, then each request. The signature covers the
            /// request once its headers' secrets are substituted.
            HTTP_FETCH_ALL_AWS = "berm.http.fetch_all.aws";

            /// Sign a URL with AWS Signature Version 4, so whoever holds it can make
            /// one kind of request without the key. Nothing is sent.
            /// `(ptr, len) -> staged length`
            ///
            /// Request fields are [`HTTP_FETCH_ALL_AWS`]'s four, the method, the URL,
            /// the exact bytes of the body as decimal text, empty to leave it unsigned,
            /// and the seconds the URL works for as decimal text, 1 to 3600. The reply
            /// is the URL. It holds the access key ID, whose secret the manifest must
            /// declare with `masked = false`.
            HTTP_SIGN_URL_AWS = "berm.http.sign_url.aws";

            /// Send one text message to WebSocket connections of this service.
            /// `(ptr, len) -> staged length`
            ///
            /// Request fields are the message, then each connection's ID; the reply is
            /// empty. A connection that closed is skipped; one another service holds is
            /// refused.
            SOCKET_SEND = "berm.socket.send";

            /// Close one WebSocket connection of this service. `(ptr, len) -> staged length`
            ///
            /// Request fields are the connection's ID and the close code as decimal text;
            /// the reply is empty. Closing one that closed already succeeds.
            SOCKET_CLOSE = "berm.socket.close";

            /// Emit one log. `(ptr, len) -> staged length`
            ///
            /// Request fields are the data, then each topic, all UTF-8; the reply is
            /// empty. The host takes the log, or has it held in the chain's journal until
            /// it reaches the host.
            EMIT = "berm.emit";

            /// Run one SQL statement against this service's own database.
            /// `(ptr, len) -> staged length`
            ///
            /// Request fields are the statement and its parameters as a JSON array. The
            /// reply is JSON: `{"columns": [..], "rows": [[..]], "read": n, "written": n}`.
            SQL = "berm.sql";

            /// Run one SQL statement against the verified caller's storage.
            CALLER_SQL = "berm.caller.sql";

            /// Read a key in the verified caller's storage.
            CALLER_GET = "berm.caller.get";

            /// Write a key in the verified caller's storage.
            CALLER_SET = "berm.caller.set";

            /// Remove a key from the verified caller's storage.
            CALLER_DELETE = "berm.caller.delete";

            /// Read one var of this service's `[vars]`. `(ptr, len) -> staged length`
            ///
            /// The request's one field is the var's name; the reply is the value this
            /// deployed copy holds, or its default, as UTF-8. A var the manifest does not
            /// declare is refused.
            VAR = "berm.var";

            /// Read one of this service's own keys. `(ptr, len) -> staged length`
            ///
            /// The request is the key; the reply is one field when the key is set and no
            /// fields when it is not. Neither this nor [`SET`] carries a service: the
            /// keyspace is whichever service is asking.
            GET = "berm.get";

            /// Write one. `(ptr, len) -> staged length`
            ///
            /// Request fields are the key and the value; the reply is empty. The host takes
            /// the write, or has it held in the chain's journal until it reaches the host.
            SET = "berm.set";

            /// Remove one. `(ptr, len) -> staged length`
            ///
            /// The request's one field is the key; the reply is empty. Removing an
            /// absent key succeeds. Held in the chain's journal like [`SET`].
            DELETE = "berm.delete";

            /// Who made this call. `(ptr, len) -> staged length`, the pair ignored.
            ///
            /// The reply is no fields when the host started the chain on the service's
            /// own behalf; else `anonymous`; `account`, its id and an owner flag (`1` or
            /// `0`); `app`, its id, the account that registered it and an owner flag; or
            /// `service`, its address and an owner flag. `app` and `service` end with the
            /// end user's issuer and subject when the chain runs for one. The runtime
            /// serves this one itself.
            CALLER = "berm.caller";

            /// [`CALLER`], a `service` answered as its address, the account that owns it
            /// and an owner flag before the end user. The runtime serves this one itself.
            CALLER_V2 = "berm.caller.v2";

            /// The authenticated API key ID for this chain. Empty when none was supplied;
            /// otherwise one field containing the ID, never the token.
            KEY_ID = "berm.key.id";

            /// Vouch for the end user the chain runs for from here on. `(ptr, len) ->
            /// staged length`
            ///
            /// The request is the subject; the issuer is the service, by a name that
            /// outlives a change of its address. The reply is empty. Refused for an empty
            /// subject or in a chain that already runs for a user.
            /// The runtime serves this one itself, and every call made after
            /// carries the user.
            VOUCH = "berm.vouch";

            /// The outside client the chain runs for. `(ptr, len) -> staged length`, the
            /// pair ignored.
            ///
            /// The reply is no fields when the embedder supplied none, else one: an opaque
            /// key that names the client for one day. The runtime serves this one itself.
            CLIENT = "berm.client";

            /// The outside client's IP address. `(ptr, len) -> staged length`, ignored.
            /// The reply is no fields when the host supplied none, else one textual
            /// IPv4 or IPv6 address.
            CLIENT_IP = "berm.client.ip";

            /// Mark this invocation's failure as refusing the call. `() -> 0`
            DENY = "berm.deny";

            /// Lower this invocation's budget, once: `(ptr, len)` holds its CPU in
            /// microseconds, its rows and its bytes of memory, each a little-endian `u64`,
            /// `0` keeping that one. `-> staged length`
            ///
            /// Refused a second time in one invocation, past a budget, and below the
            /// memory it holds already.
            LIMIT = "berm.limit";

            /// Milliseconds since the Unix epoch, as the host reads its clock. `() -> millis`
            NOW = "berm.now";

            /// Fill `(ptr, len)` with bytes from the operating system's secure random
            /// source. `(ptr, len) -> 0`
            RANDOM = "berm.random";

            /// This deployment. `(ptr, len) -> staged length`, ignored. The reply is its
            /// address and its image's digest.
            SERVICE = "berm.service";

            /// [`SERVICE`], then the account that owns the deployment.
            SERVICE_V2 = "berm.service.v2";

            /// Milliseconds left before the host stops this chain. `(0, 0) -> millis`
            DEADLINE = "berm.deadline";

            /// The host call record ID, with a `.span` suffix for nested calls.
            /// For unrecorded calls it is `local:chain.span`, scoped to the process.
            /// `(ptr, len) -> staged length`, ignored. The reply is one field.
            CALL_ID = "berm.call.id";

            /// Microseconds of CPU this invocation has left of its budget, the
            /// host's work inside its host calls counted. `(0, 0) -> micros`
            CPU_LEFT = "berm.cpu.left";
        }
    };
}

macro_rules! names {
    ($($(#[$doc:meta])* $call:ident = $name:literal;)*) => {
        $($(#[$doc])* pub const $call: &str = $name;)*

        /// Every host call this ABI defines.
        pub const ALL: &[&str] = &[$($name),*];
    };
}

host_calls!(names);

/// Host calls an earlier `berm-lang` imported that this ABI no longer serves.
/// An image importing one still loads, and a call of it is refused. A name
/// leaves [`ALL`] for this list, and never leaves this list.
pub const RETIRED: &[&str] = &[
    "berm.http.proxy",
    "berm.http.proxy_all",
    "berm.user",
    "berm.workflow.run",
];

/// Prefix on every tool's exported symbol; a tool called `init` does not
/// collide with the exports the ABI reserves. A tool takes nothing and returns
/// nothing — see [`HOST_FAIL`].
pub const TOOL_PREFIX: &str = "berm_tool_";
