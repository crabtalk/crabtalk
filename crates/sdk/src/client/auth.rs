use crate::{
    account::{
        auth::{BrowserLink, Status},
        request::DeviceToken,
    },
    client::{Client, Error},
};
use reqwest::Method;
use serde_json::json;

impl Client {
    pub async fn auth_status(&self) -> Result<Status, Error> {
        self.json(self.at(Method::GET, "/auth/status")).await
    }

    pub async fn email_code(&self, email: &str, handle: Option<&str>) -> Result<(), Error> {
        let req = self
            .at(Method::POST, "/auth/email")
            .json(&json!({"email": email, "handle": handle}));
        self.ok(req).await.map(drop)
    }

    pub async fn redeem_code(
        &self,
        email: &str,
        code: &str,
        key: &str,
    ) -> Result<DeviceToken, Error> {
        let body = json!({"email": email, "code": code, "key": key});
        self.json(self.at(Method::POST, "/auth/email/key").json(&body))
            .await
    }

    pub async fn browser_link(&self) -> Result<BrowserLink, Error> {
        self.json(self.at(Method::POST, "/auth/email/link")).await
    }
}
