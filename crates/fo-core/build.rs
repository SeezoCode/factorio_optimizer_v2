//! Compiles src/plan/quiet.cpp, which mutes SoPlex's warnings (see there).
fn main() {
    println!("cargo:rerun-if-changed=src/plan/quiet.cpp");
    cc::Build::new().cpp(true).file("src/plan/quiet.cpp").compile("fo_quiet");
}
