//! `/requests` — asking a person to pay, to set a secret or to approve a
//! deploy, by a code.

use crate::{
    account::{
        key::Scope,
        request::{
            AgentLoginRequest, CreateRequest, DeviceAuthorization, DeviceToken, DeviceTokenRequest,
            Purchase, Request,
        },
        secret::Setup,
    },
    client::{Client, Error},
    error::RequestLink,
    services::service::DeployRequest,
};
use reqwest::Method;
use std::collections::BTreeMap;

impl Client {
    /// Create a request from a service's declared review builder.
    pub async fn ask_service(
        &self,
        service: &str,
        tool: &str,
        input: &serde_json::Value,
    ) -> Result<RequestLink, Error> {
        let path = format!("{}/request/{tool}", self.path_of(service));
        self.json(self.at(Method::POST, &path).json(input)).await
    }

    /// Ask a person to pay for `purchase`, of `plan` when it is one, for the
    /// account the client acts for.
    pub async fn ask_payment(
        &self,
        purchase: Purchase,
        plan: Option<&str>,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask(&CreateRequest::Payment {
            account: self.account()?.name().to_owned(),
            purchase,
            plan: plan.map(str::to_owned),
            context: context.to_owned(),
        })
        .await
    }

    /// Ask a person to set the unset secrets of `service`, `owner/name` or one of
    /// the account's own by name alone, or its credential `credential`, with `copy` the values its
    /// credentials have them enter at the provider.
    pub async fn ask_secrets(
        &self,
        service: &str,
        credential: Option<&str>,
        copy: BTreeMap<String, String>,
        context: &str,
    ) -> Result<Request, Error> {
        let own = self.account()?.name();
        let (account, service) = service.split_once('/').unwrap_or((own, service));
        self.ask(&CreateRequest::Secret {
            account: account.to_owned(),
            service: service.to_owned(),
            credential: credential.map(str::to_owned),
            resource: None,
            copy,
            context: context.to_owned(),
        })
        .await
    }
    pub async fn ask_secret_resource(
        &self,
        service: &str,
        resource: Setup,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask(&CreateRequest::Secret {
            account: self.account()?.name().to_owned(),
            service: service.into(),
            credential: None,
            resource: Some(resource),
            copy: BTreeMap::new(),
            context: context.into(),
        })
        .await
    }

    /// Ask a person to approve deploying the account's `services` together,
    /// by name.
    pub async fn ask_deploy(
        &self,
        services: BTreeMap<String, DeployRequest>,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask_deploy_with_copy(services, BTreeMap::new(), context)
            .await
    }

    pub async fn ask_deploy_with_copy(
        &self,
        services: BTreeMap<String, DeployRequest>,
        copy: BTreeMap<String, BTreeMap<String, String>>,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask_deploy_for(self.account()?.name(), services, copy, context)
            .await
    }

    pub async fn ask_deploy_for(
        &self,
        account: &str,
        services: BTreeMap<String, DeployRequest>,
        copy: BTreeMap<String, BTreeMap<String, String>>,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask(&CreateRequest::Deploy {
            account: account.to_owned(),
            services,
            copy,
            context: context.to_owned(),
        })
        .await
    }

    /// Ask an owner of the key's account to let this client's key call
    /// `services`, each as `owner/name`, or spend `budget` USD micros a UTC
    /// day.
    pub async fn ask_grant(
        &self,
        scope: Vec<Scope>,
        services: Vec<String>,
        budget: Option<i64>,
        context: &str,
    ) -> Result<Request, Error> {
        self.ask(&CreateRequest::Grant {
            scope,
            services,
            budget,
            context: context.to_owned(),
        })
        .await
    }

    async fn ask(&self, body: &CreateRequest) -> Result<Request, Error> {
        self.json(self.at(Method::POST, "/requests").json(body))
            .await
    }

    /// End request `code` now, as if its time had run out. For the account it
    /// is for or an owner of it.
    pub async fn expire_request(&self, code: &str) -> Result<Request, Error> {
        self.json(self.at(Method::POST, &format!("/requests/{code}/expire")))
            .await
    }

    /// Ask a person to sign this computer in with a key named `client_name`.
    /// Takes no token.
    pub async fn ask_login(&self, client_name: &str) -> Result<DeviceAuthorization, Error> {
        let body = AgentLoginRequest {
            client_name: client_name.to_owned(),
        };
        self.json(self.at(Method::POST, "/requests/login").json(&body))
            .await
    }

    /// The credential the sign-in `device_code` opened, once a person approved
    /// it; refused with a [`device`](crate::account::request::device) code
    /// until then. Takes no token.
    pub async fn login_token(&self, device_code: &str) -> Result<DeviceToken, Error> {
        let body = DeviceTokenRequest {
            device_code: device_code.to_owned(),
        };
        self.json(self.at(Method::POST, "/requests/login/token").json(&body))
            .await
    }

    /// The request `code` names, once its status changes while pending or
    /// `wait` seconds pass, at most 60; at once with `wait` 0. Service requests
    /// require access to their requesting account.
    pub async fn request(&self, code: &str, wait: u64) -> Result<Request, Error> {
        let req = self
            .at(Method::GET, &format!("/requests/{code}"))
            .query(&[("wait", wait)]);
        self.json(req).await
    }
}
