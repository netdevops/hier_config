//! Pins remediation, `future()`, `difference()` and rollback output where
//! children shift position, reorder or repeat, so positional child matching
//! can never change which sibling a line is paired with.

use hier_config_core::models::{MatchRule, ParentAllowsDuplicateChildRule};
use hier_config_core::{Platform, Tree};

const RUNNING: &str = "\
hostname r1
interface Gi1
  description one
  shutdown
interface Gi2
  description two
dup
  x
dup
  y
router ospf 1
  network 10.0.0.0 area 0
  network 10.0.1.0 area 0
ip access-list extended ACL
  10 permit ip any any
  20 deny ip any any
";

/// Inserts, deletes and reorders siblings so most lines change position,
/// and keeps the duplicate `dup` sections with different children.
const INTENDED: &str = "\
hostname r2
banner-free line
interface Gi2
  description two
  shutdown
interface Gi1
  shutdown
  description one
dup
  y
dup
  z
router ospf 1
  network 10.0.1.0 area 0
  network 10.0.2.0 area 0
ip access-list extended ACL
  15 permit ip any any
  20 deny ip any any
";

const REMEDIATION: &[&str] = &[
    "no hostname r1",
    "hostname r2",
    "banner-free line",
    "interface Gi2",
    "  shutdown",
    "dup",
    "  no x",
    "  y",
    "dup",
    "  no x",
    "  z",
    "router ospf 1",
    "  no network 10.0.0.0 area 0",
    "  network 10.0.2.0 area 0",
    "ip access-list extended ACL",
    "  no 10 permit ip any any",
    "  15 permit ip any any",
];

const ROLLBACK: &[&str] = &[
    "no hostname r2",
    "no banner-free line",
    "hostname r1",
    "interface Gi2",
    "  no shutdown",
    "dup",
    "  no y",
    "  x",
    "router ospf 1",
    "  no network 10.0.2.0 area 0",
    "  network 10.0.0.0 area 0",
    "ip access-list extended ACL",
    "  no 15 permit ip any any",
    "  10 permit ip any any",
];

const FUTURE: &[&str] = &[
    "hostname r2",
    "banner-free line",
    "interface Gi2",
    "  shutdown",
    "  description two",
    "dup",
    "  y",
    "dup",
    "  z",
    "router ospf 1",
    "  network 10.0.2.0 area 0",
    "  network 10.0.1.0 area 0",
    "ip access-list extended ACL",
    "  15 permit ip any any",
    "  20 deny ip any any",
    "interface Gi1",
    "  description one",
    "  shutdown",
];

const DIFFERENCE: &[&str] = &[
    "hostname r1",
    "dup",
    "  x",
    "router ospf 1",
    "  network 10.0.0.0 area 0",
];

const REVERSE: &[&str] = &[
    "hostname r2",
    "banner-free line",
    "interface Gi2",
    "  shutdown",
    "dup",
    "  y",
    "dup",
    "  z",
    "router ospf 1",
    "  network 10.0.2.0 area 0",
];

fn tree(platform: Platform, text: &str) -> Tree {
    let mut tree = Tree::for_platform(platform);
    tree.driver
        .rules
        .parent_allows_duplicate_child
        .push(ParentAllowsDuplicateChildRule {
            match_rules: vec![],
        });
    tree.driver
        .rules
        .parent_allows_duplicate_child
        .push(ParentAllowsDuplicateChildRule {
            match_rules: vec![MatchRule::equals("dup")],
        });
    hier_config_core::parser::parse_into_tree(&mut tree, text).expect("parses");
    tree
}

fn outputs(platform: Platform) -> Vec<Vec<String>> {
    let running = tree(platform, RUNNING);
    let intended = tree(platform, INTENDED);
    let remediation = running.config_to_get_to(&intended).expect("remediation");
    let rollback = intended.config_to_get_to(&running).expect("rollback");
    let future = running.future(&remediation, false).expect("future");
    let pruned = running.future(&remediation, true).expect("pruned future");
    let difference = running.difference(&intended).expect("difference");
    let reverse = intended.difference(&running).expect("difference");
    [
        &remediation,
        &rollback,
        &future,
        &pruned,
        &difference,
        &reverse,
    ]
    .iter()
    .map(|t| t.dump_simple(false))
    .collect()
}

#[test]
fn shifted_reordered_and_duplicate_children_pair_as_before() {
    for platform in [Platform::Generic, Platform::CiscoIos] {
        let expected = [REMEDIATION, ROLLBACK, FUTURE, FUTURE, DIFFERENCE, REVERSE];
        let got = outputs(platform);
        for (output, pinned) in got.iter().zip(expected) {
            assert_eq!(output, pinned, "{platform:?}");
        }
    }
}
