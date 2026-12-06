# Running in a cloud container (Linux, headless)

How the optimizer and the in-game check were set up in a Claude Code cloud session on 2026-11-26. Nothing here
survives the container; redo it in a new one (or turn it into the environment's setup script).

## 1. The build

The optimizer is a Rust workspace; HiGHS (the planner's linear programs) and LuaJIT (the flow model's combinator
programs) are built from source on the way and need CMake, a C++ compiler and libclang. SCIP (the planner's integer
program) is downloaded prebuilt by the build, from github.com's release downloads (release-assets.githubusercontent.com),
which the container's network allows; it needs libgfortran5 (already in the image on 2026-12-06):

```bash
apt-get install -y --no-install-recommends cmake g++ libclang-dev libgfortran5
cargo build --release -j 2          # target/release/fo, fo-check, flow-sim, plan-sim
```

The download goes through the container's TLS-inspecting proxy; it works because fo-core switches on the system's
certificates for the downloader (`ureq`'s `native-certs`, see crates/fo-core/Cargo.toml).

(Until 2026-12-06 the optimizer was a Kotlin program built with Gradle on a JDK 25 downloaded here; see the history
up to commit a1f46bc.)

## 2. Factorio headless 2.1.24

The game version that `data/pyanodon.json` was exported with. **2.1.25 does not load Pyanodon**: it rejects the
`vessel` pipe ("Layers variation count mismatch ... 30 != 1").

```bash
cd /opt && curl -sSL -o h.tar.xz https://factorio.com/get-download/2.1.24/headless/linux64
tar xJf h.tar.xz && rm h.tar.xz                   # -> /opt/factorio
ln -sfn /opt/factorio/data /usr/share/factorio   # the check's config.ini reads __PATH__system-read-data__
export FACTORIO=/opt/factorio/bin/x64/factorio FACTORIO_USER_DIR=/opt/factorio-user
```

The headless build includes space-age, quality, elevated-rails and recycler, and needs no login.

## 3. Mods in `/opt/factorio-user/mods`

`fo-check` and `fo export-data` take mods from `$FACTORIO_USER_DIR/mods` (zips or folders).

- **Pyanodon code mods** from their public GitHub repositories, at the versions in `data/pyanodon.json`
  (`git clone --depth 1 --branch <version> https://github.com/pyanodon/<mod>`): pypostprocessing, pycoalprocessing,
  pyindustry, pyfusionenergy, pyrawores, pyhightech, pypetroleumhandling, pyalienlife, pyalternativeenergy, pymodpack.
- **enable-all-feature-flags** from `https://git.gay/reowned-factorio-mods/enable-all-feature-flags`.
- **The graphics mods and cargo-bays-and-unloaders** are only on the mod portal, which needs a Factorio login. They
  came from the desktop's mods folder, without images and sounds (the headless server loads none; even its own base
  has no `.png`), which made one 34 MB zip, pushed on the branch `mods-upload`:

  ```bash
  mkdir -p ~/Desktop/pymods-lite && cd ~/Desktop/pymods-lite
  for f in ~/Library/Application\ Support/factorio/mods/{py*graphics*,cargo-bays-and-unloaders}_*.zip; do
    unzip -qo "$f" -x '*.png' '*.jpg' '*.ogg' '*.wav'
  done
  cd .. && zip -qr pymods-lite.zip pymods-lite
  ```

  Empty stand-ins do not work: the graphics mods hold Lua that the code mods load (`util.sprite_load`).

## 4. What was checked

On 2026-11-26, with the Kotlin build and the Python check of that day:

- The build built.
- `jobs/py_science_1.json` with a 150 s budget solved to a valid 59 x 67 factory, and the in-game check
  (`--mods pymodpack --no-space-age --job <job> --warmup 300 --measure 300`, today `fo-check <run> ...` with the same
  options) built all 684 entities with the 23 Pyanodon mods and **passed** (py-science-pack-1 at 100% of plan).
- A base-game block (the check with Space Age on) builds and runs.

Since then the Rust build, `fo-check` and `fo export-data` have been run here the same way (docs/RUST_PORT.md).

## Does not work headless

- Krastorio2 is not installed (Krastorio2 and Krastorio2Assets are on codeberg.org; not tried).

(The game data export used to be on this list: the old exporter needed a connected player. `fo export-data` runs the
game headless and asks for the data over RCON, with the names from the game's locale dump.)
