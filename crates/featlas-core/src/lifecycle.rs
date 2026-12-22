//! Lifecycle (FE Atlas specification 0.3.0, FEA-LIFE-001): features, feature sets and training
//! sets may be `active`, `deprecated` (still usable, with a warning naming the replacement) or
//! `retired` (any reference is an error). A replacement must be another declared object of the
//! same kind. Lifecycle is metadata: it never changes identities.

use crate::diag::{Diagnostic, Stage};
use crate::model::{Lifecycle, LifecycleStatus, Project};
use crate::time::Instant;

const RULE: &str = "FEA-LIFE-001";

fn diag(code: &str, path: String, msg: String, id: &str) -> Diagnostic {
    Diagnostic::new(code, Stage::References, RULE, path, msg).related([id.to_string()])
}

/// `(kind label, id, lifecycle)` of every object that can carry one.
fn objects(p: &Project) -> Vec<(&'static str, String, String, Option<&Lifecycle>)> {
    let mut v = Vec::new();
    for (i, f) in p.features.iter().enumerate() {
        v.push((
            "feature",
            format!("/features/{i}"),
            f.id.clone(),
            f.lifecycle.as_ref(),
        ));
    }
    for (i, s) in p.feature_sets.iter().enumerate() {
        v.push((
            "feature set",
            format!("/feature_sets/{i}"),
            s.id.clone(),
            s.lifecycle.as_ref(),
        ));
    }
    for (i, t) in p.training_sets.iter().enumerate() {
        v.push((
            "training set",
            format!("/training_sets/{i}"),
            t.id.clone(),
            t.lifecycle.as_ref(),
        ));
    }
    v
}

fn lifecycle_of<'a>(p: &'a Project, kind: &str, id: &str) -> Option<&'a Lifecycle> {
    match kind {
        "feature" => p.feature(id).and_then(|f| f.lifecycle.as_ref()),
        "feature set" => p.feature_set(id).and_then(|s| s.lifecycle.as_ref()),
        _ => p.training_set(id).and_then(|t| t.lifecycle.as_ref()),
    }
}

/// A use of `kind` `id` at `path`: a warning if it is deprecated, an error if it is retired.
fn check_use(
    p: &Project,
    out: &mut Vec<Diagnostic>,
    kind: &str,
    id: &str,
    path: String,
    user: &str,
) {
    let Some(l) = lifecycle_of(p, kind, id) else {
        return;
    };
    let instead = l
        .replaced_by
        .as_ref()
        .map(|r| format!("; use {}@{} instead", r.id, r.version))
        .unwrap_or_default();
    let note = l
        .note
        .as_ref()
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    match l.status {
        LifecycleStatus::Active => {}
        LifecycleStatus::Deprecated => out.push(
            diag(
                "LIFECYCLE_DEPRECATED_IN_USE",
                path,
                format!("{user} uses deprecated {kind} {id}{instead}{note}"),
                id,
            )
            .warning(),
        ),
        LifecycleStatus::Retired => out.push(diag(
            "LIFECYCLE_RETIRED_IN_USE",
            path,
            format!("{user} uses retired {kind} {id}, which must not be used{instead}{note}"),
            id,
        )),
    }
}

pub fn lifecycle_diagnostics(p: &Project) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (kind, base, id, l) in objects(p) {
        let Some(l) = l else { continue };
        if let Some(r) = &l.replaced_by {
            let exists = match kind {
                "feature" => p.feature(&r.id).is_some_and(|f| f.version == r.version),
                "feature set" => p.feature_set(&r.id).is_some_and(|s| s.version == r.version),
                _ => p
                    .training_set(&r.id)
                    .is_some_and(|t| t.version == r.version),
            };
            if !exists || r.id == id {
                let why = if r.id == id {
                    "itself"
                } else {
                    "an undeclared object"
                };
                out.push(diag("LIFECYCLE_UNKNOWN_REPLACEMENT", format!("{base}/lifecycle/replaced_by"), format!("{kind} {id} is replaced by {}@{}, {why}; name another declared {kind} of that version", r.id, r.version), &id));
            }
        }
        if let Some(Err(m)) = l.since.as_deref().map(Instant::parse) {
            out.push(diag(
                "LIFECYCLE_TIME",
                format!("{base}/lifecycle/since"),
                m,
                &id,
            ));
        }
    }
    // Uses: feature dependencies, feature-set members, training-set features, published or
    // consumed feature sets.
    for (i, f) in p.features.iter().enumerate() {
        for (k, d) in f.dependencies.iter().enumerate() {
            check_use(
                p,
                &mut out,
                "feature",
                &d.feature,
                format!("/features/{i}/dependencies/{k}"),
                &format!("Feature {}", f.id),
            );
        }
    }
    for (i, s) in p.feature_sets.iter().enumerate() {
        for (k, m) in s.features.iter().enumerate() {
            check_use(
                p,
                &mut out,
                "feature",
                &m.id,
                format!("/feature_sets/{i}/features/{k}"),
                &format!("Feature set {}", s.id),
            );
        }
    }
    for (i, t) in p.training_sets.iter().enumerate() {
        for (k, f) in t.features.iter().enumerate() {
            check_use(
                p,
                &mut out,
                "feature",
                &f.feature,
                format!("/training_sets/{i}/features/{k}"),
                &format!("Training set {}", t.id),
            );
        }
    }
    for (i, c) in p.consumers.iter().enumerate() {
        check_use(
            p,
            &mut out,
            "feature set",
            &c.feature_set.feature_set,
            format!("/consumers/{i}/feature_set"),
            &format!("Consumer {}", c.id),
        );
    }
    for (i, d) in p.deployments.iter().enumerate() {
        for (k, t) in d.output_targets.iter().enumerate() {
            check_use(
                p,
                &mut out,
                "feature set",
                &t.feature_set,
                format!("/deployments/{i}/output_targets/{k}/feature_set"),
                &format!("Deployment {}", d.id),
            );
        }
    }
    out
}
