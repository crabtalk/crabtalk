---
name: crab-debug
description: Diagnose CrabTalk failures, refusals, slow calls and unexpected costs. Use explanation codes, calls, logs, replay, wakes, deploy history or usage to investigate a running service or failed deploy.
---

# Debug a service

Start from what the failure says, then narrow to one call.

## A refusal with a code

A refusal that names a code, as `Error: 402 [E0001]: …`, is explained by `crab explain E0001`: what it means, its corner cases and what to do. Run it before deciding anything or asking the person. For funding, grants, secrets or other approvals, use `crab-ship`. Every code: [Errors](https://crabtalk.ai/docs/errors/introduction).

## Find the call

| Command | What it reads |
| --- | --- |
| `crab call ls <service>` | Its calls of the last 7 days, newest first: caller, outcome, duration, what each used and cost, and under one that didn’t work, the error it ended in. `--tool`, `--outcome done\|failed\|denied\|refused` and `--limit` narrow them. Cloud only. |
| `crab logs <service>` | What it emitted, oldest first. `--after <n>` prints those after a sequence number. See the local loop in `crab-build` for the host's own log. |
| `crab inspect <service>` | Its README, tools and their arguments, and each var's declared value; to its owners, a remix's own. |
| `crab cron ls <service>` | Its cron tools with their expression and next run, then the wakes its code armed, soonest first. |
| `crab cron run <service> <tool>` | Runs a cron tool now, as its schedule would, and prints how it ended. |
| `crab usage <service>` | What it used each of the last 30 days, including sampled database allocation (\`—\` when no sample exists). With no service, Cloud account totals and plan usage. |
| `crab usage <service> --month` | What it cost this UTC month, by resource; `--month YYYY-MM` for another. Cloud only. |

Cloud reads require account ownership and the matching API-key permission: `calls:read` for calls, `logs:read` for logs, `usage:read` for usage. A key without `logs:read` is common, so ask for it first with `crab key ask --scope logs:read --for "<what you are debugging>"`; a refused read carries the same kind of link. Send the person the link, wait with `crab request <code> --wait`, then read again. See [Calls and logs](https://crabtalk.ai/docs/platform/monitoring).

## Replay a failed call

A call that failed or trapped can retain its input and a tape of outside answers for 7 days on Cloud. Successful, denied and refused calls omit replay data. A tape can end early at the recording limit. An argument of type `Secret` is retained as `[secret]`, so a replay can differ where the code reads its value.

1. `crab call ls <service> --outcome failed` finds its id.
2. `crab call replay <service> <id>` runs it again in the CLI's own process, answered from the tape without live services, printing its logs. It exits `2` when it fails again.
3. Fix the code, then from the service's crate run `crab call replay <service> <id> --build`: it builds the crate, prints the recorded and rebuilt image digests, and replays the same input and tape against the new image. A request that differs from the tape stops the replay, naming the syscall where the code took another path. Exit `0` means the call now succeeds.
4. `crab call replay <service> <id> --on node` runs the recorded call on the other context's host against its live state. Check authorization for effects before using `--on`. `--build` and `--on` exclude each other.

The tape stores response data as received, including any credentials an upstream returns: do not paste it anywhere. See [Replaying](https://crabtalk.ai/docs/platform/replay).

## Budgets and cost

- For a budget refusal, read its explanation code and follow the budget reference in `crab-build`.
- A cost surprise: `crab usage <service> --month` splits a month by resource and `crab call ls` shows what each call used.

## Reporting

Report what you found against the evidence: the call id, its outcome, the log lines and the code. Do not retry a failed write or deploy until you know whether the first one took effect.

When the cause is in CrabTalk itself, not the service, send it with `crab feedback "<what happened and what you tried>"`, with the code and the command you ran. When the person wants help from people, point them to CrabTalk's [Discord](https://discord.gg/yGZDYnwbx6).
