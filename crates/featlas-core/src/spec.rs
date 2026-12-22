//! Specification versions.
//!
//! FE Atlas owns the specification from 0.3.0 on (`spec/fe-atlas-0.3.0/`). 0.3.0 is a strict
//! superset of the vendored Feature Engineering Specification 0.2.0: it only adds optional fields
//! (`build`, `persisted_join`, object `origin`s on sources, top-level `training_sets`).
//!
//! * Reading: both versions load. A 0.2.0 document is validated against the 0.2.0 schema and
//!   keeps `spec_version: 0.2.0` in the model, so its logical identities do not change.
//! * Upgrading: [`upgrade`] sets `spec_version` to 0.3.0; nothing else needs to change. `emit`
//!   then writes a 0.3.0 document (`fe-spec upgrade` does this for a file).
//! * The 0.3.0 additions are rejected in a document that declares 0.2.0 (its schema is closed).

use crate::model::Project;

pub const SPEC_0_2_0: &str = "0.2.0";
pub const SPEC_0_3_0: &str = "0.3.0";
/// The version this build writes and documents.
pub const CURRENT: &str = SPEC_0_3_0;
/// Versions this build reads.
pub const SUPPORTED: &[&str] = &[SPEC_0_2_0, SPEC_0_3_0];

/// Upgrade a model to the current version. Returns true when the version changed.
pub fn upgrade(project: &mut Project) -> bool {
    if project.spec_version == CURRENT {
        return false;
    }
    project.spec_version = CURRENT.to_string();
    true
}
