//! Declarative manifest support (`schedx.yaml`).
//!
//! This module turns a yaml file into a validated, normalized,
//! env-expanded [`Manifest`] value. Reconciliation against the store
//! (`schedx up` / `schedx down`) happens in `ops::manifests`.

pub mod env;
pub mod parse;
pub mod plan;
pub mod state;

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::model::spec::JobSpec;

/// A validated, normalized, env-expanded manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// Resolved manifest name (explicit `name:` or derived from the directory).
    pub name: String,
    /// Absolute canonicalized path of the yaml file.
    pub path: PathBuf,
    /// Job name -> desired spec.
    pub jobs: BTreeMap<String, JobSpec>,
}
