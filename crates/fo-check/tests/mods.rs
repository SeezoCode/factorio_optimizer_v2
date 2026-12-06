//! Which mods a check enables, from a user folder of hand-made mods (a folder and zips), and the mod folder it gets.

mod common;

use common::{root, scratch};
use fo_check::inputs::GameEnv;
use fo_check::mods::{installed_mods, mod_info, mods_for, prepare};
use serde_json::{json, Value};
use std::path::Path;

/// A zip of [files] (stored, not compressed), as the game's mod portal serves them.
fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut out = vec![];
    let mut central = vec![];
    for (name, text) in files {
        let mut crc = flate2::Crc::new();
        crc.update(text.as_bytes());
        let local = out.len() as u32;
        let head = |sig: u32, central: bool| {
            let mut h = vec![];
            h.extend_from_slice(&sig.to_le_bytes());
            if central {
                h.extend_from_slice(&20u16.to_le_bytes()); // made by
            }
            h.extend_from_slice(&20u16.to_le_bytes()); // needed
            h.extend_from_slice(&0u16.to_le_bytes()); // flags
            h.extend_from_slice(&0u16.to_le_bytes()); // stored
            h.extend_from_slice(&0u32.to_le_bytes()); // time, date
            h.extend_from_slice(&crc.sum().to_le_bytes());
            h.extend_from_slice(&(text.len() as u32).to_le_bytes());
            h.extend_from_slice(&(text.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            if central {
                h.extend_from_slice(&[0u8; 8]); // comment, disk, attributes
                h.extend_from_slice(&0u32.to_le_bytes()[..2]);
                h.extend_from_slice(&local.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(head(0x04034b50, false));
        out.extend_from_slice(text.as_bytes());
        central.extend(head(0x02014b50, true));
    }
    let at = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn info(name: &str, version: &str, deps: &[&str]) -> String {
    json!({"name": name, "version": version, "dependencies": deps}).to_string()
}

/// A user folder: fake-a as a folder (needing fake-b, with an optional and an incompatible mod), fake-b as two zips
/// of two versions (needing Space Age), and a file that is no mod.
fn user_folder(dir: &Path) -> GameEnv {
    let mods = dir.join("user/mods");
    std::fs::create_dir_all(mods.join("fake-a_1.0.0")).unwrap();
    std::fs::write(
        mods.join("fake-a_1.0.0/info.json"),
        info("fake-a", "1.0.0", &["base >= 2.0", "fake-b >= 1.0", "? fake-optional", "(?) fake-hidden", "! fake-bad"]),
    )
    .unwrap();
    std::fs::write(mods.join("fake-a_1.0.0/control.lua"), "-- a").unwrap();
    for v in ["1.2.0", "1.10.0"] {
        let z = zip(&[
            (&format!("fake-b_{v}/info.json"), &info("fake-b", v, &["~ space-age"])),
            (&format!("fake-b_{v}/data.lua"), "-- b"),
        ]);
        std::fs::write(mods.join(format!("fake-b_{v}.zip")), z).unwrap();
    }
    std::fs::write(mods.join("mod-settings.dat"), "not a mod").unwrap();
    GameEnv { binary: dir.join("factorio"), user_dir: dir.join("user"), repo: root() }
}

#[test]
fn installed_mods_and_their_dependencies() {
    let dir = scratch("mods");
    let env = user_folder(&dir);
    let have = installed_mods(&env).unwrap();
    assert_eq!(have.keys().collect::<Vec<_>>(), ["fake-a", "fake-b"]);
    assert_eq!(have["fake-b"].version, [1, 10, 0], "the newest by version, not by name");
    assert_eq!(have["fake-b"].path, dir.join("user/mods/fake-b_1.10.0.zip"));
    assert_eq!(mod_info(&have["fake-b"].path).unwrap()["dependencies"], json!(["~ space-age"]));

    // Asked for: the mod and what it requires, after the game's own; optional and incompatible ones left out.
    let sel = mods_for("fake-a", true, None, &env).unwrap();
    assert_eq!(sel.enabled, ["base", "fake-a", "fake-b", "space-age"]);
    let sel = mods_for("fake-a", false, None, &env).unwrap();
    assert_eq!(sel.enabled, ["base", "elevated-rails", "quality", "recycler", "space-age", "fake-a", "fake-b"]);
    let e = mods_for("fake-a,fake-c", true, None, &env).unwrap_err().to_string();
    assert_eq!(
        e,
        format!(
            "mod 'fake-c' is not in {}: install it in game first (Mods -> Install)",
            dir.join("user/mods").display()
        )
    );

    // From the job's data file: its mods (not the game's core, nor the optimizer's exporter); no Space Age unless
    // the data has it.
    let data = dir.join("data.json");
    std::fs::write(
        &data,
        json!({"mods": {"core": "2.1", "base": "2.1", "fake-a": "1.0.0", "factorio-optimizer-exporter": "1"}})
            .to_string(),
    )
    .unwrap();
    let job = json!({"data": data.display().to_string()});
    let sel = mods_for("", false, Some(&job), &env).unwrap();
    assert_eq!(sel.enabled, ["base", "fake-a", "fake-b", "space-age"]);
    // --mods wins over the data file.
    let sel = mods_for("quality", true, Some(&job), &env).unwrap();
    assert_eq!(sel.enabled, ["base", "quality"]);
    // A data file built into the optimizer (the base game's) names no mods to add.
    let sel = mods_for("", false, Some(&json!({"data": "recipes.json"})), &env).unwrap();
    assert_eq!(sel.enabled, ["base", "elevated-rails", "quality", "recycler", "space-age"]);
    let e = mods_for("", false, Some(&json!({"data": "nowhere.json"})), &env).unwrap_err().to_string();
    assert_eq!(e, "the job's data file nowhere.json is missing; pass --mods instead");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_check_gets_a_mod_folder_of_its_own() {
    let dir = scratch("mods-prepare");
    let env = user_folder(&dir);
    let sel = mods_for("fake-a", true, None, &env).unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let w = prepare(&work, &sel, &env, true, true).unwrap();
    let mods = work.join("mods");
    assert_eq!(
        w.base,
        [
            env.binary.display().to_string(),
            "--config".into(),
            work.join("config.ini").display().to_string(),
            "--mod-directory".into(),
            mods.display().to_string()
        ]
    );
    assert_eq!(w.user, work.join("user"));
    assert!(w.user.join("saves").is_dir());
    // The user's mods copied as they are (a folder, the newest zip), the repository's mods without their tools.
    let mut names: Vec<String> =
        std::fs::read_dir(&mods).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let name_of = |d: &str| {
        let i: Value =
            serde_json::from_str(&std::fs::read_to_string(root().join(d).join("info.json")).unwrap()).unwrap();
        (
            i["name"].as_str().unwrap().to_string(),
            format!("{}_{}", i["name"].as_str().unwrap(), i["version"].as_str().unwrap()),
        )
    };
    let (flow, flow_dir) = name_of("mods/factory-flow");
    let (circuit, circuit_dir) = name_of("mods/flow-combinator");
    let mut want = vec![
        "factorio-optimizer-verify_0.1.0".to_string(),
        "fake-a_1.0.0".into(),
        "fake-b_1.10.0.zip".into(),
        "mod-list.json".into(),
        flow_dir.clone(),
        circuit_dir.clone(),
    ];
    want.sort();
    assert_eq!(names, want);
    assert!(mods.join("fake-a_1.0.0/control.lua").exists());
    let verify_dir = "factorio-optimizer-verify_0.1.0";
    assert!(mods.join(verify_dir).join("control.lua").exists());
    for (d, gone) in [
        (verify_dir, "probes"),
        (verify_dir, "live"),
        (flow_dir.as_str(), "README.md"),
        (circuit_dir.as_str(), "README.md"),
        (circuit_dir.as_str(), "test"),
    ] {
        assert!(mods.join(d).join("info.json").exists());
        assert!(!mods.join(d).join(gone).exists(), "{d}/{gone}");
    }
    assert!(mods.join(&circuit_dir).join("programs/flow.lua").exists());
    let list: Value = serde_json::from_str(&std::fs::read_to_string(mods.join("mod-list.json")).unwrap()).unwrap();
    let on: Vec<(&str, bool)> = list["mods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["name"].as_str().unwrap(), m["enabled"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        on,
        [
            ("base", true),
            ("elevated-rails", false),
            ("quality", false),
            ("recycler", false),
            ("space-age", true),
            ("fake-a", true),
            ("fake-b", true),
            ("factorio-optimizer-verify", true),
            (flow.as_str(), true),
            (circuit.as_str(), true)
        ]
    );
    let settings: Value = serde_json::from_str(&std::fs::read_to_string(&w.settings).unwrap()).unwrap();
    assert_eq!(settings["autosave_interval"], json!(100000));
    let _ = std::fs::remove_dir_all(&dir);
}
