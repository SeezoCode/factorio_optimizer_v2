//! `fo export-data` against a fake game: a shell script in the game's place that records its command line, makes a
//! save on --create, writes a locale dump on --dump-prototype-locale and, as a server, says it has RCON up and waits
//! for /quit; and a thread in the test that answers on the RCON port as the exporter mod does, writing the export
//! where the game writes it.

mod common;

use common::{root, scratch};
use fo_check::export::{add_names, export_data, summary, write_data, ExportOptions, Names, OUTPUT};
use fo_check::inputs::GameEnv;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SCRIPT: &str = r#"#!/bin/sh
D='@DIR@'
printf '%s\n' "$*" >> "$D/calls.txt"
prev=
for a in "$@"; do
  if [ "$prev" = "--config" ]; then W=$(dirname "$a"); fi
  if [ "$prev" = "--create" ]; then echo "fresh save" > "$a"; exit 0; fi
  if [ "$a" = "--dump-prototype-locale" ]; then
    @LOCALE@
    exit 0
  fi
  prev=$a
done
echo "   0.900 Info RemoteCommandProcessor.cpp:133: Starting RCON interface at IP ADDR:({0.0.0.0:0})"
i=0
while [ ! -e "$D/quit" ] && [ $i -lt 900 ]; do sleep 0.1; i=$((i+1)); done
echo "   9.000 Goodbye"
"#;

const LOCALE_OK: &str = r#"mkdir -p "$W/user/script-output"; cp "$D"/locale/*.json "$W/user/script-output/""#;
const LOCALE_FAILS: &str = "exit 1";

/// The export the fake mod writes: names left out (no player to translate them), as on a headless server.
fn export() -> Value {
    json!({
        "game_version": "2.1",
        "exporter": "factorio-optimizer-exporter 0.1.1",
        "mods": {"base": "2.1.24", "factorio-optimizer-exporter": "0.1.1"},
        "recipes": {
            "iron-gear-wheel": {"name": "iron-gear-wheel", "products": [{"type": "item", "name": "iron-gear-wheel", "amount": 1}]},
            "basic-oil-processing": {"name": "basic-oil-processing", "products": [{"type": "fluid", "name": "petroleum-gas", "amount": 45}]},
            "mystery": {"name": "mystery", "products": [{"type": "item", "name": "a", "amount": 1}, {"type": "item", "name": "b", "amount": 1}]}
        },
        "items": {"iron-gear-wheel": {"name": "iron-gear-wheel"}, "a": {"name": "a"}},
        "fluids": {"petroleum-gas": {"name": "petroleum-gas"}},
        "entities": {"assembling-machine-2": {"name": "assembling-machine-2", "crafting_categories": ["crafting"]}},
        "quality": {"normal": {"name": "normal"}},
        "logistics": {"belts": [{"name": "transport-belt"}], "inserters": [{"name": "inserter"}, {"name": "fast-inserter"}]}
    })
}

/// The game's locale dump: names a player would see (the recipe for oil processing has its own name, gears only
/// their item's).
fn locale() -> Vec<(&'static str, Value)> {
    vec![
        ("recipe-locale.json", json!({"names": {"basic-oil-processing": "Basic oil processing"}})),
        ("item-locale.json", json!({"names": {"iron-gear-wheel": "Iron gear wheel", "a": "Thing A"}})),
        ("fluid-locale.json", json!({"names": {"petroleum-gas": "Petroleum gas"}})),
        ("entity-locale.json", json!({"names": {"assembling-machine-2": "Assembling machine 2"}})),
        ("quality-locale.json", json!({"names": {"normal": "Normal"}})),
    ]
}

struct FakeGame {
    dir: PathBuf,
}

impl FakeGame {
    fn new(name: &str, locale_step: &str) -> FakeGame {
        let dir = scratch(name);
        std::fs::create_dir_all(dir.join("user/mods")).unwrap();
        std::fs::create_dir_all(dir.join("locale")).unwrap();
        for (f, v) in locale() {
            std::fs::write(dir.join("locale").join(f), v.to_string()).unwrap();
        }
        let script = SCRIPT.replace("@DIR@", &dir.display().to_string()).replace("@LOCALE@", locale_step);
        let bin = dir.join("factorio");
        std::fs::write(&bin, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGame { dir }
    }

    fn env(&self) -> GameEnv {
        GameEnv { binary: self.dir.join("factorio"), user_dir: self.dir.join("user"), repo: root() }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls.txt")).unwrap_or_default().lines().map(str::to_string).collect()
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        let _ = std::fs::write(self.dir.join("quit"), "");
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn arg_after<'a>(args: &'a [&'a str], flag: &str) -> &'a str {
    args.iter().position(|a| *a == flag).map(|i| args[i + 1]).unwrap_or_else(|| panic!("no {flag} in {args:?}"))
}

fn read_packet(s: &mut TcpStream) -> Option<(i32, i32, String)> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).ok()?;
    let mut rest = vec![0u8; i32::from_le_bytes(len) as usize];
    s.read_exact(&mut rest).ok()?;
    let id = i32::from_le_bytes(rest[0..4].try_into().unwrap());
    let kind = i32::from_le_bytes(rest[4..8].try_into().unwrap());
    Some((id, kind, String::from_utf8_lossy(&rest[8..rest.len() - 2]).into_owned()))
}

fn reply(s: &mut TcpStream, id: i32, body: &str) {
    let mut p = vec![];
    p.extend_from_slice(&(body.len() as i32 + 10).to_le_bytes());
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&0i32.to_le_bytes());
    p.extend_from_slice(body.as_bytes());
    p.extend_from_slice(b"\0\0");
    s.write_all(&p).unwrap();
}

/// The exporter mod on the server's RCON port: /export_optimizer_data writes the export; the commands it got.
fn serve(dir: &Path) -> Vec<String> {
    let t = Instant::now();
    let line = loop {
        let calls = std::fs::read_to_string(dir.join("calls.txt")).unwrap_or_default();
        if let Some(l) = calls.lines().find(|l| l.contains("--start-server")) {
            break l.to_string();
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the server was never started");
        std::thread::sleep(Duration::from_millis(50));
    };
    let args: Vec<&str> = line.split(' ').collect();
    let port: u16 = arg_after(&args, "--rcon-bind").strip_prefix("127.0.0.1:").unwrap().parse().unwrap();
    let password = arg_after(&args, "--rcon-password").to_string();
    let work = Path::new(arg_after(&args, "--start-server")).parent().unwrap().to_path_buf();
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (mut s, _) = listener.accept().unwrap();
    let (id, kind, pw) = read_packet(&mut s).unwrap();
    assert_eq!((kind, pw), (3, password));
    reply(&mut s, id, "");
    let mut seen = vec![];
    while let Some((id, _, text)) = read_packet(&mut s) {
        seen.push(text.clone());
        match text.as_str() {
            "/export_optimizer_data" => {
                let out = work.join("user/script-output");
                std::fs::create_dir_all(&out).unwrap();
                std::fs::write(out.join(OUTPUT), export().to_string()).unwrap();
                reply(&mut s, id, "");
            }
            "/quit" => {
                std::fs::write(dir.join("quit"), "").unwrap();
                reply(&mut s, id, "");
                break;
            }
            other => panic!("unexpected command {other}"),
        }
    }
    seen
}

fn run(game: &FakeGame, keep: bool) -> (Value, Vec<String>, Vec<String>) {
    let said = Mutex::new(vec![]);
    let dir = game.dir.clone();
    let server = std::thread::spawn(move || serve(&dir));
    let o = ExportOptions { timeout_s: 60, keep, ..Default::default() };
    let data = export_data(&o, &game.env(), &|l: &str| said.lock().unwrap().push(l.to_string())).unwrap();
    let commands = server.join().unwrap();
    (data, commands, said.into_inner().unwrap())
}

#[test]
fn an_export_over_rcon_with_the_names_from_the_locale_dump() {
    let game = FakeGame::new("export-ok", LOCALE_OK);
    let (data, commands, said) = run(&game, true);
    assert_eq!(commands, vec!["/export_optimizer_data", "/quit"]);
    assert_eq!(said[0], "mods: base, elevated-rails, quality, recycler, space-age");
    let n = |sec: &str, k: &str| data[sec][k]["translated_name"].as_str().unwrap().to_string();
    assert_eq!(n("recipes", "basic-oil-processing"), "Basic oil processing");
    // No name of its own: its product's, as the game shows it.
    assert_eq!(n("recipes", "iron-gear-wheel"), "Iron gear wheel");
    // Neither (two products): its prototype name.
    assert_eq!(n("recipes", "mystery"), "mystery");
    assert_eq!(n("items", "a"), "Thing A");
    assert_eq!(n("fluids", "petroleum-gas"), "Petroleum gas");
    assert_eq!(n("entities", "assembling-machine-2"), "Assembling machine 2");
    // The game ran with folders of its own: the locale dump, the save, the server, each with the export's config and
    // mod folder, which has the exporter mod (without its Python driver) and a mod list enabling it.
    let calls = game.calls();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(calls[0].ends_with("--dump-prototype-locale"));
    assert!(calls[1].contains("--create"));
    assert!(calls[2].contains("--start-server"));
    let kept = said.iter().find_map(|l| l.strip_prefix("work folder kept: ")).map(PathBuf::from).unwrap();
    for c in &calls {
        assert!(c.contains(&format!("--config {}", kept.join("config.ini").display())), "{c}");
        assert!(c.contains(&format!("--mod-directory {}", kept.join("mods").display())), "{c}");
    }
    let info: Value =
        serde_json::from_str(&std::fs::read_to_string(root().join("tools/factorio-exporter/info.json")).unwrap())
            .unwrap();
    let m = kept.join("mods").join(format!("{}_{}", info["name"].as_str().unwrap(), info["version"].as_str().unwrap()));
    assert!(m.join("control.lua").is_file() && m.join("info.json").is_file());
    assert!(!m.join("export.py").exists());
    let list: Value = serde_json::from_str(&std::fs::read_to_string(kept.join("mods/mod-list.json")).unwrap()).unwrap();
    assert!(list["mods"].as_array().unwrap().iter().any(|x| x["name"] == info["name"] && x["enabled"] == true));
    // The user's mods folder and settings are untouched: nothing was written there.
    assert_eq!(std::fs::read_dir(game.dir.join("user/mods")).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&kept);

    // Written as recipes.json is: two-space indent, names as they are, a newline at the end.
    let out = game.dir.join("out/data.json");
    write_data(&out, &data).unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.starts_with("{\n  \"game_version\": \"2.1\",\n"), "{text}");
    assert!(text.ends_with("}\n"));
    assert_eq!(
        summary(&out, &data),
        format!(
            "wrote {}: 3 recipes, 2 items, 1 crafting machines, 1 belts, 2 inserters (mods: base, factorio-optimizer-exporter)",
            out.display()
        )
    );
}

#[test]
fn without_a_locale_dump_the_names_are_the_prototypes_own() {
    let game = FakeGame::new("export-no-locale", LOCALE_FAILS);
    let (data, _, said) = run(&game, false);
    assert!(said.iter().any(|l| l.starts_with("no locale dump (")), "{said:?}");
    assert_eq!(data["recipes"]["basic-oil-processing"]["translated_name"], "basic-oil-processing");
    assert_eq!(data["items"]["a"]["translated_name"], "a");
    // The work folder is gone after a success.
    let calls = game.calls();
    let config = calls[0].split(' ').skip_while(|a| *a != "--config").nth(1).unwrap().to_string();
    assert!(!Path::new(&config).parent().unwrap().exists());
}

#[test]
fn names_an_export_already_has_stay() {
    let mut d = json!({"recipes": {"r": {"translated_name": "Mine"}}, "items": {}});
    let mut names = Names::new();
    names.insert("recipes".into(), serde_json::from_value(json!({"r": "Theirs"})).unwrap());
    assert_eq!(add_names(&mut d, &names), 0);
    assert_eq!(d["recipes"]["r"]["translated_name"], "Mine");
}
