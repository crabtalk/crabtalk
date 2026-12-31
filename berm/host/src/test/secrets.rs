use crate::{
    env::{Holder, Secrets},
    test::Granted,
};
use anyhow::Result;
use berm_abi::secrets;

impl Secrets for Granted {
    async fn grant(&self, service: &str, secret: &str, host: &str) -> Result<Option<String>> {
        Ok(self
            .values
            .lock()
            .get(&(service.to_owned(), secret.to_owned(), host.to_owned()))
            .cloned())
    }

    async fn holder(&self, service: &str, id: &str, host: &str) -> Result<Option<Holder>> {
        Ok(self
            .holders
            .lock()
            .get(&(service.into(), id.into(), host.into()))
            .cloned())
    }

    async fn put(&self, service: &str, _: &str, value: &str, hosts: &[String]) -> Result<String> {
        let id = format!("{}{}", secrets::PREFIX, uuid::Uuid::new_v4().simple());
        for host in hosts {
            let grant = (service.to_owned(), id.clone(), host.clone());
            self.values.lock().insert(grant.clone(), value.to_owned());
            self.holders.lock().insert(grant, Holder::Service);
        }
        Ok(id)
    }

    async fn remove(&self, service: &str, id: &str) -> Result<bool> {
        let mut holders = self.holders.lock();
        let held = holders.len();
        holders.retain(|(on, secret, _), holder| {
            on != service || secret != id || *holder != Holder::Service
        });
        let removed = holders.len() != held;
        if removed {
            self.values
                .lock()
                .retain(|(on, secret, _), _| on != service || secret != id);
        }
        Ok(removed)
    }

    async fn names(&self, service: &str) -> Result<Vec<String>> {
        Ok(self
            .values
            .lock()
            .keys()
            .filter(|(granted, _, _)| granted == service)
            .map(|(_, secret, _)| secret.clone())
            .collect())
    }
}
