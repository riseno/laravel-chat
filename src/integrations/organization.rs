//! The `organization` feature: each laravel-organization `Organization` has threads of its own,
//! and message bodies, names and files are sealed with its key. Without the feature, everything
//! is organization `0`, bodies and names are sealed with `APP_KEY`, and files are stored as given.

/// Seals and opens message bodies and names: with the current organization's key under the
/// feature, with `APP_KEY` without it.
pub(crate) struct Sealer {
    #[cfg(feature = "organization")]
    encrypter: laravel::crypt::Encrypter,
}

#[cfg(feature = "organization")]
mod sealed {
    use laravel::storage::Bytes;
    use laravel_organization::{Organization, OrganizationStorage};

    use super::Sealer;

    /// The current organization's id. Chat runs in an organization, so none fails closed.
    pub(crate) fn organization() -> laravel::Result<i64> {
        Organization::current()
            .map(|organization| organization.id)
            .ok_or_else(|| laravel_organization::Error::NoCurrentOrganization.into())
    }

    /// What a hint names the organization by, so a client in several knows which to ask.
    pub(crate) fn hint_organization() -> Option<String> {
        Organization::current().map(|organization| organization.slug)
    }

    impl Sealer {
        pub(crate) async fn current() -> laravel::Result<Self> {
            Ok(Self {
                encrypter: laravel_organization::encrypter().await?,
            })
        }

        pub(crate) fn seal(&self, body: &str) -> laravel::Result<String> {
            Ok(self.encrypter.encrypt_string(body)?)
        }

        pub(crate) fn open(&self, sealed: &str) -> laravel::Result<String> {
            Ok(self.encrypter.decrypt_string(sealed)?)
        }
    }

    /// Writes a file under the organization's directory, sealed with its key.
    pub(crate) async fn put(
        disk: Option<&str>,
        path: &str,
        contents: Vec<u8>,
    ) -> laravel::Result<()> {
        storage(disk)?.encrypted().put(path, contents).await
    }

    pub(crate) async fn get(disk: Option<&str>, path: &str, _size: u64) -> laravel::Result<Bytes> {
        storage(disk)?.encrypted().get(path).await
    }

    pub(crate) async fn delete(disk: Option<&str>, path: &str) -> laravel::Result<()> {
        storage(disk)?.delete(path).await
    }

    fn storage(disk: Option<&str>) -> laravel::Result<OrganizationStorage> {
        let storage = laravel_organization::storage()?;
        Ok(disk.map_or_else(|| storage.clone(), |disk| storage.disk(disk)))
    }
}

#[cfg(not(feature = "organization"))]
mod sealed {
    use laravel::storage::{self, Bytes, Disk};

    use super::Sealer;

    pub(crate) fn organization() -> laravel::Result<i64> {
        Ok(0)
    }

    pub(crate) fn hint_organization() -> Option<String> {
        None
    }

    impl Sealer {
        pub(crate) async fn current() -> laravel::Result<Self> {
            Ok(Self {})
        }

        pub(crate) fn seal(&self, body: &str) -> laravel::Result<String> {
            laravel::crypt::encrypt_string(body)
        }

        pub(crate) fn open(&self, sealed: &str) -> laravel::Result<String> {
            laravel::crypt::decrypt_string(sealed)
        }
    }

    pub(crate) async fn put(
        disk: Option<&str>,
        path: &str,
        contents: Vec<u8>,
    ) -> laravel::Result<()> {
        storage(disk)?.put(path, contents).await
    }

    /// The disk's `get` stops at 8 MiB, and a photo or a voice note may be more.
    pub(crate) async fn get(disk: Option<&str>, path: &str, size: u64) -> laravel::Result<Bytes> {
        storage(disk)?.get_with_limit(path, size).await
    }

    pub(crate) async fn delete(disk: Option<&str>, path: &str) -> laravel::Result<()> {
        storage(disk)?.delete(path).await
    }

    fn storage(disk: Option<&str>) -> laravel::Result<Disk> {
        disk.map_or_else(storage::default_disk, storage::disk)
    }
}

pub(crate) use sealed::{delete, get, hint_organization, organization, put};
