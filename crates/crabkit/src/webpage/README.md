# Webpage

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

Fetches a public HTML page within bounds, reads its metadata, and converts it to Markdown, preserving headings, links, lists, tables and code blocks.

## Using it

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["webpage"] }
```

Declare the hosts it may read in the service's `crab.toml`, every public one here:

```toml
[http]
fetch = ["*"]
```

```rust,ignore
use crabkit::webpage::{page::Page, reading::Reading};

let page = Page::fetch("https://example.com", "Example/1.0 (+https://example.com/bot)")?;
let markdown = Reading::try_from(&page)?;
```

`Page::fetch` and `markdown::copy` send the `User-Agent` they are given. `markdown::copy(&url, agent, timeout, limit)` answers a page's Markdown copy at its URL with `.md` appended (`index.html.md` for a directory URL), and `None` when the site serves none there; `markdown::negotiated` checks an answer to `Accept: text/markdown` (`markdown::ACCEPT`), and `copy_url` and `has_copy` the `.md` copy.

`Page::try_from((url, html))` parses HTML a service already holds, such as a crawler's, as the page at `url`. `Page` retains the final URL, resolved base URL, HTTP response, and the parsed HTML document with original link attributes, without scripts other than JSON-LD, styles, SVG and `noscript`; `scripts` counts the scripts removed. `Page::metas` returns matching meta elements, including empty declarations. `Reading` resolves or removes link and image URLs during Markdown conversion, leaving the page document unchanged.

`canonical::Canonical::declared(&page)` answers each canonical declared in a `<link rel="canonical">` or a `Link` header, with its resolved target, and `applies_to` whether one applies to the page's own URL. `structured::Block::all(&page)` answers each JSON-LD block with its `@type`s and what is wrong with its shape. `robots::Directive::inspect(&page)` answers the page's robots, googlebot, googlebot-news and bingbot meta tags and `X-Robots-Tag` headers.

`section::Section::split(title, markdown)` cuts Markdown at its level one to three headings outside fenced code, a fence closed by a line of its own character at least as long, each section with its heading and the anchor a site gives it: a heading's own link fragment, else the heading lowercased with spaces as `-` and other punctuation dropped (`section::anchor`). The text before the first heading takes the title and an empty anchor.

## Limits

Fetches server-returned UTF-8 HTML, without JavaScript execution, browser login or PDF parsing. Each request has a ten-second timeout; at most three redirects are followed. A URL or redirect target over 4096 bytes fails. A response over 4 MiB, HTML over 512 KiB once its scripts, styles, SVG and `noscript` are removed, extracted Markdown over 128 KiB, unsupported content types and unsuccessful HTTP responses fail explicitly. `Page::fetch` bounds HTML complexity to 12,000 DOM nodes, 12,000 start tags, 12,000 total attributes, depth 128 and 128 attributes per element.

The reader prefers the first main region, then the first article, then the body. It removes navigation, scripts, styles, footers, sidebars and forms. Relative links and image sources resolve against the page's base URL. HTTP(S), mail and telephone links are retained.

## License

Apache-2.0
