//! Port of src/main/kotlin/route/Spoilage.kt (Gleba spoilage, spoilage.mode "drain"): which machines hold something
//! that spoils, and what it spoils into.

use crate::data::game_constants::{spoil_result, spoils};
use crate::plan::MachineInstance;
use indexmap::IndexSet;

/// Whether anything going into or out of [m] spoils (its fuel counts: a biochamber's nutrients).
pub fn spoil_prone(m: &MachineInstance) -> bool {
    m.demand.keys().any(|k| spoils(k)) || m.item_products().keys().any(|k| spoils(k))
}

/// What spoils into what around [m]: the spoil results of its ingredients and products.
pub fn spoil_results(m: &MachineInstance) -> IndexSet<String> {
    m.demand.keys().chain(m.item_products().keys()).filter_map(|k| spoil_result(k)).map(String::from).collect()
}
