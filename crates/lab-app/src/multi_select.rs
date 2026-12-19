//! Pure multi-selection transitions: plain click, Ctrl+click toggle, Shift+click range,
//! and whole-group matching.

use lab_core::{Command, CommandError, Document, Group, GroupId, NodeId, PlatformId, SelectionTarget};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sel {
    pub primary: Option<SelectionTarget>,
    pub extra: Vec<NodeId>,
}

impl Sel {
    pub fn from_nodes(nodes: &[NodeId]) -> Self {
        let Some((&first, rest)) = nodes.split_first() else {
            return Self::default();
        };
        Self { primary: Some(SelectionTarget::Node(first)), extra: rest.to_vec() }
    }
}

pub fn chain_roots(doc: &Document, selected: &[NodeId]) -> Vec<NodeId> {
    let mut roots = Vec::new();
    for &id in selected {
        let root = doc.chain_root(id);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

pub fn next_group_name(doc: &Document) -> String {
    let mut n = 1usize;
    while doc.groups.iter().any(|g| g.name == format!("Group {n}")) {
        n += 1;
    }
    format!("Group {n}")
}

/// Right-click keeps an active multi-selection when hitting an already-selected node,
/// and otherwise selects the clicked target (clearing stale extras).
pub fn right_click(doc: &Document, prev: &Sel, hit: Option<SelectionTarget>) -> Sel {
    if let Some(SelectionTarget::Node(id)) = hit
        && (prev.primary == Some(SelectionTarget::Node(id)) || prev.extra.contains(&id))
    {
        return prev.clone();
    }
    click(doc, prev, hit)
}

pub fn make_group_command(doc: &Document, selected: &[NodeId]) -> (Command, Group) {
    let members = chain_roots(doc, selected);
    let group = Group {
        id: GroupId(doc.next_free_id()),
        name: next_group_name(doc),
        members,
    };
    (Command::AddGroup { group: group.clone(), index: None }, group)
}

pub fn is_whole_group(doc: &Document, sel: &Sel) -> Option<GroupId> {
    let SelectionTarget::Node(primary) = sel.primary? else {
        return None;
    };
    let group = doc.group_of(primary)?;
    let all_in_group = sel.extra.iter().all(|id| group.members.contains(id));
    let all_members_selected =
        group.members.iter().all(|m| *m == primary || sel.extra.contains(m));
    (all_in_group && all_members_selected).then_some(group.id)
}

pub fn click(doc: &Document, prev: &Sel, hit: Option<SelectionTarget>) -> Sel {
    let Some(target) = hit else {
        return Sel::default();
    };
    let SelectionTarget::Node(id) = target else {
        return Sel { primary: Some(target), extra: Vec::new() };
    };
    let root = doc.chain_root(id);
    if let Some(group) = doc.group_of(root) {
        if is_whole_group(doc, prev) == Some(group.id) {
            return Sel { primary: Some(SelectionTarget::Node(id)), extra: Vec::new() };
        }
        let extra = group.members.iter().copied().filter(|&m| m != root).collect();
        return Sel { primary: Some(SelectionTarget::Node(root)), extra };
    }
    Sel { primary: Some(SelectionTarget::Node(id)), extra: Vec::new() }
}

/// The whole stack `node` is in: its base first, then every part on it.
pub fn stack(doc: &Document, node: NodeId) -> Sel {
    let root = doc.chain_root(node);
    Sel { primary: Some(SelectionTarget::Node(root)), extra: doc.descendants(root) }
}

/// Slide commands for the other selected parts' stacks while `primary` slides by `delta` mm:
/// each stack's nearest sliding mate moves the same amount, within its own travel. Stacks
/// without a slide, locked parts and `primary` itself are skipped.
pub fn slide_others(
    doc: &Document,
    catalog: &lab_catalog::Catalog,
    primary: NodeId,
    delta: f64,
    selected: &[NodeId],
) -> Vec<Command> {
    let def = |n: &lab_core::Node| catalog.get(&n.part);
    let mut done = vec![primary];
    let mut out = Vec::new();
    for &id in selected {
        let Some(lab_mates::StackMove::Slide(t)) = lab_mates::stack_move(doc, def, id) else { continue };
        if done.contains(&t) {
            continue;
        }
        done.push(t);
        let Some(n) = doc.node(t).filter(|n| !n.locked) else { continue };
        let lab_core::Attach::Mate { slide, .. } = n.attach else { continue };
        if let Some((attach, position)) = lab_mates::slide_to(doc, def, n, slide + delta) {
            out.push(Command::SetAttach { id: t, parent: n.parent, attach, position, rotation: n.rotation });
        }
    }
    out
}

/// The hint for a selected stacked part: what a drag of it moves, and how to pick the stack.
pub fn stack_hint(doc: &Document, catalog: &lab_catalog::Catalog, sel: &Sel) -> Option<String> {
    let SelectionTarget::Node(id) = sel.primary? else { return None };
    let node = doc.node(id)?;
    let stacked = doc.chain_root(id) != id || doc.children(lab_core::Parent::Node(id)).next().is_some();
    if !stacked {
        return None;
    }
    if !sel.extra.is_empty() {
        return (*sel == stack(doc, id))
            .then(|| "Whole stack selected: drag its base to move it · click a part to pick just that part".into());
    }
    let name = |t: NodeId| doc.node(t).map_or(String::new(), |n| n.name.clone());
    let drag = match lab_mates::stack_move(doc, |n| catalog.get(&n.part), id)? {
        lab_mates::StackMove::Slide(t) if t == id => format!("Drag: {} slides up and down in its holder, within its travel", node.name),
        lab_mates::StackMove::Slide(t) => format!("Drag: moves up and down with {} in its holder", name(t)),
        lab_mates::StackMove::Base(t) if t == id => "Drag: moves the whole stack, snapping to holes".into(),
        lab_mates::StackMove::Base(t) => format!("Drag: moves the whole stack by {}, snapping to holes", name(t)),
    };
    Some(format!("{drag} · Alt+click or click again: whole stack"))
}

pub fn toggle(prev: &Sel, node: NodeId) -> Sel {
    let Some(SelectionTarget::Node(primary)) = prev.primary else {
        return Sel { primary: Some(SelectionTarget::Node(node)), extra: Vec::new() };
    };
    if primary == node {
        let mut extra = prev.extra.clone();
        let next_primary = extra.pop().map(SelectionTarget::Node);
        return Sel { primary: next_primary, extra };
    }
    let mut extra = prev.extra.clone();
    if let Some(pos) = extra.iter().position(|&id| id == node) {
        extra.remove(pos);
    } else {
        extra.push(node);
    }
    Sel { primary: Some(SelectionTarget::Node(primary)), extra }
}

pub fn range(rows: &[(i32, i32)], prev: &Sel, node: NodeId) -> Sel {
    let Some(SelectionTarget::Node(primary)) = prev.primary else {
        return Sel { primary: Some(SelectionTarget::Node(node)), extra: Vec::new() };
    };
    let row_pos = |target: NodeId| {
        rows.iter().position(|&(kind, id)| kind == 0 && u64::try_from(id).ok() == Some(target.0))
    };
    let (Some(a), Some(b)) = (row_pos(primary), row_pos(node)) else {
        let mut extra = prev.extra.clone();
        if node != primary && !extra.contains(&node) {
            extra.push(node);
        }
        return Sel { primary: Some(SelectionTarget::Node(primary)), extra };
    };
    let (lo, hi) = (a.min(b), a.max(b));
    let mut extra = Vec::new();
    for &(kind, id) in &rows[lo..=hi] {
        if kind == 0
            && let Ok(raw) = u64::try_from(id)
        {
            let nid = NodeId(raw);
            if nid != primary && !extra.contains(&nid) {
                extra.push(nid);
            }
        }
    }
    Sel { primary: Some(SelectionTarget::Node(primary)), extra }
}

/// Plain-sentence toast text for a refused `AddGroup` command.
pub fn group_error_message(error: &CommandError) -> String {
    match error {
        CommandError::GroupTooSmall => "Select parts to group".into(),
        CommandError::AlreadyGrouped(_) => "A selected part is already in a group".into(),
        CommandError::GroupCrossPlatform => "Parts on different platforms can't be grouped".into(),
        CommandError::GroupMemberNotRoot(_) => "Only top-level parts or assemblies can be grouped".into(),
        other => other.to_string(),
    }
}

/// Scene-tree row click (and relation-chip selection via kind 0): plain click on a node row
/// selects just that node; clicking a group folder row (kind 3) selects the whole group.
pub fn scene_row_click(
    doc: &Document,
    prev: &Sel,
    kind: i32,
    id: i32,
    ctrl: bool,
    shift: bool,
    visible_rows: impl FnOnce() -> Vec<(i32, i32)>,
) -> Option<Sel> {
    match kind {
        3 if id >= 0 => doc.group(GroupId(id as u64)).map(|g| Sel::from_nodes(&g.members)),
        0 if id >= 0 => {
            let nid = NodeId(id as u64);
            Some(if ctrl {
                toggle(prev, nid)
            } else if shift {
                range(&visible_rows(), prev, nid)
            } else if prev.primary == Some(SelectionTarget::Node(nid)) && prev.extra.is_empty() {
                Sel::default()
            } else {
                Sel { primary: Some(SelectionTarget::Node(nid)), extra: Vec::new() }
            })
        }
        1 if id >= 0 => {
            let target = SelectionTarget::Platform(PlatformId(id as u64));
            let hit = (prev.primary != Some(target) || !prev.extra.is_empty()).then_some(target);
            Some(Sel { primary: hit, extra: Vec::new() })
        }
        2 => {
            let target = SelectionTarget::Room;
            let hit = (prev.primary != Some(target) || !prev.extra.is_empty()).then_some(target);
            Some(Sel { primary: hit, extra: Vec::new() })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_core::glam::{DQuat, DVec3};
    use lab_core::part::Params;
    use lab_core::{Attach, Finish, Group, Node, Parent, PlatformId, Shape};
    use lab_mates::StackMove;

    /// A mated M1 stack on a table (base, post holder, post at slide −20, mount, mirror) and the
    /// built-in catalog.
    fn m1() -> (Document, lab_catalog::Catalog, impl Fn(&str) -> NodeId) {
        let mut doc = lab_core::sample::demo_document();
        doc.nodes.clear();
        let pid = doc.platforms[0].id;
        let mate = |me: &str, on: &str, slide: f64| Attach::Mate { self_conn: me.into(), parent_conn: on.into(), slide, twist: 0.0 };
        let parts = [
            ("M1 · base", "thorlabs:BA1/M", Parent::Platform(pid), Attach::Free),
            ("M1 · post holder", "thorlabs:PH40/M", Parent::Node(NodeId(1)), mate("bottom", "top", 0.0)),
            ("M1 · post", "thorlabs:TR50/M", Parent::Node(NodeId(2)), mate("bottom", "bore", -20.0)),
            ("M1 · mount", "thorlabs:KM100/M", Parent::Node(NodeId(3)), mate("base_tap", "top", 0.0)),
            ("M1", "generic:mirror-25.4", Parent::Node(NodeId(4)), mate("seat", "optic_seat", 0.0)),
        ];
        for (i, (name, part, parent, attach)) in parts.into_iter().enumerate() {
            let mut n = make_node(i as u64 + 1, parent);
            (n.name, n.part, n.attach) = (name.into(), part.into(), attach);
            doc.nodes.push(n);
        }
        let ids: Vec<(String, NodeId)> = doc.nodes.iter().map(|n| (n.name.clone(), n.id)).collect();
        let find = move |name: &str| ids.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name}")).1;
        (doc, lab_catalog::Catalog::load_builtin().0, find)
    }

    /// Each joint of a post stack: the post slides in its holder; the mount and the optic ride
    /// that slide; the holder and the base move the whole stack by its base.
    #[test]
    fn stack_drag_follows_each_joint() {
        let (doc, catalog, id) = m1();
        let moves = |name: &str| lab_mates::stack_move(&doc, |n| catalog.get(&n.part), id(name));
        let (base, post) = (id("M1 · base"), id("M1 · post"));
        assert_eq!(moves("M1 · post"), Some(StackMove::Slide(post)), "post in holder: Z within travel");
        assert_eq!(moves("M1 · mount"), Some(StackMove::Slide(post)), "mount on post: rides the post");
        assert_eq!(moves("M1"), Some(StackMove::Slide(post)), "optic in mount: moves as the mount allows");
        assert_eq!(moves("M1 · post holder"), Some(StackMove::Base(base)), "holder: the whole stack");
        assert_eq!(moves("M1 · base"), Some(StackMove::Base(base)), "base: the whole stack");
    }

    /// A slide past the travel stops at its end, and the part moves along the bore axis only.
    #[test]
    fn slide_is_clamped_to_the_travel() {
        let (doc, catalog, id) = m1();
        let def = |n: &Node| catalog.get(&n.part);
        let post = doc.node(id("M1 · post")).unwrap();
        let Attach::Mate { slide, .. } = post.attach else { panic!("{:?}", post.attach) };
        let (Attach::Mate { slide: top, .. }, at_top) = lab_mates::slide_to(&doc, def, post, 1e6).unwrap() else { panic!() };
        let (Attach::Mate { slide: bottom, .. }, _) = lab_mates::slide_to(&doc, def, post, -1e6).unwrap() else { panic!() };
        assert!(bottom < top && slide >= bottom && slide <= top, "{bottom} ≤ {slide} ≤ {top}");
        let moved = at_top - post.position;
        assert!((moved.length() - (top - slide)).abs() < 1e-9 && moved.truncate().length() < 1e-9, "{moved:?}");
    }

    /// Multi-select: while one post slides, every other selected stack slides its own post by the
    /// same amount within its travel; a stack with no slide stays put; the drag undoes in one step.
    #[test]
    fn multi_select_slides_each_stack_in_its_own_travel() {
        let (mut doc, catalog, id) = m1();
        // A second stack: M2's post sits at −10, 5 mm below the top of its travel (−5).
        let n = doc.nodes.len() as u64;
        let copies: Vec<Node> = doc.nodes.iter().map(|o| {
            let mut c = o.clone();
            c.id = NodeId(o.id.0 + n);
            c.name = o.name.replacen("M1", "M2", 1);
            if let Parent::Node(p) = c.parent {
                c.parent = Parent::Node(NodeId(p.0 + n));
            }
            if let Attach::Mate { slide, .. } = &mut c.attach && c.name == "M2 · post" {
                *slide = -10.0;
            }
            c
        }).collect();
        doc.nodes.extend(copies);
        let ids: Vec<(String, NodeId)> = doc.nodes.iter().map(|n| (n.name.clone(), n.id)).collect();
        let id2 = |name: &str| ids.iter().find(|(n, _)| n == name).unwrap().1;
        let (p1, p2) = (id("M1 · post"), id2("M2 · post"));

        let others = slide_others(&doc, &catalog, p1, 10.0, &[id("M1 · mount"), id2("M2")]);
        let [Command::SetAttach { id: moved, attach: Attach::Mate { slide, .. }, .. }] = &others[..] else { panic!("{others:?}") };
        assert_eq!((*moved, *slide), (p2, -5.0), "clamped at the top of M2's travel");

        let mut session = crate::Session::new_clean(doc.clone(), None);
        for step in [4.0, 10.0] {
            let post = session.doc.node(p1).unwrap().clone();
            let Attach::Mate { slide, .. } = post.attach else { panic!() };
            let (attach, position) = lab_mates::slide_to(&session.doc, |n| catalog.get(&n.part), &post, -20.0 + step).unwrap();
            let mut batch = vec![Command::SetAttach { id: p1, parent: post.parent, attach, position, rotation: post.rotation }];
            batch.extend(slide_others(&session.doc, &catalog, p1, -20.0 + step - slide, &[id2("M2")]));
            session.history.execute_coalescing(&mut session.doc, Command::Batch(batch), "Move M1 · post", "gizmo").unwrap();
        }
        session.history.end_gesture();
        assert!(matches!(session.doc.node(p2).unwrap().attach, Attach::Mate { slide, .. } if slide == -5.0));
        session.history.undo(&mut session.doc).unwrap().unwrap();
        assert!(session.doc.content_eq(&doc), "one undo step restores both stacks");
    }

    /// Alt+click / second click picks the stack, base first; its hint says how to narrow.
    #[test]
    fn whole_stack_selection_and_hints() {
        let (doc, catalog, id) = m1();
        let sel = stack(&doc, id("M1 · mount"));
        assert_eq!(sel.primary, Some(SelectionTarget::Node(id("M1 · base"))));
        for part in ["M1 · post holder", "M1 · post", "M1 · mount", "M1"] {
            assert!(sel.extra.contains(&id(part)), "{part}");
        }
        assert!(stack_hint(&doc, &catalog, &sel).unwrap().starts_with("Whole stack selected"));
        let one = |name: &str| stack_hint(&doc, &catalog, &Sel { primary: Some(SelectionTarget::Node(id(name))), extra: vec![] });
        assert!(one("M1 · post").unwrap().contains("slides up and down in its holder"));
        assert!(one("M1").unwrap().contains("with M1 · post in its holder"));
        assert!(one("M1 · post holder").unwrap().contains("by M1 · base, snapping to holes"));
        assert!(one("M1 · base").unwrap().ends_with("Alt+click or click again: whole stack"));
    }

    fn make_node(id: u64, parent: Parent) -> Node {
        Node {
            id: NodeId(id),
            name: format!("N{id}"),
            part: "generic:box".into(),
            parent,
            attach: Attach::Free,
            position: DVec3::ZERO,
            rotation: DQuat::IDENTITY,
            shape: Shape::Part,
            finish: Finish::Stainless,
            params: Params::new(),
            pickable: true,
            locked: false,
            select_lock: false,
            note: String::new(),
            symbol_2d: None,
        }
    }

    fn doc_with_group() -> Document {
        let mut doc = Document::new("Test");
        let plat = Parent::Platform(PlatformId(1));
        doc.nodes.push(make_node(1, plat));
        doc.nodes.push(make_node(2, plat));
        doc.nodes.push(make_node(3, plat));
        doc.nodes.push(make_node(4, Parent::Node(NodeId(1))));
        doc.nodes.push(make_node(5, plat));
        doc.groups.push(Group {
            id: GroupId(10),
            name: "Group 1".into(),
            members: vec![NodeId(1), NodeId(2), NodeId(3)],
        });
        doc
    }

    #[test]
    fn toggle_adds_and_removes() {
        let empty = Sel::default();
        let s = toggle(&empty, NodeId(1));
        assert_eq!(s, Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![] });

        let s = toggle(&s, NodeId(2));
        assert_eq!(s, Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2)] });

        let s = toggle(&s, NodeId(3));
        assert_eq!(
            s,
            Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2), NodeId(3)] }
        );

        let s = toggle(&s, NodeId(2));
        assert_eq!(s, Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(3)] });

        // Platform or Room primary is dropped when toggling a node in.
        let plat = Sel { primary: Some(SelectionTarget::Platform(PlatformId(1))), extra: vec![] };
        assert_eq!(
            toggle(&plat, NodeId(5)),
            Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![] }
        );
        let room = Sel { primary: Some(SelectionTarget::Room), extra: vec![] };
        assert_eq!(
            toggle(&room, NodeId(5)),
            Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![] }
        );
    }

    #[test]
    fn toggle_off_primary_promotes_last_extra() {
        let sel = Sel {
            primary: Some(SelectionTarget::Node(NodeId(1))),
            extra: vec![NodeId(2), NodeId(3)],
        };
        let next = toggle(&sel, NodeId(1));
        assert_eq!(
            next,
            Sel { primary: Some(SelectionTarget::Node(NodeId(3))), extra: vec![NodeId(2)] }
        );

        let next = toggle(&next, NodeId(3));
        assert_eq!(next, Sel { primary: Some(SelectionTarget::Node(NodeId(2))), extra: vec![] });

        let next = toggle(&next, NodeId(2));
        assert_eq!(next, Sel { primary: None, extra: vec![] });
    }

    #[test]
    fn click_group_member_selects_whole_group() {
        let doc = doc_with_group();
        let empty = Sel::default();

        // Clicking a direct member selects the whole group with that member as primary.
        let sel = click(&doc, &empty, Some(SelectionTarget::Node(NodeId(2))));
        assert_eq!(
            sel,
            Sel { primary: Some(SelectionTarget::Node(NodeId(2))), extra: vec![NodeId(1), NodeId(3)] }
        );
        assert_eq!(is_whole_group(&doc, &sel), Some(GroupId(10)));

        // Clicking a child of a grouped chain root selects the whole group with its chain root as primary.
        let from_child = click(&doc, &empty, Some(SelectionTarget::Node(NodeId(4))));
        assert_eq!(
            from_child,
            Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2), NodeId(3)] }
        );
        assert_eq!(is_whole_group(&doc, &from_child), Some(GroupId(10)));
    }

    #[test]
    fn click_again_selects_member_alone() {
        let doc = doc_with_group();
        let whole = click(&doc, &Sel::default(), Some(SelectionTarget::Node(NodeId(2))));
        assert_eq!(is_whole_group(&doc, &whole), Some(GroupId(10)));

        // Clicking a member while the whole group is selected narrows to that clicked node alone.
        let alone = click(&doc, &whole, Some(SelectionTarget::Node(NodeId(2))));
        assert_eq!(alone, Sel { primary: Some(SelectionTarget::Node(NodeId(2))), extra: vec![] });
        assert_eq!(is_whole_group(&doc, &alone), None);

        // Clicking a child while the whole group is selected narrows to that child alone.
        let child_alone = click(&doc, &whole, Some(SelectionTarget::Node(NodeId(4))));
        assert_eq!(child_alone, Sel { primary: Some(SelectionTarget::Node(NodeId(4))), extra: vec![] });
        assert_eq!(is_whole_group(&doc, &child_alone), None);
    }

    #[test]
    fn click_none_platform_room_and_ungrouped() {
        let doc = doc_with_group();
        let whole = click(&doc, &Sel::default(), Some(SelectionTarget::Node(NodeId(1))));

        assert_eq!(click(&doc, &whole, None), Sel::default());
        assert_eq!(
            click(&doc, &whole, Some(SelectionTarget::Platform(PlatformId(1)))),
            Sel { primary: Some(SelectionTarget::Platform(PlatformId(1))), extra: vec![] }
        );
        assert_eq!(
            click(&doc, &whole, Some(SelectionTarget::Room)),
            Sel { primary: Some(SelectionTarget::Room), extra: vec![] }
        );
        assert_eq!(
            click(&doc, &whole, Some(SelectionTarget::Node(NodeId(5)))),
            Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![] }
        );
    }

    #[test]
    fn is_whole_group_requires_exact_member_set() {
        let doc = doc_with_group();
        let subset = Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2)] };
        assert_eq!(is_whole_group(&doc, &subset), None);

        let superset = Sel {
            primary: Some(SelectionTarget::Node(NodeId(1))),
            extra: vec![NodeId(2), NodeId(3), NodeId(5)],
        };
        assert_eq!(is_whole_group(&doc, &superset), None);

        let reordered = Sel {
            primary: Some(SelectionTarget::Node(NodeId(3))),
            extra: vec![NodeId(1), NodeId(2)],
        };
        assert_eq!(is_whole_group(&doc, &reordered), Some(GroupId(10)));
    }

    #[test]
    fn range_selects_visible_nodes_between() {
        let rows = [(2, 0), (1, 1), (0, 5), (0, 6), (0, 7)];
        let prev = Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![] };
        let sel = range(&rows, &prev, NodeId(7));
        assert_eq!(
            sel,
            Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![NodeId(6), NodeId(7)] }
        );

        // Reverse range keeps primary unchanged and skips non-node rows between them.
        let rows_mixed = [(0, 5), (1, 1), (3, 10), (0, 6), (0, 7)];
        let prev_end = Sel { primary: Some(SelectionTarget::Node(NodeId(7))), extra: vec![] };
        let sel = range(&rows_mixed, &prev_end, NodeId(5));
        assert_eq!(
            sel,
            Sel { primary: Some(SelectionTarget::Node(NodeId(7))), extra: vec![NodeId(5), NodeId(6)] }
        );

        // No primary (or non-node primary) selects the clicked node as primary.
        let sel = range(&rows, &Sel::default(), NodeId(6));
        assert_eq!(sel, Sel { primary: Some(SelectionTarget::Node(NodeId(6))), extra: vec![] });
        let plat = Sel { primary: Some(SelectionTarget::Platform(PlatformId(1))), extra: vec![] };
        assert_eq!(
            range(&rows, &plat, NodeId(6)),
            Sel { primary: Some(SelectionTarget::Node(NodeId(6))), extra: vec![] }
        );
    }

    #[test]
    fn range_fallback_keeps_primary_and_extras_when_row_hidden() {
        let rows = [(2, 0), (1, 1), (0, 3), (0, 5)];
        // Primary is hidden inside a collapsed folder; keep primary and existing extras, add clicked node.
        let prev = Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2)] };
        assert_eq!(
            range(&rows, &prev, NodeId(3)),
            Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2), NodeId(3)] }
        );
        // Clicking an already-selected extra or primary does not duplicate it.
        let prev2 = Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(3)] };
        assert_eq!(range(&rows, &prev2, NodeId(3)), prev2);
        assert_eq!(range(&rows, &prev2, NodeId(1)), prev2);

        // Clicked row not in visible rows keeps primary and extras and adds the clicked node.
        let prev_vis = Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![NodeId(3)] };
        assert_eq!(
            range(&rows, &prev_vis, NodeId(9)),
            Sel { primary: Some(SelectionTarget::Node(NodeId(5))), extra: vec![NodeId(3), NodeId(9)] }
        );
    }

    #[test]
    fn group_action_names_group_n() {
        let mut doc = doc_with_group(); // already contains "Group 1"
        doc.nodes.push(make_node(6, Parent::Platform(PlatformId(1))));
        let (cmd, group) = make_group_command(&doc, &[NodeId(5), NodeId(6)]);
        assert_eq!(group.name, "Group 2");
        assert!(matches!(cmd, Command::AddGroup { ref group, index: None } if group.name == "Group 2"));

        // Lowest unused n >= 1 wins even when a higher number exists.
        doc.groups.push(Group {
            id: GroupId(20),
            name: "Group 3".into(),
            members: vec![NodeId(5), NodeId(6)],
        });
        assert_eq!(next_group_name(&doc), "Group 2");
    }

    #[test]
    fn right_click_keeps_selected_and_clears_outside() {
        let doc = doc_with_group();
        let multi = Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(5)] };
        // Right-clicking primary or an extra keeps the selection unchanged.
        assert_eq!(right_click(&doc, &multi, Some(SelectionTarget::Node(NodeId(1)))), multi);
        assert_eq!(right_click(&doc, &multi, Some(SelectionTarget::Node(NodeId(5)))), multi);
        // Right-clicking an ungrouped node outside the selection clears stale extras.
        let mut doc2 = doc.clone();
        doc2.nodes.push(make_node(6, Parent::Platform(PlatformId(1))));
        assert_eq!(
            right_click(&doc2, &multi, Some(SelectionTarget::Node(NodeId(6)))),
            Sel { primary: Some(SelectionTarget::Node(NodeId(6))), extra: vec![] }
        );
        // Right-clicking platform/empty clears extras.
        assert_eq!(right_click(&doc, &multi, None), Sel::default());
        assert_eq!(
            right_click(&doc, &multi, Some(SelectionTarget::Platform(PlatformId(1)))),
            Sel { primary: Some(SelectionTarget::Platform(PlatformId(1))), extra: vec![] }
        );
    }

    #[test]
    fn scene_row_plain_click_selects_single_node_not_group() {
        let doc = doc_with_group();
        let empty = Sel::default();

        // Plain click on a grouped member's own tree row (kind 0) selects just that part.
        assert_eq!(
            scene_row_click(&doc, &empty, 0, 2, false, false, Vec::new),
            Some(Sel { primary: Some(SelectionTarget::Node(NodeId(2))), extra: vec![] })
        );
        // Plain click on a child of a grouped member (e.g. from tree or relation chip) selects just that child.
        assert_eq!(
            scene_row_click(&doc, &empty, 0, 4, false, false, Vec::new),
            Some(Sel { primary: Some(SelectionTarget::Node(NodeId(4))), extra: vec![] })
        );
        // Clicking the folder row (kind 3) selects the whole group.
        let group_sel = scene_row_click(&doc, &empty, 3, 10, false, false, Vec::new).unwrap();
        assert_eq!(group_sel, Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![NodeId(2), NodeId(3)] });
        // Clicking a member's row while the whole group is selected narrows to just that member.
        assert_eq!(
            scene_row_click(&doc, &group_sel, 0, 1, false, false, Vec::new),
            Some(Sel { primary: Some(SelectionTarget::Node(NodeId(1))), extra: vec![] })
        );
        // Clicking the sole selected row again clears the selection.
        let sole = Sel { primary: Some(SelectionTarget::Node(NodeId(2))), extra: vec![] };
        assert_eq!(scene_row_click(&doc, &sole, 0, 2, false, false, Vec::new), Some(Sel::default()));
    }

    #[test]
    fn group_error_messages_are_plain_sentences() {
        let cases = [
            (CommandError::GroupTooSmall, "Select parts to group"),
            (CommandError::AlreadyGrouped(NodeId(12)), "A selected part is already in a group"),
            (CommandError::GroupCrossPlatform, "Parts on different platforms can't be grouped"),
            (CommandError::GroupMemberNotRoot(NodeId(7)), "Only top-level parts or assemblies can be grouped"),
        ];
        for (err, expected) in cases {
            let msg = group_error_message(&err);
            assert_eq!(msg, expected);
            assert!(!msg.contains("NodeId"), "debug text leaked: {msg}");
        }
    }
}
