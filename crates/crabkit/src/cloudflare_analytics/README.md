# Cloudflare Analytics Rust library

Read daily page views, visits, top paths and referrers for one Cloudflare zone hostname through the [GraphQL Analytics API](https://developers.cloudflare.com/analytics/graphql-api/tutorials/end-customer-analytics/).

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["cloudflare-analytics"] }
```

A consuming service passes the name of the secret holding a Cloudflare API token, a declared secret or a granted secret resource, to `traffic::Site::find`, which finds the zone serving a hostname, and to `Site::traffic`. The token needs Zone Read and zone Analytics Read access. The query accepts an inclusive start and exclusive end in Unix seconds, up to 31 days. Counts identify adaptive sampling when Cloudflare reports a sample interval above one. `traffic::hostname` normalizes a hostname as `Site::find` and `Site::new` take it: trimmed, lowercased, without trailing dots and with Unicode labels in Punycode; `Site::find` refuses one that is not a domain name before asking Cloudflare.

The credential that holds the token names `api.cloudflare.com` in its `hosts`.
