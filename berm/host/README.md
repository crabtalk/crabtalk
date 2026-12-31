# berm-host

The shared host for Berm daemons, built on the Wasmtime-backed [`berm`](https://crates.io/crates/berm) runtime.

`Host<E>` manages deployed services, persistent state, logs, crons and wakes, per-service databases, a log of each call, and usage accounting. The daemon authenticates callers and serves its own routes.

Implement `Env` to supply HTTP transport, image fetching, peer calls, secret resolution, an invocation observer, and the clock. Pass those implementations and the layers put around every call from outside as `Edges` to `Host::open`, use `Edges::enter` for an optional scope around every invocation (including nested and scheduled calls), then call `Host::boot` inside a Tokio runtime to restore services and start background work.

The `test` feature adds `berm_host::test`: a host whose edges a test holds, running a service's built image under the real engine. Fetches answer what the test arranged, the clock stands where the test set it, and the test fires the wakes the service armed.

`Config` controls instance capacity, the most and the default budget of CPU, rows read, rows written and memory, call depth, executable residency, the disk compilation cache, and the database directory. See [`crab node`](https://crates.io/crates/crabtalk) for a daemon using this host.

`code_cache` defaults to 64 MiB of accounted image bytes and `code_idle` to `"5m"`. Idle code is evicted without stopping or removing its deployment. The next outside, nested, scheduled or peer call reloads it. `cache_dir` defaults to `cache` beside the host state file and retains Wasmtime artifacts across restarts. Boot restores metadata without compiling code; older rows without a footprint compile once, record it and discard the executable. Restoration keeps existing deployments discoverable when their account allowance has been lowered. Metadata reads and storage sampling include cold services without warming them. Cache expiry does not change execution memory-time charges.

`host::Caller.key` carries the authenticated API key ID. The embedder verifies it; the local host trusts supplied caller metadata. `berm_lang::key::id()` reads that ID throughout the chain, including peer links. Scheduled calls carry no key.

Nested calls use qualified `owner/service` addresses or bare names within the caller's scope. `Peers::call` authorizes calls crossing scopes, including colocated targets; `Peers::link` transports calls within a scope to another host. Local hosts have no account gateway. Local caller storage selects the unchecked caller and any supplied user. Removing a deployment retains its caller files.

For a group deploy, the host preflights every member, switches members one at a time and attempts to restore earlier images if a later switch fails. Applied migrations stay in place and may prevent restoration.

`Host::event_page` reads a named `#[tool(events = "name")]` source under the supplied caller's authorization and checks its page framing before returning a resume position. A read without a cursor returns the current checkpoint. Tool authorization refusals return `403`; ordinary source failures return `400`. Native discovery metadata comes from `berm_api::events::Source`. An event tool's call answers the data it read on this host in the `berm-reads` header. `Host::watch` sets the data whose saves the host tells `Peers::saved`, once for all saves since it last answered, across restarts; newly watched data and a deploy count as saves. MCP subscriptions and callback delivery are Cloud's.

`Host::live` returns a fresh `database` snapshot: committed SQLite allocation, the writer's enforced capacity, and an epoch-second measurement time. WAL, logs and code caches are excluded. Recorded database samples refresh on deployment and during minute maintenance. History reads use those samples. The host persists local calls, logs, usage, and meters every second or when 512 calls have accumulated. The legacy `stored` field remains separate.

Outside calls denied a node call slot or a host memory reservation receive HTTP 503 with E0098.

Service databases share caches of at most 64 idle writer connections and 64 idle read connections per host. Active transactions retain their writer connection. Writer jobs execute in submission order on Tokio's blocking pool; idle services hold no dedicated writer thread. Capacity limits and SQL guards are reapplied when a connection reopens.

Replay tapes hash HTTP requests before substituting credentials and retain responses as received. An upstream response can put a credential on a tape.

An invocation scope can refuse admission with `berm_host::Denied`; outside calls keep that HTTP status. HTTP transports receive the sending invocation’s `chain` and `span` on each request.

A service declaring `secret_resources = true` can use `{secret:ID}` for a runtime secret resource. `Secrets::grant` must authorize the complete deployment, resource ID and destination host. An authenticated call can use granted resources owned by its account. Scheduled calls require an account binding for the resource, deployment and destination, and the grant must still be active. Bindings survive host restarts. Rebind resources after a deployment moves to another host. Missing grants refuse the request before dispatch; HTTP permissions remain independently enforced. Individual resource IDs are not added to `Deps.secrets`.

`Secrets::holder` says who holds a runtime resource: `Holder::Account` is the account ID the binding checks compare, and `Holder::Service` a secret the service saved itself, usable by any of its calls. Its default returns no grant. `Secrets::put` and `Secrets::remove` serve `berm.secret.put` and `berm.secret.remove`, which require the resource capability, refuse queries and take effect before the call ends; their defaults refuse. `put` is called only with hosts the HTTP permission allows. A failed call's kept input has `[secret]` in place of each argument whose schema is `writeOnly`. `berm.secret.resource` and `berm.secret.bind` require the resource capability and HTTP permission. Binding requires an authenticated write call. `berm.http.fetch_all.literal_body` keeps body bytes literal while applying the usual header secret grants.

A tool's `#[tool(idempotency = "24h")]` declaration declares a guarantee enforced by that tool or its upstream provider. The host does not add idempotency to arbitrary tools.

## License

AGPL-3.0-only
