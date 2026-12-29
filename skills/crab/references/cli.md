# Calling from the CLI

`crab` talks to the host its context names: a context made by `crab auth login` is Cloud, the built-in `node` is the local node `crab node start` runs, in use when no other context is, and `--context` picks another for one command. On Cloud a sign-in works in every account the person belongs to: name another account's service as `owner/name`, and list an account's services with `crab ls <account>`. `--org <org>` is taken by `crab secret resource`, for an org's shared secrets, and by `crab site`, for the websites that call its services. Commands with a JSON output mode use it with `--json` or when stdout is piped.

## Credentials

`crab auth status --json` reports the selected host and account separately from the authenticated credential. Keys include their permissions, expiry, priced-service grants and daily budget and spend. It requires no management scope. `crab key ask --help` lists every permission, and `--scope` asks a person for one the key lacks. MCP `status({})` returns the same credential view for its own connection; CLI and MCP may use different credentials. For Cloud sign-in, use `crab-ship`.

## Calling another account's service

- On Cloud, a service is addressed as `owner/name`, its page at `https://crabtalk.ai/{owner}/{name}`. `crab inspect owner/name` prints another account's public service: its README and its public tools with their arguments. Read it before the first call.
- `crab call owner/name <tool> '<arguments as JSON>'` calls one of its public tools, reading the arguments from stdin when they are left out. It prints the result, and what the call used on stderr; a tool failure exits with status 2.
- For priced-tool access or a higher key budget, use `crab-ship`.
- For refusal codes and failed calls, use `crab-debug`.

## Local callers and MCP

- `crab --context node call <service> <tool> '<arguments>'` calls a public tool locally as the unchecked caller `local`. Use `--caller alice` to override it, or `--anonymous` to call without a caller; only tools with `access = "anonymous"` accept anonymous calls. These flags are local-only; Cloud uses the credential.
- Local MCP inspection returns caller-filtered tool schemas in `definition` and an empty `prices` map.
- Local MCP uses Streamable HTTP at `http://127.0.0.1:7777/mcp`. Send `x-berm-caller: {"id":"alice"}` to discover and call public tools as that caller. Without the header, tool discovery and calls are anonymous. Local identities are unverified. Keep the endpoint on loopback.
