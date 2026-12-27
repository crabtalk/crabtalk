# Stripe

Rust library for code running in a CrabTalk service. It has no standalone tools or deployable template; link it into your service, then expose the operations your users need.

Stripe subscriptions for a product's users: Checkout, the customer portal, and each user's plan, kept from Stripe's events.

## Using it

Add the library to your service's crate:

```toml
[dependencies]
crabkit = { git = "https://github.com/crabtalk/crabtalk", tag = "v0.2.6", features = ["stripe"] }
```

Call it from your own tools:

```rust,ignore
use alloc::string::String;
use berm_lang::{Result, tool};
use crabkit::stripe::{Data, Session, Subscriber};

/// Open a subscription checkout
///
/// Subscribes the calling user to `plan`.
#[tool]
pub fn upgrade(plan: String, success: String, cancel: String) -> Result<Session> {
    Subscriber::calling()?.checkout(&plan, &success, &cancel)
}

/// Keeps the subscription a Stripe event names
#[tool(webhook = "stripe")]
pub fn webhook(data: Data) -> Result<()> {
    data.keep()
}
```

Declare the credential in the service's `crab.toml`:

```toml
[credentials.stripe]
title = "Stripe restricted key"
guide = """
The service uses this key to make Checkout and customer portal sessions for its users, create their Stripe customers, and read their subscriptions and the prices they choose. Whoever holds it can act on the Stripe account within its permissions, so give it only these.

At https://dashboard.stripe.com/apikeys, create a restricted key with Write on Checkout Sessions, Customer portal and Customers, Read on Subscriptions and Prices, and None on everything else. Make it in test mode for development and in live mode for production: a test key starts with `rk_test_` and moves no money, a live key starts with `rk_live_` and charges real cards.
"""
hosts = ["api.stripe.com"]
secrets = [
    { name = "STRIPE_SECRET_KEY", label = "Restricted key", pattern = '^rk_(test|live)_' },
]
```

Its tables are `stripe_customers` and `stripe_subscriptions`. Copy the files of [migrations/stripe](https://github.com/crabtalk/crabtalk/tree/main/crates/crabkit/migrations/stripe) into the service's `migrations/service/`, numbered after the ones already there.

- `Subscriber::calling()`: the end user the call carries; a call with none is refused. `Subscriber { user }` names another.
- `subscriber.checkout(plan, success, cancel)`: a Checkout session subscribing the user to the price whose `lookup_key` is `plan`, sending them to `success` once they subscribe and to `cancel` if they leave. Their first checkout makes their Stripe customer. Answers `Session {url}`.
- `subscriber.portal(back)`: a customer portal session for the user, sending them back to `back`. Refused before their first checkout.
- `subscriber.plan()`: the `lookup_key` of the price the user's active or trialing subscription is on.
- `subscriber.customer()`: the user's Stripe `Customer`, once they have checked out.
- `data.keep()`: keeps the subscription a Stripe event names, a subscription's own or a Checkout session's, as Stripe answers it now. A tool marked `#[tool(webhook = "stripe")]` calls it.
- `Price::find`, `Customer::create`, `customer.checkout`, `customer.portal` and `Subscription::retrieve` are the Stripe API calls these make.

## Setting it up

1. Create a restricted key with Write on Checkout Sessions, customer portal sessions and Customers, Read on Subscriptions and Prices, and None on everything else. Set it as the secret `STRIPE_SECRET_KEY`.
2. Each `#[tool(webhook = "stripe")]` tool adds its own signing credential to setup. Follow its guide to configure `https://api.crabtalk.ai/services/<owner>/<service>/webhooks/<tool>` and provision its signing secret.
3. Give each price a plan a user can choose a `lookup_key`.
