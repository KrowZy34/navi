use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum MemoryError {
    #[error("Database migration error: {0}")]
    MigrationError(String),

    #[error("Database storage error: {0}")]
    StorageError(String),

    #[error("Vault filesystem error: {0}")]
    VaultError(String),
}
