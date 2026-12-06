//! Port of tools/factory-flow/pack.py: the factory-flow mod packed for the game, build/factory-flow_<version>.zip, to
//! put in Factorio's mods folder. (A check does not need it: it copies the mod's folder into its own mods folder.)
//!
//! The zip holds every file of mods/factory-flow under the folder `<name>_<version>/` (the name and version from its
//! info.json), deflated, less the Markdown files. (pack.py also left out the Python scripts that lived beside the mod,
//! tag.py and itself.)

use anyhow::{bail, Context, Result};
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The files of [dir] the zip takes, by their path under it ('/'-separated), each folder's files sorted by name
/// before its subfolders.
pub fn files_of(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        let mut entries: Vec<std::fs::DirEntry> =
            std::fs::read_dir(dir).with_context(|| dir.display().to_string())?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        let (dirs, files): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.path().is_dir());
        for f in files {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.ends_with(".md") {
                continue;
            }
            let rel = f
                .path()
                .strip_prefix(root)?
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, f.path()));
        }
        for d in dirs {
            walk(root, &d.path(), out)?;
        }
        Ok(())
    }
    let mut out = vec![];
    walk(dir, dir, &mut out)?;
    Ok(out)
}

/// A file's modification time as a zip's (DOS) time and date, in UTC.
fn dos_time(path: &Path) -> (u16, u16) {
    let secs = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // (Days since 1970 to a civil date: Howard Hinnant's algorithm.)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    if y < 1980 {
        return (0, (1 << 5) | 1);
    }
    let time = ((rem / 3600) << 11) | (((rem % 3600) / 60) << 5) | ((rem % 60) / 2);
    let date = ((y - 1980) << 9) | (m << 5) | d;
    (time as u16, date as u16)
}

/// A zip of [files] (name in the zip, file on disk), deflated.
pub fn zip(files: &[(String, PathBuf)]) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = vec![];
    let mut central: Vec<u8> = vec![];
    for (name, path) in files {
        let data = std::fs::read(path).with_context(|| path.display().to_string())?;
        let mut crc = Crc::new();
        crc.update(&data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&data)?;
        let packed = enc.finish()?;
        if data.len() > u32::MAX as usize || out.len() > u32::MAX as usize || name.len() > u16::MAX as usize {
            bail!("{name}: too large for a zip without zip64");
        }
        let (time, date) = dos_time(path);
        let mode = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(path).map_or(0o100644, |m| m.permissions().mode())
            }
            #[cfg(not(unix))]
            {
                0o100644
            }
        };
        let offset = out.len() as u32;
        let head = |sig: u32, b: &mut Vec<u8>| {
            b.extend(sig.to_le_bytes());
        };
        // The local header, then the data.
        head(0x0403_4b50, &mut out);
        for v in [20u16, 0, 8, time, date] {
            out.extend(v.to_le_bytes());
        }
        for v in [crc.sum(), packed.len() as u32, data.len() as u32] {
            out.extend(v.to_le_bytes());
        }
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(&packed);
        // Its central directory entry (made on Unix, so the file's mode goes with it).
        head(0x0201_4b50, &mut central);
        for v in [(3u16 << 8) | 20, 20, 0, 8, time, date] {
            central.extend(v.to_le_bytes());
        }
        for v in [crc.sum(), packed.len() as u32, data.len() as u32] {
            central.extend(v.to_le_bytes());
        }
        for v in [name.len() as u16, 0, 0, 0, 0] {
            central.extend(v.to_le_bytes());
        }
        central.extend(((mode & 0xFFFF) << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (cd_offset, cd_len, n) = (out.len() as u32, central.len() as u32, files.len() as u16);
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for v in [0u16, 0, n, n] {
        out.extend(v.to_le_bytes());
    }
    out.extend(cd_len.to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

/// pack.py: the mod in [mod_dir] (mods/factory-flow) zipped to [build]/<name>_<version>.zip. Returns its path.
pub fn pack(mod_dir: &Path, build: &Path) -> Result<PathBuf> {
    let info: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(mod_dir.join("info.json"))
            .with_context(|| mod_dir.join("info.json").display().to_string())?,
    )?;
    let field = |k: &str| -> Result<String> {
        Ok(match info.get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => bail!("{}: no \"{k}\"", mod_dir.join("info.json").display()),
        })
    };
    let top = format!("{}_{}", field("name")?, field("version")?);
    let files: Vec<(String, PathBuf)> =
        files_of(mod_dir)?.into_iter().map(|(rel, p)| (format!("{top}/{rel}"), p)).collect();
    std::fs::create_dir_all(build)?;
    let path = build.join(format!("{top}.zip"));
    std::fs::write(&path, zip(&files)?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_the_mod_folder_less_notes() {
        let dir = std::env::temp_dir().join(format!("fo-check-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = dir.join("mod");
        std::fs::create_dir_all(m.join("lib/locale")).unwrap();
        std::fs::write(m.join("info.json"), r#"{"name": "factory-flow", "version": "0.2.0"}"#).unwrap();
        std::fs::write(m.join("control.lua"), "-- the mod\n".repeat(50)).unwrap();
        std::fs::write(m.join("README.md"), "notes").unwrap();
        std::fs::write(m.join("lib/a.lua"), "return {}").unwrap();
        std::fs::write(m.join("lib/locale/NOTES.md"), "no").unwrap();
        std::fs::write(m.join("lib/locale/en.cfg"), "[mod-name]").unwrap();
        let path = pack(&m, &dir.join("build")).unwrap();
        assert_eq!(path.file_name().unwrap(), "factory-flow_0.2.0.zip");
        let bytes = std::fs::read(&path).unwrap();
        let names: Vec<String> = crate::mods::zip_entries(&bytes).unwrap().into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            names,
            [
                "factory-flow_0.2.0/control.lua",
                "factory-flow_0.2.0/info.json",
                "factory-flow_0.2.0/lib/a.lua",
                "factory-flow_0.2.0/lib/locale/en.cfg"
            ]
        );
        // The game reads it as it reads an installed mod: info.json comes back whole, the rest inflates to the bytes.
        assert_eq!(crate::mods::mod_info(&path).unwrap()["version"], "0.2.0");
        let entries = crate::mods::zip_entries(&bytes).unwrap();
        let lua = crate::mods::zip_read(&bytes, entries[0].1).unwrap();
        assert_eq!(String::from_utf8(lua).unwrap(), "-- the mod\n".repeat(50));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dos_dates() {
        let dir = std::env::temp_dir().join(format!("fo-check-dos-{}", std::process::id()));
        std::fs::write(&dir, "x").unwrap();
        let (_, date) = dos_time(&dir);
        // (A file written now: this year or later, a month and a day in range.)
        assert!((date >> 9) + 1980 >= 2024);
        assert!((1..=12).contains(&((date >> 5) & 15)) && (1..=31).contains(&(date & 31)));
        let _ = std::fs::remove_file(&dir);
    }
}
