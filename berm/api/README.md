# berm-api

What a service says it is, and what the local host's control API speaks.

Here rather than in the service, so a client can read an image and talk to the
API without linking a compiler.

```rust
let manifest = berm_api::Manifest::try_from(wasm.as_slice())?;
for tool in &manifest.tools {
    println!("{}: {}", tool.name, tool.description);
}
```

`Manifest::try_from(&[u8])` reads the `.berm.abi`, `.berm.service` and `.berm.kits` sections without compiling or running the image. An image without the `.berm.service` section `crab build` appends is refused here. Each tool record carries the `ABI_VERSION` it was built against; a version outside `MIN_ABI_VERSION` to `ABI_VERSION`, or none, is refused as `UnspokenAbi`. That is the deploy check, and it refuses a record kind or field this host doesn't know as `UnknownPart`. `Manifest::accepted(&[u8])` reads an image a host already accepted, to run it: it skips what it doesn't know and checks nothing a deploy checks. `project::Project` reads a service's or a kit's `crab.toml`; its optional `image` is an `owner/service` publication address, parsed by `reference::Reference`. `Manifest.imports` comes from the linked Wasm imports; `Deps.http` holds the merged HTTP destinations configured under `[http]`.

`events::Source::try_from(&ToolSpec)` checks a durable event hook and extracts its filter and payload schemas. `Source::qualify` prefixes the external event name with its deployment address. `Source::page` decodes a source response and checks its resume framing. The cursor stays in the source's tool arguments and is excluded from subscription filters. Manifest loading rejects malformed sources and duplicate event names. These definitions do not implement MCP subscriptions or delivery.

Tool responses carry `host::DENIED` (`berm-denied: 1`) when the tool refused the call, for its caller or what it asked. The `Output::Failed` body remains unchanged.

`Service`, `ToolSpec` and `Output` are the control API's own shapes.
`Output::Failed` is the service's own report and arrives with the same `200` a
result does: the call was fine and the tool said no.

`schema::Validator::try_from(&schema)` compiles a reusable validator; `validate(&value)` checks each input with the same error format as the one-shot `schema::validate`. References are resolved without HTTP or filesystem retrieval. `schema::redact(&schema, &mut input)` replaces each value the schema marks `writeOnly`. Run `cargo run --release -p berm-api --example validation` to compare repeated compilation with reuse.

## License

Apache-2.0

`Deps::secret_resources` permits host-granted runtime secret IDs in HTTP placeholders. `project::Project` reads `secret_resources = true`; linked dependencies merge this capability and permission changes require upgrade review. Individual resources and grants are managed separately from image declarations. Fixed secret names cannot be opaque resource IDs.

Repeat `prompt = "find recent Rust releases"` on `#[tool]` or an OpenAPI operation entry for up to three prompts, at most 120 characters each. The built image stores them in `prompts`, and `crab inspect` lists them.
