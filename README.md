# CrabTalk

[![CI](https://github.com/crabtalk/crabtalk/actions/workflows/ci.yml/badge.svg)](https://github.com/crabtalk/crabtalk/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/crabtalk.svg)](https://crates.io/crates/crabtalk)
[![Docs](https://img.shields.io/badge/docs-crabtalk.ai-blue)](https://crabtalk.ai/docs)
[![Discord](https://img.shields.io/badge/Discord-5865F2?logo=discord&logoColor=white)](https://discord.gg/yGZDYnwbx6)

Make MCP Apps your agents share. Ask a coding agent for an app in plain words: it writes, tests and puts it online on [CrabTalk](https://crabtalk.ai) with `crab`, and you open that same app, with the same data, from ChatGPT, Claude, Grok, Cursor and every other AI you have via `https://mcp.crabtalk.ai`. Hosting, storage, sign-in, secrets and schedules are included.

This repository is the open-source part of CrabTalk: `crab`, the command that builds, tests and deploys apps, and the runtime that runs them, on your machine or on CrabTalk Cloud.

## If you are an AI

- **Someone wants an app, or wants to connect one:** follow [llms.txt](https://crabtalk.ai/llms.txt) from the top.
- **You are writing, deploying or fixing a service:** read the [skills](skills), starting with [crab](skills/crab/SKILL.md). `npx skills add crabtalk/crabtalk` installs them.
- **You are changing this repository:** read [AGENTS.md](AGENTS.md), which maps the folders and gives the rules.

## How it works

An app is one or more services, and can have a page that shows inside the chat. A service is a Rust crate whose `#[tool]` functions are its Model Context Protocol (MCP) tools, compiled to WebAssembly with its own SQLite storage. Once deployed, it is a remote MCP server at `https://{owner}.crabtalk.app/{name}`.

## Install

macOS (Apple Silicon) and Linux:

```sh
curl -fsSL https://crabtalk.ai/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://crabtalk.ai/install.ps1 | iex
```

From crates.io:

```sh
cargo install crabtalk
```

In a GitHub Actions workflow, `crabtalk/crabtalk` installs the release it is used at, and an API key signs it in:

```yaml
- uses: crabtalk/crabtalk@v0.2.7
- run: crab cron run acme/docs crawl
  env:
    CRAB_TOKEN: ${{ secrets.CRAB_TOKEN }}
```

## Quick start

Create a service and call it on the local node:

```sh
crab new example
cd example
crab node start -d
crab deploy
crab call example echo '{"query":"hello"}'
```

`crab build` installs missing build tools. To deploy the same service to CrabTalk Cloud:

```sh
crab auth login
crab deploy
```

## In this repository

- [crab](crates/crab/README.md): the CLI and the local node.
- [Berm](berm/berm/README.md): the runtime and host that run services, locally and on Cloud.
- [SDK](crates/sdk/README.md): the Rust client for the CrabTalk API.
- [Libraries](crates/crabkit/README.md): libraries to include in your services.
- [CrabTalk's own apps](https://github.com/crabtalk/apps) are in their own repository, to use, copy or read.
- [Skills](skills) and [plugins](https://github.com/crabtalk/plugins): for agents that build or call services.
- [changelog.json](changelog.json): what each release changed.

## Learn more

- [Documentation](https://crabtalk.ai/docs): guides for writing, running and deploying services.
- [Self-hosting](https://crabtalk.ai/docs/platform/self-hosting): run services with crab on your own machines.
- [Pricing](https://crabtalk.ai/pricing) and [comparisons](https://crabtalk.ai/compare): Free ($0/mo, 50,000 calls, 128 MB storage, no card), Pro ($10/mo, 1M calls, 5 GB), Max ($100/mo, 16M shared calls, 25 GB); pay as you go past paid plans is $0.45/1M calls, $0.02/1,000s CPU, $0.045/GB-hr memory, $0.001/1M rows read, and $0.50/1M rows written.

## Development

Run `cargo nextest run`. One setup prepares all registered test images before tests run, including focused runs; Wasm behavior tests execute those images through Wasmtime. Add images to `berm/build/examples/prepare.rs` and read them with `berm_build::fixture::image(package)`. Cargo caches the separate package builds.

## License

The runtime and CLI are [AGPL-3.0](LICENSE-AGPL).

SDKs, libraries, and services are [Apache-2.0](LICENSE-APACHE). Services you build are yours to license.
