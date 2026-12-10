//! M7 A: copy, cut, paste and duplicate of whole sets (docs/M7-PLAN.md).

use std::collections::{HashMap, HashSet};

use lab_core::{Attach, Command, Document, LatticeIndex, Node, NodeId, Parent, compute_holes};

/// Fallback paste offset when the root's parent has no hole grid.
const FREE_STEP: f64 = 25.0;

/// The selected chain roots and all their descendants, in selection order (parents first within each chain).
pub fn copy(doc: &Document, selection: &[NodeId]) -> Vec<Node> {
    let mut seen: HashSet<NodeId> = HashSet::new();
    let mut out: Vec<Node> = Vec::new();
    for &id in selection {
        let root = doc.chain_root(id);
        if seen.contains(&root) {
            continue;
        }
        for nid in std::iter::once(root).chain(doc.descendants(root)) {
            if seen.insert(nid)
                && let Some(n) = doc.node(nid)
            {
                out.push(n.clone());
            }
        }
    }
    out
}

/// Fresh ids, parents remapped inside the list, roots moved one hole pitch in +X (`Hole { i + 1 }`,
/// `Free` roots +pitch, 25 mm without a grid; a root whose next hole does not exist becomes `Free`
/// at the same pose). Returns the command and the new root ids.
pub fn paste(doc: &Document, nodes: &[Node]) -> Option<(Command, Vec<NodeId>)> {
    let mut next = doc.next_free_id();
    let mut map: HashMap<NodeId, NodeId> = HashMap::new();
    let mut out = Vec::new();
    let mut roots = Vec::new();
    for n in nodes {
        let mut node = n.clone();
        match n.parent {
            // Inside the copied set: follow the remapped parent (dropped if its parent was).
            Parent::Node(p) if nodes.iter().any(|m| m.id == p) => match map.get(&p) {
                Some(&np) => node.parent = Parent::Node(np),
                None => continue,
            },
            Parent::Node(p) if doc.node(p).is_none() => continue,
            Parent::Platform(p) => {
                let platform = doc.platform(p)?;
                let holes = compute_holes(platform).ok();
                let pitch = holes.as_ref().map(|h| h.pitch.x).filter(|x| *x > 0.0).unwrap_or(FREE_STEP);
                if let Attach::Hole { hole } = node.attach {
                    let next = LatticeIndex { i: hole.i + 1, j: hole.j };
                    node.attach = if holes.is_some_and(|h| h.contains(next)) { Attach::Hole { hole: next } } else { Attach::Free };
                }
                node.position.x += pitch;
                roots.push(NodeId(next));
            }
            _ => {
                node.position.x += FREE_STEP;
                roots.push(NodeId(next));
            }
        }
        node.id = NodeId(next);
        map.insert(n.id, node.id);
        next += 1;
        out.push(node);
    }
    (!out.is_empty()).then(|| (Command::PlaceAssembly { nodes: out }, roots))
}

/// POLA-203: `copy` output made position-free: the first root becomes the anchor at hole (0,0)
/// (or the origin when it is not on a hole); other roots keep their offset from it.
pub fn bundle_nodes(mut nodes: Vec<Node>) -> Vec<Node> {
    let ids: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
    let is_root = |n: &Node| !matches!(n.parent, Parent::Node(p) if ids.contains(&p));
    let Some(anchor) = nodes.first().cloned() else { return nodes };
    let anchor_hole = match anchor.attach {
        Attach::Hole { hole } => Some(hole),
        _ => None,
    };
    for n in nodes.iter_mut().filter(|n| is_root(n)) {
        n.position -= anchor.position;
        match (&mut n.attach, anchor_hole) {
            (Attach::Hole { hole }, Some(a)) => {
                hole.i -= a.i;
                hole.j -= a.j;
            }
            (attach @ Attach::Hole { .. }, None) => *attach = Attach::Free,
            _ => {}
        }
    }
    nodes
}

pub use lab_app::bundle::place_bundle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_remaps_a_hole_set() {
        let mut doc = lab_core::sample::demo_document();
        let mut root = doc.nodes.iter().find(|n| matches!(n.parent, Parent::Platform(_))).expect("demo has a part on a platform").clone();
        root.attach = Attach::Hole { hole: lab_core::LatticeIndex { i: 3, j: 4 } };
        root.id = NodeId(doc.allocate_id());
        doc.nodes.push(root.clone());
        // A 5-node mated chain under it.
        let mut parent = root.id;
        for _ in 0..4 {
            let mut child = root.clone();
            child.id = NodeId(doc.allocate_id());
            child.parent = Parent::Node(parent);
            child.attach = Attach::Mate { self_conn: "a".into(), parent_conn: "b".into(), slide: 0.0, twist: 0.0 };
            parent = child.id;
            doc.nodes.push(child);
        }
        let root = &root;
        let Attach::Hole { hole } = root.attach.clone() else { unreachable!() };
        let copied = copy(&doc, &[*doc.descendants(root.id).last().unwrap()]);
        assert_eq!(copied.len(), 1 + doc.descendants(root.id).len());
        let (Command::PlaceAssembly { nodes }, roots) = paste(&doc, &copied).unwrap() else { panic!() };
        assert_eq!(nodes.len(), copied.len());
        assert!(nodes.iter().all(|n| doc.node(n.id).is_none()));
        assert_eq!(roots, vec![nodes[0].id]);
        assert_eq!(nodes[0].attach, Attach::Hole { hole: lab_core::LatticeIndex { i: hole.i + 1, j: hole.j } });
        for n in &nodes[1..] {
            let Parent::Node(p) = n.parent else { panic!() };
            assert!(nodes.iter().any(|m| m.id == p));
        }
    }

    #[test]
    fn paste_at_the_last_column_does_not_point_at_a_missing_hole() {
        let mut doc = lab_core::sample::demo_document();
        let mut root = doc.nodes.iter().find(|n| matches!(n.parent, Parent::Platform(_))).unwrap().clone();
        let Parent::Platform(plat) = root.parent else { unreachable!() };
        let holes = compute_holes(doc.platform(plat).unwrap()).unwrap();
        let last = holes.iter().max_by_key(|h| h.i).unwrap();
        assert!(!holes.contains(LatticeIndex { i: last.i + 1, j: last.j }));
        root.attach = Attach::Hole { hole: last };
        root.id = NodeId(doc.allocate_id());
        doc.nodes.push(root.clone());
        let (Command::PlaceAssembly { nodes }, _) = paste(&doc, &[root.clone()]).unwrap() else { panic!() };
        assert_eq!(nodes[0].attach, Attach::Free);
        assert!(nodes[0].position.x > root.position.x, "same pose, shifted one pitch");
    }

    #[test]
    fn bundle_roots_past_the_plate_are_freed() {
        let doc = lab_core::sample::demo_document();
        let template = doc.nodes.iter().find(|n| matches!(n.parent, Parent::Platform(_))).unwrap().clone();
        let Parent::Platform(plat) = template.parent else { unreachable!() };
        let holes = compute_holes(doc.platform(plat).unwrap()).unwrap();
        let last = holes.iter().max_by_key(|h| h.i).unwrap();
        let mut nodes = vec![
            Node { attach: Attach::Hole { hole: last }, ..template.clone() },
            Node { attach: Attach::Hole { hole: LatticeIndex { i: last.i + 1, j: last.j } }, ..template },
        ];
        lab_app::bundle::free_missing_holes(&mut nodes, Some(&holes));
        assert_eq!(nodes[0].attach, Attach::Hole { hole: last });
        assert_eq!(nodes[1].attach, Attach::Free);
    }

    #[test]
    fn bundle_saved_at_3_4_lands_at_10_2() {
        use lab_core::LatticeIndex;
        let mut doc = lab_core::sample::demo_document();
        let mut root = doc.nodes.iter().find(|n| matches!(n.parent, Parent::Platform(_))).expect("demo has a part on a platform").clone();
        root.attach = Attach::Hole { hole: LatticeIndex { i: 3, j: 4 } };
        root.id = NodeId(doc.allocate_id());
        doc.nodes.push(root.clone());
        let mut parent = root.id;
        for _ in 0..2 {
            let mut child = root.clone();
            child.id = NodeId(doc.allocate_id());
            child.parent = Parent::Node(parent);
            child.attach = Attach::Mate { self_conn: "a".into(), parent_conn: "b".into(), slide: 0.0, twist: 0.0 };
            parent = child.id;
            doc.nodes.push(child);
        }
        let saved = bundle_nodes(copy(&doc, &[parent]));
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0].attach, Attach::Hole { hole: LatticeIndex { i: 0, j: 0 } });
        let target = doc.platforms.last().unwrap().id;
        let drop = Attach::Hole { hole: LatticeIndex { i: 10, j: 2 } };
        let at = lab_core::glam::DVec3::new(250.0, 50.0, 0.0);
        let next = doc.next_free_id();
        let (nodes, skipped) = place_bundle(&saved, next, Parent::Platform(target), &drop, at, |_| true);
        assert_eq!((nodes.len(), skipped), (3, 0));
        assert!(nodes.iter().all(|n| doc.node(n.id).is_none()));
        assert_eq!(nodes[0].parent, Parent::Platform(target));
        assert_eq!(nodes[0].attach, drop);
        assert_eq!(nodes[0].position, at);
        assert_eq!(nodes[1].parent, Parent::Node(nodes[0].id));
        assert_eq!(nodes[2].parent, Parent::Node(nodes[1].id));
        // A missing middle part drops it and its child.
        let (nodes, skipped) = place_bundle(&saved, next, Parent::Platform(target), &drop, at, |n| n.id != saved[1].id);
        assert_eq!((nodes.len(), skipped), (1, 2));
    }

    fn test_node(template: &Node, id: u64, parent: Parent, attach: Attach) -> Node {
        Node { id: NodeId(id), parent, attach, ..template.clone() }
    }

    #[test]
    fn copy_constrained_child_before_root_no_duplicates() {
        let demo = lab_core::sample::demo_document();
        let template = demo.nodes.first().expect("demo has a node");
        let mut doc = Document::new("Copy");
        doc.nodes.push(test_node(template, 1, Parent::Room, Attach::Free));
        doc.nodes.push(test_node(template, 2, Parent::Node(NodeId(1)), Attach::Constrained { constraints: Vec::new() }));
        doc.nodes.push(test_node(template, 3, Parent::Node(NodeId(2)), Attach::Constrained { constraints: Vec::new() }));
        doc.nodes.push(test_node(template, 9, Parent::Room, Attach::Free));

        let copied = copy(&doc, &[NodeId(3), NodeId(1), NodeId(9)]);
        let ids: Vec<NodeId> = copied.iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![NodeId(1), NodeId(2), NodeId(3), NodeId(9)]);
    }

    #[test]
    fn bundle_of_whole_chain_from_bottom_part() {
        use lab_core::LatticeIndex;
        let demo = lab_core::sample::demo_document();
        let template = demo.nodes.iter().find(|n| matches!(n.parent, Parent::Platform(_))).expect("demo has a part on a platform");
        let plat = template.parent;
        let mut doc = Document::new("Chain");
        doc.nodes.push(test_node(template, 1, plat, Attach::Hole { hole: LatticeIndex { i: 2, j: 3 } }));
        doc.nodes.push(test_node(
            template,
            2,
            Parent::Node(NodeId(1)),
            Attach::Mate { self_conn: "a".into(), parent_conn: "b".into(), slide: 0.0, twist: 0.0 },
        ));
        doc.nodes.push(test_node(template, 3, Parent::Node(NodeId(2)), Attach::Constrained { constraints: Vec::new() }));
        doc.nodes.push(test_node(template, 4, Parent::Node(NodeId(3)), Attach::Constrained { constraints: Vec::new() }));
        doc.nodes.push(test_node(template, 5, Parent::Node(NodeId(4)), Attach::Constrained { constraints: Vec::new() }));

        let copied = copy(&doc, &[NodeId(5)]);
        assert_eq!(copied.len(), 5);
        assert_eq!(copied.iter().map(|n| n.id).collect::<Vec<_>>(), vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4), NodeId(5)]);
    }
}
