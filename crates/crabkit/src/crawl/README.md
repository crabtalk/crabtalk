# Crawl

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

An incremental crawler for CrabTalk services: the domains a service watches, each site's robots.txt and sitemaps, and the pages of the kinds the service names, fetched on its schedule into its database and recrawled when they change.

## Using it

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["crawl"] }
```

Declare the hosts it may read in the service's `crab.toml`, every public one here:

```toml
[http]
fetch = ["*"]
```

The local node refuses a host matched only by a pattern when it resolves to an address that is not public.

Its tables are `crawl_sites`, `crawl_urls` and `crawl_pages`. Copy the files of [migrations/crawl](https://github.com/crabtalk/crabtalk/tree/main/crates/crabkit/migrations/crawl) into the service's `migrations/service/`, numbered after the ones already there.

```rust,ignore
use berm_lang::{Result, tool};

/// Crawl the sites due
#[tool(cron)]
pub fn crawl() -> Result<()> {
    crabkit::crawl::tick::<Pages>()?;
    Ok(())
}
```

## A crawler

Implement `Crawler` with a `Schedule`, its `User-Agent`, and the kind of each URL a sitemap lists that it fetches. `ACCEPT`, `text/html` unless set, is the `Accept` pages are fetched with. `LASTMOD`, `true` unless set, lets a sitemap's `lastmod` decide when a page is fetched again; set to `false`, each page is fetched again by `refetch` or each pass, as a page with no `lastmod` is. `TEXT`, `true` unless set, keeps each page's text; set to `false`, pages are stored without it:

```rust,ignore
use crabkit::crawl::{Crawler, Schedule};
use url::Url;

pub struct Pages;

impl Crawler for Pages {
    const SCHEDULE: Schedule = Schedule {
        recrawl: 7 * 24 * 60 * 60 * 1000,
        refetch: 30 * 24 * 60 * 60 * 1000,
        sites: 20,
        sitemaps: 4 << 20,
        pages: 50,
        html: 2 << 20,
        page: 256 << 10,
        failures: 3,
        timeout: 10_000,
    };
    const AGENT: &'static str = "example/0.1";

    fn kind(_domain: &str, url: &Url) -> Option<&'static str> {
        (url.path() == "/pricing").then_some("pricing")
    }
}
```

- `watch(domains)` watches each domain; one already watched is left as it is. `watch_first(domains)` watches each to be read before the other sites due. `unwatch(domains)` drops each site with its URLs and pages, and `unlist(urls)` drops each URL and its page; a sitemap that lists one of a kind the crawler names keeps it again.
- `list::<C>(domain, urls, bytes)` keeps each URL on a watched site that is of a kind `C` names, fetched as the site's sitemap URLs are once the site is read, each read for `bytes` of HTML when given. A sitemap read leaves it, and a robots.txt that disallows it drops it. `Crawler::read` may list the links of the page it is handed, in the same call.
- Each request fails when nothing answered within `Schedule::timeout` milliseconds. A site that answered a page with nothing is fetched no more that tick.
- A site is read every `recrawl`: its robots.txt, then the sitemaps it names, else `/sitemap.xml`, at most 12 sitemap files, `.gz` ones skipped. The URLs of a kind that robots.txt allows replace the site's last. robots.txt is read as RFC 9309 says, the groups naming the token before the `/` in `AGENT`, even one with no rules, else those naming `*`, their patterns matched against the URL's path and query percent-encoded, octets outside ASCII encoded and escapes in uppercase hex; a 4xx allows everything, and a 5xx or a failed request fails the read. A read whose sitemaps timed out or answered 5xx, none answering that names no sitemaps or lists URLs, keeps the site's last URLs and the failure as its error, and logs it in `Read`'s `sitemaps`; a sitemap answering anything else but 200 is absent, and a site whose sitemaps are all absent has no URLs. A failed read is tried again on a later tick until `failures` in a row, and then `recrawl` after the last. A site keeps its last error and when it failed, a page that answered nothing its last error.
- A page is fetched when new, when its URL's `lastmod` changed, or, with no `lastmod` or when its last fetch failed or answered an error, `refetch` after it last was, with `If-None-Match` and `If-Modified-Since` from what it last answered. A redirect is followed over HTTP or HTTPS within the site, five at most. Sites watched first are read and fetched before the rest.
- A page answered with HTML keeps its title (`<title>`, else `og:title`), its description (`description`, else `og:description`) and, with `TEXT`, up to 64 KiB of its text. A page that holds no text, such as one rendered by JavaScript, is stored without text. A page answered as `text/markdown` keeps its first level-one heading as its title and up to 64 KiB of its Markdown as its text, one answered as `text/plain` up to 64 KiB of its text, with no title, and one answered as XML no title or text.
- `Crawler::read` is handed each page that answered `200` with HTML, Markdown, plain text or XML (`application/xml`, `text/xml`), its domain, URL, kind and `Body`, in the call that stored it, and answers the bytes it stored itself; by default it stores nothing.
- A site sees one request at a time; a tick's requests go out in batches over `berm.http.fetch_all`.
- A tick stops at 8 MiB stored, or at `html` bytes of HTML read, Markdown not counted, and leaves the rest due; all of it commits with the call. The first site due is read for `sitemaps` bytes of sitemaps; the rest share as many, and one cut at its share is left due. A page is read for its first `page` bytes of HTML, or the bytes it was listed with; one read for more than the tick's HTML has left is left due, unless it is the tick's first, which is read past `html`, so no page is read cut at what a tick has left. A robots.txt is read for its first 500 KiB. Each request takes at most the bytes left for it, and the host cuts the rest of its answer.
- What a site's read changed in its URLs is written 100 URLs a tick, up to 400 rows with their indexes; while some is left, a tick reads and fetches nothing else and answers `true`.
- A tick logs `Read` for each site read and `ReadFailed` and `FetchFailed` for each failure.
- `tick` answers whether it left sites or pages due with none of its sites failing a page, so a service can run another tick right away, through a wake.
- `pass::<C>(since)` is a run of a pass that began at `since`, in place of `recrawl` and `refetch`: it reads the sites not read since the pass began and fetches the pages new, changed, or fetched or failed before it began, so a page is fetched once a pass however long the pass runs. It answers as `tick` does. The service keeps when its pass began and starts the next run while one answers `true`.
- `store::site`, `store::urls` and `store::page` read back a site, its URLs by kind, and a page; `store::failed` the sites whose last read failed.

## License

Apache-2.0
