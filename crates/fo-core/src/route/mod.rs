//! Stage 3: routing. Belts (and pipes) between the placed machines, by negotiated congestion ([path_finder]), with
//! direct insertion between neighbours ([access]) and the pieces around it.

pub mod access;
pub mod loop_gates;
pub mod min_heap;
pub mod overflow_last;
pub mod path_finder;
pub mod pipes;
pub mod port_ends;
pub mod ring_ports;
pub mod spoilage;
pub mod surplus_control;
pub mod sushi_gates;

pub use access::{AccessOption, DiLink, EffectiveTerminal};
pub use loop_gates::{add_loop_gates, LoopGates};
pub use overflow_last::{
    add_overflow_after_user, add_overflow_last, add_provider_level, with_provider_bars, OverflowLast, OverflowWired,
};
pub use path_finder::{route, ChainStat, RouteProblem, RouteResult, RouteStats};
pub use port_ends::{
    exit_room, fluid_void_at, outward_of, walled_port, with_port_ends, ExitTile, PortEnds, JOINS_PIPES,
};
pub use ring_ports::{ring_ports, RingedPorts};
pub use spoilage::{place_drains, DrainResult};
pub use surplus_control::{add_surplus_control, SurplusControl};
pub use sushi_gates::add_sushi_gates;
