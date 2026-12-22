//! The vendored 0.2.0 bundle stays byte-for-byte as shipped, and the FE Atlas 0.3.0 text is
//! self-contained: it carries every 0.2.0 rule and every FEA-* rule the code reports, and its
//! links resolve.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn the_0_2_0_bundle_matches_its_manifest() {
    let bundle = root().join("spec/feature-engineering-spec-v0.2.0");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(bundle.join("MANIFEST.json")).unwrap())
            .unwrap();
    let mut listed = BTreeSet::new();
    for f in manifest["files"].as_array().unwrap() {
        let rel = f["path"].as_str().unwrap();
        let bytes = std::fs::read(bundle.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            f["sha256"].as_str().unwrap(),
            "{rel} changed: the bundle is vendored unchanged"
        );
        listed.insert(rel.to_string());
    }
    let mut all = Vec::new();
    files(&bundle, &mut all);
    let extra: Vec<String> = all
        .iter()
        .map(|p| {
            p.strip_prefix(&bundle)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .filter(|r| r != "MANIFEST.json" && !listed.contains(r) && !r.contains("__pycache__"))
        .collect();
    assert!(
        extra.is_empty(),
        "files added inside the vendored bundle: {extra:?}"
    );
    let note =
        std::fs::read_to_string(root().join("spec/feature-engineering-spec-v0.2.0.LICENSE.md"))
            .unwrap();
    assert!(note.contains("Apache License, Version 2.0"));
}

#[test]
fn the_0_3_0_text_carries_every_0_2_0_rule_and_every_fea_rule_in_use() {
    let rule = Regex::new(r"\*\*(SEM-[A-Z]+-\d+):\*\*").unwrap();
    let old = std::fs::read_to_string(
        root().join("spec/feature-engineering-spec-v0.2.0/SPECIFICATION.md"),
    )
    .unwrap();
    let new = std::fs::read_to_string(root().join("spec/fe-atlas-0.3.0/SPECIFICATION.md")).unwrap();
    let ids = |t: &str| {
        rule.captures_iter(t)
            .map(|c| c[1].to_string())
            .collect::<BTreeSet<_>>()
    };
    let (a, b) = (ids(&old), ids(&new));
    assert!(
        a.len() > 50 && a.is_subset(&b),
        "missing in 0.3.0: {:?}",
        a.difference(&b).collect::<Vec<_>>()
    );
    let fea = Regex::new(r#""(FEA-[A-Z]+-\d+)""#).unwrap();
    let mut used = BTreeSet::new();
    let mut src = Vec::new();
    files(&root().join("crates/featlas-core/src"), &mut src);
    for p in src {
        used.extend(
            fea.captures_iter(&std::fs::read_to_string(p).unwrap())
                .map(|c| c[1].to_string()),
        );
    }
    let register =
        std::fs::read_to_string(root().join("spec/fe-atlas-0.3.0/SEMANTIC_RULES.md")).unwrap();
    let missing: Vec<&String> = used
        .iter()
        .filter(|r| !register.contains(r.as_str()) || !new.contains(r.as_str()))
        .collect();
    assert!(
        used.len() >= 8 && missing.is_empty(),
        "FEA rules not documented: {missing:?}"
    );
}

#[test]
fn links_in_the_0_3_0_documents_resolve() {
    let link = Regex::new(r"\]\(([^)\s]+)\)").unwrap();
    let mut docs = Vec::new();
    files(&root().join("spec/fe-atlas-0.3.0"), &mut docs);
    docs.push(root().join("spec/feature-engineering-spec-v0.2.0.LICENSE.md"));
    let mut broken = Vec::new();
    let mut checked = 0;
    for d in docs
        .iter()
        .filter(|d| d.extension().is_some_and(|e| e == "md"))
    {
        let text = std::fs::read_to_string(d).unwrap();
        for c in link.captures_iter(&text) {
            let target = c[1].split('#').next().unwrap();
            if target.is_empty() || target.contains("://") {
                continue;
            }
            checked += 1;
            if !d.parent().unwrap().join(target).exists() {
                broken.push(format!("{}: {target}", d.display()));
            }
        }
    }
    assert!(checked > 10 && broken.is_empty(), "{broken:#?}");
}
