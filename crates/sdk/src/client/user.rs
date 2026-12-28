//! `/user` — the account the token names.

use crate::{
    account::{org::PublicAccount, user::AuthMe},
    client::{Client, Error},
};
use reqwest::Method;

impl Client {
    /// The account the token names, with what funds it and what it has spent.
    pub async fn me(&self) -> Result<AuthMe, Error> {
        self.json(self.at(Method::GET, "/user")).await
    }

    /// The person `user` names, by handle or id.
    pub async fn user(&self, user: &str) -> Result<PublicAccount, Error> {
        self.json(self.at(Method::GET, &format!("/users/{user}")))
            .await
    }
}
