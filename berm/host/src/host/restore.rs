use crate::{
    Denied, deny,
    env::Env,
    host::{self, Deploying, Host},
    state::service,
};
use axum::http::StatusCode;
use berm::database::Databases;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{task, time};

const SETTLE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

pub struct Restoring<'a, E: Env> {
    host: &'a Host<E>,
    service: String,
    size: u64,
    paused: Option<bool>,
    _deploying: Deploying<'a>,
}

impl<E: Env> Host<E> {
    pub async fn restorable(&self, service: &str) -> Result<String, Denied> {
        let (scope, name) = host::split(service);
        let row = service::row(&self.store, scope, name)
            .await?
            .ok_or_else(|| {
                deny(StatusCode::NOT_FOUND, "no such service").explained(Denied::DATA_UNAVAILABLE)
            })?;
        if !self.databases.path(service).exists() {
            return Err(deny(
                StatusCode::CONFLICT,
                format!("{name} keeps no database, so there is nothing to restore"),
            )
            .explained(Denied::NO_DATABASE));
        }
        Ok(row.storage_id)
    }

    pub fn staged(&self, service: &str) -> PathBuf {
        self.databases.path(&staged(service))
    }

    pub async fn restoring(
        &self,
        service: &str,
        storage_id: &str,
    ) -> Result<Restoring<'_, E>, Denied> {
        let deploying = self.deploying.hold(service).await;
        if self.restorable(service).await? != storage_id {
            return Err(
                deny(StatusCode::NOT_FOUND, "the service was deployed again")
                    .explained(Denied::DATA_UNAVAILABLE),
            );
        }
        let (scope, name) = host::split(service);
        let size = service::row(&self.store, scope, name)
            .await?
            .map_or(berm_api::host::DATABASE_SIZE, |row| row.size);
        Ok(Restoring {
            host: self,
            service: service.to_owned(),
            size,
            paused: None,
            _deploying: deploying,
        })
    }
}

impl<E: Env> Restoring<'_, E> {
    pub async fn fit(&self) -> Result<Vec<String>, Denied> {
        let Some(current) = self.host.current(&self.service).await? else {
            return Err(deny(
                StatusCode::CONFLICT,
                "this host cannot read the service's image; deploy it again first",
            ));
        };
        let databases = Databases::new(self.host.databases.root().to_owned());
        let name = staged(&self.service);
        let database = databases.get(&name).map_err(internal)?;
        database.limit(self.size).await.map_err(|error| {
            deny(StatusCode::UNPROCESSABLE_ENTITY, format!("{error:#}"))
                .explained(Denied::SEED_SIZE)
        })?;
        let migrations = database
            .migrate(current.manifest.migrations())
            .await
            .map_err(|error| {
                deny(StatusCode::CONFLICT, format!("{error:#}")).explained(Denied::OTHER_SCHEMA)
            })?;
        drop(database);
        task::spawn_blocking(move || databases.close(&name))
            .await
            .map_err(anyhow::Error::from)?
            .map_err(internal)?;
        Ok(migrations)
    }

    pub async fn pause(&mut self) -> Result<(), Denied> {
        self.paused = Some(self.host.stopped(&self.service));
        self.host.stops.mark(&self.service, true);
        self.host.databases.suspend(&self.service);
        let deadline = Instant::now() + self.host.deadline + SETTLE;
        loop {
            let (databases, service) = (self.host.databases.clone(), self.service.clone());
            match task::spawn_blocking(move || databases.close(&service))
                .await
                .map_err(anyhow::Error::from)?
            {
                Ok(()) => return Ok(()),
                Err(_) if Instant::now() < deadline => time::sleep(POLL).await,
                Err(error) => {
                    return Err(deny(StatusCode::CONFLICT, format!("{error:#}; try again")));
                }
            }
        }
    }

    pub async fn finish(self) {
        let (host, service) = (self.host, self.service.clone());
        let (scope, name) = host::split(&service);
        if let Err(error) = service::advance(&host.store, scope, name).await {
            tracing::error!(service, %error, "counting the restore as a commit failed");
        }
        drop(self);
        if let Err(error) = host.commits.watches.deployed(&service).await {
            tracing::error!(service, %error, "counting the restore for its watched data failed");
        }
        if let Err(error) = host.sample(&service).await {
            tracing::warn!(service, "sampling usage failed: {error:#}");
        }
    }
}

impl<E: Env> Drop for Restoring<'_, E> {
    fn drop(&mut self) {
        let Some(stopped) = self.paused else {
            return;
        };
        let databases = &self.host.databases;
        databases.resume(&self.service);
        if let Err(error) = databases.get_with_limit(&self.service, Some(self.size)) {
            tracing::error!(
                service = self.service,
                "opening its database failed: {error:#}"
            );
        }
        self.host.stops.mark(&self.service, stopped);
        self.host.waking.notify_one();
    }
}

pub fn discard(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if let Err(error) = std::fs::remove_file(&file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), %error, "a staged restore stays");
        }
    }
}

fn staged(service: &str) -> String {
    format!("{service}.restore")
}

fn internal(error: anyhow::Error) -> Denied {
    deny(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
}
