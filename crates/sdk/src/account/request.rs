//! `/requests` — what an account asks a person to do, handed to them as a
//! short code: pay for a purchase, set secrets of a service, sign a device in
//! as them, approve a deploy, or let an API key spend.

use crate::{
    account::{
        key::{CreateKeyRequest, KeyService, Scope},
        org::PublicAccount,
        secret::Setup,
    },
    services::service::DeployRequest,
};
use berm_api::{Credential, Deployed, Manifest, OAuth, OAuthProvider};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a request asks of the person.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestKind {
    /// Pay for a purchase.
    Payment,
    /// Set secrets of a service.
    Secret,
    /// Sign a device in as the person: RFC 8628's device grant.
    Login,
    /// Approve a deploy of the account's services, which runs as the person
    /// approving it.
    Deploy,
    /// Let an API key do more, call other accounts' priced services, or spend
    /// more in a day.
    Grant,
    /// Review and execute one service-defined action.
    Service,
}

berm_api::text_enum!(RequestKind);

/// What a payment request buys.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purchase {
    /// A paid plan's subscription.
    Plan,
    /// Credit, in an amount chosen at checkout.
    Credit,
}

berm_api::text_enum!(Purchase);

/// Where a request stands.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestStatus {
    /// Waiting on the person.
    Pending,
    /// Approved and deploying.
    Deploying,
    /// Approved service action awaiting an execution outcome.
    Running,
    /// A service action failed, and a retry retains its request ID and input;
    /// or a service of an approved deploy did not go live, and `results` says
    /// why.
    Failed,
    /// Paid, the secrets set, the sign-in approved, or every service of the
    /// deploy live.
    Completed,
    /// The person declined it.
    Declined,
    /// Left pending past `expires_at`.
    Expired,
}

berm_api::text_enum!(RequestStatus);

/// What to ask a person, at `POST /requests`, for the account `account` names
/// by handle or id.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CreateRequest {
    /// Pay for a purchase.
    Payment {
        account: String,
        purchase: Purchase,
        /// The plan a `plan` purchase subscribes to.
        #[serde(default)]
        plan: Option<String>,
        /// What it is for, in the asker's words, shown to the person.
        #[serde(default)]
        context: String,
    },
    /// Set secrets of one of the account's services: every credential its
    /// runtime declares with a secret unset, and each unset secret in no
    /// credential, or the one `credential` names, set or not.
    Secret {
        account: String,
        service: String,
        #[serde(default)]
        credential: Option<String>,
        #[serde(default)]
        resource: Option<Setup>,
        /// The values its credentials' `copy` labels, by key; one fills
        /// every credential declaring its key.
        #[serde(default)]
        copy: BTreeMap<String, String>,
        /// What it is for, in the asker's words, shown to the person.
        #[serde(default)]
        context: String,
    },
    /// Deploy the account's services together, by name, once a person
    /// approves; as `POST /orgs/{org}/services/deploys` deploys them.
    Deploy {
        account: String,
        services: BTreeMap<String, DeployRequest>,
        /// Provider copy values, by service and key.
        #[serde(default)]
        copy: BTreeMap<String, BTreeMap<String, String>>,
        /// One short sentence describing the change, at most 160 characters.
        /// Shown to the person; keep setup instructions in credential guides.
        #[serde(default)]
        context: String,
    },
    /// Let the key making the request hold `scope`, call `services`, each as
    /// `owner/name`, or spend `budget` USD micros a UTC day, once an owner of
    /// its account approves.
    Grant {
        #[serde(default)]
        scope: Vec<Scope>,
        #[serde(default)]
        services: Vec<String>,
        #[serde(default)]
        budget: Option<i64>,
        /// What it is for, in the asker's words, shown to the person.
        #[serde(default)]
        context: String,
    },
}

/// A request, as the person who opens its code sees it.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// What a person types at `/pay`, `/secrets`, `/device` or `/deploy`,
    /// as `WDJB-MJHT`.
    pub code: String,
    /// The page that opens it.
    pub url: String,
    pub kind: RequestKind,
    pub status: RequestStatus,
    /// When a deploy was approved; absent before approval or for other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<i64>,
    /// The account it is for; none for a sign-in until a person approves it.
    pub account: Option<PublicAccount>,
    pub context: String,
    pub created_at: i64,
    pub expires_at: i64,
    /// What a payment request buys.
    pub purchase: Option<Purchase>,
    /// The plan a `plan` purchase subscribes to.
    pub plan: Option<String>,
    /// The plan's monthly price in microdollars; none for credit, whose
    /// amount is chosen at checkout.
    pub price_micros: Option<i64>,
    /// The service a secret request sets secrets of.
    pub service: Option<String>,
    /// What a secret request asks for, each set on its own. A secret in no
    /// credential is one of its own, by the secret's name, with no title.
    #[serde(default)]
    pub credentials: Vec<AskedCredential>,
    /// The registered client a sign-in is for, by its name; none for a
    /// device's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Where a client's sign-in sends the person back to once approved or
    /// declined, its code or error on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<String>,
    /// What a deploy request deploys, by service.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deploys: BTreeMap<String, DeployRequest>,
    /// What each image a deploy request deploys says it is, by service, read
    /// from the image when it was asked.
    #[cfg_attr(feature = "utoipa", schema(value_type = Object))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub manifests: BTreeMap<String, Manifest>,
    /// Each service an approved deploy put live, by name.
    #[cfg_attr(feature = "utoipa", schema(value_type = Object))]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deployed: BTreeMap<String, Deployed>,
    #[serde(default)]
    #[cfg_attr(feature = "utoipa", schema(value_type = Object))]
    pub results: BTreeMap<String, crate::services::service::DeployResult>,
    #[serde(default)]
    pub asks: BTreeMap<String, Vec<AskedCredential>>,
    /// Why an approved deploy did not go live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The error code explaining `failure`, as `E0020`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explain: Option<String>,
    /// What a grant request asks for its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// The dedicated key's settings, reviewed when authorizing a client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<CreateKeyRequest>,
    /// The issued key, absent until the client exchanges its code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ServiceAction>,
}

/// What a grant request asks for one API key, beside what the key holds now.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Access {
    /// The key's label.
    pub label: String,
    pub hint: String,
    /// The permissions it asks for, or once approved, those it was given.
    #[serde(default)]
    pub scope: Vec<Scope>,
    /// The priced services it asks to call.
    pub services: Vec<KeyService>,
    /// The daily budget it asks for, in USD micros.
    pub budget: Option<i64>,
    /// Its daily budget now, in USD micros.
    pub current: i64,
    /// What it spent on tool prices today, UTC, in USD micros.
    pub spent: i64,
}

/// A credential a secret request asks for, as its service declared it when
/// the request was made.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskedCredential {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_id: Option<String>,
    #[serde(default)]
    pub title: String,
    /// How to get its secrets, in Markdown.
    #[serde(default)]
    pub guide: String,
    /// What the person enters at the provider, from the request's `copy`.
    #[serde(default)]
    pub copy: Vec<CopyValue>,
    /// Manifest destinations; provisioning cannot change them.
    #[serde(default)]
    pub hosts: Vec<String>,
    pub secrets: Vec<AskedSecret>,
    /// Legacy Google OAuth scopes from requests created before `oauth`. Kept
    /// for compatibility; prefer `oauth`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub google: Vec<String>,
    /// OAuth provider and scopes it asks for. A credential with one is set by
    /// connecting an account, never by entering its secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<OAuth>,
    /// Set through this request. The request completes once every one is.
    #[serde(default)]
    pub saved: bool,
}

impl AskedCredential {
    /// The OAuth provider and scopes this credential asks for, reading both
    /// `oauth` and legacy `google`.
    pub fn oauth_spec(&self) -> Option<(OAuthProvider, &[String])> {
        if let Some(oauth) = &self.oauth {
            Some((oauth.provider, oauth.scopes.as_slice()))
        } else if !self.google.is_empty() {
            Some((OAuthProvider::Google, self.google.as_slice()))
        } else {
            None
        }
    }

    /// `credential`, declared as `id`, with the values `copy` gives its copy
    /// keys; a key `copy` gives no value is left out.
    pub fn new(id: String, credential: Credential, copy: &BTreeMap<String, String>) -> Self {
        let oauth = credential.oauth_spec().map(|(provider, scopes)| OAuth {
            provider,
            scopes: scopes.to_vec(),
        });
        let google = match &oauth {
            Some(OAuth {
                provider: OAuthProvider::Google,
                scopes,
            }) => scopes.clone(),
            _ => Vec::new(),
        };
        Self {
            id,
            secret_id: None,
            title: credential.title,
            guide: credential.guide,
            copy: credential
                .copy
                .into_iter()
                .filter_map(|(key, label)| {
                    copy.get(&key).map(|value| CopyValue {
                        label,
                        value: value.clone(),
                    })
                })
                .collect(),
            hosts: credential.hosts,
            secrets: credential
                .secrets
                .into_iter()
                .map(|secret| AskedSecret {
                    name: secret.name,
                    label: secret.label,
                    masked: secret.masked,
                    pattern: secret.pattern,
                    set: false,
                })
                .collect(),
            google,
            oauth,
            saved: false,
        }
    }
}

/// A value the person enters at the provider, beside its label there.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyValue {
    pub label: String,
    pub value: String,
}

/// A secret a request asks for.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskedSecret {
    pub name: String,
    /// What the provider calls it; the name when empty.
    #[serde(default)]
    pub label: String,
    /// Whether the entry field hides the value while it is typed.
    pub masked: bool,
    /// A regular expression a value must match.
    #[serde(default)]
    pub pattern: Option<String>,
    pub set: bool,
}

/// Where paying a request goes next.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayResponse {
    /// Stripe Checkout, or none when an active subscription moved onto the
    /// plan in place.
    pub url: Option<String>,
}

/// One credential's values by secret name, at `PUT /requests/{code}/secrets`.
/// A secret already provisioned for these manifest destinations may be left out.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretValues {
    pub values: BTreeMap<String, String>,
}

/// Ask for a dedicated agent key at `POST /requests/login`.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentLoginRequest {
    pub client_name: String,
}

/// A sign-in request a device made, at `POST /requests/login`: RFC 8628's
/// device authorization response.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceAuthorization {
    /// What the device polls with. Never shown to the person.
    pub device_code: String,
    /// What the person enters at `verification_uri`, as `WDJB-MJHT`.
    pub user_code: String,
    pub verification_uri: String,
    /// The page that opens the request without typing its code.
    pub verification_uri_complete: String,
    /// Seconds the codes last.
    pub expires_in: i64,
    /// Seconds to wait between polls.
    pub interval: u64,
}

/// A device's poll, at `POST /requests/login/token`.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceTokenRequest {
    pub device_code: String,
}

/// The credential issued to the first poll after approval.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceToken {
    pub token: String,
    /// The account an agent key acts for. Personal sessions omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<PublicAccount>,
}

/// RFC 8628's error codes a poll answers, in [`Error::Api`]'s `code`.
///
/// [`Error::Api`]: crate::client::Error::Api
pub mod device {
    /// Not approved or declined yet.
    pub const AUTHORIZATION_PENDING: &str = "authorization_pending";
    /// Polled sooner than `interval` after the last poll.
    pub const SLOW_DOWN: &str = "slow_down";
    /// The person declined it.
    pub const ACCESS_DENIED: &str = "access_denied";
    /// Past its expiry, or its token already answered.
    pub const EXPIRED_TOKEN: &str = "expired_token";
}

/// A host-bound service review and its execution receipt.
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAction {
    pub service: String,
    pub title: String,
    pub body: String,
    pub tool: String,
    #[cfg_attr(feature = "utoipa", schema(value_type = Object))]
    pub input: serde_json::Value,
    pub digest: String,
    pub price_micros: Option<i64>,
    pub requested_by: String,
    pub approved_by: Option<String>,
    #[cfg_attr(feature = "utoipa", schema(value_type = Object))]
    pub result: Option<serde_json::Value>,
    /// Approving it deletes what it names permanently.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}
