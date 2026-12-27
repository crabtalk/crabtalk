# Upstash Redis

Read and write UTF-8 strings, manage expiry and counters, or run pipelines and transactions from your service using the Upstash Redis Rust library.

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["upstash"] }
```

```rust,ignore
use crabkit::upstash::api::Redis;

let redis = Redis::new("https://your-database.upstash.io")?;
redis.set("report:42", "ready", Some(3600))?;
let report = redis.get("report:42")?;
let count = redis.increment("reports", 1)?;
```

Declare the credential in the service's `crab.toml`, its host your database's:

```toml
[credentials.upstash_redis]
title = "Upstash Redis database"
guide = "Copy the REST token from your database in the [Upstash console](https://console.upstash.com). Grant it only to your database’s exact host. A read-only token supports reads; writes require the standard token."
hosts = ["your-database.upstash.io"]
secrets = [{ name = "UPSTASH_REDIS_REST_TOKEN", label = "REST token" }]
```

Pass the endpoint explicitly. `command` also accepts Redis command arguments as strings and returns a JSON value.

[REST API, pipelines and transactions](https://upstash.com/docs/redis/features/restapi)
