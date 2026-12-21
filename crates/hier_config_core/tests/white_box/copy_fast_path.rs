//! Pins `add_deep_copy_of` (behind `future()`, `merge()`, remediation and
//! `difference()`) to a node-by-node reference built from
//! `add_shallow_copy_of`, which always takes the general insertion path. Covers
//! every corpus case, merged and plain copies, fresh and populated destinations,
//! repeated sibling texts, and the depth limit.

use crate::arena::NodeId;
use crate::models::{MatchRule, ParentAllowsDuplicateChildRule};
use crate::tree::MAX_TREE_DEPTH;
use crate::{Platform, Tree, TreeError};
use std::fs;
use std::path::Path;

/// Every observable per-node field in preorder, plus a check that each text
/// lookup returns the first sibling carrying that text.
fn fingerprint(tree: &Tree) -> Vec<String> {
    fn walk(tree: &Tree, node_id: NodeId, depth: usize, out: &mut Vec<String>) {
        let children = &tree.arena[node_id].children;
        for child_id in children.iter() {
            let node = &tree.arena[child_id];
            let first = children.iter().find(|&id| tree.arena[id].text == node.text);
            assert_eq!(children.get(&node.text), first, "index for {:?}", node.text);
            out.push(format!(
                "{depth}|{}|{:?}|{:?}|{:?}|{}|{}|{}",
                node.text,
                node.tags(),
                node.comments(),
                node.instances(),
                node.order_weight,
                node.real_indent_level,
                node.new_in_config,
            ));
            walk(tree, child_id, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, tree.root, 0, &mut out);
    out
}

/// Deep copy through the general one-node-at-a-time path.
fn reference_copy(
    dst: &mut Tree,
    parent: NodeId,
    src: &Tree,
    id: NodeId,
    merged: bool,
    copied: &mut Vec<NodeId>,
) -> Result<NodeId, TreeError> {
    let new_id = dst.add_shallow_copy_of(parent, src, id, merged)?;
    copied.push(id);
    for child in src.arena[id].children.iter() {
        reference_copy(dst, new_id, src, child, merged, copied)?;
    }
    Ok(new_id)
}

/// Copies every top-level child of `src` into a clone of `dst` both ways and
/// asserts identical results, errors and copy order.
fn assert_copies_match(dst: &Tree, src: &Tree, label: &str) {
    for merged in [false, true] {
        let (mut fast, mut slow) = (dst.clone(), dst.clone());
        let (mut fast_copied, mut slow_copied) = (Vec::new(), Vec::new());
        for child in src.arena[src.root].children.iter() {
            let fast_result =
                fast.add_deep_copy_of_with(fast.root, src, child, merged, &mut |_, id| {
                    fast_copied.push(id);
                });
            let slow_root = slow.root;
            let slow_result =
                reference_copy(&mut slow, slow_root, src, child, merged, &mut slow_copied);
            assert_eq!(
                fast_result.map(|_| ()),
                slow_result.map(|_| ()),
                "{label} merged={merged}"
            );
        }
        assert_eq!(fast_copied, slow_copied, "{label} merged={merged} order");
        assert_eq!(
            fingerprint(&fast),
            fingerprint(&slow),
            "{label} merged={merged}"
        );
    }
}

#[test]
fn corpus_deep_copies_match_reference() {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cases");
    let mut checked = 0;
    for platform_dir in fs::read_dir(&cases).unwrap() {
        let platform_dir = platform_dir.unwrap().path();
        let name = platform_dir.file_name().unwrap().to_str().unwrap();
        let platform: Platform = name.to_uppercase().parse().unwrap();
        for case in fs::read_dir(&platform_dir).unwrap() {
            let case = case.unwrap().path();
            let parse = |file: &str| {
                Tree::from_str(platform, &fs::read_to_string(case.join(file)).unwrap()).unwrap()
            };
            let (running, intended) = (parse("running.conf"), parse("intended.conf"));
            let label = case.display().to_string();
            let empty = Tree::new(running.driver.clone());
            assert_copies_match(&empty, &running, &format!("{label} into empty"));
            assert_copies_match(&intended, &running, &format!("{label} into intended"));
            checked += 1;
        }
    }
    assert!(checked > 0);
}

fn allow_duplicates(tree: &mut Tree) {
    for match_rules in [vec![], vec![MatchRule::startswith("dup")]] {
        tree.driver
            .rules
            .parent_allows_duplicate_child
            .push(ParentAllowsDuplicateChildRule { match_rules });
    }
}

#[test]
fn repeated_sibling_texts_match_reference_with_either_duplicate_policy() {
    let text =
        "dup\n  x\n  x\n  y\ndup\n  x\nsolo\n  a\n  b\n  c\n  d\n  e\n  f\n  g\n  h\n  i\n  j";
    let mut src = Tree::for_platform(Platform::Generic);
    allow_duplicates(&mut src);
    crate::parser::parse_into_tree(&mut src, text).unwrap();
    let strict = Tree::for_platform(Platform::Generic);
    let mut lenient = Tree::for_platform(Platform::Generic);
    allow_duplicates(&mut lenient);
    assert_copies_match(&strict, &src, "strict destination");
    assert_copies_match(&lenient, &src, "lenient destination");
}

#[test]
fn untrimmed_source_texts_match_reference_even_when_they_collide_once_trimmed() {
    // Only direct node edits leave untrimmed text, but the copy must still trim,
    // reject empty text, and catch siblings that collide after trimming.
    let cases: [&[&str]; 4] = [
        &[" a", "a", "b"],
        &["a ", "b", "\u{b}c", "c"],
        &["é", "x\u{a0}", "plain"],
        &["fine", "   "],
    ];
    for (index, texts) in cases.iter().enumerate() {
        let mut src = Tree::for_platform(Platform::Generic);
        let section = src.add_child(src.root, "section", true, false).unwrap();
        for (position, text) in texts.iter().enumerate() {
            let child = src
                .add_child(section, &format!("placeholder {position}"), true, false)
                .unwrap();
            src.arena[child].text = std::sync::Arc::from(*text);
            src.add_child(child, "nested", true, false).unwrap();
        }
        let mut children = std::mem::take(&mut src.arena[section].children);
        children.rebuild_mapping(&src.arena);
        src.arena[section].children = children;
        let empty = Tree::for_platform(Platform::Generic);
        let mut lenient = Tree::for_platform(Platform::Generic);
        allow_duplicates(&mut lenient);
        lenient
            .driver
            .rules
            .parent_allows_duplicate_child
            .push(ParentAllowsDuplicateChildRule {
                match_rules: vec![MatchRule::equals("section")],
            });
        assert_copies_match(&empty, &src, &format!("case {index} strict"));
        assert_copies_match(&lenient, &src, &format!("case {index} lenient"));
    }
}

#[test]
fn copies_hitting_the_depth_limit_fail_at_the_same_node() {
    let mut src = Tree::for_platform(Platform::Generic);
    let mut node = src.root;
    for level in 0..MAX_TREE_DEPTH - 1 {
        node = src
            .add_child(node, &format!("level {level}"), true, false)
            .unwrap();
        src.add_child(node, &format!("leaf {level}"), true, false)
            .unwrap();
    }
    let mut dst = Tree::for_platform(Platform::Generic);
    let mut parent = dst.root;
    for level in 0..3 {
        parent = dst
            .add_child(parent, &format!("pad {level}"), true, false)
            .unwrap();
    }
    let top = src.arena[src.root].children.get("level 0").unwrap();
    for merged in [false, true] {
        let (mut fast, mut slow) = (dst.clone(), dst.clone());
        let mut slow_copied = Vec::new();
        let mut fast_copied = Vec::new();
        let fast_result = fast.add_deep_copy_of_with(parent, &src, top, merged, &mut |_, id| {
            fast_copied.push(id);
        });
        let slow_result = reference_copy(&mut slow, parent, &src, top, merged, &mut slow_copied);
        assert_eq!(
            fast_result,
            Err(TreeError::MaxDepthExceeded(MAX_TREE_DEPTH))
        );
        assert_eq!(slow_result.map(|_| ()), fast_result.map(|_| ()));
        assert_eq!(fast_copied, slow_copied, "merged={merged}");
        assert_eq!(fingerprint(&fast), fingerprint(&slow), "merged={merged}");
    }
}
