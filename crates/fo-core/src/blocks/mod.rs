//! Factories of blocks (port of src/main/kotlin/blocks): the plan split into blocks, each block searched on its own,
//! then floorplanned and stitched, on command only. This module holds the pieces; the phases (crates/fo-run) run them.

pub mod assemble;
pub mod compact;
pub mod engine;
pub mod finish;
pub mod floorplan;
pub mod global_route;
pub mod merge;
pub mod parallel_route;
pub mod partition;
pub mod rebalance;
pub mod resume;
pub mod rotate;
pub mod split;
pub mod stitch;
pub mod templates;

pub use compact::{compact_layout, Compaction};
pub use engine::{block_config, critical_blocks, run_engine, BlockStatus, EngineCommand, EngineEvent, EngineOutcome, EngineSetup, EngineStatus, Job};
pub use floorplan::{soft_shapes, DirSet, FpBlock, FpNet, FpParams, FpPlan, FpShape, FpState, Floorplanner};
pub use global_route::{global_route, CoarseLink, GlobalRoute};
pub use parallel_route::{clashes, route_corridors, split_by_guides, PARALLEL_MIN_LINKS};
pub use partition::{machine_weights, partition_plan, BlockSize, Partition, PartitionModel};
pub use rebalance::{imbalance, rebalance, rebalance_with, BalanceBound};
pub use rotate::{turn_layout, turn_tile, turned};
pub use split::{
    balances, block_plan, block_plan_of, estimated_area, link_mismatches, links_for, machine_depth, reserved_block,
    shared_outputs, split_plan, whole_machines, with_bot_links, with_local_sinks, with_sushi_loops, BlockGeometry,
    BlockPlan, Link, SliverMove, Split, SplitOptions, EDGE, HUB,
};
pub use stitch::{grow, stitch_route, tighten, Arrangement, BlockShape, FailedStitch, StitchAttempt, StitchOptions, Stitched};
pub use finish::{factory_manifest, finish_factory, Factory};
pub use assemble::{assemble_factory, floorplan_input, initial_pads, reshape_targets, AssembleContext, FloorplanInput, Stitching};
pub use merge::{merge_blocks, neighbour_pairs, state_without};
pub use resume::{
    block_from_json, block_json, deadlock_of, load_block, load_split, recipe_counts, resume_problem, save_all, save_block,
    save_split, saved_job, split_fits, split_from_json, split_json, unstitchable,
};
pub use templates::{column_capacity, column_machine, column_recipes, layouts, MAX_INGREDIENTS, MAX_MODULES};
