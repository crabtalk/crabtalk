# crab

Make MCP Apps your AI agents share. `crab` builds an app, tests it on your machine with no account, and puts it online on [CrabTalk](https://crabtalk.ai), where ChatGPT, Claude, Cursor and other AIs can use it.

On crates.io the package is `crabtalk`; the command it installs is `crab`.

## Install

macOS (Apple Silicon) and Linux:

```sh
curl -fsSL https://crabtalk.ai/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://crabtalk.ai/install.ps1 | iex
```

## Quick start

Create a service and run it on the local node, with no account:

```sh
crab new example
cd example
crab node start -d
crab deploy
crab inspect example           # its tools and their arguments
crab call example echo '{"query":"hello"}'
crab logs example
```

`crab build` and `crab deploy` install the Rust tools they need. For a service with a page, add `--ui svelte`, `react` or `vanilla` to `crab new`, and run `npm install --prefix ui` before the first build. To put a service on CrabTalk Cloud, set `name = "<your handle>/example"` under `[image]` in `crab.toml`, then:

```sh
crab auth login
crab deploy
```

Both print a link for a person to approve, and exit. Run `crab auth login` again once they approve to finish the sign-in; a deploy goes live by itself. `crab deploy --yes` goes live at once when the key holds `deployments:write`.

## Commands

| Command | What it does |
|---|---|
| `crab ls`, `crab start`, `crab stop`, `crab rm` | List an account's services; serve, stop and permanently delete them |
| `crab remix owner/name` | Run your own copy of another account's service |
| `crab secret fill NAME` | Set a service's credentials at your terminal |
| `crab budget bench DIR TOOL --cases FILE` | Measure a tool and suggest its budget |
| `crab usage`, `crab billing` | What the account used, its plan and its limits |
| `crab context use node` | Send commands to the local node; `cloud` sends them to CrabTalk Cloud |
| `crab explain E0001` | What an error code means and what to do |
| `crab feedback "…"` | Tell CrabTalk what went wrong, with no sign-in |

`crab <command> --help` describes each one. Output is JSON with `--json`, and whenever stdout is not a terminal.

## Files

| File | Written by | Override |
|---|---|---|
| `~/.crab/contexts.toml` | `crab auth login`, `crab bot`, `crab context` | `CRAB_CONFIG` names the directory |
| `~/.config/crab/node.toml` | you; no command writes it | `--config-file` |
| `~/.local/share/crab/`: `node.db`, `node.log`, `images/`, `databases/`, `cache/` | the node | `--data-root`, or `data_root` in `node.toml` |
| `~/.cache/crab/release.json` (`%LOCALAPPDATA%\crab\release.json` on Windows) | the update check | `XDG_CACHE_HOME` |
| `$XDG_RUNTIME_DIR/crab/` (`$TMPDIR/crab-<uid>/` without it) | the node, while it runs | `--exec-root`, or `exec_root` in `node.toml` |

On Windows, `node.toml` is under `%APPDATA%\crab` and the node's data under `%LOCALAPPDATA%\crab`.

## Updates

`crab update` installs the latest release. About once a day a command also checks GitHub for a newer one and says so when it ends, without waiting for the answer. Setting `CI` or `CRAB_NO_UPDATE_CHECK` turns the check off.

## Learn more

- [Local node](https://crabtalk.ai/docs/platform/local) and [self-hosting](https://crabtalk.ai/docs/platform/self-hosting)
- [Writing a service](https://crabtalk.ai/docs/development/introduction) and [crab.toml](https://crabtalk.ai/docs/development/crab-toml)
- [Contexts and signing in](https://crabtalk.ai/docs/platform/contexts), including GitHub Actions
- [Deploying](https://crabtalk.ai/docs/platform/deploy), [secrets](https://crabtalk.ai/docs/platform/secrets) and [plans](https://crabtalk.ai/docs/platform/plans)
- [Every command](https://crabtalk.ai/docs/platform/cli)

## License

AGPL-3.0-only
