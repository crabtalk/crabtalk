//! A host's services, at `/services/{owner}/{name}`: on a local node, under
//! [`LOCAL`](crate::client::LOCAL).

use crate::{
    client::{Client, Error},
    services::{
        domain::{AddDomain, Domain},
        service::{
            Billing, Costed, DeployRequest, DeployResult, DeploySetRequest, Deployment,
            DeploymentStatus, ExportRequest, Image, ImageSummary, MeteredDay, Owned, Recovery,
            RecoveryState, RestoreRequest, Secret, SetSecret, Terms, ToolCosted, UpgradePolicy,
            Upload, UploadRequest,
        },
    },
};
use berm_api::{
    Deployed, Listing, Logged, Meter, Output, Runtime, Service, Setting,
    host::{self, CallInput, Caller, CronJob, Crons, Live, ToolUpdate, Wakes},
};
use reqwest::{Body, Method, RequestBuilder};
use serde::Serialize;
use std::{collections::BTreeMap, time::Duration};

const EXPORTS: &str = "/exports";
const RESTORES: &str = "/restores";
const POLL: Duration = Duration::from_secs(1);

impl Client {
    /// Stream the service's seed-compatible SQLite data export, as it is now or, from
    /// Cloud's backups, as it was `at` milliseconds since the Unix epoch.
    pub async fn export(&self, name: &str, at: Option<i64>) -> Result<reqwest::Response, Error> {
        if self.owner.is_none() {
            if at.is_some() {
                return Err(Error::Host("a local node keeps no backups"));
            }
            let path = format!("{}{}", self.path_of(name), host::EXPORT);
            return self.stream(self.at(Method::GET, &path)).await;
        }
        let export = self.recover(name, EXPORTS, &ExportRequest { at }).await?;
        let url = export
            .url
            .ok_or_else(|| Error::Decode("the export has no url".to_owned()))?;
        self.stream(self.http.get(url)).await
    }

    /// Return the service's storage to what it was `at` milliseconds since the Unix epoch.
    pub async fn restore(&self, name: &str, at: i64) -> Result<Recovery, Error> {
        if self.owner.is_none() {
            return Err(Error::Host("a local node keeps no backups"));
        }
        self.recover(name, RESTORES, &RestoreRequest { at }).await
    }

    async fn recover(
        &self,
        name: &str,
        kind: &str,
        request: &impl Serialize,
    ) -> Result<Recovery, Error> {
        let path = format!("{}{kind}", self.path_of(name));
        let mut recovery: Recovery = self
            .json(self.at(Method::POST, &path).json(request))
            .await?;
        while recovery.state == RecoveryState::Working {
            tokio::time::sleep(POLL).await;
            recovery = self
                .json(self.at(Method::GET, &format!("{path}/{}", recovery.id)))
                .await?;
        }
        match recovery.state {
            RecoveryState::Failed => Err(Error::Api {
                status: 409,
                code: None,
                message: recovery.error.unwrap_or_default(),
                reset_at: None,
                explain: recovery.explain,
                request: None,
            }),
            _ => Ok(recovery),
        }
    }

    /// The services of `account`, a person or an org by handle or id, that the
    /// caller may see; the client's own account's when it is `None`.
    pub async fn list(&self, account: Option<&str>) -> Result<Vec<Owned>, Error> {
        let own = self.addressed();
        let account = account.unwrap_or_else(|| own.name());
        self.json(self.at(Method::GET, &format!("/services/{account}")))
            .await
    }

    /// `name` as anyone it is visible to sees it: its IDL, what it served,
    /// its project and the registry reference it runs.
    pub async fn listing(&self, name: &str) -> Result<Listing, Error> {
        self.json(self.at(Method::GET, &self.path_of(name))).await
    }

    pub async fn published_image(&self, name: &str, version: Option<&str>) -> Result<Image, Error> {
        self.json(
            self.at(Method::GET, &format!("/images/{name}"))
                .query(&[("version", version)]),
        )
        .await
    }

    pub async fn image_versions(&self, name: &str) -> Result<Vec<ImageSummary>, Error> {
        self.json(self.at(Method::GET, &format!("/images/{name}/versions")))
            .await
    }

    pub async fn download_image(
        &self,
        name: &str,
        version: Option<&str>,
    ) -> Result<Vec<u8>, Error> {
        self.bytes(
            self.at(Method::GET, &format!("/images/{name}/download"))
                .query(&[("version", version)]),
        )
        .await
    }

    pub async fn publish_image(&self, name: &str, digest: &str) -> Result<(), Error> {
        self.ok(self
            .at(Method::PUT, &format!("/images/{name}"))
            .json(&serde_json::json!({"digest":digest})))
            .await?;
        Ok(())
    }

    pub async fn upgrade_policy(&self, name: &str) -> Result<UpgradePolicy, Error> {
        let path = format!("{}/upgrades", self.service(name)?);
        self.json(self.at(Method::GET, &path)).await
    }

    pub async fn set_upgrade_policy(&self, name: &str, enabled: bool) -> Result<(), Error> {
        let path = format!("{}/upgrades", self.service(name)?);
        self.ok(self
            .at(Method::PUT, &path)
            .json(&serde_json::json!({"enabled": enabled})))
            .await?;
        Ok(())
    }

    pub async fn inspect(&self, name: &str) -> Result<Service, Error> {
        let path = format!("{}/idl", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// How `name` runs: what its IDL leaves out, for its owners.
    pub async fn runtime(&self, name: &str) -> Result<Runtime, Error> {
        let path = format!("{}/runtime", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// Deploy as `name` what `deploy` names.
    pub async fn deploy(&self, name: &str, deploy: &DeployRequest) -> Result<Deployed, Error> {
        let request = self.at(Method::PUT, &self.path_of(name)).json(deploy);
        self.json(request).await
    }

    /// Deploy the services `set` names together: every one is checked before
    /// any switches, and one refused refuses the set.
    pub async fn deploy_set(
        &self,
        set: &DeploySetRequest,
    ) -> Result<BTreeMap<String, DeployResult>, Error> {
        let path = match &self.owner {
            Some(owner) => format!("/services/{}", owner.name()),
            None => format!("{}/deploys", self.addressed().services()),
        };
        self.json(self.at(Method::POST, &path).json(set)).await
    }

    /// `name`'s last 100 deploys on Cloud, newest first, refused and failed
    /// ones included.
    pub async fn deploys(&self, name: &str) -> Result<Vec<Deployment>, Error> {
        let path = format!("{}/deploys", self.service(name)?);
        self.json(self.at(Method::GET, &path)).await
    }

    /// Pending approvals and recorded attempts, including a service not yet deployed.
    pub async fn deployment_status(&self, name: &str) -> Result<DeploymentStatus, Error> {
        self.account()?;
        let path = format!("{}/deploys/status", self.service(name)?);
        self.json(self.at(Method::GET, &path)).await
    }

    /// Where to upload `seed` for a deploy of `name` on Cloud to name.
    pub async fn seed(&self, name: &str, seed: &UploadRequest) -> Result<Upload, Error> {
        self.account()?;
        let path = format!("{}/seed", self.path_of(name));
        self.json(self.at(Method::POST, &path).json(seed)).await
    }

    /// Where to upload `image` for a deploy of `name` to name.
    pub async fn image(&self, name: &str, image: &UploadRequest) -> Result<Upload, Error> {
        let path = format!("{}/image", self.path_of(name));
        self.json(self.at(Method::POST, &path).json(image)).await
    }

    /// Upload the `size` bytes of `body` to `url`, an upload [`Client::seed`]
    /// or [`Client::image`] answered.
    pub async fn upload(&self, url: &str, body: impl Into<Body>, size: u64) -> Result<(), Error> {
        let request = self
            .http
            .put(url)
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(body);
        self.ok(request).await.map(drop)
    }

    /// Call `tool` of `service`, as `caller` on a local node, which takes it
    /// unverified.
    pub async fn call(
        &self,
        service: &str,
        tool: &str,
        arguments: Vec<u8>,
        caller: Option<&Caller>,
    ) -> Result<(Output, Option<Meter>), Error> {
        if self.owner.is_none() && service.contains('/') {
            return Err(Error::Host(
                "the local node has no accounts: call its services by name alone",
            ));
        }
        let path = format!("{}/tools/{tool}", self.path_of(service));
        let request = self.as_caller(self.at(Method::POST, &path).body(arguments), caller)?;
        self.answered(request).await
    }

    /// What a call of each of `name`'s public tools is held to and costs.
    pub async fn terms(&self, name: &str) -> Result<Terms, Error> {
        let path = format!("{}/terms", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// What each of `name`'s tools used over the last 30 days, by tool, for
    /// its owners. A tool not called is left out.
    pub async fn tools(&self, name: &str) -> Result<BTreeMap<String, ToolCosted>, Error> {
        let path = format!("{}/calls/tools", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// `name`'s meters over the last 30 days, a day each.
    pub async fn meters(&self, name: &str) -> Result<Vec<MeteredDay>, Error> {
        let path = format!("{}/meters", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// `name`'s cron tools, for its owners.
    pub async fn crons(&self, name: &str) -> Result<Crons, Error> {
        let path = format!("{}/crons", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// Run `name`'s cron tool `tool` now, for its owners, and answer it once
    /// the run ended.
    pub async fn run_cron(&self, name: &str, tool: &str) -> Result<CronJob, Error> {
        let path = format!("{}/crons/{tool}/runs", self.path_of(name));
        self.json(self.at(Method::POST, &path)).await
    }

    /// The wakes armed to call `name`'s tools that have not run, for its owners.
    pub async fn wakes(&self, name: &str) -> Result<Wakes, Error> {
        let path = format!("{}/wakes", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// Each var of `name`'s `[vars]`, with the value it holds, for its owners.
    pub async fn vars(&self, name: &str) -> Result<Vec<Setting>, Error> {
        let path = format!("{}/vars", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// When `name`'s deprecated tool `tool` stops being served, in epoch
    /// seconds; `None` clears it.
    pub async fn sunset(&self, name: &str, tool: &str, sunset: Option<i64>) -> Result<(), Error> {
        let path = format!("{}/tools/{tool}", self.path_of(name));
        let body = ToolUpdate { sunset };
        self.ok(self.at(Method::PATCH, &path).json(&body)).await?;
        Ok(())
    }

    /// `name`'s calls over the last 7 days, newest first, at most `limit`,
    /// only those of `tool` or ended as `outcome` when given. Cloud only.
    pub async fn calls(
        &self,
        name: &str,
        tool: Option<&str>,
        outcome: Option<&str>,
        limit: u32,
    ) -> Result<Vec<Costed>, Error> {
        let path = format!("{}/calls", self.service(name)?);
        let mut req = self.at(Method::GET, &path).query(&[("limit", limit)]);
        if let Some(tool) = tool {
            req = req.query(&[("tool", tool)]);
        }
        if let Some(outcome) = outcome {
            req = req.query(&[("outcome", outcome)]);
        }
        self.json(req).await
    }

    /// What `name`'s call `id` ran with. Only a call that failed keeps it.
    pub async fn call_input(&self, name: &str, id: u64) -> Result<CallInput, Error> {
        let path = format!("{}/calls/{id}/input", self.path_of(name));
        self.json(self.at(Method::GET, &path)).await
    }

    /// `name`'s call `id`'s tape, as berm encodes one. Only a call that failed
    /// keeps it.
    pub async fn call_tape(&self, name: &str, id: u64) -> Result<Vec<u8>, Error> {
        let path = format!("{}/calls/{id}/tape", self.path_of(name));
        self.bytes(self.at(Method::GET, &path)).await
    }

    /// The image `name`'s call `id` ran. Only a call that failed names one.
    pub async fn call_image(&self, name: &str, id: u64) -> Result<Vec<u8>, Error> {
        let path = format!("{}/calls/{id}/image", self.path_of(name));
        self.bytes(self.at(Method::GET, &path)).await
    }

    /// What `name` used in UTC month `month`, `YYYY-MM`, or this one, and what
    /// it cost. Cloud only.
    pub async fn billing(&self, name: &str, month: Option<&str>) -> Result<Billing, Error> {
        let path = format!("{}/billing", self.service(name)?);
        let mut req = self.at(Method::GET, &path);
        if let Some(month) = month {
            req = req.query(&[("month", month)]);
        }
        self.json(req).await
    }

    /// What `name` is using now, read from the node running it. Cloud only.
    pub async fn live(&self, name: &str) -> Result<Live, Error> {
        let path = format!("{}/usage", self.service(name)?);
        self.json(self.at(Method::GET, &path)).await
    }

    /// `name`'s secrets, by name.
    pub async fn secrets(&self, name: &str) -> Result<Vec<Secret>, Error> {
        let path = self.secrets_path(name);
        self.json(self.at(Method::GET, &path)).await
    }

    /// Provision a manifest-declared secret value.
    pub async fn put_secret(&self, name: &str, secret: &str, value: &str) -> Result<(), Error> {
        let path = format!("{}/{secret}", self.secrets_path(name));
        self.ok(self.at(Method::PUT, &path).json(&SetSecret {
            value: value.to_owned(),
        }))
        .await?;
        Ok(())
    }

    /// Revoke `name`'s secret `secret`.
    pub async fn delete_secret(&self, name: &str, secret: &str) -> Result<(), Error> {
        let path = format!("{}/{secret}", self.secrets_path(name));
        self.ok(self.at(Method::DELETE, &path)).await?;
        Ok(())
    }

    /// `name`'s custom domains. Cloud only.
    pub async fn domains(&self, name: &str) -> Result<Vec<Domain>, Error> {
        let path = format!("{}/domains", self.service(name)?);
        self.json(self.at(Method::GET, &path)).await
    }

    /// Serve `name`'s MCP server at `host` too, once its records are set. Cloud
    /// only.
    pub async fn add_domain(&self, name: &str, host: &str) -> Result<Domain, Error> {
        let path = format!("{}/domains", self.service(name)?);
        self.json(self.at(Method::POST, &path).json(&AddDomain {
            host: host.to_owned(),
        }))
        .await
    }

    /// Stop serving `name` at `host`. Cloud only.
    pub async fn remove_domain(&self, name: &str, host: &str) -> Result<(), Error> {
        let path = format!("{}/domains/{host}", self.service(name)?);
        self.ok(self.at(Method::DELETE, &path)).await?;
        Ok(())
    }

    /// Serve `name` again, stopped or deployed stopped.
    pub async fn start(&self, name: &str) -> Result<(), Error> {
        let path = format!("{}/start", self.path_of(name));
        self.ok(self.at(Method::POST, &path)).await?;
        Ok(())
    }

    /// Stop serving `name`, keeping what it committed.
    pub async fn stop(&self, name: &str) -> Result<(), Error> {
        let path = format!("{}/stop", self.path_of(name));
        self.ok(self.at(Method::POST, &path)).await?;
        Ok(())
    }

    pub async fn undeploy(&self, name: &str) -> Result<(), Error> {
        self.ok(self.at(Method::DELETE, &self.path_of(name)))
            .await?;
        Ok(())
    }

    /// `name`'s logs after `after`, oldest first, at most `limit`.
    pub async fn logs(&self, name: &str, after: u64, limit: u64) -> Result<Vec<Logged>, Error> {
        let path = format!("{}/logs", self.path_of(name));
        let request = self
            .at(Method::GET, &path)
            .query(&[("after", after), ("limit", limit)]);
        self.json(request).await
    }

    fn secrets_path(&self, name: &str) -> String {
        format!("{}/secrets", self.path_of(name))
    }

    /// `name`'s path, for a route only Cloud serves.
    fn service(&self, name: &str) -> Result<String, Error> {
        self.account()?;
        Ok(self.path_of(name))
    }

    /// The path of `name`: `owner/name` names another account's service, and
    /// a bare name the context's own.
    pub(super) fn path_of(&self, name: &str) -> String {
        match name.contains('/') {
            true => format!("/services/{name}"),
            false => format!("/services/{}/{name}", self.addressed().name()),
        }
    }

    pub(crate) fn as_caller(
        &self,
        request: RequestBuilder,
        caller: Option<&Caller>,
    ) -> Result<RequestBuilder, Error> {
        let Some(caller) = caller else {
            return Ok(request);
        };
        if self.owner.is_some() {
            return Err(Error::Host(
                "Cloud calls as the token; a caller is for the local node",
            ));
        }
        let caller = serde_json::to_string(caller).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(request.header(host::CALLER, caller))
    }

    /// A tool's answer and the meter its headers carry.
    async fn answered(&self, request: RequestBuilder) -> Result<(Output, Option<Meter>), Error> {
        let response = self.send(request).await?;
        let status = response.status();
        let meter = response
            .headers()
            .get(host::METER)
            .and_then(|value| serde_json::from_slice(value.as_bytes()).ok());
        let body = response.text().await?;
        if !status.is_success() {
            return Err(Error::refusal(status, body));
        }
        let output = serde_json::from_str(&body).map_err(|e| Error::Decode(e.to_string()))?;
        Ok((output, meter))
    }
}
