//! Schematic symbols for the SVG export, from the `SVG components` folder. Embedded with
//! `include_str!`, so export works with no files next to the exe.

use std::sync::OnceLock;

use serde::Deserialize;

const MANIFEST: &str = include_str!("../../../SVG components/manifest.json");

macro_rules! symbol_files {
    ($($id:literal),* $(,)?) => {
        &[$(($id, include_str!(concat!("../../../SVG components/symbols/", $id, ".svg")))),*]
    };
}

/// `(id, svg file)` of every symbol. Keep in step with `manifest.json` (a test checks it).
const FILES: &[(&str, &str)] = symbol_files!(
    "laser", "mirror", "flip-mirror", "dichroic", "bs-plate", "bs-cube",
    "pbs-cube", "lens-convex", "lens-concave", "lens-plano-convex", "lens-plano-concave",
    "lens-meniscus-convex", "lens-meniscus-concave", "objective", "hwp", "qwp",
    "polarizer", "nd-filter", "bandpass-filter", "iris", "pinhole", "beam-dump",
    "prism", "grating", "aom", "eom", "crystal", "isolator",
    "fiber-coupler", "fiber-cable", "photodiode", "spcm", "camera", "spectrometer",
    "shutter", "cavity", "vapor-cell"
);

#[derive(Debug, Deserialize)]
struct Manifest {
    symbols: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    generators: Vec<String>,
    #[serde(default)]
    parts: Vec<String>,
    size: [f64; 2],
    beam_axis: String,
}

/// One symbol: nominal size in mm (width along the beam, height across it), drawn centred on the
/// optical axis with the beam entering from the left.
#[derive(Debug)]
pub struct Symbol {
    pub id: String,
    pub name: String,
    pub kinds: Vec<String>,
    pub generators: Vec<String>,
    pub parts: Vec<String>,
    pub size: [f64; 2],
    /// The symbol's +x follows the part's -Y axis (mirrors and other reflective parts).
    pub reversed: bool,
    /// The drawing inside the root `<svg>`.
    pub inner: &'static str,
}

/// All symbols, in manifest order.
pub fn symbols() -> &'static [Symbol] {
    static ALL: OnceLock<Vec<Symbol>> = OnceLock::new();
    ALL.get_or_init(|| {
        let manifest: Manifest = serde_json::from_str(MANIFEST).expect("SVG components/manifest.json is valid");
        manifest
            .symbols
            .into_iter()
            .filter_map(|e| {
                let (_, file) = FILES.iter().find(|(id, _)| *id == e.id)?;
                let start = file.find('>')? + 1;
                let end = file.rfind("</svg>")?;
                Some(Symbol {
                    reversed: e.beam_axis == "-y",
                    inner: file[start..end].trim(),
                    id: e.id,
                    name: e.name,
                    kinds: e.kinds,
                    generators: e.generators,
                    parts: e.parts,
                    size: e.size,
                })
            })
            .collect()
    })
}

pub fn symbol(id: &str) -> Option<&'static Symbol> {
    symbols().iter().find(|s| s.id == id)
}

/// Which lens drawing a lens part gets: `convex`, `concave`, `plano-convex`, `plano-concave`,
/// `meniscus-convex` (positive) or `meniscus-concave` (negative). The part's `lens_shape` meta
/// wins, then its name, then the sign of the focal length (negative is concave).
pub fn lens_shape(name: &str, shape: Option<&str>, focal_mm: Option<f64>) -> &'static str {
    let text = shape.unwrap_or(name).to_lowercase();
    let concave = if text.contains("concave") || text.contains("negative") {
        true
    } else if text.contains("convex") || text.contains("positive") {
        false
    } else {
        focal_mm.is_some_and(|f| f < 0.0)
    };
    match (text.contains("meniscus"), text.contains("plano"), concave) {
        (true, _, true) => "meniscus-concave",
        (true, _, false) => "meniscus-convex",
        (_, true, true) => "plano-concave",
        (_, true, false) => "plano-convex",
        (_, _, true) => "concave",
        (_, _, false) => "convex",
    }
}

/// The best symbol for a part, or `None` (the export then draws its outline).
/// Order: exact part id, then generator, then kind. A lens part gets the drawing for its
/// `lens` shape (see [`lens_shape`]); `None` keeps the matched symbol.
pub fn symbol_for(part_id: &str, kind: Option<&str>, generator: Option<&str>, lens: Option<&str>) -> Option<&'static Symbol> {
    let score = |s: &Symbol| -> u8 {
        if s.parts.iter().any(|p| p == part_id) {
            4
        } else if generator.is_some_and(|g| s.generators.iter().any(|x| x == g)) && (s.kinds.is_empty() || kind.is_some_and(|k| s.kinds.iter().any(|x| x == k))) {
            3
        } else if kind.is_some_and(|k| s.kinds.iter().any(|x| x == k)) {
            if s.generators.is_empty() { 2 } else { 1 }
        } else {
            0
        }
    };
    let best = symbols().iter().map(|s| (score(s), s)).filter(|(n, _)| *n > 0).reduce(|a, b| if b.0 > a.0 { b } else { a })?.1;
    match lens {
        Some(shape) if best.id == "lens-convex" => symbol(&format!("lens-{shape}")).or(Some(best)),
        _ => Some(best),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_manifest_entry_has_a_valid_file() {
        let manifest: Manifest = serde_json::from_str(MANIFEST).unwrap();
        assert!(manifest.symbols.len() >= 30);
        assert_eq!(symbols().len(), manifest.symbols.len(), "a manifest id has no embedded file");
        for s in symbols() {
            assert!(s.size[0] > 0.0 && s.size[1] > 0.0, "{} has no size", s.id);
            assert!(s.inner.starts_with(&format!("<g id=\"{}\"", s.id)), "{}: root group id", s.id);
            for banned in ["<text", "href", "<script", "<image", "<defs"] {
                assert!(!s.inner.contains(banned), "{} contains {banned}", s.id);
            }
            // Colour comes from `currentColor`; a fixed colour could not be recoloured.
            for banned in ["rgb(", "stroke-width"] {
                assert!(!s.inner.contains(banned), "{} contains {banned}", s.id);
            }
        }
        for (id, _) in FILES {
            assert!(symbol(id).is_some(), "{id} is embedded but not in the manifest");
        }
    }

    #[test]
    fn lookup_prefers_part_id_then_generator_then_kind() {
        let id = |p, k, g| symbol_for(p, k, g, None).map(|s| s.id.as_str());
        assert_eq!(id("generic:aom", Some("modulator"), Some("modulator_box")), Some("aom"));
        assert_eq!(id("generic:eom", Some("modulator"), Some("modulator_box")), Some("eom"));
        assert_eq!(id("generic:bs-cube-1in", Some("bs"), Some("cube")), Some("bs-cube"));
        assert_eq!(id("x:pbs", Some("pbs"), Some("cube")), Some("pbs-cube"));
        assert_eq!(id("x:spcm", Some("detector"), Some("spcm")), Some("spcm"));
        assert_eq!(id("x:pd", Some("detector"), Some("photodiode")), Some("photodiode"));
        assert_eq!(id("x:m", Some("mirror"), None), Some("mirror"));
        assert_eq!(id("x:iris", Some("iris"), Some("iris")), Some("iris"));
        let lens = |shape| symbol_for("generic:lens-1in", Some("lens"), Some("lens"), Some(shape)).map(|s| s.id.as_str());
        for shape in ["convex", "concave", "plano-convex", "plano-concave", "meniscus-convex", "meniscus-concave"] {
            let want = symbol(&format!("lens-{shape}")).expect("a symbol for every lens shape");
            assert_eq!(lens(shape), Some(want.id.as_str()));
        }
    }

    #[test]
    fn lens_shape_reads_meta_then_name_then_focal_length() {
        assert_eq!(lens_shape("Plano-Convex Lens, f = 100 mm", None, Some(100.0)), "plano-convex");
        assert_eq!(lens_shape("Plano-Concave Lens", None, Some(-50.0)), "plano-concave");
        assert_eq!(lens_shape("Biconvex lens", None, None), "convex");
        assert_eq!(lens_shape("Bi-concave lens", None, None), "concave");
        assert_eq!(lens_shape("Positive meniscus lens", None, None), "meniscus-convex");
        assert_eq!(lens_shape("Meniscus lens", None, Some(-30.0)), "meniscus-concave");
        assert_eq!(lens_shape("Lens", None, Some(-30.0)), "concave");
        assert_eq!(lens_shape("Lens", None, None), "convex");
        assert_eq!(lens_shape("Plano-Convex Lens", Some("meniscus-concave"), Some(100.0)), "meniscus-concave");
    }

    #[test]
    fn unknown_parts_fall_back_to_the_outline() {
        assert!(symbol_for("thorlabs:TR30", None, Some("post"), None).is_none());
        assert!(symbol_for("x:mount", None, Some("kinematic_mount"), None).is_none());
        assert!(symbol_for("x:odd", Some("no-such-kind"), None, None).is_none());
    }
}
