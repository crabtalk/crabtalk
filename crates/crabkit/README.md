# crabkit

Reusable library modules for CrabTalk services, each behind a feature of the same name. No feature is on by default.

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["stripe"] }
```

| Library | Does |
| --- | --- |
| [`auth`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/auth/README.md) | Sign-in for a product's users: GitHub and Google logins as sessions kept in its own database |
| [`cloudflare-analytics`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/cloudflare_analytics/README.md) | Cloudflare zone page views, visits, top paths and referrers |
| [`crawl`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/crawl/README.md) | An incremental crawler: robots.txt, sitemaps, and the pages of the kinds a service names, recrawled when they change |
| [`github`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/github/README.md) | GitHub repositories, issues, pull requests and releases, and OAuth sign-in |
| [`lake`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/lake/README.md) | Feeds a source service follows: items and threads fetched on its schedule into its database, and RSS and Atom reading |
| [`neon`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/neon/README.md) | Neon Postgres over HTTP: parameterized statements and transactions |
| [`search-console`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/search_console/README.md) | A Google Search Console property's search performance, URL index status and sitemaps |
| [`stripe`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/stripe/README.md) | Stripe subscriptions for a product's users: Checkout, the customer portal, and each user's plan |
| [`supabase`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/supabase/README.md) | Supabase over HTTPS: PostgREST tables and functions, and Storage objects |
| [`upstash`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/upstash/README.md) | Upstash Redis over HTTPS: UTF-8 strings, expiry, counters, pipelines and transactions |
| [`webpage`](https://github.com/crabtalk/crabtalk/blob/main/crates/crabkit/src/webpage/README.md) | Public HTML pages fetched within bounds, their metadata, canonical, JSON-LD and robots directives, and the page as Markdown cut at its headings |

Turn on a feature and call its library from your own tools, such as `crabkit::stripe`. The service declares the credentials, hosts and tables a library needs in its own `crab.toml` and `migrations/`; each library's README has them ready to copy.

## License

Apache-2.0
