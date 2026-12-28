//! Soplón: takes photos of the parts of Windows that installers touch
//! (registry, program folders, services, startup entries, scheduled tasks,
//! firewall rules) and tells you what changed between two of them.

#[cfg(windows)]
pub mod collect;
pub mod diff;
pub mod filter;
pub mod html;
pub mod model;
#[cfg(windows)]
mod pool;
pub mod report;
pub mod store;
pub mod undo;

pub use model::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0} no es una foto de Soplón")]
    NotSnapshot(String),
    #[error("{0} es de una versión de prueba anterior de Soplón; toma la foto de nuevo")]
    OldFormat(String),
    #[error("{0} es de una versión de Soplón más nueva; actualiza Soplón para abrirla")]
    NewerFormat(String),
    #[error("la foto {0} está dañada: {1}")]
    Corrupt(String, String),
}
