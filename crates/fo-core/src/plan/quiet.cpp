// SoPlex, SCIP's linear program solver, writes warnings to C++'s std::cerr whatever SCIP's own verbosity is. The
// planner's 1e-9 tolerance makes SCIP retry a hard LP at 1e-12, which SoPlex refuses ("Cannot set feasibility
// tolerance to small value 1e-12 without GMP - using 1e-10"): harmless, but 924 lines for Py logistic science's plan.
// Only C++ code writes to std::cerr (Rust's stderr does not go through it), and in this program that is SoPlex, so the
// stream is muted for good. Called once, before the first SCIP solve.
#include <iostream>

extern "C" void fo_mute_cxx_stderr() {
    std::cerr.setstate(std::ios_base::badbit);
}
