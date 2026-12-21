use crate::platforms::PlatformOps;
use crate::platforms::post_load_enabled;
use crate::tree::Tree;
use crate::view::config::ConfigOps;

pub const RULES_JSON: &str = include_str!("rules.json");

#[derive(Debug, Clone, Copy)]
pub struct CiscoXr;

impl PlatformOps for CiscoXr {
    fn rules_json(&self) -> &'static str {
        RULES_JSON
    }

    fn run_post_load(&self, tree: &mut Tree) {
        run_post_load(tree);
    }

    fn view_ops(&self) -> Option<&'static dyn ConfigOps> {
        Some(&crate::view::platforms::cisco_xr::CONFIG_OPS)
    }
}

pub static OPS: CiscoXr = CiscoXr;

pub fn run_post_load(tree: &mut Tree) {
    if post_load_enabled(tree, "fixup_xr_comments") {
        fixup_xr_comments(tree);
    }
}

pub fn fixup_xr_comments(tree: &mut Tree) {
    // Parsing already drops bare `!` separators, so most trees have no comment
    // line at all; a flat pass over the arena settles that cheaply.
    if !tree
        .arena()
        .iter()
        .any(|(id, node)| id != tree.root && node.text.starts_with('!'))
    {
        return;
    }
    // Only a parent with a `!` child has anything to fix, and most have none, so
    // find those first rather than copying every parent's child list.
    let parents: Vec<_> = std::iter::once(tree.root)
        .chain(tree.descendants(tree.root))
        .filter(|&id| {
            tree[id]
                .children
                .iter()
                .any(|child| tree[child].text.starts_with('!'))
        })
        .collect();

    for parent_id in parents {
        if tree.get(parent_id).is_none() {
            continue;
        }
        let siblings = tree[parent_id].children.as_slice().to_vec();
        let mut comment_buffer = Vec::new();
        for sibling_id in siblings {
            if tree.get(sibling_id).is_none() {
                continue;
            }
            let text = &tree[sibling_id].text;
            if text.starts_with('!') {
                // Strip a single leading '!' only: the real-world `!! IOS XR
                // Configuration 7.x` header must keep its second bang, matching v3.
                let comment_text = text.strip_prefix('!').unwrap_or(text).trim_start();
                if !comment_text.is_empty() {
                    comment_buffer.push(comment_text.to_string());
                }
                tree.delete_child(sibling_id);
            } else if !comment_buffer.is_empty() {
                for comment in &comment_buffer {
                    tree.node_mut(sibling_id)
                        .comments_mut()
                        .insert(comment.clone());
                }
                comment_buffer.clear();
            }
        }
    }
}
