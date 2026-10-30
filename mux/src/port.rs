//! The port through which the core keeps views.

use std::future::Future;

use crate::view::{Name, View};

/// A view could not be loaded or saved; the text says why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Failed(pub String);

/// What a load found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// The view last saved.
    Found(View),
    /// No view this build can read was saved under that name.
    Empty,
}

/// Where views are kept.
pub trait Views: Send + Sync + 'static {
    /// The view last saved under `name`.
    fn load(&self, name: &Name) -> impl Future<Output = Result<Kept, Failed>> + Send;

    /// Keeps `view` under `name`.
    fn save(&self, name: &Name, view: &View) -> impl Future<Output = Result<(), Failed>> + Send;
}
