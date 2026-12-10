//! Parts and meshes embedded in a project file, so it opens on another machine (POLA-68).

use std::collections::{BTreeSet, HashSet};

use lab_catalog::{Catalog, Source, mesh_path, user_dir};
use lab_core::Document;
use lab_core::part::{Geometry, PartDef};
use lab_file::{EmbeddedFile, atomic_write};

/// `parts/<id as a safe file name>.toml` (`:` and `/` become `_`, as before).
fn toml_name(id: &str) -> String {
    format!("parts/{}.toml", lab_import::sanitize_file_name(id))
}

/// `file` with a short hash of the part id before `.toml`: a name two ids cannot share.
fn with_hash(file: &str, id: &str) -> String {
    let stem = file.strip_suffix(".toml").unwrap_or(file);
    format!("{stem}-{}.toml", &blake3::hash(id.as_bytes()).to_hex()[..8])
}

/// The archive entry for part `id`: `toml_name`, hashed when another id already took that name.
fn entry_name(id: &str, used: &mut HashSet<String>) -> String {
    let plain = toml_name(id);
    let name = if used.contains(&plain) { with_hash(&plain, id) } else { plain };
    used.insert(name.clone());
    name
}

/// For every distinct `node.part` from the user library: its def as TOML and, for a mesh part,
/// the GLB. Plus `thumbnail.png` if `thumbnail` is Some.
pub fn collect(doc: &Document, catalog: &Catalog, thumbnail: Option<Vec<u8>>) -> Vec<EmbeddedFile> {
    let mut out = Vec::new();
    let ids: BTreeSet<&str> = doc.nodes.iter().map(|n| n.part.as_str()).collect();
    let mut meshes = BTreeSet::new();
    let mut used = HashSet::new();
    for id in ids {
        if catalog.source(id) != Some(Source::User) {
            continue;
        }
        let Some(def) = catalog.get(id) else { continue };
        let Ok(text) = toml::to_string(def) else { continue };
        out.push(EmbeddedFile { name: entry_name(id, &mut used), data: text.into_bytes() });
        if let Geometry::Mesh { asset } = &def.geometry
            && let Some(hex) = asset.strip_prefix("blake3:")
            && meshes.insert(hex.to_string())
            && let Some((_, path)) = mesh_path(asset)
            && let Ok(data) = std::fs::read(&path)
        {
            out.push(EmbeddedFile { name: format!("parts/meshes/{hex}.glb"), data });
        }
    }
    if let Some(data) = thumbnail {
        out.push(EmbeddedFile { name: "thumbnail.png".into(), data });
    }
    out
}

/// Trust boundary: each TOML must parse as a PartDef; each GLB's BLAKE3 must equal its name.
/// Unknown ids go to `<user_dir>/parts/embedded/`, meshes to `<user_dir>/meshes/` (skipped if
/// present). The caller reloads the catalog when the count is non-zero. Returns how many parts
/// were added and the ids skipped because a local part with that id exists.
pub fn unpack(catalog: &Catalog, extras: &[EmbeddedFile]) -> (usize, Vec<String>) {
    let Some(user) = user_dir() else { return (0, Vec::new()) };
    for extra in extras {
        let Some(hex) = extra.name.strip_prefix("parts/meshes/").and_then(|f| f.strip_suffix(".glb")) else {
            continue;
        };
        let target = user.join("meshes").join(format!("{hex}.glb"));
        if target.is_file() || !blake3::hash(&extra.data).to_hex().eq_ignore_ascii_case(hex) {
            continue;
        }
        let _ = std::fs::create_dir_all(user.join("meshes"));
        let _ = atomic_write(&target, &extra.data);
    }
    let (mut added, mut skipped) = (0, Vec::new());
    for extra in extras.iter().filter(|e| e.name.starts_with("parts/") && e.name.ends_with(".toml")) {
        let Some(def) = std::str::from_utf8(&extra.data).ok().and_then(|t| toml::from_str::<PartDef>(t).ok()) else {
            continue;
        };
        if catalog.get(&def.id).is_some() {
            if catalog.get(&def.id) != Some(&def) {
                skipped.push(def.id);
            }
            continue;
        }
        let dir = user.join("parts").join("embedded");
        if write_part_file(&dir, extra.name.trim_start_matches("parts/"), &def.id, &extra.data) {
            added += 1;
        }
    }
    (added, skipped)
}

/// Writes `data` as `dir/file`. Never overwrites the file of a different part that happens to
/// share the name: that part goes to a hash-suffixed name instead.
fn write_part_file(dir: &std::path::Path, file: &str, id: &str, data: &[u8]) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let other = std::fs::read_to_string(dir.join(file)).ok().and_then(|t| toml::from_str::<PartDef>(&t).ok());
    let file = if other.is_some_and(|o| o.id != id) { with_hash(file, id) } else { file.to_string() };
    atomic_write(&dir.join(file), data).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_that_flatten_to_one_name_get_distinct_entries() {
        let mut used = HashSet::new();
        let a = entry_name("user:A/B", &mut used);
        let b = entry_name("user:A_B", &mut used);
        let c = entry_name(r"user:A\B", &mut used);
        assert_eq!(a, "parts/user_A_B.toml");
        assert!(b.starts_with("parts/user_A_B-") && b.ends_with(".toml") && b != a);
        assert!(c != a && c != b);
        assert_eq!(entry_name("user:other", &mut used), "parts/user_other.toml");
    }

    #[test]
    fn unsafe_ids_become_safe_entry_names() {
        let mut used = HashSet::new();
        assert_eq!(entry_name("user:a\"b*c?", &mut used), "parts/user_a_b_c_.toml");
        assert_eq!(toml_name("thorlabs:KM100/M"), "parts/thorlabs_KM100_M.toml");
    }

    #[test]
    fn unpack_never_overwrites_another_parts_file() {
        let dir = std::env::temp_dir().join(format!("labsetup-embed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let toml = |id: &str| {
            format!("id = \"{id}\"\nname = \"x\"\ncategory = \"c\"\n[geometry]\nkind = \"parametric\"\ngenerator = \"riser\"\n")
        };
        assert!(write_part_file(&dir, "user_a.toml", "user:a", toml("user:a").as_bytes()));
        // Same id again: replaced in place.
        assert!(write_part_file(&dir, "user_a.toml", "user:a", toml("user:a").as_bytes()));
        // A different id with the same file name: goes to a hashed name, the first stays.
        assert!(write_part_file(&dir, "user_a.toml", "user/a", toml("user/a").as_bytes()));
        let first = std::fs::read_to_string(dir.join("user_a.toml")).unwrap();
        assert!(first.contains("user:a"), "{first}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
