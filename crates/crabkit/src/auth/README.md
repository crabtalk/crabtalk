# Auth

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

Sign-in for a product's users: a GitHub or Google login turned into a session the service keeps in its own database, for an account each of the user's identities signs in to.

## Using it

Add the library to your service's crate:

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["auth"] }
```

Call it from your own tools:

```rust,ignore
use alloc::string::String;
use berm_lang::{Result, tool};
use crabkit::auth::{Account, Identity, Session};

/// Signs in with a GitHub authorization code
#[tool(access = "anonymous")]
pub fn sign_in(code: String, redirect: String) -> Result<Session> {
    Identity::github(&code, &redirect)?.sign_in()
}

/// The account a session is signed in to
#[tool(query, access = "anonymous")]
pub fn account(session: String) -> Result<Account> {
    Account::load(Account::session(&session)?)
}
```

GitHub code exchange and profile requests use the [GitHub library](../github/README.md). Auth maps that profile to an identity and manages account linking and sessions. Its OAuth app credentials are distinct from the optional repository API token.

Declare the hosts and credentials in the service's `crab.toml`, leaving out a provider it doesn't offer:

```toml
[http]
fetch = ["api.github.com", "openidconnect.googleapis.com"]

[credentials.github]
title = "GitHub OAuth app"
guide = """
1. [Register a new OAuth app](https://github.com/settings/applications/new), or for an org, open its Settings, then Developer settings, then OAuth Apps.
2. Give the app the product's name and homepage, and the Authorization callback URL from this page, then register it.
3. Copy its Client ID.
4. Generate a client secret and copy it at once: GitHub shows it only once.
"""
copy = { callback = "Authorization callback URL" }
hosts = ["github.com"]
secrets = [
    { name = "GITHUB_CLIENT_ID", label = "Client ID", masked = false },
    { name = "GITHUB_CLIENT_SECRET", label = "Client secret" },
]

[credentials.google]
title = "Google OAuth client"
guide = """
1. Open [Credentials](https://console.cloud.google.com/apis/credentials) in Google Cloud. A project with no OAuth consent screen is asked for one first: give it the scopes openid, email and profile.
2. Create credentials of type OAuth client ID, with application type Web application.
3. Add the Authorized redirect URI from this page, then create it.
4. Copy the client ID and client secret it shows.
"""
copy = { callback = "Authorized redirect URI" }
hosts = ["oauth2.googleapis.com"]
secrets = [
    { name = "GOOGLE_CLIENT_ID", label = "Client ID", masked = false, pattern = '^[0-9]+-[a-z0-9]+\.apps\.googleusercontent\.com$' },
    { name = "GOOGLE_CLIENT_SECRET", label = "Client secret" },
]
```

Its tables are `auth_accounts`, `auth_identities` and `auth_sessions`. Copy the files of [migrations/auth](https://github.com/crabtalk/crabtalk/tree/main/crates/crabkit/migrations/auth) into the service's `migrations/service/`, numbered after the ones already there.

- `Identity::github(code, redirect)` and `Identity::google(code, redirect, verifier)`: the identity an authorization code was granted for, `redirect` the `redirect_uri` it was asked for with and `verifier` the PKCE `code_verifier` when it was asked for with a challenge.
- `identity.sign_in()`: a session of the account the identity signs in to, made on its first sign-in. Answers `Session {token, expires}`.
- `identity.link(session)`: adds the identity to the account `session` is signed in to, and answers the account. Refuses an identity that already signs in to another account.
- `Account::session(token)`: the id of the account the session is signed in to, refused once it expired or was signed out.
- `Account::load(id)`: the account and its identities.
- `Session::end(token)`: signs the session out, answering whether it was signed in.

A session lasts 30 days. Its token is 32 bytes from `berm_lang::random` as 64 hex digits; `auth_sessions` keeps only its sha256. `email` is GitHub's public email, or Google's when it is verified.

## Setting it up

The secrets are two credentials, `github` (a GitHub OAuth app) and `google` (a Google OAuth client of type Web application, with the scopes `openid email profile`). Both send the user back to the page on the product's site that takes the code: `crab secret request <service> --copy callback=<that page's URL>` asks a person to set them.

The site checks the `state` it sent the user away with before calling.
