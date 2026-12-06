//! The planner's SCIP is a shared library in the build folder (russcip downloads it): its folder goes into the
//! binary's library path (rpath), so the binary runs on its own, not only under `cargo run`.
fn main() {
    if let Ok(dir) = std::env::var("DEP_SCIP_LIBDIR") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,{dir}");
    }
}
