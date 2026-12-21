pub mod event;
pub mod incident;
pub mod store;
pub mod system;
#[cfg(windows)]
pub mod windows_source;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
