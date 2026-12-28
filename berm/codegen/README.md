# berm-codegen

The proc macros of a service: `#[tool]`, `#[derive(Schema)]`, `#[event]`, `#[error_code]`, `declare_service!`, `syscalls!` and `hosts!`. Re-exported by [`berm-lang`](https://crates.io/crates/berm-lang) — depend on that, not on this.

```rust
use berm_lang::{Result, tool};

/// Greet by name
#[tool(access = "public")]
pub fn greet(
    /// Who to greet.
    name: String,
) -> Result<String> {
    Ok(format!("hello, {name}"))
}
```

A function marked `#[tool]` is a tool; the first line of its doc comment is its title and the remaining lines are its description, and a tool without one is a compile error. Its parameters are its arguments and the `Ok` of its `Result` is its reply, each typed by `Schema`. An `Option<T>` result has an `anyOf` schema accepting `T` or `null`; optional object fields may be omitted. `#[tool]` takes `query`, `cron`, `webhook`, `events = "name"`, `request`, `access`, `price`, `catalog`, `budget(...)`, `idempotency` and `prompt`. A tool without `access` is private, called by the account running the service; `access = "public"` takes every signed-in caller. An event source is read-only and cannot also be a cron or webhook handler; its history contract is in [berm-lang](https://github.com/crabtalk/crabtalk/blob/main/berm/lang/README.md#durable-event-sources). `#[tool]`, `#[derive(Schema)]`, `#[event]` and `#[error_code]` go on items anywhere in the crate.

Each `#[tool]` expands to the function, its export `berm_tool_<name>`, and its record in the `.berm.abi` section, naming the crate it is compiled in. Tool declarations are compiled into that ABI section. `crab build` appends service runtime settings from `crab.toml`.

Repeat `prompt = "find recent Rust releases"` on `#[tool]` or an OpenAPI operation entry for up to three prompts, at most 120 characters each. The built image stores them in `prompts`, and `crab inspect` lists them.

## License

Apache-2.0
