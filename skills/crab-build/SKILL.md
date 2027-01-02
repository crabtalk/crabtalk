---
name: crab-build
description: Write or change CrabTalk service code and test it locally with the Crab CLI. Covers tools, crab.toml, storage, library reuse and tool budget sizing.
---

# Build a service

Read the relevant source before writing code; [Where the truth is](references/sources.md) maps each question to it. For a service that wraps an existing HTTP API, start with `crab-wrap`. Deploying to Cloud, secrets on Cloud and anything a person approves belong to `crab-ship`; a failed call belongs to `crab-debug`.

## Choose how to use a capability

CrabTalk's own apps are in [crabtalk/apps](https://github.com/crabtalk/apps). Libraries are features of `crabkit`. Check the [apps](https://github.com/crabtalk/apps) and [crabkit](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/README.md) before writing an integration. Call an existing deployment, remix a remixable one, or link its library when those fit the task. Write a product service for its own behavior. Its tools, its database, its secrets and its public surface are the product's.

## A service

- A service is a library crate in the product's repository, built as a `cdylib` (`[lib] crate-type = ["cdylib", "rlib"]`, no bin target), with a `crab.toml` beside its `Cargo.toml`. Its tools are functions marked `#[berm_lang::tool(...)]`; what it reaches for is declared in `crab.toml`.
- `crab new` writes one with `echo` and durable `remember`/`recall` examples, a 64 MiB storage reservation, and no generated tool-specific test; add tests for the tools you keep. `--ui vanilla|svelte|react` adds an MCP App page; pages belong to `crab-ui`.
- `crab build` builds its image and prints the path. A bare `cargo build` writes an image a host refuses. `crab build` installs missing Rust build tools through the official rustup installer and adds the `wasm32-unknown-unknown` target; no manual toolchain setup is required.
- A service with standard-library dependencies enables `berm-lang = { workspace = true, features = ["std"] }` and omits `#![no_std]`. Default guest builds remain `no_std`.
- Host calls are discovered from the final Wasm imports. Configure direct fetch destinations outside your credentials under `[http]` with `fetch = ["api.example.com"]`; missing or empty lists add no hosts. Library destinations merge into the service.
- Skills for the service's callers go in `skills/` beside `crab.toml`, one directory per skill holding a `SKILL.md` with `name` (the directory's name) and `description` frontmatter; `[image] skills` names another directory. The build embeds them and refuses a skill of more than 512 files or 16 MiB.
- A setting whoever deploys a copy chooses, such as the keywords a monitor watches, is a var: declared under `[vars]` in `crab.toml` with a `default` and a `description`, read with `berm_lang::var("name")`. A secret is never a var.
- A client that holds a live connection, such as a chat room or live updates, connects to a socket tool, `#[tool(socket)]`. The host holds each WebSocket and calls the tool once per `Open`, `Message` and `Close` event, as the caller who opened it; the tool answers with `berm_lang::socket::send`, `send_all` and `close`, and keeps what it knows about a connection in storage under the connection's ID. See [WebSockets](https://crabtalk.ai/docs/development/sockets).
- `http::Request::new(method, url, headers, body).rotating().send()` opts one request into hosted rotating egress. Declare the destination under `[http] fetch`. A local node fetches directly and logs a warning.
- A request to AWS is signed by the host: `http::Aws { key_id, secret_key, region, service }` names the two secrets that hold the access key, and `.fetch` or `.fetch_all` sends. `service` is the signing name, such as `ses` for `email.us-east-1.amazonaws.com`. Declare both secrets in one credential with the exact AWS hosts. To let a browser or an app upload or read one file in an S3 or R2 bucket, answer `.sign_url(method, url, size, expires)`: check that the caller may have the file first, keep `expires` to minutes, and declare the access key ID with `masked = false`. To take AWS events, have them put in an SQS queue and read it from a cron. See [AWS](https://crabtalk.ai/docs/development/aws).

## Logo

Draw the logo of every new service and save it as `logo.svg` beside `crab.toml`. The person sees it when they approve the deploy, and on the service's page. `crab build` packs it into the image; `logo.png`, `logo.webp` and `logo.jpg` work too, one file of at most 256 KB.

- Draw one simple shape that says what the service does, in one or two flat colors on a solid background that fills a square `viewBox`, such as `0 0 512 512`. Its corners are rounded where it is shown.
- Keep the shape in the middle 70% and check that it reads at 32 pixels.
- Leave out text, gradients, fonts, scripts and links to other files. Never draw another company's logo.

To use a picture hosted elsewhere, set `[image] logo` to its HTTPS address, which takes the place of the file.

## Tool declarations and titles

Declare metadata beside the function: `#[tool(query, access = "public", catalog = "web.search", budget(cpu = 50_000, memory = 32))]`. A tool without `access` is private: the account running the service calls it, as do its members and keys, and nobody else is told it exists. `access = "public"` takes every signed-in caller, services included, and `anonymous` also takes calls with no sign-in. Who else a tool admits is its own check on `berm_lang::caller()`. Price defaults to free; `price = 2_000` charges $0.002 per call from the built image. Catalog and idempotency default to absent; `idempotency = "24h"` declares a target-owned deduplication window. Give every tool agents call one to three prompts, each what a person asks their agent in their own words, `prompt = "find recent Rust releases"`, at most 120 characters. A prompt names neither the tool, the service nor CrabTalk: the service page copies it with the service's address, its page and CrabTalk's setup link after it. `crab inspect` lists them. See [Prompts](https://crabtalk.ai/docs/development/macros#prompts).

The first doc-comment line is the title: at most 60 characters, no final period. Name the action verb first, such as "Send email" or "Count daily site views". Omit the service name and filler such as "This tool" or "Allows you to". After a blank comment line, describe inputs, side effects and limits.

The text of an `Err` goes to the caller and is kept with the call for the service's owner to read, up to 1,000 characters. Name what went wrong in it, such as `songs.example answered 503`, and keep credentials out of it.

Give every tool with `access` a catalog job: see [Catalog](https://crabtalk.ai/docs/platform/catalog). Internal cron and webhook handlers stay unclassified and take no prompts. Write the README by [the README guide](https://github.com/crabtalk/apps/blob/main/README-guide.md).

## Storage

- On Cloud a service reserves its `[storage] size`, 1GiB by default for shared storage. A service using caller storage alone reserves zero shared storage by default. The build records the reservation in the image. Size it to what the service holds and check the account's total against its plan.
- Keep the service database's `*.sql` migrations in `migrations/service` and each caller's in `migrations/caller`, or name other directories under `[storage.migrations]` as `service` and `caller`. Caller migrations are what `berm_lang::caller_storage` needs. Caller files are separate from shared storage and count against the billed account's plan. See [Caller storage](https://crabtalk.ai/docs/development/caller-storage). A deploy runs new caller migrations on every caller's storage and is refused with E0087 when one fails; keep each migration working with the previous code: give a new column a default, and remove a column or table only in a later deploy.
- A tool reads its own pending storage writes during the call. Changes commit only on `Ok`; `Err`, a trap or an exceeded deadline discards them. Independent calls cannot read pending changes. HTTP actions and changes already committed by another service are outside the transaction. See [Transactions](https://crabtalk.ai/docs/development/data#transactions).

## Calling other services

Service code calls running deployments with `berm_lang::call("owner/service", tool, args)`; no `calls` manifest field is used. Cross-account targets must be public and accept service callers; priced calls charge the calling service's account. `crab inspect <service> --idl` writes a deployed service's IDL, which `declare_service!` reads. `berm_lang::client()` reads the daily opaque client key and `berm_lang::client_ip()` the outside IPv4/IPv6 address, when supplied; both follow nested calls.

## Reusing services and libraries

- Keep `berm-lang` and `crabkit` on the same Crab revision. `crab new` writes `berm-lang` at the tag of the CLI's release, and `crabkit` goes beside it with a feature per library:

  ```toml
  [dependencies]
  berm-lang = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.7" }
  crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.7", features = ["auth"] }
  ```

- For libraries in `crabkit`, enable the matching feature and call the API from your tools, such as `crabkit::auth`. Declare the credentials, hosts and tables the library needs in your service's own `crab.toml` and `migrations/service/`; its README has them ready to copy.
- Deployable services also expose Rust APIs: depend on them with `default-features = false` to disable their standalone tool exports. Their deployment name, visibility, tool access, prices, crons, vars and database sizing stay with their own deployment. A dependency with migrations needs a stable `id` in its `crab.toml`.

## The local loop

- `crab node start -d` starts the local node at `127.0.0.1:7777` in the background. `crab node status` says whether it runs; `crab node stop` stops it. Its output is `~/.local/share/crab/node.log`. The built-in context `node` reaches it and is in use when no other context is; use `crab --context node auth status` to check the connection. The local loop needs no account or login.
- `crab --context node deploy [dir]` starts the node if needed, then builds and deploys the service in `dir` (default `.`) or workspace services with a `crab.toml` beneath it. Repeat `-p <name>` to select services anywhere in the workspace. Run it again after a change.
- Use `crab` for local caller identities and `crab-ship` for local secret provisioning and service lifecycle commands.
- Run Rust tests with `cargo nextest run`. Tests belong in each crate's `tests/` directory.

## Tool budgets

Size each tool's `#[tool(budget(...))]` from its built WebAssembly execution before Cloud deployment. Native tests and image builds do not establish valid runtime budgets. Follow [Sizing tool budgets](references/budgets.md).

## A local crab checkout

- A product builds against a local checkout by patching crab's git source in its root `Cargo.toml`, one path per crate it uses:

  ```toml
  [patch."https://github.com/crabtalk/crabtalk"]
  berm-lang = { path = "../crabtalk/berm/lang" }
  crabkit = { path = "../crabtalk/crates/crabkit" }
  ```

- What a service needs from berm or a library and cannot get is a change to crab, made in crab. What only one product needs stays in that product's service.
- In the Crab workspace, Nextest 0.9.98 or newer is required and CI uses `cargo nextest run`. Workspace Wasm behavior tests read `berm_build::fixture::image(package)`; register images in `berm/build/examples/prepare.rs`. A Nextest setup script prepares the registered images even on focused runs. Only builder and CLI build tests should compile images inside a test. Update affected READMEs, examples, website guides and these skills alongside behavior or layout changes.
