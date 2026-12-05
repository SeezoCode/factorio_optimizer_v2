//! Stage 5 and the trial under it (port of src/main/kotlin/search): one trial places, routes, powers and validates a
//! box ([trial]); the search tries box sizes and seeds ([search]).

pub mod calibrate;
pub mod trial;

pub use trial::{
    crowded_lane_pair, heat_port_tiles, legalize, missing_link_ports, run_trial, score, validation_spec,
    AttemptSummary, TrialEvent, TrialResult, TrialSetup,
};
#[allow(clippy::module_inception)]
pub mod search;
pub use calibrate::{calibrate, CalibrationResult};
pub use search::{port_manifest, Improvement, Search, SearchControl, SearchEvent, SearchResult, ATTEMPTS_HEADER};
