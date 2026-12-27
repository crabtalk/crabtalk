use anyhow::{Context, Result, bail};
use berm_api::digest;
use berm_build::{
    Builder,
    fixture::{self, COMPAT, Compat},
};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
};

const PACKAGES: &[&str] = &[
    "berm-fixture",
    "berm-bare",
    "berm-broken",
    "berm-feed",
    "berm-account",
    "berm-billing",
    "berm-keeper",
    "berm-site",
    "berm-openapi",
    "berm-linked-services",
    "berm-socket",
];

fn main() -> Result<()> {
    let output =
        env::var_os("NEXTEST_ENV").context("run this example as a nextest setup script")?;
    let mut output = BufWriter::new(OpenOptions::new().append(true).open(output)?);
    let builder = Builder::new(&env::current_dir()?)?;
    // Separate builds preserve each service's dependency features.
    for package in PACKAGES {
        let image = builder
            .build(Some(package))
            .with_context(|| format!("preparing {package}"))?;
        writeln!(output, "{}={}", fixture::variable(package), image.display())?;
    }
    output.flush()?;
    for pair in COMPAT {
        for (_, sha256) in pair.images() {
            if !Compat::path(sha256).exists()
                && let Err(error) = fetch(sha256)
            {
                eprintln!("{error:#}");
            }
        }
    }
    Ok(())
}

/// Download the saved image whose SHA-256 hex is `sha256` from the `compat`
/// release into the checkout, keeping it only when its bytes hash to it. A
/// failure leaves it missing, and the test that reads it names the URL.
fn fetch(sha256: &str) -> Result<()> {
    let url = Compat::url(sha256);
    let image = reqwest::blocking::get(&url)
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.bytes())
        .with_context(|| format!("fetching {url}"))?;
    if digest::hex(&image) != sha256 {
        bail!("{url} doesn't hash to its name");
    }
    let path = Compat::path(sha256);
    fs::create_dir_all(path.parent().context("a saved image's directory")?)?;
    fs::write(&path, &image).with_context(|| format!("writing {}", path.display()))
}
