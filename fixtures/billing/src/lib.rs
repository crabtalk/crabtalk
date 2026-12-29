//! The reference subscriptions service: Stripe Checkout, the customer portal
//! and each user's plan through `crabkit::stripe`, and its webhook.

#![cfg_attr(target_arch = "wasm32", no_std)]

extern crate alloc;

use alloc::string::String;
use berm_lang::{Result, tool};
use crabkit::stripe::{Data, Session, Subscriber};

/// Checkout
///
/// Opens a Stripe Checkout session subscribing the calling user to a
/// plan, and answers the URL to send them to.
#[tool(access = "public")]
pub fn checkout(
    /// The plan: the `lookup_key` of one of the product's Stripe prices.
    price: String,
    /// Where Checkout sends the user once they subscribe.
    success: String,
    /// Where Checkout sends the user if they leave without subscribing.
    cancel: String,
) -> Result<Session> {
    Subscriber::calling()?.checkout(&price, &success, &cancel)
}

/// Portal
///
/// Opens a Stripe customer portal session for the calling user, and
/// answers the URL to send them to.
#[tool(access = "public")]
pub fn portal(
    /// Where the portal sends the user back to.
    back: String,
) -> Result<Session> {
    Subscriber::calling()?.portal(&back)
}

/// Plan
///
/// The calling user's plan: the `lookup_key` of the price their active or
/// trialing subscription is on, or `null` without one.
#[tool(query, access = "public")]
pub fn plan() -> Result<Option<String>> {
    Subscriber::calling()?.plan()
}

/// Webhook
///
/// Keeps the subscription a Stripe event names as Stripe answers it now.
#[tool(webhook = "stripe", access = "private")]
pub fn webhook(
    /// What the event is about.
    data: Data,
) -> Result<()> {
    data.keep()
}
