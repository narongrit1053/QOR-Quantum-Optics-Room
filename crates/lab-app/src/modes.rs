//! Quantum-circuit export: the optical modes of a setup, its elements in beam order, and, when the
//! setup is linear and lossless, the overall transfer matrix. See `docs/MODES-FORMAT.md`.
//!
//! A *path* is a beam between two elements (beams that leave one element in the same direction
//! towards the same element are one path, so interfering arms meet). Every path carries two modes,
//! H (lab horizontal) and V. The matrix is found by tracing H and V light from each source through
//! the real optics, so wave plates, splitters and mirror flips are exactly what the viewport shows.

use std::collections::HashMap;
use std::f64::consts::TAU;

use lab_catalog::Catalog;
use lab_core::model::Document;
use lab_core::part::ParamValue;
use lab_optics::{horizontal, scene, trace, Field, Polarization, Port, PortKind, Segment, Source, Trace};
use serde_json::{json, Value};

type C = (f64, f64);

/// Segments join when their ends are this close (mm).
const JOIN: f64 = 1e-6;
/// Columns of the matrix are unit and orthogonal within this.
const TOL: f64 = 1e-5;

/// What the exporter needs to know about a node besides its optics.
#[derive(Clone, Debug)]
pub struct NodeInfo {
    pub name: String,
    pub part: String,
    /// Catalog kind of its first optical port ("detector", "fiber", "dump", ...).
    pub kind: String,
    /// Detector efficiency 0 to 1 (`detector_efficiency` parameter, default 1); not part of the trace.
    pub efficiency: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    from: (u64, String),
    to: Option<(u64, String)>,
    dir: [i32; 3],
    wavelength_pm: u64,
}

fn len(s: &Segment) -> f64 {
    s.start.distance(s.end)
}

/// The segment each one continues from, found from the trace alone: it ends where the child starts
/// (or at the fiber coupler the child is relaunched from) and the optical path carries on.
fn parents(t: &Trace, ports: &[Port]) -> Vec<Option<usize>> {
    let linked = |a: &Segment, b: &Segment| {
        let Some((n, p)) = &a.hit else { return false };
        let link = ports.iter().find(|q| q.node == *n && q.port == *p).and_then(|q| q.link);
        link.is_some_and(|(to, _)| ports.iter().any(|q| q.node == to && q.kind == PortKind::Stop && q.origin.distance(b.start) < JOIN))
    };
    (0..t.segments.len())
        .map(|j| {
            (0..j).rev().find(|&k| {
                let (a, b) = (&t.segments[k], &t.segments[j]);
                a.source == b.source
                    && a.hit.is_some()
                    && (a.end.distance(b.start) < JOIN || linked(a, b))
                    && (a.path_start + len(a) - b.path_start).abs() < JOIN
            })
        })
        .collect()
}

fn keys(t: &Trace, parent: &[Option<usize>], wavelength: &dyn Fn(u64) -> f64) -> Vec<Key> {
    t.segments
        .iter()
        .zip(parent)
        .map(|(s, p)| {
            let from = p.and_then(|p| t.segments[p].hit.clone()).map_or((s.source.0, String::new()), |(n, port)| (n.0, port));
            let d = (s.end - s.start).normalize_or_zero() * 1000.0;
            Key {
                from,
                to: s.hit.as_ref().map(|(n, p)| (n.0, p.clone())),
                dir: [d.x.round() as i32, d.y.round() as i32, d.z.round() as i32],
                wavelength_pm: (wavelength(s.source.0) * 1000.0).round() as u64,
            }
        })
        .collect()
}

/// H and V components of the field at the end of `s`, with the propagation phase `e^{ikL}` of the whole
/// optical path (time dependence e^{-iωt}, as in the optics).
fn amplitude(f: &Field, s: &Segment, wavelength_nm: f64) -> [C; 2] {
    let d = (s.end - s.start).normalize_or_zero();
    let h = horizontal(d, s.frame_x);
    let v = d.cross(h);
    let phase = if wavelength_nm > 0.0 { TAU * (s.path_start + len(s)) * 1e6 / wavelength_nm } else { 0.0 };
    let (c, s) = (phase.cos(), phase.sin());
    let rot = |(re, im): C| (re * c - im * s, re * s + im * c);
    [rot(f.dot(h)), rot(f.dot(v))]
}

fn kind_name(k: PortKind, info: &NodeInfo) -> String {
    match k {
        PortKind::Source => "source",
        PortKind::Mirror => "mirror",
        PortKind::Lens => "lens",
        PortKind::Bs => "beam_splitter",
        PortKind::Pbs => "polarizing_beam_splitter",
        PortKind::Hwp => "half_wave_plate",
        PortKind::Qwp => "quarter_wave_plate",
        PortKind::Isolator => "isolator",
        PortKind::Polarizer => "polarizer",
        PortKind::Dichroic => "dichroic_mirror",
        PortKind::Aom => "aom",
        PortKind::Pass | PortKind::Stop => return info.kind.clone(),
    }
    .into()
}

fn params(p: &Port, info: &NodeInfo) -> Value {
    match p.kind {
        PortKind::Bs => json!({"reflectance": p.ratio, "transmittance": 1.0 - p.ratio}),
        PortKind::Pbs => json!({"transmits": "component in the plane of incidence", "reflects": "component perpendicular to the plane of incidence"}),
        PortKind::Hwp => json!({"angle_deg": p.angle_deg, "retardance_deg": 180.0}),
        PortKind::Qwp => json!({"angle_deg": p.angle_deg, "retardance_deg": 90.0}),
        PortKind::Polarizer | PortKind::Isolator => json!({"angle_deg": p.angle_deg}),
        PortKind::Lens => json!({"focal_length_mm": p.focal_length}),
        PortKind::Dichroic => json!({"cutoff_nm": p.cutoff_nm, "reflects": if p.reflect_above { "above the cutoff" } else { "below the cutoff" }}),
        PortKind::Aom => json!({"efficiency": p.ratio, "deflection_deg": p.angle_deg}),
        PortKind::Stop if info.kind == "detector" => json!({"efficiency": info.efficiency}),
        _ => json!({}),
    }
}

fn mode_ids(path: usize) -> [String; 2] {
    [format!("p{path}:H"), format!("p{path}:V")]
}

/// The export of `sources` and `ports`; `info` names each node.
pub fn export_scene(title: &str, sources: &[Source], ports: &[Port], info: &dyn Fn(u64) -> NodeInfo) -> Value {
    // Trace the full {H (0°), V (90°)} polarization basis so waveplates + polarizers/PBS never hide an arm.
    let runs: Vec<Trace> = [0.0, 90.0]
        .into_iter()
        .map(|az| {
            let probe: Vec<Source> = sources
                .iter()
                .map(|s| Source { pol: Polarization { azimuth_deg: az, ellipticity_deg: 0.0 }, ..s.clone() })
                .collect();
            trace(&probe, ports)
        })
        .collect();
    let wavelength = |node: u64| sources.iter().find(|s| s.node.0 == node).map_or(0.0, |s| s.wavelength_nm);

    // Paths and element order, merged across both basis polarizations.
    let mut path_of: HashMap<Key, usize> = HashMap::new();
    let mut paths: Vec<(Key, bool)> = Vec::new();
    let mut path_json: Vec<Value> = Vec::new();
    let mut order: Vec<(u64, Option<&Port>)> = sources.iter().map(|s| (s.node.0, None)).collect();
    let name = |n: u64| info(n).name;

    for t in &runs {
        let parent = parents(t, ports);
        let key = keys(t, &parent, &wavelength);
        for (i, (s, k)) in t.segments.iter().zip(key).enumerate() {
            let seg_has_child = parent.contains(&Some(i));
            if let std::collections::hash_map::Entry::Vacant(e) = path_of.entry(k.clone()) {
                let idx = paths.len();
                e.insert(idx);
                paths.push((k.clone(), seg_has_child));
                let nm = wavelength(s.source.0);
                let d = (s.end - s.start).normalize_or_zero();
                path_json.push(json!({
                    "id": format!("p{idx}"),
                    "source": name(s.source.0),
                    "from": name(k.from.0),
                    "to": k.to.as_ref().map(|(to, _)| name(*to)),
                    "wavelength_nm": nm,
                    "direction": [d.x, d.y, d.z],
                    "start_mm": [s.start.x, s.start.y, s.start.z],
                    "length_mm": len(s),
                    "path_length_before_mm": s.path_start,
                    "phase_rad": if nm > 0.0 { (TAU * len(s) * 1e6 / nm).rem_euclid(TAU) } else { 0.0 },
                    "modes": mode_ids(idx),
                }));
            } else {
                let idx = path_of[&k];
                paths[idx].1 |= seg_has_child;
            }
            if let Some((hit_node, p)) = &s.hit
                && !order.iter().any(|(o, _)| *o == hit_node.0)
            {
                order.push((hit_node.0, ports.iter().find(|q| q.node == *hit_node && q.port == *p)));
            }
        }
    }
    let modes: Vec<Value> = (0..paths.len())
        .flat_map(|n| mode_ids(n).into_iter().zip(["H", "V"]).map(move |(id, pol)| json!({"id": id, "path": format!("p{n}"), "polarization": pol})))
        .collect();

    // Elements: sources, then every node a beam ends on, in the order the beams reach them.
    let mut elements: Vec<Value> = Vec::new();
    for (node, port) in order {
        let i = info(node);
        let ins: Vec<String> = (0..paths.len()).filter(|&n| paths[n].0.to.as_ref().is_some_and(|(t, _)| *t == node)).flat_map(mode_ids).collect();
        let outs: Vec<String> = (0..paths.len()).filter(|&n| paths[n].0.from.0 == node).flat_map(mode_ids).collect();
        let (kind, params) = match port {
            Some(p) => (kind_name(p.kind, &i), params(p, &i)),
            None => ("source".to_owned(), json!({})),
        };
        elements.push(json!({"node": node, "name": i.name, "part": i.part, "kind": kind, "params": params, "inputs": ins, "outputs": outs}));
    }

    // Inputs: the first path of each source. Outputs: paths nothing continues from.
    let input_paths: Vec<usize> = (0..paths.len()).filter(|&n| paths[n].0.from.1.is_empty()).collect();
    let output_paths: Vec<usize> = (0..paths.len()).filter(|&n| !paths[n].1).collect();
    let row_of: HashMap<&Key, usize> = output_paths.iter().enumerate().map(|(r, &n)| (&paths[n].0, r)).collect();
    let inputs: Vec<String> = input_paths.iter().flat_map(|&n| mode_ids(n)).collect();
    let outputs: Vec<String> = output_paths.iter().flat_map(|&n| mode_ids(n)).collect();

    // Matrix: one column per input mode, found by tracing it through the optics.
    let mut columns: Vec<Vec<C>> = Vec::new();
    let mut lost = 0.0_f64;
    for &n in &input_paths {
        let node = paths[n].0.from.0;
        for azimuth in [0.0, 90.0] {
            let src: Vec<Source> = sources.iter().filter(|s| s.node.0 == node).map(|s| Source { pol: Polarization { azimuth_deg: azimuth, ellipticity_deg: 0.0 }, ..s.clone() }).collect();
            let c = trace(&src, ports);
            let cp = parents(&c, ports);
            let ck = keys(&c, &cp, &wavelength);
            let mut col = vec![(0.0, 0.0); outputs.len()];
            for (i, s) in c.segments.iter().enumerate() {
                if cp.contains(&Some(i)) {
                    continue;
                }
                let Some(&r) = row_of.get(&ck[i]) else {
                    lost += s.power;
                    continue;
                };
                for (pol, a) in amplitude(&s.field, s, wavelength(node)).into_iter().enumerate() {
                    col[2 * r + pol].0 += a.0;
                    col[2 * r + pol].1 += a.1;
                }
            }
            columns.push(col);
        }
    }
    let efficient = elements
        .iter()
        .filter(|e| e["kind"] == "detector")
        .all(|e| e["params"]["efficiency"].as_f64().is_none_or(|x| x >= 1.0 - TOL));
    let dot = |a: &[C], b: &[C]| a.iter().zip(b).fold((0.0, 0.0), |s, (x, y)| (s.0 + x.0 * y.0 + x.1 * y.1, s.1 + x.0 * y.1 - x.1 * y.0));
    let orthonormal = columns.iter().enumerate().all(|(i, a)| {
        columns.iter().enumerate().all(|(j, b)| {
            let (re, im) = dot(a, b);
            (re - f64::from(i == j)).abs() < TOL && im.abs() < TOL
        })
    });
    let reason = if lost > TOL {
        Some("some light leaves the traced paths (blocked, too weak, or it left the setup)")
    } else if !efficient {
        Some("a detector has an efficiency below 1")
    } else if !orthonormal {
        Some("light is lost or absorbed (polarizer, isolator, dichroic, or an unequal split between modes)")
    } else if columns.is_empty() {
        Some("the setup has no beam")
    } else {
        None
    };
    let unitary = reason.is_none().then(|| {
        let at = |f: fn(C) -> f64| -> Vec<Vec<f64>> { (0..outputs.len()).map(|r| columns.iter().map(|c| f(c[r])).collect()).collect() };
        json!({"rows": outputs, "columns": inputs, "real": at(|c| c.0), "imag": at(|c| c.1), "square": outputs.len() == inputs.len()})
    });
    json!({
        "format": "labsetup-modes",
        "version": 1,
        "title": title,
        "conventions": {
            "polarization": "H is the lab horizontal for the beam direction, V = direction x H",
            "phase": "time dependence exp(-i w t); a beam of optical path L gains exp(+i 2 pi L / wavelength)",
            "matrix": "output = U * input; rows are output modes, columns are input modes; element [r][c] = real[r][c] + i*imag[r][c]",
        },
        "paths": path_json,
        "modes": modes,
        "elements": elements,
        "inputs": inputs,
        "outputs": outputs,
        "linear": true,
        "lossless": reason.is_none(),
        "lossless_note": reason,
        "unitary": unitary,
    })
}

/// The export of `doc`. Mesh blockers are not considered (the same as `validate --physics`).
pub fn export(doc: &Document, catalog: &Catalog) -> Value {
    let part = |id: &str| catalog.get(id).cloned();
    let (sources, ports) = scene(doc, &part);
    let info = |id: u64| {
        let node = doc.nodes.iter().find(|n| n.id.0 == id);
        let def = node.and_then(|n| catalog.get(&n.part));
        NodeInfo {
            name: node.map_or_else(|| id.to_string(), |n| n.name.clone()),
            part: node.map(|n| n.part.clone()).unwrap_or_default(),
            kind: def.and_then(|d| d.optical_ports.first()).map(|p| p.kind.clone()).unwrap_or_default(),
            efficiency: node.and_then(|n| n.params.get("detector_efficiency")).and_then(ParamValue::as_f64).map_or(1.0, |e| e.clamp(0.0, 1.0)),
        }
    };
    export_scene(&doc.name, &sources, &ports, &info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_core::glam::{DQuat, DVec3};
    use lab_core::model::NodeId;

    fn port(node: u64, kind: PortKind, at: DVec3, normal: DVec3) -> Port {
        Port {
            node: NodeId(node),
            port: "p".into(),
            kind,
            origin: at,
            normal: normal.normalize(),
            radius: 12.7,
            focal_length: None,
            angle_deg: 0.0,
            ratio: 0.5,
            cutoff_nm: 0.0,
            reflect_above: false,
            link: None,
            frame_x: DVec3::X,
        }
    }

    fn info(id: u64) -> NodeInfo {
        let (name, kind) = match id {
            1 => ("Laser", "source"),
            2 => ("BS1", "bs"),
            3 => ("M1", "mirror"),
            4 => ("M2", "mirror"),
            5 => ("BS2", "bs"),
            6 => ("D1", "detector"),
            _ => ("D2", "detector"),
        };
        NodeInfo { name: name.into(), part: format!("test:{name}"), kind: kind.into(), efficiency: 1.0 }
    }

    /// A Mach-Zehnder: laser, BS1, mirrors M1 (upper arm) and M2 (lower arm, `delta` mm longer), BS2, D1 and D2.
    fn mach_zehnder(delta: f64, pol: f64) -> Value {
        let (a, b) = (DVec3::new(1.0, -1.0, 0.0), DVec3::new(-1.0, 1.0, 0.0));
        let ports = vec![
            port(1, PortKind::Source, DVec3::ZERO, DVec3::X),
            port(2, PortKind::Bs, DVec3::new(100.0, 0.0, 0.0), a),
            port(3, PortKind::Mirror, DVec3::new(100.0, 100.0, 0.0), b),
            port(4, PortKind::Mirror, DVec3::new(200.0 + delta, 0.0, 0.0), a),
            port(5, PortKind::Bs, DVec3::new(200.0, 100.0, 0.0), a),
            port(6, PortKind::Stop, DVec3::new(300.0, 100.0, 0.0), DVec3::X),
            port(7, PortKind::Stop, DVec3::new(200.0, 200.0, 0.0), DVec3::Y),
        ];
        let source = Source {
            node: NodeId(1),
            origin: DVec3::ZERO,
            dir: DVec3::X,
            wavelength_nm: 780.0,
            waist_mm: 0.5,
            m2: 1.0,
            pol: Polarization { azimuth_deg: pol, ellipticity_deg: 0.0 },
            frame_x: DVec3::Y,
        };
        export_scene("Mach-Zehnder", &[source], &ports, &info)
    }

    /// Power of the first column (H input) that reaches the two detectors: (D1, D2).
    fn detector_power(v: &Value) -> (f64, f64) {
        let u = &v["unitary"];
        let power = |name: &str| -> f64 {
            let path_to = |id: &str| {
                let p = id.split(':').next().unwrap();
                v["paths"].as_array().unwrap().iter().find(|x| x["id"] == p).unwrap()["to"] == name
            };
            u["rows"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, id)| path_to(id.as_str().unwrap()))
                .map(|(r, _)| u["real"][r][0].as_f64().unwrap().powi(2) + u["imag"][r][0].as_f64().unwrap().powi(2))
                .sum()
        };
        (power("D1"), power("D2"))
    }

    #[test]
    fn mach_zehnder_lists_modes_and_elements_in_beam_order() {
        let v = mach_zehnder(0.0, 0.0);
        let names: Vec<&str> = v["elements"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names[..2], ["Laser", "BS1"]);
        assert!(["M1", "M2", "BS2", "D1", "D2"].iter().all(|n| names.contains(n)), "{names:?}");
        let bs1 = v["elements"].as_array().unwrap().iter().find(|e| e["name"] == "BS1").unwrap();
        assert_eq!(bs1["kind"], "beam_splitter");
        assert_eq!(bs1["params"]["reflectance"], 0.5);
        assert_eq!(bs1["inputs"].as_array().unwrap().len(), 2, "one path in, H and V");
        assert_eq!(bs1["outputs"].as_array().unwrap().len(), 4, "two paths out, H and V");
        // The two arms join into one path per detector, so the outputs are 2 detectors x (H, V).
        assert_eq!(v["outputs"].as_array().unwrap().len(), 4);
        assert_eq!(v["inputs"].as_array().unwrap().len(), 2);
        assert_eq!(v["lossless"], true, "{}", v["lossless_note"]);
    }

    #[test]
    fn mach_zehnder_matrix_is_lossless_and_follows_the_path_difference() {
        let balanced = detector_power(&mach_zehnder(0.0, 0.0));
        assert!((balanced.0 + balanced.1 - 1.0).abs() < 1e-6, "{balanced:?}");
        assert!(balanced.0.max(balanced.1) > 0.999, "equal arms send everything to one port: {balanced:?}");
        // A half-wavelength longer lower arm (the mirror moves half a wavelength along x) swaps the ports.
        let shifted = detector_power(&mach_zehnder(780e-6 / 2.0, 0.0));
        assert!((shifted.0 + shifted.1 - 1.0).abs() < 1e-6, "{shifted:?}");
        assert!(shifted.0 > 0.999 && balanced.1 > 0.999 || shifted.1 > 0.999 && balanced.0 > 0.999, "{balanced:?} -> {shifted:?}");
        // A quarter wavelength splits the light evenly.
        let quarter = detector_power(&mach_zehnder(780e-6 / 4.0, 0.0));
        assert!((quarter.0 - 0.5).abs() < 1e-3, "{quarter:?}");
    }

    #[test]
    fn the_matrix_is_an_isometry_with_unit_columns() {
        let v = mach_zehnder(1e-4, 0.0);
        let u = &v["unitary"];
        let (re, im) = (u["real"].as_array().unwrap(), u["imag"].as_array().unwrap());
        for c in 0..2 {
            let norm: f64 = (0..re.len()).map(|r| re[r][c].as_f64().unwrap().powi(2) + im[r][c].as_f64().unwrap().powi(2)).sum();
            assert!((norm - 1.0).abs() < 1e-6, "column {c}: {norm}");
        }
        assert_eq!(u["square"], false);
    }

    #[test]
    fn a_polarizer_makes_the_setup_lossy_so_there_is_no_matrix() {
        let ports = vec![
            port(1, PortKind::Source, DVec3::ZERO, DVec3::X),
            Port { angle_deg: 0.0, ..port(2, PortKind::Polarizer, DVec3::new(100.0, 0.0, 0.0), DVec3::X) },
            port(6, PortKind::Stop, DVec3::new(200.0, 0.0, 0.0), DVec3::X),
        ];
        let source = Source {
            node: NodeId(1),
            origin: DVec3::ZERO,
            dir: DVec3::X,
            wavelength_nm: 780.0,
            waist_mm: 0.5,
            m2: 1.0,
            pol: Polarization::default(),
            frame_x: DVec3::Y,
        };
        let v = export_scene("P", &[source], &ports, &info);
        assert_eq!(v["lossless"], false);
        assert!(v["unitary"].is_null());
        assert_eq!(v["elements"][1]["kind"], "polarizer");
    }

    #[test]
    fn two_source_mach_zehnder_is_square_unitary() {
        let (a, b) = (DVec3::new(1.0, -1.0, 0.0), DVec3::new(-1.0, 1.0, 0.0));
        let ports = vec![
            port(1, PortKind::Source, DVec3::ZERO, DVec3::X),
            port(8, PortKind::Source, DVec3::new(100.0, -100.0, 0.0), DVec3::Y),
            port(2, PortKind::Bs, DVec3::new(100.0, 0.0, 0.0), a),
            port(3, PortKind::Mirror, DVec3::new(100.0, 100.0, 0.0), b),
            port(4, PortKind::Mirror, DVec3::new(200.0, 0.0, 0.0), a),
            port(5, PortKind::Bs, DVec3::new(200.0, 100.0, 0.0), a),
            port(6, PortKind::Stop, DVec3::new(300.0, 100.0, 0.0), DVec3::X),
            port(7, PortKind::Stop, DVec3::new(200.0, 200.0, 0.0), DVec3::Y),
        ];
        let src = |id, origin, dir, fx| Source {
            node: NodeId(id),
            origin,
            dir,
            wavelength_nm: 780.0,
            waist_mm: 0.5,
            m2: 1.0,
            pol: Polarization::default(),
            frame_x: fx,
        };
        let two_info = |id: u64| match id {
            8 => NodeInfo { name: "Laser2".into(), part: "test:Laser2".into(), kind: "source".into(), efficiency: 1.0 },
            other => info(other),
        };
        let v = export_scene(
            "MZ2",
            &[src(1, DVec3::ZERO, DVec3::X, DVec3::Y), src(8, DVec3::new(100.0, -100.0, 0.0), DVec3::Y, -DVec3::X)],
            &ports,
            &two_info,
        );
        assert_eq!(v["lossless"], true, "{}", v["lossless_note"]);
        let u = &v["unitary"];
        assert_eq!(u["square"], true);
        let (re, im) = (u["real"].as_array().unwrap(), u["imag"].as_array().unwrap());
        assert_eq!((re.len(), re[0].as_array().unwrap().len()), (4, 4));
        // Verify U U† = I as well as U† U = I.
        for r1 in 0..4 {
            for r2 in 0..4 {
                let mut sum_re = 0.0;
                let mut sum_im = 0.0;
                for c in 0..4 {
                    let (a_re, a_im) = (re[r1][c].as_f64().unwrap(), im[r1][c].as_f64().unwrap());
                    let (b_re, b_im) = (re[r2][c].as_f64().unwrap(), im[r2][c].as_f64().unwrap());
                    sum_re += a_re * b_re + a_im * b_im;
                    sum_im += a_im * b_re - a_re * b_im;
                }
                let want = if r1 == r2 { 1.0 } else { 0.0 };
                assert!((sum_re - want).abs() < 1e-5 && sum_im.abs() < 1e-5, "UU†[{r1},{r2}] = ({sum_re}, {sum_im})");
            }
        }
    }

    #[test]
    fn hwp_and_pbs_is_lossless_isometry_and_detector_efficiency_and_aom_work() {
        let hwp_pbs_ports = vec![
            port(1, PortKind::Source, DVec3::ZERO, DVec3::X),
            Port { angle_deg: 22.5, ..port(2, PortKind::Hwp, DVec3::new(100.0, 0.0, 0.0), DVec3::X) },
            port(3, PortKind::Pbs, DVec3::new(200.0, 0.0, 0.0), DVec3::new(1.0, -1.0, 0.0)),
            port(6, PortKind::Stop, DVec3::new(300.0, 0.0, 0.0), DVec3::X),
            port(7, PortKind::Stop, DVec3::new(200.0, 100.0, 0.0), DVec3::Y),
        ];
        let source = Source {
            node: NodeId(1),
            origin: DVec3::ZERO,
            dir: DVec3::X,
            wavelength_nm: 780.0,
            waist_mm: 0.5,
            m2: 1.0,
            pol: Polarization::default(),
            frame_x: DVec3::Y,
        };
        let v = export_scene("HWP-PBS", std::slice::from_ref(&source), &hwp_pbs_ports, &info);
        assert_eq!(v["lossless"], true, "{}", v["lossless_note"]);
        let (p1, p2) = detector_power(&v);
        assert!((p1 - 0.5).abs() < 1e-5 && (p2 - 0.5).abs() < 1e-5, "{p1}, {p2}");

        // Detector with efficiency 0.85 marks network lossy.
        let det_info = |id: u64| match id {
            6 => NodeInfo { efficiency: 0.85, ..info(6) },
            other => info(other),
        };
        let v_lossy = export_scene("DetEff", std::slice::from_ref(&source), &hwp_pbs_ports, &det_info);
        assert_eq!(v_lossy["lossless"], false);
        assert!(v_lossy["unitary"].is_null());
        assert!(v_lossy["elements"].as_array().unwrap().iter().any(|e| e["kind"] == "detector" && e["params"]["efficiency"] == 0.85));

        // Lossless AOM: efficiency 0.7 splits power into 0th and 1st order detectors, keeping unitarity.
        let dir1 = DQuat::from_rotation_z(5.0_f64.to_radians()) * DVec3::X;
        let aom_ports = vec![
            port(1, PortKind::Source, DVec3::ZERO, DVec3::X),
            Port { angle_deg: 5.0, ratio: 0.7, ..port(2, PortKind::Aom, DVec3::new(100.0, 0.0, 0.0), DVec3::X) },
            port(6, PortKind::Stop, DVec3::new(200.0, 0.0, 0.0), DVec3::X),
            port(7, PortKind::Stop, DVec3::new(100.0, 0.0, 0.0) + dir1 * 100.0, dir1),
        ];
        let v_aom = export_scene("AOM", &[source], &aom_ports, &info);
        assert_eq!(v_aom["lossless"], true, "{}", v_aom["lossless_note"]);
        assert!(!v_aom["unitary"].is_null());
    }
}
