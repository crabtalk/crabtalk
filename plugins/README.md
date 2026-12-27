# CrabTalk for ChatGPT

The plugin shows and manages a person's MCP Apps on CrabTalk, in the chat. It connects to `https://mcp.crabtalk.ai/manage`, a fixed set of nine tools: `show_apps`, `show_app`, `show_connections`, `services`, `inspect`, `status`, `search`, `remix` and `send_feedback`. None of them runs a person's apps; `send_feedback` sends a message to the CrabTalk team. To run apps from ChatGPT, add `https://mcp.crabtalk.ai` or one app's own address yourself.

## Contents

- [`.codex-plugin/plugin.json`](crabtalk/.codex-plugin/plugin.json): the listing text, and the review cases under `extensions.com.openai.review.test_cases`.
- [`.mcp.json`](crabtalk/.mcp.json): the server's address. ChatGPT finds its OAuth sign-in from there. The archive holds no credentials.
- [`skills/crab`](crabtalk/skills/crab/SKILL.md): this plugin's own `crab` skill. The [`crab` skill](../skills/crab/SKILL.md) that `npx skills add crabtalk/crabtalk` installs describes the full server, whose `query` and `call` tools this connection doesn't have.

## Build

From the repository root, with Python 3:

```sh
python3 plugins/bundle.py
```

This assembles `plugins/build/crabtalk` and writes `plugins/crabtalk.zip`, replacing the previous ones. Git ignores both. The release workflow builds the same archive and uploads it to the draft release.

The repository marketplace at `.agents/plugins/marketplace.json` points to `plugins/build/crabtalk`, so build before using it. It isn't part of the archive.

## Sign-in

Each person connects their own account and approves the connection on a CrabTalk page. `show_app` needs permission to read calls and usage, and `show_connections` to read keys.

## Submitting

- The tools listed here have to match the server's. Don't rename or remove one while a version is in review.
- A change to the listing text or the skill needs a new version number, a new archive and another review.
- The reviewer's sign-in goes in the portal's form, never in the archive. Its account needs a few apps, because the review cases use them.
- The five positive and three negative cases have not been run in ChatGPT yet.
