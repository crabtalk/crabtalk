# crabtalk-sdk

Rust types and HTTP client for the CrabTalk Cloud API at `https://api.crabtalk.ai`. The same client also talks to the local node, `crab node`.

## Install

```toml
[dependencies]
crabtalk-sdk = { version = "0.2.6", features = ["client"] }
```

| Feature   | Adds                                              |
| --------- | ------------------------------------------------- |
| `client`  | `crabtalk_sdk::client`, the HTTP client (reqwest) |
| `utoipa`  | `utoipa::ToSchema` on every wire type             |

With no features, the crate provides request and response types and display formatting, without the HTTP client.

## Usage

```rust
use crabtalk_sdk::client::{Client, Error, Owner};

#[tokio::main]
async fn main() -> Result<(), Error> {
    let client = Client::new("https://api.crabtalk.ai")
        .token(std::env::var("CRABTALK_TOKEN").expect("CRABTALK_TOKEN"))
        .owner(Owner::User("alice".into()));

    for service in client.list().await? {
        println!("{}", service.name);
    }
    Ok(())
}
```

The token is a session token or an API key. Without `owner`, the client addresses a local node at `base`, and account calls return `Error::Host`.

`Client::health` probes `/meta/health` on Cloud and the local node. `Client::plans` returns Cloud plans. Local clients return `Error::Host` with login guidance. `Client::rates` returns the deployment's compute rates, included CPU and budget ceilings when supplied.

`Client::deployment_status` returns pending approvals and recorded deploy attempts, including before a service exists. `Client::deploys` returns recorded attempts only.

`Client::secret_resources` lists secret metadata and service grants; Cloud API keys need `secrets:read`. Creating, rotating and deleting resources, and changing grants, require a session. Values are never returned. `Client::ask_secret_resource` creates an approval request for a person to supply a value.

`Client::update_key` applies budget, scope and service access together. `UpdateKeyRequest::services` replaces the granted `owner/name` list; `Some(vec![])` clears it, and `None` preserves it. Updating keys requires a session.

A `429` that names its `Retry-After` is sent again after that wait, up to three times, unless its body streams. `Error::retryable` is true for transport failures, `429` and `5xx` only. A structured refusal carries its stable `code` (e.g. `orgs_closed`); branch on that rather than on the status.

`PublicPlan::included` is what a plan includes each period, `call` what it includes in each call. Plans may also carry a pay as you go maximum and a ceiling on what one call may use. `Period` answers what was used of the plan, what pay as you go comes to at the rates `/meta/rates` serves (`compute_micros`) of its limit (`limit_micros`), and what of that was collected. `Credit::micros` is prepaid, which pays priced tools and rotating IPs, with `expiring_micros` due within 30 days and the auto-refill settings. `Credit::recovery_until` is when a held account's services are retired.

## Modules

| Module    | Holds                                               |
| --------- | --------------------------------------------------- |
| `account` | Auth, users, orgs, API keys, apps, billing |
| `services` | Services: deploys, secrets, meters, costs |
| `system`  | `/meta` (version, rates) and feedback               |
| `mcp` | Shared tool names and argument schemas, discovery and inspection types |
| `error`   | The two error envelopes the API answers with        |
| `format`  | Byte counts in B, KB, MB, GB and TB (powers of 1024) |
| `client`  | `Client`, `Owner`, `Error` (feature `client`)        |

`berm_api` is re-exported for the service, call and meter types the service calls return.

Service usage includes an optional `database` snapshot with `used`, `limit` and epoch-second `at`. Missing snapshots from older hosts are unknown. Account periods expose `storage.databases` and `storage.objects`, the two components of allocated storage.

`Earned::net` reports profit after all attributed costs. `Earned::payable` excludes costs already charged to the owning account; payout calculations use this balance before transfer fees.

`Client::auth_status` reads `GET /auth/status` for the current credential without a management scope. Its `account::auth::Status` distinguishes API keys, sessions and local callers; API keys include their account, permissions, expiry, daily budget and spend, and priced-service grants. The MCP `status` tool returns the same credential view.

## License

Apache-2.0
