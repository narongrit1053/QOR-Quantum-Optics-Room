//! Bill of materials rows and CSV: the project's parts grouped by vendor, part number and spec. Pure,
//! shared by the app's BOM export, the Parts List drawer and `labsetup-cli bom`.

use std::collections::BTreeMap;

use lab_catalog::Catalog;
use lab_core::model::{Document, NodeId, Platform, PlatformId};
use lab_core::outline::Outline;
use lab_core::part::ParamValue;
use lab_core::presets::{PRESETS, Preset};

pub struct BomRow {
    pub vendor: String,
    pub part_number: String,
    pub name: String,
    /// Node names that differ from the part's default name, sorted, joined with `, `.
    pub labels: String,
    pub spec: String,
    pub quantity: u32,
    /// Instance node ids grouped into this row (empty for platform rows).
    pub nodes: Vec<NodeId>,
    /// Platform ids grouped into this row (empty for node rows).
    pub platforms: Vec<PlatformId>,
    /// Product page URL from catalog metadata or Thorlabs part rule, empty when unknown.
    pub url: String,
    /// Stable per-part key (`vendor:part`, or `vendor:name` when unnumbered) for `stock.json`.
    pub stock_key: String,
}

fn fmt_param(value: &ParamValue) -> String {
    match value {
        ParamValue::Number(v) => v.to_string(),
        ParamValue::Text(s) => s.clone(),
        ParamValue::Flag(b) => b.to_string(),
    }
}

fn stock_key(vendor: &str, part_number: &str, name: &str) -> String {
    if part_number.is_empty() {
        format!("{vendor}:{name}")
    } else {
        format!("{vendor}:{part_number}")
    }
}

/// Matches a platform to a built-in preset when outline shape, dimensions, thickness, surface and
/// standard hole grid match within tolerance.
fn platform_preset(platform: &Platform) -> Option<&'static Preset> {
    let Outline::Rectangle { size } = &platform.outline else { return None };
    let grid = platform.hole_grid.as_ref().map(|g| g.standard())?;
    let (pw, pd) = (size.x, size.y);
    PRESETS.iter().find(|pr| {
        if pr.id == "custom" || pr.kind != platform.kind || pr.surface != platform.surface || pr.grid != grid {
            return false;
        }
        if (pr.thickness - platform.thickness).abs() > 0.5 {
            return false;
        }
        let (a, b) = pr.size;
        ((a - pw).abs() <= 0.5 && (b - pd).abs() <= 0.5) || ((a - pd).abs() <= 0.5 && (b - pw).abs() <= 0.5)
    })
}

/// One row per (vendor, part_number, spec); sorted by vendor, part number, spec. Pure.
pub fn rows(doc: &Document, catalog: &Catalog) -> Vec<BomRow> {
    let mut map: BTreeMap<(String, String, String), BomRow> = BTreeMap::new();
    let mut labels: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    let mut add = |vendor: String,
                   part_number: String,
                   name: String,
                   spec: String,
                   url: String,
                   label: Option<&str>,
                   node_id: Option<NodeId>,
                   platform_id: Option<PlatformId>| {
        let key = (vendor.clone(), part_number.clone(), spec.clone());
        if let Some(l) = label.filter(|l| *l != name) {
            labels.entry(key.clone()).or_default().push(l.to_string());
        }
        let stock_key = stock_key(&vendor, &part_number, &name);
        let row = map.entry(key).or_insert_with(|| BomRow {
            vendor,
            part_number,
            name,
            labels: String::new(),
            spec,
            quantity: 0,
            nodes: Vec::new(),
            platforms: Vec::new(),
            url: String::new(),
            stock_key,
        });
        row.quantity += 1;
        if let Some(id) = node_id {
            row.nodes.push(id);
        }
        if let Some(pid) = platform_id {
            row.platforms.push(pid);
        }
        if row.url.is_empty() && !url.is_empty() {
            row.url = url;
        }
    };
    for node in &doc.nodes {
        // Beams are drawn, not bought.
        let def = catalog.get(&node.part).or_else(|| legacy(&node.part).and_then(|id| catalog.get(id)));
        if node.part == "beam" || def.is_some_and(|d| d.category.starts_with("beam")) {
            continue;
        }
        let spec = node.params.iter().map(|(k, v)| format!("{k}={}", fmt_param(v))).collect::<Vec<_>>().join("; ");
        let id = node.part.split_once(':').map_or(node.part.as_str(), |(_, id)| id);
        match def {
            Some(def) => {
                let vendor = if def.vendor.is_empty() { "Generic".to_string() } else { def.vendor.clone() };
                let number = if def.part_number.is_empty() {
                    def.id.split_once(':').map_or(def.id.as_str(), |(_, id)| id).to_string()
                } else {
                    def.part_number.clone()
                };
                let url = def
                    .meta
                    .get("url")
                    .filter(|u| !u.is_empty())
                    .cloned()
                    .or_else(|| {
                        (vendor.eq_ignore_ascii_case("thorlabs") && !number.is_empty())
                            .then(|| crate::views::thorlabs_page(&number))
                    })
                    .unwrap_or_default();
                add(vendor, number, def.name.clone(), spec, url, Some(&node.name), Some(node.id), None);
            }
            None => add("Generic".into(), id.to_string(), readable(id), spec, String::new(), Some(&node.name), Some(node.id), None),
        }
    }
    for platform in &doc.platforms {
        let (min, max) = platform.outline.bounds();
        let size = format!("{}×{}", max.x - min.x, max.y - min.y);
        let spec = format!("{size}×{} mm", platform.thickness);
        let (vendor, part_number, url) = match platform_preset(platform) {
            Some(pr) => {
                if let Some(pn) = pr.hint.strip_prefix("Thorlabs ") {
                    ("Thorlabs".to_string(), pn.to_string(), crate::views::thorlabs_page(pn))
                } else {
                    ("Generic".to_string(), pr.id.to_string(), String::new())
                }
            }
            None => ("Generic".to_string(), String::new(), String::new()),
        };
        add(vendor, part_number, format!("{} {size}", platform.name), spec, url, None, None, Some(platform.id));
    }
    for (key, mut l) in labels {
        l.sort();
        if let Some(row) = map.get_mut(&key) {
            row.labels = l.join(", ");
        }
    }
    map.into_values().collect()
}

/// Built-in parts for the `generic:*` ids of older documents (the demo).
fn legacy(id: &str) -> Option<&'static str> {
    Some(match id {
        "generic:post-holder-40" => "thorlabs:PH40/M",
        "generic:base-25x75" => "thorlabs:BA1/M",
        "generic:kinematic-mount-1in" => "thorlabs:KM100/M",
        "generic:half-wave-plate-1in" => "generic:hwp-1in",
        "generic:lens-1in-f100" => "generic:lens-1in",
        _ => return None,
    })
}

/// `post-holder-40` → `Post holder 40`.
fn readable(id: &str) -> String {
    let text = id.replace(['-', '_'], " ");
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// One CSV field. A leading `=` `+` `-` `@`, tab or CR would run as a formula in a spreadsheet, so
/// such a field gets a `'` in front; then it is quoted when it holds `,` `"` or a line break.
pub(crate) fn field(text: &str) -> String {
    let guarded = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{text}") } else { text.to_string() };
    if guarded.contains([',', '"', '\n', '\r']) { format!("\"{}\"", guarded.replace('"', "\"\"")) } else { guarded }
}

/// RFC 4180: header `Vendor,Part number,Name,Labels,Spec,Quantity`, fields with `,` `"` or newlines
/// quoted, CRLF line ends, UTF-8 with BOM (Excel). Pure.
pub fn to_csv(rows: &[BomRow]) -> String {
    let mut out = String::from("\u{feff}Vendor,Part number,Name,Labels,Spec,Quantity\r\n");
    for r in rows {
        let q = r.quantity.to_string();
        let line = [&r.vendor, &r.part_number, &r.name, &r.labels, &r.spec, &q].map(|f| field(f)).join(",");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_core::glam::{DQuat, DVec2, DVec3};
    use lab_core::holes::HoleGrid;
    use lab_core::model::{Attach, Finish, Node, NodeId, Parent, PlatformKind, Shape, Support, Surface};
    use lab_core::outline::{Outline, OutlineCorner};
    use lab_core::part::{Geometry, PartDef};
    use lab_core::presets::{platform_from_preset, preset};

    fn def(id: &str, vendor: &str, number: &str, name: &str) -> PartDef {
        PartDef {
            id: id.into(),
            version: 1,
            vendor: vendor.into(),
            part_number: number.into(),
            name: name.into(),
            category: "x".into(),
            tags: vec![],
            geometry: Geometry::Mesh { asset: "a".into() },
            connectors: vec![],
            optical_ports: vec![],
            meta: Default::default(),
            features: Vec::new(),
        }
    }

    #[test]
    fn groups_and_quotes() {
        let catalog = Catalog::from_defs(vec![
            def("generic:post", "", "", "Post, 1\""),
            def("thorlabs:KM100", "Thorlabs", "KM100", "Mount"),
        ]);
        let mut doc = Document::new("t");
        let mut add = |part: &str, len: Option<f64>| {
            let mut n = Node {
                select_lock: false,
                note: String::new(),
                symbol_2d: None,
                id: NodeId(doc.nodes.len() as u64 + 1),
                name: if part == "thorlabs:KM100" { "Mount".into() } else { part.into() },
                part: part.into(),
                parent: Parent::Room,
                attach: Attach::Free,
                position: DVec3::ZERO,
                rotation: DQuat::IDENTITY,
                shape: Shape::Part,
                finish: Finish::Stainless,
                params: Default::default(),
                pickable: true,
                locked: false,
            };
            if let Some(l) = len {
                n.params.insert("length".into(), ParamValue::Number(l));
            }
            doc.nodes.push(n);
        };
        add("generic:post", Some(50.0));
        add("generic:post", Some(75.0));
        add("thorlabs:KM100", None);
        add("thorlabs:KM100", None);
        add("mystery:x", None);
        doc.nodes[3].name = "M3".into();
        let r = rows(&doc, &catalog);
        let km = r.iter().find(|r| r.part_number == "KM100").unwrap();
        assert_eq!(km.labels, "M3");
        assert_eq!(km.quantity, 2);
        assert_eq!(km.nodes, vec![NodeId(3), NodeId(4)]);
        assert_eq!(km.url, "https://www.thorlabs.com/item/KM100");
        assert_eq!(km.stock_key, "Thorlabs:KM100");
        assert_eq!(r.len(), 4);
        assert!(r.iter().any(|r| r.vendor == "Generic" && r.name == "X"));
        let csv = to_csv(&r);
        assert!(csv.contains("\"Post, 1\"\"\""));
        assert_eq!(field("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(field("@cmd"), "'@cmd");
        assert_eq!(field("\t-1"), "'\t-1");
        assert_eq!(field("+1,5"), "\"'+1,5\"");
        assert_eq!(field("Post"), "Post");
        assert!(csv.starts_with("\u{feff}Vendor,Part number,Name,Labels,Spec,Quantity\r\n"));
    }

    #[test]
    fn demo_has_no_beams_or_unknowns() {
        let catalog = Catalog::load_default().0;
        let mut doc = lab_core::sample::demo_document();
        let mut ph3 = doc.nodes.iter().find(|n| n.part != "beam").unwrap().clone();
        ph3.part = "thorlabs:PH3".into();
        ph3.params.clear();
        doc.nodes.push(ph3);
        let r = rows(&doc, &catalog);
        let seen: Vec<_> = r.iter().map(|r| (&r.vendor, &r.part_number, &r.name)).collect();
        assert!(r.iter().all(|r| r.vendor != "Unknown" && r.part_number != "beam"), "{seen:?}");
        assert!(r.iter().any(|r| r.vendor == "Thorlabs" && r.part_number == "PH3"), "{seen:?}");
        assert!(r.iter().any(|r| r.vendor == "Thorlabs" && r.part_number == "PH40/M"), "{seen:?}");
    }

    #[test]
    fn platforms_pick_up_preset_part_numbers_when_known() {
        let catalog = Catalog::default();
        let mut doc = Document::new("Platforms");
        doc.platforms.push(platform_from_preset(&doc, preset("bb-m-600x450").unwrap(), PlatformId(1), None));
        doc.platforms.push(platform_from_preset(&doc, preset("table-m-1200x900").unwrap(), PlatformId(2), None));
        doc.platforms.push(Platform {
            id: PlatformId(3),
            name: "Custom".into(),
            kind: PlatformKind::Custom,
            surface: Surface::Stainless,
            outline: Outline::Polygon {
                corners: [DVec2::ZERO, DVec2::new(300.0, 0.0), DVec2::new(300.0, 200.0), DVec2::new(0.0, 200.0)]
                    .into_iter()
                    .map(|point| OutlineCorner { point, radius: 0.0 })
                    .collect(),
            },
            thickness: 25.0,
            top_height: 25.0,
            position: DVec2::ZERO,
            rotation_z: 0.0,
            hole_grid: Some(HoleGrid::metric()),
            support: Support::Fixed,
            select_lock: false,
        });
        let r = rows(&doc, &catalog);
        let bb = r.iter().find(|x| x.platforms == vec![PlatformId(1)]).unwrap();
        assert_eq!((bb.vendor.as_str(), bb.part_number.as_str()), ("Thorlabs", "MB4560/M"));
        assert_eq!(bb.url, "https://www.thorlabs.com/item/MB4560_M");
        let tbl = r.iter().find(|x| x.platforms == vec![PlatformId(2)]).unwrap();
        assert_eq!((tbl.vendor.as_str(), tbl.part_number.as_str()), ("Generic", "table-m-1200x900"));
        let custom = r.iter().find(|x| x.platforms == vec![PlatformId(3)]).unwrap();
        assert_eq!((custom.vendor.as_str(), custom.part_number.as_str()), ("Generic", ""));
    }
}
