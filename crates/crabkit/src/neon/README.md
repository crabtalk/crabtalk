# Neon

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

Neon's SQL over HTTP for CrabTalk services: parameterized statements and transactions against a Neon Postgres database, each one HTTPS request through `berm.http.fetch`. The password stays a secret the host substitutes; the service never holds it.

## Using it

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["neon"] }
```

Declare the credential in the service's `crab.toml`, its host your project's SQL-over-HTTP endpoint: `api.` followed by the connection string’s host without its first label. For `ep-cool-river-123456.us-east-2.aws.neon.tech`, or its `-pooler` host, that is `api.us-east-2.aws.neon.tech`.

```toml
[credentials.neon]
title = "Neon database password"
guide = "Use the database password from the connection details in your Neon project dashboard."
hosts = ["api.us-east-2.aws.neon.tech"]
secrets = [{ name = "NEON_PASSWORD", label = "Password" }]
```

Provision `NEON_PASSWORD` after deploying this manifest; its destinations come from the credential declaration. The connection string carries it as `{secret:NEON_PASSWORD}`, substituted unencoded, so the password must be valid in a URL as is.

## Queries

```rust,ignore
use crabkit::neon::{Neon, Statement};

let neon: Neon = "postgresql://app:{secret:NEON_PASSWORD}@ep-cool-river-123456.us-east-2.aws.neon.tech/app"
    .parse()?;

// Rows, each a tuple of its columns in order.
let items = neon.rows::<(i64, String)>("SELECT id, title FROM items WHERE done = $1", &(false,))?;

// Rows affected.
let updated = neon.execute("UPDATE items SET done = true WHERE id = $1", &(42,))?;

// Several statements in one transaction, in one request.
let answers = neon.transaction(&[
    Statement::new("INSERT INTO items (title) VALUES ($1)", &("write docs",))?,
    Statement::new("SELECT COUNT(*) FROM items", &[(); 0])?,
])?;
let counted = answers[1].rows::<(i64,)>()?;
```

Parameters are a tuple bound to `$1`, `$2`, … in order, or `&[(); 0]` for none. A column decodes by its type: `bool` as a boolean, `int2`, `int4`, `int8` and `oid` as integers, `float4` and `float8` as numbers (a string when not finite), `json` and `jsonb` as their value, `NULL` as `None`, and every other type as its Postgres text.

A failure Neon answers fails the call with `Neon answered <status>: <message> (<SQLSTATE>)`.
