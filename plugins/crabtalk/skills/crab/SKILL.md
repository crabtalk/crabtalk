---
name: crab
description: See and manage the MCP Apps a person has on CrabTalk, find a public one and remix it, and use or make MCP Apps with the crab command when there is a terminal.
---

# CrabTalk

CrabTalk hosts MCP Apps: small apps that open in a chat and that all of a person's AIs can share. The connected CrabTalk tools show and manage them. They never run an app. An app's address is `owner/name`, and its page is `https://crabtalk.ai/{owner}/{name}`.

## In the chat

- To show someone their apps, use `show_apps`. For one app, use `show_app` with its address. For who can act for their account, use `show_connections`. The person sees each as a page, so add only what they asked beyond it.
- To find something out yourself, use `services` for their apps, `inspect` for what one app does, and `status` for which account is connected and what this connection may do.
- When CrabTalk itself fails, is unclear or is missing something, offer to tell its team with `send_feedback`. Say what happened and what was tried, in plain text, and leave out secrets and personal data. Nobody replies to it.
- When a tool is refused for a missing permission, name the permission and say that the person can change it at `https://crabtalk.ai/settings/access`.

## Getting an app

1. Find a public app with `search`, then read it with `inspect`.
2. Agree with the person on the app and a name for it, and ask for any value it needs. Never ask for a password, token or key in the chat.
3. Start their copy with `remix`, giving `image` as the app's address and `service` as the new name. It is private unless they ask to share it.
4. Give the person the returned `url`. Nothing goes online until they approve it there.

When nothing fits, an app can be made from scratch, which needs a terminal.

## Using an app

- With a terminal, use `crab`, CrabTalk's command line tool, as below.
- Without one, say that this plugin can't run the app, and give the app's page.

## With a terminal

Check for the command with `crab --version`. If it is missing, ask before installing it, with the steps at `https://crabtalk.ai/docs/platform/quickstart.md`.

1. Sign in with `crab auth login --device`. It prints a link; give it to the person, and run the same command again once they have approved.
2. Read an app with `crab inspect owner/name`.
3. Use it with `crab call owner/name <tool> '<arguments as JSON>'`. Ask first when the tool changes or sends something.

To make or change an app, follow `https://crabtalk.ai/llms.txt`.

## What this plugin doesn't do

It doesn't change who an app is shared with, reveal stored secrets, or change a plan or billing. Say so, and give the app's page or `https://crabtalk.ai/settings`.

Report only what a tool returned. Never make up an app, a tool or a result.
