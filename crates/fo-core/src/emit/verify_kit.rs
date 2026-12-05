//! Port of src/main/kotlin/emit/VerifyKit.kt: small blueprints that each test one fact from the plan's verify list in
//! game (editor or sandbox). Power is not included: build an electric-energy-interface (editor) next to the medium
//! pole in each one. See docs/VERIFY.md.
//!
//! The Kotlin version built the cases in code; here they are data (resources/verify_kit.json, written from the
//! Kotlin cases by tests/golden/src/VerifyKitDump.java), the same blueprints.

use super::blueprint::{encode_blueprint, Blueprint, BlueprintRoot};
use serde::Deserializer;

use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
pub struct Case {
    pub id: String,
    pub title: String,
    /// What to look for in game.
    pub check: String,
    /// Needs Space Age.
    pub space_age: bool,
    #[serde(deserialize_with = "inner")]
    pub blueprint: Blueprint,
}

#[derive(Clone, Debug, Deserialize)]
pub struct VerifyKit {
    pub cases: Vec<Case>,
    /// A hand-built layout to compare test 1's against (docs/VERIFY.md).
    #[serde(deserialize_with = "inner")]
    pub t1_hand: Blueprint,
}

/// The file holds each blueprint as the game reads it: {"blueprint": {...}}.
fn inner<'de, D: Deserializer<'de>>(d: D) -> Result<Blueprint, D::Error> {
    Ok(BlueprintRoot::deserialize(d)?.blueprint)
}

impl VerifyKit {
    pub fn load() -> VerifyKit {
        serde_json::from_str(include_str!("../../resources/verify_kit.json")).expect("the built-in verification kit")
    }

    /// Writes every case as `<id>.txt` (a blueprint string) and `t1-hand.txt` into [dir].
    pub fn write(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        for c in &self.cases {
            std::fs::write(dir.join(format!("{}.txt", c.id)), encode_blueprint(&c.blueprint))?;
        }
        std::fs::write(dir.join("t1-hand.txt"), encode_blueprint(&self.t1_hand))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::blueprint::{to_blueprint, to_layout, BuildQuality};

    #[test]
    fn every_case_reads_back() {
        crate::data::load_default_data();
        let kit = VerifyKit::load();
        assert_eq!(kit.cases.len(), 28);
        for c in &kit.cases {
            assert_eq!(c.blueprint.label, c.title);
            // A layout read from the case writes the same blueprint again (normal quality: only v27 builds better).
            // v23 has a heat interface (editor only), which no layout holds.
            let Ok(l) = to_layout(&c.blueprint, 0, 0) else {
                assert_eq!(c.id, "v23-aquilo-heating");
                continue;
            };
            if c.id != "v27-quality-buildings" {
                assert_eq!(to_blueprint(&l, &BuildQuality::default()), c.blueprint, "{}", c.id);
            }
        }
    }
}
