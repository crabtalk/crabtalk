# Search Console

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

A Google Search Console property's search performance, URL index status and sitemaps, read through a Google account connected to the deployment.

## Using it

Add the library to your service's crate:

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["search-console"] }
```

Call it from your own tools:

```rust,ignore
use berm_lang::{Result, tool};
use crabkit::search_console::{Dimension, Performance, Property, Search};

/// Top search queries over the last 28 days
#[tool(query)]
pub fn queries() -> Result<Vec<Performance>> {
    let property = Property(berm_lang::var("property")?);
    property.search(&Search::last(28, berm_lang::now(), Dimension::Query))
}
```

Declare the credential in the service's `crab.toml`:

```toml
[credentials.search_console]
title = "Google Search Console"
optional = true
hosts = ["searchconsole.googleapis.com"]
oauth = { provider = "google", scopes = ["https://www.googleapis.com/auth/webmasters.readonly"] }
```

- `Property(String)` is `sc-domain:example.com` for a domain property, or a URL-prefix property's URL, `https://example.com/`.
- `property.search(&Search)` reports clicks, impressions, click-through rate and average position, one row per value of a `Dimension` (query, page, country, device or date), most clicked first. `Search::last(days, now, by)` covers the last `days` days up to `now`; `filter` keeps rows whose dimension equals a text; `limit` runs 1 to 25,000.
- `property.inspect(url)` is Google's index status of one URL, in Google's terms.
- `property.sitemaps()` lists the submitted sitemaps with their URL counts, errors and warnings.
- Each operation makes one request, which the host authorizes with the connected account's access token. Errors keep Google's status and message.

## Setting it up

`search_console` is a Google credential: on CrabTalk, the deployment's owner connects a Google account that can read the property, and approves the scope `https://www.googleapis.com/auth/webmasters.readonly`. CrabTalk keeps the account's token fresh; the service never sees it. Without a connected account, Google refuses every operation.

[Search Console API](https://developers.google.com/webmaster-tools/v1/api_reference_index) · [Usage limits](https://developers.google.com/webmaster-tools/limits)
