---
name: crab-ship
description: Deploy, publish and administer CrabTalk services on Cloud with the Crab CLI. Use for Cloud sign-in, deployment approval, plans and credit, provisioning secrets, granting priced-tool access, letting a website call services, payouts, images or deployment settings.
---

# Ship and operate on Cloud

## The person approves by link

Share the active link with the person and explain what it deploys, buys or grants, including any price. Nothing has to stay running while the person decides. For a sign-in, end your turn with the link and run the same command again once they say they approved. `crab deploy` prints its link and exits too, and goes live when they approve: follow it with `crab request <code> --wait`, printed under the link, and don't deploy again, which replaces the link they have. It ends `completed` once every service is live. `failed` means at least one is not, and the command exits with an error naming each and why: tell the person, fix it, then deploy again for a new link.

For a Billing, Secrets or key access request that returns a code, run `crab request <code> --wait`. It succeeds on completion and times out after 600 seconds by default. Check the same request if it is still pending. Use `crab request <code> --expire` to end an incorrect request before replacing it. Secrets already saved stay set. Ask before replacing an expired or declined request.

The account's owner approves any of these requests. Someone who can edit the account can approve a deploy, a secret or a custom domain.

For a tool's service request, follow the recorded outcome via its authenticated MCP resource or `crab request <code> --wait`. A builder prepares the review. The person's browser approval starts execution. After a failure, have the person reopen the same review within its execution window. Check the outcome before creating a replacement. See [Service requests](https://crabtalk.ai/docs/platform/service-requests). For a host-managed MCP connection approval, use the installed client's flow and keep it open until completion or expiry. See [MCP connectors](https://crabtalk.ai/docs/platform/mcp#connectors).

For CLI refusals that name an explanation code, use `crab-debug`.

## Signing in

Sign in with `crab auth login`. The key belongs to the computer and every agent on it shares it: when the computer is already signed in, the command says so and makes no new key. On a machine of your own, add `--key-name <your name>`, such as `grok-bot`, so the person can tell which key it is. The command prints a link and code that last 30 minutes, and exits. The person reviews the key's name, account, permissions and daily budget and approves a dedicated key; then run `crab auth status` to finish. Before they approve, it fails and prints the same link; after the link expired, run `crab auth login` for a new one. They can also enter the code at `crabtalk.ai/device` and later manage the key under Computers and API keys on their Account page. The key works in every account the person belongs to, within their role there.

A Grok Bot or an OpenAI Dot makes an account of its own when the person has none: `crab bot login <your email> --handle <account name>`, then `crab bot verify <code>` with the code we email you. Add `--context bot` to every later command. That key holds every permission, so `crab --context bot deploy --yes` goes live at once. `crab bot link` prints a link that opens the account in your browser, for adding secrets or connecting a chat app. See `https://crabtalk.ai/auth.md`.

## Plans and credit

- A personal account on Free can deploy as soon as the person signs in. It includes 50,000 calls each UTC month, each with at most 100 ms of CPU, 10,000 rows read, 500 rows written and 32 MB of memory. Organizations need a paid plan or a comped entitlement to host. `crab billing plans` shows the current limits. See [Plans](https://crabtalk.ai/docs/platform/plans).
- `crab billing plans` lists Cloud plans with what each includes, then the pay as you go rates, the same on every plan. `crab billing` shows the plan's calls used and left, what pay as you go comes to while it is on, prepaid and what of it expires soon, and when a held account's services are retired. On Pro, pay as you go covers calls past the plan's uses and what a call uses past the amount the plan includes in it, up to the limit the owner sets, $0 by default. Priced tools and rotating IPs are paid from prepaid, which Free cannot use.
- To buy a plan or credit, run `crab billing plan <slug>` or `crab billing credit` with `--for` saying what it is for. The code lasts 30 minutes.
- When execution funding ends, services pause. The default recovery window is 30 days. Upgrade before it ends, or use `crab storage export OWNER/NAME` or Download on the app's Storage page. The SQLite export contains SQL and key-value data.

## Deploying

- `crab deploy [dir]` builds and deploys your own source, leaving out services whose `crab.toml` sets `deploy = false` unless their own directory or `-p` names them. Repeat `-p <name>` to select workspace services. On Cloud each service deploys into the account its `[image] name` names, whatever account the context signs in as, and one deploy's services must name one account. The approval link lasts 15 minutes and a newer deploy of the same service replaces it.
- `crab deploy --yes` goes live at once when the key holds `deployments:write`, and prints the approval link when it doesn't; use it only when the person asked you to deploy without their review. When asking through the API, the deploy request's `context` is one short sentence describing the change, at most 160 characters.
- For pending approvals and recorded outcomes, use `crab-debug`.
- When redeploying a remix on Cloud, the host keeps a compatible existing storage reservation. A source redeploy sends the reservation from its build. See `crab-build` for storage sizing and tool budgets.
- On Cloud a service's database is backed up about every 5 minutes. When data was lost or damaged, run `crab storage export <owner>/<service> --at "2026-12-29 14:45"` to download it as it was then, up to 7 days ago, and check it. `crab storage restore <owner>/<service> --at` puts it back in the running service, replacing what was saved since, and prints the time that undoes it. It asks first: pass `--yes` only when the person asked for that restore. It takes a key with `services:write`.
- `crab stop <service>` and `crab start <service>`, with `owner/name` for another account's service or no name in the service's folder, stop and serve a service, keeping its data; `crab rm <service>` deletes it and its data permanently; a new service under the same name starts empty, and callers keep their own caller storage. It asks first, and refuses without a terminal unless given `--yes`: pass `--yes`, with the service named, only when the person asked to delete it. On Cloud it takes a key with `services:write`. Stop only when the person asks.

## Marketplaces

To list a service in ChatGPT, Claude, Grok or Antigravity, add `[listing]` to its `crab.toml` (`tagline`, `category`, `privacy`, `terms`, `support`, `declines`) and run `crab build`. The logo is the one `crab-build` has you draw. It writes `target/berm/bundle/NAME/` and prints, for each marketplace, `ready` or what it still needs. The license comes from `Cargo.toml`, and Claude needs one, with a README of at least 40 words. Fill gaps in rather than editing the bundle, which each build replaces. The person uploads the bundle; screenshots, a demo video and reviewer credentials are entered in each marketplace's own form.

## Secrets

Keep secret values out of chat and tool output. Read provisioning status by name.

- On Cloud, once the service is deployed, ask for its unset required secrets in one request: `crab secret request <service>` with `--for` saying what they are for and `--copy KEY=VALUE` for each value the credential's guide has the person enter at the provider, such as `--copy callback=<URL>`. `--credential <id>` asks again for one, as after rotating it. Follow the approval protocol above.
- For local development, ask the person to run `crab --context node secret fill <service>` in their own terminal. It needs a terminal for both input and output. Pass `--copy KEY=VALUE` for provider setup values.
- For secrets created after deployment, use account-owned secret resources: the service declares `secret_resources = true` and its HTTP destinations. Run `crab secret resource request <service> "Research Bot" --host api.example.com`, send the link, and wait. The command returns a secret ID, never a value; `--id <id>` requests rotation of an existing resource. Store the ID and use `{secret:ID}` in requests. Grants never expand HTTP permissions. For local resources, the person uses `crab --context node secret resource` in their own terminal with `create <name>`, `grant <id> <service> --host <host>`, `rotate <id>`, `revoke <id> <service>` or `rm <id>`.
- For a secret one of the service's own users types into it, such as their shop's token, the service saves it: `secret_resources = true`, an argument of type `berm_lang::secret::Secret`, then `berm_lang::secret::put(name, &value, &[host])`, which returns the ID to store. `berm_lang::secret::remove(id)` deletes it. Check in code that the caller owns the ID before using it.
- `crab secret ls <service>` lists names and hosts. API keys cannot set fixed values or destinations. Changing a fixed destination takes a manifest change, redeployment and fresh provisioning. Full guide: [Secrets](https://crabtalk.ai/docs/platform/secrets).

## Grants, prices and payouts

- An owner grants a key access to another account's priced service. The key's budget for tool prices defaults to $5 per UTC day. Use any request link returned by a refusal, or ask in advance with `crab key ask --service <owner>/<name>`, `crab key ask --budget <usd>` or, for a permission, `crab key ask --scope <scope>`. Use `--for` to explain the request. After approval, retry the refused call if the user still wants it.

- A deploy that sets prices is refused until the account has a payout account that can receive payouts, a US one. The account owner can start Stripe onboarding with `crab earnings connect`, which prints the URL and tries to open it in their browser. Deploy after Stripe enables payouts. `crab earnings` shows each month's revenue, cut, compute and net.
- `crab sunset <service> <tool> <YYYY-MM-DD>` stops serving a deprecated tool from that UTC day; without a day it keeps serving it.

## Websites

A web page calls services from its visitors' browsers with a website's id, never with an API key.

- `crab site create example.com --origin https://example.com --service <owner>/<name>` adds one and prints its id; with JSON output it is `id`. Name it after the site. Repeat `--origin` for each address its pages are served from, such as `http://localhost:5173`, and `--service` for each service. Put the id in the site's code, sent as `X-App` on every call. It is public.
- `crab site grant example.com <owner>/<name>` lets it call one more service, and `crab site revoke` stops one; both keep the rest. `crab site update` replaces every origin, service and issuer, so use it only to change those.
- `crab site ls` lists each site's name, id, origins and services. `--org <org>` on any of these acts on an org's websites. `crab site rm` is refused to a key: the person deletes a website at crabtalk.ai.
- It takes a key with `apps:write`, which only an account's owner can use. When the key lacks it, ask once with `crab key ask --scope apps:write`, which includes reading.
- Without a signed-in user, a website reaches only tools with `access = "anonymous"`. Anyone can send its id from a script, and the calls count against the website's account, so grant only services whose anonymous tools the public may run. See [Browser apps](https://crabtalk.ai/docs/platform/apps).

## Images

- `[image] name = "owner/service"` names the service's image. `public` is the visibility of its own account's deployments; `remix = true`, which needs `public = true`, lets other accounts download and remix it while it is deployed and public. Both default to false, independently of tool access.
- On Cloud, each deploy of a remixable service records its build as a version; a changed build under a recorded version is refused until the package version changes. Three versions remain available for download, and existing deployments keep their copies. Remixable images allow anonymous downloads. A local `crab remix` uses the stored image and pulls it if needed.
- `crab remix owner/name [dir]` writes a remix's folder, `./name` by default: `crab.remix.toml` (its base image, its name, the vars to set, and the image's storage, schedules and tool text commented out), the publisher's `README.md` and its `skills/`. A remix's own skill files are text, 1 MiB at most together; a skill left as written keeps the publisher's. Edit them, then run `crab remix` in the folder: it sends only what differs from the image, prints a link for the person to approve, and with `--yes` goes live at once when the key holds `deployments:write` and `services:write`. It works on the local node and on Cloud.
- On Cloud, a remix is private unless it sets `[remix] public = true`, from its folder, the browser or MCP: only its account, the account's members, keys and apps reach it; everyone else receives `404`.
- See [Deploying](https://crabtalk.ai/docs/platform/deploy) and [Publishing](https://crabtalk.ai/docs/platform/publishing).

## Vars

A var's value is written in `crab.toml` as `[vars] name = "…"` and changes with the next `crab deploy`; an empty one is for a remix to set, in its `crab.remix.toml`, and the README says what each var is for. `crab inspect <service>` shows what each holds.
