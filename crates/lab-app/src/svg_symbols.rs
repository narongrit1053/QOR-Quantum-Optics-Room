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
    "laser", "mirror", "mirror-concave", "plate-dichroic", "plate-split", "plate-wave", "plate-pol",
    "plate-filter", "cube-bs", "cube-pbs", "lens-convex", "lens-concave", "lens-plano-convex",
    "lens-plano-concave", "lens-meniscus-convex", "lens-meniscus-concave", "aperture", "block",
    "prism", "grating", "box-aom", "box-eom", "box-crystal", "box-iso", "box-cell", "coupler",
    "detector-pd", "detector-spcm", "detector-cam", "cavity-open", "cavity", "cavity-open-pzt",
    // Only for drawing on the 2D diagram: no 3D part gets one of these by itself.
    "lens-cylindrical", "axicon", "objective", "beam-expander", "retroreflector", "mirror-flip",
    "mirror-piezo", "mirror-d", "galvo", "slm", "dmd", "faraday-rotator", "shutter", "chopper",
    "crystal-poled", "delay-stage", "lamp", "optical-amplifier", "laser-fibre", "fibre-splitter",
    "fibre-coil", "power-meter", "wavemeter", "spectrometer", "beam-profiler", "oscilloscope",
    "spectrum-analyser", "signal-generator", "rf-amplifier", "rf-mixer", "rf-splitter",
    "phase-shifter", "low-pass-filter", "servo", "lock-in", "hv-driver", "power-supply",
    "computer", "vacuum-chamber", "atom-cloud", "ion-trap", "coil-pair", "magnet", "cryostat",
    "sample", "blank-box", "circle-node", "summing-junction"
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
    bbox: [f64; 4],
    beam_axis: String,
    /// Drawn length along +x of a symbol that stretches (see [`Symbol::length`]).
    #[serde(default)]
    length: Option<f64>,
    /// Heading of the palette it is listed under.
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    glass: bool,
}

/// One symbol in real mm. Its origin is the part's optical port, +x is the beam direction and
/// `bbox` is the drawing's box `[x0, y0, x1, y1]` around that origin.
#[derive(Debug)]
pub struct Symbol {
    pub id: String,
    pub name: String,
    pub kinds: Vec<String>,
    pub generators: Vec<String>,
    pub parts: Vec<String>,
    pub size: [f64; 2],
    pub bbox: [f64; 4],
    /// The symbol's +x follows the part's -Y axis (mirrors and other reflective parts).
    pub reversed: bool,
    /// Drawn port-to-port length (mm) of a symbol that stretches along +x to the part's real
    /// length (a cavity); `None` for a fixed-size symbol. See [`Symbol::stretched`].
    pub length: Option<f64>,
    /// The drawing inside the root `<svg>`.
    pub inner: &'static str,
    /// Heading it is listed under in the palette.
    pub group: String,
    /// Light can be seen in it: a beam behind it shows through. Other symbols hide it.
    pub glass: bool,
}

/// The symbols that were glass before the manifest said so.
fn is_glass(id: &str) -> bool {
    ["cube-", "lens-", "plate-", "cavity-open"].iter().any(|s| id.starts_with(s)) || matches!(id, "prism" | "box-cell" | "aperture")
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
                    length: e.length,
                    inner: file[start..end].trim(),
                    group: e.group.unwrap_or_else(|| "Symbols".into()),
                    glass: e.glass || is_glass(&e.id),
                    id: e.id,
                    name: e.name,
                    kinds: e.kinds,
                    generators: e.generators,
                    parts: e.parts,
                    size: e.size,
                    bbox: e.bbox,
                })
            })
            .collect()
    })
}

impl Symbol {
    /// The symbol's box when stretched to `length` mm (this symbol's own box when it is fixed).
    pub fn bbox_for(&self, length: Option<f64>) -> [f64; 4] {
        let grow = self.length.zip(length).map_or(0.0, |(base, new)| new - base);
        [self.bbox[0], self.bbox[1], self.bbox[2] + grow, self.bbox[3]]
    }

    /// The drawing stretched along +x to `length` mm between its two mirrors: the body (or the
    /// beam mode, which has a fill and no outline) gets longer, the far mirror moves with it and
    /// a label stays centred. Outlines are rewritten, not scaled, so strokes and corners keep
    /// their real size. A fixed symbol, or a `length` equal to its own, comes back unchanged.
    pub fn stretched(&self, length: f64) -> String {
        let Some(base) = self.length.filter(|b| (length - b).abs() > 1e-6 && length > 0.0) else { return self.inner.to_string() };
        let num = |v: f64| format!("{:.2}", v).trim_end_matches('0').trim_end_matches('.').to_string();
        let grow = length - base;
        // Body: the rect's width and the end of its two bore lines (2 mm short of the far face).
        let mut out = self
            .inner
            .replace(&format!("width=\"{}\"", num(base)), &format!("width=\"{}\"", num(length)))
            .replace(&format!("L{} ", num(base - 2.0)), &format!("L{} ", num(length - 2.0)));
        // The beam mode is fill only, so it can be scaled about the first mirror.
        let scale = format!("{:.4}", length / base);
        out = out.replacen("<g id=\"cavity-mode\"", &format!("<g id=\"cavity-mode\" transform=\"scale({} 1)\"", scale.trim_end_matches('0').trim_end_matches('.')), 1);
        // The far mirror moves by the growth, the label by half of it.
        for (group, by) in [("cavity-out", grow), ("cavity-label", grow / 2.0)] {
            out = out.replacen(&format!("<g id=\"{group}\""), &format!("<g id=\"{group}\" transform=\"translate({} 0)\"", num(by)), 1);
        }
        out
    }
}

/// The palette: every group with its symbols whose name, id or group has all words of `search`.
pub fn palette_groups(search: &str) -> Vec<(&'static str, Vec<&'static Symbol>)> {
    let words: Vec<String> = search.to_lowercase().split_whitespace().map(Into::into).collect();
    let mut out: Vec<(&str, Vec<&Symbol>)> = Vec::new();
    for s in symbols() {
        let text = format!("{} {} {}", s.name, s.id, s.group).to_lowercase();
        if !words.iter().all(|w| text.contains(w)) {
            continue;
        }
        match out.iter_mut().find(|(g, _)| *g == s.group) {
            Some((_, list)) => list.push(s),
            None => out.push((&s.group, vec![s])),
        }
    }
    out
}

/// A small picture of the symbol, in dark lines.
pub fn thumbnail(s: &Symbol) -> String {
    let [x0, y0, x1, y1] = s.bbox;
    let line = ((x1 - x0) / 72.0).max((y1 - y0) / 40.0) * 1.2;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" color=\"#333333\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"{line:.3}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</svg>",
        x0 - line, y0 - line, x1 - x0 + 2.0 * line, y1 - y0 + 2.0 * line, s.inner
    )
}

pub fn symbol(id: &str) -> Option<&'static Symbol> {
    symbols().iter().find(|s| s.id == id)
}

/// The inspector's entry for "pick the symbol automatically".
pub const AUTO: &str = "Auto";

/// The entry for "leave this part out of the 2D diagram", saved as [`NONE_ID`].
pub const NONE: &str = "None";
pub const NONE_ID: &str = "none";

/// The `symbol_2d` value of a list entry (`None` for [`AUTO`] or an unknown name).
pub fn choice_id(name: &str) -> Option<String> {
    if name == NONE {
        return Some(NONE_ID.into());
    }
    symbols().iter().find(|s| s.name == name).map(|s| s.id.clone())
}

/// The list entry of a `symbol_2d` value ([`AUTO`] when it is not set or no symbol has the id).
pub fn choice_name(id: Option<&str>) -> &'static str {
    match id {
        Some(NONE_ID) => NONE,
        _ => id.and_then(symbol).map_or(AUTO, |s| s.name.as_str()),
    }
}

/// The entries of the inspector's "2D symbol" list: [`AUTO`], [`NONE`], then every symbol by name.
pub fn symbol_choices() -> Vec<&'static str> {
    [AUTO, NONE].into_iter().chain(symbols().iter().map(|s| s.name.as_str())).collect()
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
/// `lens` shape (see [`lens_shape`]) and a concave mirror its own drawing; `None` keeps the
/// matched symbol.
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
        Some("concave") if best.id == "mirror" => symbol("mirror-concave").or(Some(best)),
        _ => Some(best),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_manifest_entry_has_a_valid_file() {
        let manifest: Manifest = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest.symbols.len(), 80);
        assert_eq!(symbols().len(), manifest.symbols.len(), "a manifest id has no embedded file");
        for s in symbols() {
            assert!(s.size[0] > 0.0 && s.size[1] > 0.0, "{} has no size", s.id);
            let [x0, y0, x1, y1] = s.bbox;
            assert!((x1 - x0 - s.size[0]).abs() < 0.01 && (y1 - y0 - s.size[1]).abs() < 0.01, "{}: bbox and size differ", s.id);
            assert!(s.inner.starts_with(&format!("<g id=\"{}\"", s.id)), "{}: root group id", s.id);
            // The words are outlined paths (Inter Bold, OFL): no live text, nothing external.
            for banned in ["<text", "href", "<script", "<image", "<defs", "rgb(", "stroke-width"] {
                assert!(!s.inner.contains(banned), "{} contains {banned}", s.id);
            }
        }
        for (id, _) in FILES {
            assert!(symbol(id).is_some(), "{id} is embedded but not in the manifest");
        }
    }

    /// The symbols that stand for no 3D part: all after the 32 first ones.
    fn only_2d() -> Vec<&'static Symbol> {
        FILES[32..].iter().map(|(id, _)| symbol(id).unwrap()).collect()
    }

    #[test]
    fn no_part_gets_a_2d_only_symbol_by_itself() {
        let only = only_2d();
        assert_eq!(only.len(), 48);
        for s in &only {
            assert!(s.kinds.is_empty() && s.generators.is_empty() && s.parts.is_empty(), "{} matches 3D parts", s.id);
        }
        let shapes = ["convex", "concave", "plano-convex", "plano-concave", "meniscus-convex", "meniscus-concave"].map(Some);
        for def in lab_catalog::Catalog::load_builtin().0.all() {
            let generator = match &def.geometry {
                lab_core::part::Geometry::Parametric { generator, .. } => Some(generator.as_str()),
                lab_core::part::Geometry::Mesh { .. } => None,
            };
            let kinds = def.optical_ports.iter().map(|p| Some(p.kind.as_str())).chain([None, Some("cavity")]);
            for kind in kinds {
                for shape in shapes.into_iter().chain([None]) {
                    if let Some(s) = symbol_for(&def.id, kind, generator, shape) {
                        assert!(!only.iter().any(|o| o.id == s.id), "{} gets {}", def.id, s.id);
                    }
                }
            }
        }
    }

    #[test]
    fn every_symbol_is_reachable_from_a_part() {
        for s in symbols().iter().filter(|s| !only_2d().iter().any(|o| o.id == s.id)) {
            // Picked by hand only: the open cavity is what a cavity gets automatically.
            if ["cavity", "cavity-open-pzt"].contains(&s.id.as_str()) {
                continue;
            }
            let by_part = s.parts.first().and_then(|p| symbol_for(p, None, None, None));
            let by_kind = s.kinds.first().and_then(|k| symbol_for("x:any", Some(k), s.generators.first().map(String::as_str), None));
            let by_gen = s.generators.first().and_then(|g| symbol_for("x:any", None, Some(g), None));
            let by_shape = s.id.strip_prefix("lens-").and_then(|shape| symbol_for("generic:lens-1in", Some("lens"), Some("lens"), Some(shape)));
            let concave_mirror = (s.id == "mirror-concave").then(|| symbol_for("generic:mirror-1in", Some("mirror"), None, Some("concave"))).flatten();
            let found = [by_part, by_kind, by_gen, by_shape, concave_mirror].into_iter().flatten().any(|f| f.id == s.id);
            assert!(found, "no part reaches the symbol {}", s.id);
        }
    }

    #[test]
    fn the_open_cavity_scales_its_beam_mode_and_moves_the_far_mirror() {
        for id in ["cavity-open", "cavity-open-pzt"] {
            let open = symbol(id).unwrap();
            assert_eq!(open.length, Some(100.0));
            assert_eq!(open.stretched(100.0), open.inner, "its own length changes nothing");
            let long = open.stretched(150.0);
            assert!(long.contains("<g id=\"cavity-mode\" transform=\"scale(1.5 1)\""), "{id}: the beam mode scales");
            assert!(long.contains("id=\"cavity-out\" transform=\"translate(50 0)\""), "{id}: the far mirror moves");
            assert!(!long.contains("id=\"cavity-in\" transform"), "{id}: the input mirror stays");
            assert_eq!(open.bbox_for(Some(150.0))[2], open.bbox[2] + 50.0);
        }
    }

    #[test]
    fn the_cavity_stretches_by_rewriting_numbers_not_scaling() {
        let cavity = symbol("cavity").unwrap();
        assert_eq!(cavity.length, Some(100.0));
        assert_eq!(cavity.stretched(100.0), cavity.inner, "its own length changes nothing");
        let long = cavity.stretched(150.0);
        assert!(long.contains("width=\"150\"") && long.contains("L148 -2.5") && long.contains("L148 2.5"), "body and bore lines reach the far mirror");
        assert!(long.contains("id=\"cavity-out\" transform=\"translate(50 0)\"") && long.contains("id=\"cavity-label\" transform=\"translate(25 0)\""));
        assert!(!long.contains("scale(") && !long.contains("stroke-width"));
        assert_eq!(cavity.bbox_for(Some(150.0)), [-6.35, -15.0, 156.35, 15.0]);
        // A fixed symbol is never stretched.
        let mirror = symbol("mirror").unwrap();
        assert_eq!(mirror.stretched(150.0), mirror.inner);
        assert_eq!(mirror.bbox_for(Some(150.0)), mirror.bbox);
    }

    #[test]
    fn lookup_prefers_part_id_then_generator_then_kind() {
        let id = |p, k, g| symbol_for(p, k, g, None).map(|s| s.id.as_str());
        assert_eq!(id("generic:aom", Some("modulator"), Some("modulator_box")), Some("box-aom"));
        assert_eq!(id("generic:eom", Some("modulator"), Some("modulator_box")), Some("box-eom"));
        assert_eq!(id("generic:bs-cube-1in", Some("bs"), Some("cube")), Some("cube-bs"));
        assert_eq!(id("x:plate-bs", Some("bs"), Some("mirror")), Some("plate-split"));
        assert_eq!(id("x:pbs", Some("pbs"), Some("cube")), Some("cube-pbs"));
        assert_eq!(id("x:spcm", Some("detector"), Some("spcm")), Some("detector-spcm"));
        assert_eq!(id("x:cam", Some("detector"), Some("camera")), Some("detector-cam"));
        assert_eq!(id("x:pd", Some("detector"), Some("photodiode")), Some("detector-pd"));
        assert_eq!(id("x:m", Some("mirror"), None), Some("mirror"));
        assert_eq!(id("generic:cavity-62", Some("mirror"), Some("modulator_box")), Some("cavity-open"));
        assert_eq!(id("x:two-mirror-part", Some("cavity"), None), Some("cavity-open"));
        assert_eq!(id("x:iris", Some("iris"), Some("iris")), Some("aperture"));
        assert_eq!(id("x:dump", Some("dump"), Some("beam_dump")), Some("block"));
        assert_eq!(id("x:hwp", Some("hwp"), Some("waveplate")), Some("plate-wave"));
        assert_eq!(symbol_for("x:cm", Some("mirror"), None, Some("concave")).map(|s| s.id.as_str()), Some("mirror-concave"));
        assert_eq!(symbol_for("x:m", Some("mirror"), None, Some("convex")).map(|s| s.id.as_str()), Some("mirror"));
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
    fn the_palette_lists_every_symbol_once_and_finds_words() {
        let all = palette_groups("");
        assert_eq!(all.iter().map(|g| g.1.len()).sum::<usize>(), symbols().len());
        let found: Vec<&str> = palette_groups(" MIRROR concave ").iter().flat_map(|g| &g.1).map(|s| s.id.as_str()).collect();
        assert_eq!(found, ["mirror-concave"]);
        assert!(palette_groups("no such symbol").is_empty());
        // What the manifest may leave out.
        let e: Entry = serde_json::from_str(r#"{"id":"x","name":"X","size":[1,1],"bbox":[0,0,1,1],"beam_axis":"+y"}"#).unwrap();
        assert!(e.group.is_none() && !e.glass);
        assert!(symbol("lens-convex").unwrap().glass && !symbol("laser").unwrap().glass);
    }

    #[test]
    fn unknown_parts_fall_back_to_the_outline() {
        assert!(symbol_for("thorlabs:TR30", None, Some("post"), None).is_none());
        assert!(symbol_for("x:mount", None, Some("kinematic_mount"), None).is_none());
        assert!(symbol_for("x:odd", Some("no-such-kind"), None, None).is_none());
    }
}
