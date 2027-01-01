use crate::digest;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{fmt, fs, io, ops::Deref, path::Path, str::FromStr};
use url::Url;

/// A service logo's absolute HTTPS URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Logo(Url);

impl FromStr for Logo {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match Url::parse(value) {
            Ok(url) if url.scheme() == "https" && url.has_host() => Ok(Self(url)),
            _ => bail!(
                "logo must be an absolute HTTPS URL; a file goes beside crab.toml as logo.svg"
            ),
        }
    }
}

impl TryFrom<String> for Logo {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}

impl From<Logo> for String {
    fn from(logo: Logo) -> Self {
        logo.0.into()
    }
}

impl Deref for Logo {
    type Target = Url;

    fn deref(&self) -> &Url {
        &self.0
    }
}

impl fmt::Display for Logo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Where CrabTalk serves each logo an image carries, by its SHA-256 in
/// lowercase hex.
pub const SERVED: &str = "https://api.crabtalk.ai/meta/logos/";

/// The most bytes a logo an image carries holds.
pub const MAX_BYTES: usize = 256 << 10;

/// A logo's file, beside `crab.toml` or in an image's
/// [`berm_abi::LOGO_SECTION`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub kind: Kind,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Svg,
    Png,
    Webp,
    Jpeg,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Svg, Self::Png, Self::Webp, Self::Jpeg];

    /// The kind of picture `bytes` hold, by what they open with.
    fn of(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [0x89, b'P', b'N', b'G', ..] => Some(Self::Png),
            [0xff, 0xd8, 0xff, ..] => Some(Self::Jpeg),
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Some(Self::Webp),
            _ => {
                let text = str::from_utf8(bytes).ok()?;
                let text = text.trim_start_matches('\u{feff}').trim_start();
                (text.starts_with('<') && text.contains("<svg")).then_some(Self::Svg)
            }
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Jpeg => "jpg",
        }
    }

    /// Its media type.
    pub fn media(self) -> &'static str {
        match self {
            Self::Svg => "image/svg+xml",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
        }
    }
}

impl Picture {
    /// The `logo.svg`, `logo.png`, `logo.webp` or `logo.jpg` in `dir`. Refused
    /// when `dir` holds more than one.
    pub fn beside(dir: &Path) -> Result<Option<Self>> {
        let mut found: Option<(String, Self)> = None;
        for kind in Kind::ALL {
            let name = format!("logo.{}", kind.extension());
            let bytes = match fs::read(dir.join(&name)) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error).with_context(|| format!("cannot read {name}")),
            };
            if let Some((other, _)) = &found {
                bail!("{} holds {other} and {name}; keep one", dir.display());
            }
            let picture = Self::try_from(bytes).with_context(|| name.clone())?;
            ensure!(
                picture.kind == kind,
                "{name} holds a {}",
                picture.kind.media()
            );
            found = Some((name, picture));
        }
        Ok(found.map(|(_, picture)| picture))
    }

    /// The logo `image` carries.
    #[cfg(feature = "image")]
    pub fn from_image(image: &[u8]) -> Result<Option<Self>> {
        crate::Image(image)
            .section(berm_abi::LOGO_SECTION)?
            .map(|bytes| Self::try_from(bytes.to_vec()))
            .transpose()
    }

    /// Its SHA-256, in lowercase hex.
    pub fn sha256(&self) -> String {
        digest::hex(&self.bytes)
    }

    /// Its address once CrabTalk holds it.
    pub fn logo(&self) -> Result<Logo> {
        format!("{SERVED}{}", self.sha256()).parse()
    }
}

/// Refused past [`MAX_BYTES`], or when they are no picture of a [`Kind`].
impl TryFrom<Vec<u8>> for Picture {
    type Error = anyhow::Error;

    fn try_from(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BYTES,
            "a logo is {} bytes, past the {MAX_BYTES}-byte limit",
            bytes.len()
        );
        let kind = Kind::of(&bytes).context("a logo is an SVG, PNG, WebP or JPEG picture")?;
        Ok(Self { kind, bytes })
    }
}
