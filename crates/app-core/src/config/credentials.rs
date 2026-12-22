use super::*;

/// Errors deliberately omit backend details, which might contain sensitive data.
#[derive(Debug, Error)]
#[error("credential store operation failed")]
pub struct VaultError;
pub trait CredentialVault: Send + Sync {
    fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError>;
    fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError>;
    fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError>;
}
/// Platform credential store under a fixed service namespace.
pub struct OsCredentialVault;
impl OsCredentialVault {
    fn entry(reference: &CredentialReference) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(crate::APP_SLUG, &reference.0).map_err(|_| VaultError)
    }
}
impl CredentialVault for OsCredentialVault {
    fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError> {
        Self::entry(reference)?
            .set_password(secret)
            .map_err(|_| VaultError)
    }
    fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError> {
        match Self::entry(reference)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(VaultError),
        }
    }
    fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError> {
        match Self::entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(VaultError),
        }
    }
}
