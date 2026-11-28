pub mod children;
pub mod node;

// White-box regressions deliberately construct layouts the public API cannot.
#[cfg(test)]
#[path = "../../tests/white_box/mod.rs"]
mod white_box;

pub use children::Children;
pub use node::Node;

use crate::arena::{Arena, NodeId};
use crate::driver::Driver;
use crate::models::{Dump, DumpLine, Instance, MatchRule, Platform, TagRule, TextStyle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ops::Index;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeError {
    EmptyText,
    DuplicateChild(Vec<String>),
    NodeNotFound(NodeId),
    InvalidParent(NodeId),
    UnterminatedBanner(String),
    InvalidRegex(String),
    MaxDepthExceeded(usize),
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyText => write!(f, "text was empty"),
            Self::DuplicateChild(path) => write!(f, "Found a duplicate section: {path:?}"),
            Self::NodeNotFound(id) => write!(f, "Node not found: {id:?}"),
            Self::InvalidParent(id) => write!(f, "Invalid parent: {id:?}"),
            Self::InvalidRegex(message) => write!(f, "Invalid regex rule: {message}"),
            Self::MaxDepthExceeded(limit) => write!(
                f,
                "Maximum configuration depth of {limit} exceeded; the configuration \
is nested too deeply to process"
            ),
            Self::UnterminatedBanner(text) => write!(
                f,
                "Unterminated banner: we are still in a banner for some reason at \
the end of the configuration while parsing {text:?}. Banners must be closed by \
their delimiter or by a '!' line."
            ),
        }
    }
}

impl std::error::Error for TreeError {}

/// Maximum depth a configuration tree may reach, counting the root as depth 0.
///
/// Several traversals over the tree (XML serialization, remediation, dumping) are
/// written recursively, so an arbitrarily deep tree overflows the thread stack and
/// kills the process with SIGSEGV rather than raising something a caller can catch.
/// Real configurations nest a handful of levels; a few pathological platform rules
/// (`indent_adjust`, e.g. Huawei `rsa peer-public-key`) can add one level per line,
/// so a hostile or corrupt input can nest without bound. 1,000 is far above any
/// genuine configuration yet leaves ample headroom under the 8 MiB default stack
/// for those recursive walks, turning the crash into a [`TreeError::MaxDepthExceeded`].
pub const MAX_TREE_DEPTH: usize = 1_000;

/// Substitutes `{name}` in a reference pattern and unescapes literal `{{`/`}}`.
///
/// Done in a single left-to-right pass so that a doubled placeholder such as
/// `{{name}}` collapses to the literal text `{name}` instead of being mangled by
/// substituting the inner `{name}` first.
fn expand_reference_re(reference_re: &str, escaped_name: &str) -> String {
    let mut out = String::with_capacity(reference_re.len() + escaped_name.len());
    let mut rest = reference_re;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix("{{") {
            out.push('{');
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("}}") {
            out.push('}');
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("{name}") {
            out.push_str(escaped_name);
            rest = tail;
        } else {
            let mut chars = rest.chars();
            let character = chars.next().expect("rest is non-empty");
            out.push(character);
            rest = chars.as_str();
        }
    }
    out
}

/// An arena-backed hierarchical configuration tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    arena: Arena<Node>,
    pub root: NodeId,
    pub driver: Driver,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new(Driver::default())
    }
}

impl Index<NodeId> for Tree {
    type Output = Node;

    #[inline]
    fn index(&self, id: NodeId) -> &Node {
        &self.arena[id]
    }
}

impl Tree {
    /// Creates a new empty tree with the given platform driver.
    pub fn new(driver: Driver) -> Self {
        let mut arena = Arena::new();
        let root = arena.insert(Node::root());
        Self {
            arena,
            root,
            driver,
        }
    }

    /// Creates a new tree for a specific platform.
    pub fn for_platform(platform: Platform) -> Self {
        Self::new(Driver::for_platform(platform))
    }

    /// Creates a new tree for a specific platform and loads a configuration string into it.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if `config_raw` cannot be parsed into a tree, most
    /// commonly [`TreeError::DuplicateChild`].
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Platform, Tree};
    ///
    /// let config = "hostname router1\ninterface GigabitEthernet0/0\n  description WAN\n";
    /// let tree = Tree::from_str(Platform::CiscoIos, config)?;
    ///
    /// assert_eq!(tree.len(), 3);
    /// # Ok::<(), hier_config_core::TreeError>(())
    /// ```
    pub fn from_str(platform: Platform, config_raw: &str) -> Result<Self, TreeError> {
        crate::parser::parse_tree(Driver::for_platform(platform), config_raw)
    }

    /// Creates a new tree for a specific platform and loads a configuration string into it,
    /// running stock post-load callbacks followed additively by the provided custom callbacks.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if `config_raw` cannot be parsed into a tree, most
    /// commonly [`TreeError::DuplicateChild`].
    pub fn from_str_with_callbacks<F>(
        platform: Platform,
        config_raw: &str,
        callbacks: impl IntoIterator<Item = F>,
    ) -> Result<Self, TreeError>
    where
        F: Fn(&mut Self),
    {
        crate::parser::parse_tree_with_callbacks(
            Driver::for_platform(platform),
            config_raw,
            callbacks,
        )
    }

    /// Ingests a JSON document into a config tree for `platform`.
    ///
    /// # Errors
    /// Returns [`crate::formats::FormatError`] if `data` is not valid JSON or cannot be mapped.
    pub fn from_json(
        platform: Platform,
        data: &str,
        list_keys: Option<&[String]>,
    ) -> Result<Self, crate::formats::FormatError> {
        crate::formats::from_json(Driver::for_platform(platform), data, list_keys)
    }

    /// Ingests an XML document into a config tree for `platform`.
    ///
    /// # Errors
    /// Returns [`crate::formats::FormatError`] if `source` is not well-formed XML or cannot be mapped.
    pub fn from_xml(
        platform: Platform,
        source: &str,
        list_keys: Option<&[String]>,
    ) -> Result<Self, crate::formats::FormatError> {
        crate::formats::from_xml(Driver::for_platform(platform), source, list_keys)
    }

    /// Applies a custom callback to mutate this tree.
    pub fn apply_callback<F: FnOnce(&mut Self)>(&mut self, callback: F) {
        callback(self);
    }

    /// Number of all descendant nodes in the tree.
    pub fn len(&self) -> usize {
        self.all_children(self.root).len()
    }

    /// Returns true if the tree has no child nodes.
    pub fn is_empty(&self) -> bool {
        self.arena[self.root].children.is_empty()
    }

    /// Gets an immutable reference to a node.
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.arena.get(id)
    }

    fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.arena.get_mut(id)
    }

    pub(crate) fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.arena[id]
    }

    pub(crate) const fn arena(&self) -> &Arena<Node> {
        &self.arena
    }

    pub(crate) fn reserve_nodes(&mut self, additional: usize) {
        self.arena.reserve(additional);
    }

    pub(crate) fn shrink_node_storage(&mut self) {
        self.arena.shrink_excess();
    }

    /// Number of live nodes, including the root and any unattached nodes.
    pub const fn storage_len(&self) -> usize {
        self.arena.len()
    }

    /// Updates the indentation recorded on a live node.
    pub fn set_real_indent_level(&mut self, id: NodeId, value: i32) {
        if let Some(node) = self.get_mut(id) {
            node.real_indent_level = value;
        }
    }

    /// Updates the sort weight of a live node.
    pub fn set_node_order_weight(&mut self, id: NodeId, value: i32) {
        if let Some(node) = self.get_mut(id) {
            node.order_weight = value;
        }
    }

    /// Marks whether a live node is new in the configuration.
    pub fn set_new_in_config(&mut self, id: NodeId, value: bool) {
        if let Some(node) = self.get_mut(id) {
            node.new_in_config = value;
        }
    }

    /// Gets the comments of a live node without exposing its links for mutation.
    pub fn comments_mut(&mut self, id: NodeId) -> Option<&mut BTreeSet<String>> {
        self.get_mut(id).map(Node::comments_mut)
    }

    /// Gets the instances of a live node without exposing its links for mutation.
    pub fn instances_mut(&mut self, id: NodeId) -> Option<&mut Vec<Instance>> {
        self.get_mut(id).map(Node::instances_mut)
    }

    /// Distance from `node_id` to the root (root has depth 0, top-level children have depth 1).
    pub fn depth(&self, node_id: NodeId) -> usize {
        if node_id == self.root || !self.arena.contains(node_id) {
            return 0;
        }
        let mut count = 0;
        let mut curr = self.arena[node_id].parent;
        while let Some(parent_id) = curr {
            count += 1;
            if parent_id == self.root {
                break;
            }
            curr = self.arena.get(parent_id).and_then(|p| p.parent);
        }
        count
    }

    /// Returns `true` when `node_id` is at least `limit` levels below the root.
    ///
    /// Walks at most `limit` links so the check stays cheap on shallow trees and
    /// bounded on pathological ones.
    fn depth_at_least(&self, node_id: NodeId, limit: usize) -> bool {
        if limit == 0 {
            return true;
        }
        let mut seen = 0;
        let mut curr = Some(node_id);
        while let Some(id) = curr {
            if id == self.root {
                return false;
            }
            seen += 1;
            if seen >= limit {
                return true;
            }
            curr = self.arena.get(id).and_then(|node| node.parent);
        }
        false
    }

    /// Yields ancestor `NodeId`s starting from the top-level child down to `node_id`.
    pub fn lineage(&self, node_id: NodeId) -> Vec<NodeId> {
        if node_id == self.root || !self.arena.contains(node_id) {
            return Vec::new();
        }
        let mut chain = Vec::new();
        let mut curr = Some(node_id);
        while let Some(id) = curr {
            if id == self.root {
                break;
            }
            chain.push(id);
            curr = self.arena.get(id).and_then(|n| n.parent);
        }
        chain.reverse();
        chain
    }

    /// Yields configuration texts along the lineage from top-level child down to `node_id`.
    pub fn path(&self, node_id: NodeId) -> Vec<String> {
        let mut refs = Vec::new();
        self.path_refs(node_id, &mut refs);
        refs.into_iter().map(str::to_owned).collect()
    }

    /// Replaces the buffer with text slices from the top-level child down to `node_id`.
    fn path_refs<'a>(&'a self, node_id: NodeId, buf: &mut Vec<&'a str>) {
        buf.clear();
        let mut curr = Some(node_id);
        while let Some(node) = curr
            .filter(|&id| id != self.root)
            .and_then(|id| self.arena.get(id))
        {
            buf.push(&node.text);
            curr = node.parent;
        }
        buf.reverse();
    }

    /// Checks if a node's lineage matches a sequence of match rules.
    ///
    /// Walks the parent chain against the rules in reverse rather than materializing
    /// [`Self::lineage`]; this runs for every rule of every node during remediation.
    pub fn is_lineage_match(&self, node_id: NodeId, rules: &[MatchRule]) -> bool {
        if node_id == self.root || !self.arena.contains(node_id) {
            return rules.is_empty();
        }

        let mut curr = Some(node_id);
        for rule in rules.iter().rev() {
            let Some(id) = curr.filter(|&id| id != self.root) else {
                return false;
            };
            let Some(node) = self.arena.get(id) else {
                return false;
            };
            if !rule.is_match(&node.text) {
                return false;
            }
            curr = node.parent;
        }
        curr.is_none_or(|id| id == self.root)
    }

    /// Checks if duplicate children are allowed under `parent_id`.
    ///
    /// A rule with empty `match_rules` matches the root's empty lineage, which
    /// is how a driver opts the top level into duplicates (#215).
    pub fn is_duplicate_child_allowed(&self, parent_id: NodeId) -> bool {
        self.driver
            .rules
            .parent_allows_duplicate_child
            .iter()
            .any(|rule| self.is_lineage_match(parent_id, &rule.match_rules))
    }

    /// Adds a child to `parent_id`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError::InvalidParent`] if `parent_id` is not in the arena, or
    /// [`TreeError::DuplicateChild`] if a child with the same text already exists and
    /// the platform driver does not allow duplicates under this parent.
    pub fn add_child(
        &mut self,
        parent_id: NodeId,
        text: &str,
        check_if_present: bool,
        return_if_present: bool,
    ) -> Result<NodeId, TreeError> {
        let trimmed = self.validated_child_text(parent_id, text)?;
        let indent = self.child_indent(parent_id);
        self.add_validated_child(
            parent_id,
            Arc::from(trimmed),
            indent,
            check_if_present,
            return_if_present,
        )
    }

    /// [`Tree::add_child`] for the parser's per-line hot path.
    ///
    /// `make_text` receives the child's position under `parent_id` and returns
    /// its text, which the parser has already trimmed. The new node's
    /// `real_indent_level` is `indent`. The parent is looked up once to
    /// validate and once to index and append the child, instead of per step,
    /// and the depth walk is skipped for parents within one level of the root.
    pub(crate) fn add_parsed_child(
        &mut self,
        parent_id: NodeId,
        indent: i32,
        make_text: impl FnOnce(usize) -> Arc<str>,
    ) -> Result<NodeId, TreeError> {
        let root = self.root;
        let Some(parent) = self.arena.get(parent_id) else {
            return Err(TreeError::InvalidParent(parent_id));
        };
        let position = parent.children.len();
        let shallow = parent_id == root || parent.parent == Some(root);
        let text = make_text(position);
        debug_assert_eq!(text.as_ref(), text.trim());
        if text.is_empty() {
            return Err(TreeError::EmptyText);
        }
        if !shallow && self.depth_at_least(parent_id, MAX_TREE_DEPTH) {
            return Err(TreeError::MaxDepthExceeded(MAX_TREE_DEPTH));
        }

        let predicted = self.arena.next_id();
        let children = &mut self.arena[parent_id].children;
        if children.claim(&text, predicted).is_none() {
            children.push_claimed(predicted);
            let child_id = self.insert_child_node(parent_id, text, indent);
            debug_assert_eq!(child_id, predicted);
            return Ok(child_id);
        }
        self.add_validated_child(parent_id, text, indent, true, false)
    }

    /// [`Tree::add_child`] for text already held in an `Arc`, which the new
    /// node shares when it needs no trimming.
    fn add_shared_text_child(
        &mut self,
        parent_id: NodeId,
        text: &Arc<str>,
        check_if_present: bool,
        return_if_present: bool,
    ) -> Result<NodeId, TreeError> {
        let trimmed = self.validated_child_text(parent_id, text)?;
        let shared = if trimmed.len() == text.len() {
            Arc::clone(text)
        } else {
            Arc::from(trimmed)
        };
        let indent = self.child_indent(parent_id);
        self.add_validated_child(
            parent_id,
            shared,
            indent,
            check_if_present,
            return_if_present,
        )
    }

    /// Links a new child carrying `shared` under `parent_id`.
    ///
    /// Takes the text by value and moves it into the node, so the only extra
    /// reference is the parent's index entry; borrowing it would cost a further
    /// reference-count increment and decrement for every parsed line.
    fn add_validated_child(
        &mut self,
        parent_id: NodeId,
        shared: Arc<str>,
        indent: i32,
        check_if_present: bool,
        return_if_present: bool,
    ) -> Result<NodeId, TreeError> {
        let predicted = self.arena.next_id();
        if !check_if_present {
            self.arena[parent_id]
                .children
                .append(&shared, predicted, true);
            let child_id = self.insert_child_node(parent_id, shared, indent);
            debug_assert_eq!(child_id, predicted);
            return Ok(child_id);
        }

        let Some(existing_id) = self.arena[parent_id].children.claim(&shared, predicted) else {
            let child_id = self.insert_child_node(parent_id, shared, indent);
            debug_assert_eq!(child_id, predicted);
            self.arena[parent_id].children.push_claimed(child_id);
            return Ok(child_id);
        };

        if self.is_duplicate_child_allowed(parent_id) {
            self.arena[parent_id]
                .children
                .append(&shared, predicted, false);
            let child_id = self.insert_child_node(parent_id, shared, indent);
            debug_assert_eq!(child_id, predicted);
            return Ok(child_id);
        }
        if return_if_present {
            return Ok(existing_id);
        }
        let mut path = self.path(parent_id);
        path.push(shared.to_string());
        Err(TreeError::DuplicateChild(path))
    }

    /// Trims `text` and checks that it can become a child of `parent_id`.
    fn validated_child_text<'t>(
        &self,
        parent_id: NodeId,
        text: &'t str,
    ) -> Result<&'t str, TreeError> {
        let trimmed = text.trim();
        self.validate_child(parent_id, trimmed)?;
        Ok(trimmed)
    }

    /// Checks that already-trimmed `trimmed` can become a child of `parent_id`.
    fn validate_child(&self, parent_id: NodeId, trimmed: &str) -> Result<(), TreeError> {
        if trimmed.is_empty() {
            return Err(TreeError::EmptyText);
        }

        if !self.arena.contains(parent_id) {
            return Err(TreeError::InvalidParent(parent_id));
        }

        // Central depth guard: every node in the tree is created through here, so
        // bounding depth once keeps the recursive traversals (XML, remediation,
        // dumping) from overflowing the stack. See `MAX_TREE_DEPTH`.
        if self.depth_at_least(parent_id, MAX_TREE_DEPTH) {
            return Err(TreeError::MaxDepthExceeded(MAX_TREE_DEPTH));
        }
        Ok(())
    }

    /// Inserts a node whose parent is `parent_id` without linking it into the
    /// parent's children, at `real_indent_level` `indent`.
    fn insert_child_node(&mut self, parent_id: NodeId, text: Arc<str>, indent: i32) -> NodeId {
        let mut node = Node::from_shared_text(text, Some(parent_id));
        node.real_indent_level = indent;
        self.arena.insert(node)
    }

    /// The `real_indent_level` of a new child of `parent_id`.
    fn child_indent(&self, parent_id: NodeId) -> i32 {
        self.arena[parent_id].real_indent_level + 1
    }

    /// Appends a child sharing `text` to `parent_id` without a duplicate check,
    /// validated like [`Self::add_child`].
    ///
    /// The first child carrying a text stays the one returned by lookups.
    pub(crate) fn append_shared_child(
        &mut self,
        parent_id: NodeId,
        text: &Arc<str>,
    ) -> Result<NodeId, TreeError> {
        let trimmed = self.validated_child_text(parent_id, text)?;
        let indent = self.child_indent(parent_id);
        let child_id = if trimmed.len() == text.len() {
            self.insert_child_node(parent_id, Arc::clone(text), indent)
        } else {
            self.insert_child_node(parent_id, Arc::from(trimmed), indent)
        };
        self.attach_child(parent_id, child_id);
        Ok(child_id)
    }

    /// Appends an unlinked child of `parent_id` to its children.
    fn attach_child(&mut self, parent_id: NodeId, child_id: NodeId) {
        let text = Arc::clone(&self.arena[child_id].text);
        self.arena[parent_id].children.append(&text, child_id, true);
    }

    /// Adds multiple children directly under `parent_id`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] under the same conditions as [`Tree::add_child`], for the
    /// first child that cannot be added.
    pub fn add_children(
        &mut self,
        parent_id: NodeId,
        lines: &[&str],
    ) -> Result<Vec<NodeId>, TreeError> {
        let mut ids = Vec::with_capacity(lines.len());
        for line in lines {
            ids.push(self.add_child(parent_id, line, true, false)?);
        }
        Ok(ids)
    }

    /// Adds a nested chain of children under `parent_id`, returning the deepest child.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] under the same conditions as [`Tree::add_child`], for the
    /// first level of the chain that cannot be added.
    pub fn add_children_deep(
        &mut self,
        parent_id: NodeId,
        lines: &[&str],
    ) -> Result<NodeId, TreeError> {
        let mut curr = parent_id;
        for line in lines {
            curr = self.add_child(curr, line, true, true)?;
        }
        Ok(curr)
    }

    /// Adds a shallow copy of a node from `source_tree` under `parent_id`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError::NodeNotFound`] if the source is missing, [`TreeError::InvalidParent`]
    /// if the destination parent is missing,
    /// or [`TreeError::DuplicateChild`] if the copy would duplicate an existing child.
    pub fn add_shallow_copy_of(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
        merged: bool,
    ) -> Result<NodeId, TreeError> {
        let src_node = source_tree
            .arena
            .get(source_id)
            .ok_or(TreeError::NodeNotFound(source_id))?;
        // A merge instance records the recursive tag union; a leaf's union is
        // its own tags, which `copy_node_from` reads directly.
        let branch_tags = if merged && !source_tree.has_own_tags(source_id, src_node) {
            source_tree.tags(source_id)
        } else {
            BTreeSet::new()
        };
        self.copy_node_from(parent_id, source_tree, source_id, merged, branch_tags)
    }

    /// Whether `tags(node_id)` is the node's own tag set rather than a union
    /// over its children.
    fn has_own_tags(&self, node_id: NodeId, node: &Node) -> bool {
        node.is_leaf() && node_id != self.root
    }

    /// Copies one node from `source_tree` under `parent_id`. A merged copy
    /// records an instance whose tags are `branch_tags` for branches.
    fn copy_node_from(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
        merged: bool,
        branch_tags: BTreeSet<String>,
    ) -> Result<NodeId, TreeError> {
        let src_node = source_tree
            .arena
            .get(source_id)
            .ok_or(TreeError::NodeNotFound(source_id))?;
        let new_id = self.add_shared_text_child(parent_id, &src_node.text, true, merged)?;
        let own_tags = source_tree
            .has_own_tags(source_id, src_node)
            .then(|| src_node.tags());
        let comments = src_node.comments();

        let target_node = &mut self.arena[new_id];
        target_node.order_weight = src_node.order_weight;
        // Empty writes would allocate an extras block for nothing; `Node`
        // equality and serialisation treat both representations alike.
        if !comments.is_empty() {
            target_node.comments_mut().extend(comments.iter().cloned());
        }
        if merged {
            target_node.instances_mut().push(Instance {
                id: u64::from(source_id.index),
                comments: comments.clone(),
                tags: own_tags.map_or(branch_tags, BTreeSet::clone),
            });
        }
        if let Some(tags) = own_tags
            && !tags.is_empty()
        {
            target_node.tags_mut().extend(tags.iter().cloned());
        }

        Ok(new_id)
    }

    /// Merged deep copy that returns the copied subtree's tag union, so each
    /// branch instance is filled from its children instead of rewalking them.
    fn deep_copy_merged(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
        on_copy: &mut impl FnMut(NodeId, NodeId),
    ) -> Result<(NodeId, BTreeSet<String>), TreeError> {
        let new_id =
            self.copy_node_from(parent_id, source_tree, source_id, true, BTreeSet::new())?;
        on_copy(new_id, source_id);
        let src_node = &source_tree.arena[source_id];
        if source_tree.has_own_tags(source_id, src_node) {
            return Ok((new_id, src_node.tags().clone()));
        }
        let mut union = BTreeSet::new();
        let mut result = Ok(());
        for child_id in src_node.children.iter() {
            match self.deep_copy_merged(new_id, source_tree, child_id, on_copy) {
                Ok((_, tags)) if union.is_empty() => union = tags,
                Ok((_, tags)) => union.extend(tags),
                Err(error) => {
                    // Keep the instance complete, as an eager union would be.
                    union = source_tree.tags(source_id);
                    result = Err(error);
                    break;
                }
            }
        }
        if !union.is_empty()
            && let Some(instance) = self.arena[new_id].instances_mut().last_mut()
        {
            instance.tags.clone_from(&union);
        }
        result.map(|()| (new_id, union))
    }

    /// Adds a shallow copy of a node that lives in the *same* tree.
    ///
    /// This is the aliased counterpart of [`Tree::add_shallow_copy_of`]: it takes a
    /// single mutable borrow instead of a separate source tree, which is required when
    /// the source and destination are the same tree (otherwise the caller would have to
    /// hold a write and a read lock on one `RwLock` simultaneously and deadlock).
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] under the same conditions as [`Tree::add_shallow_copy_of`].
    pub fn add_shallow_copy_within(
        &mut self,
        parent_id: NodeId,
        source_id: NodeId,
        merged: bool,
    ) -> Result<NodeId, TreeError> {
        let (text, order_weight, comments, is_leaf) = {
            let src_node = self
                .arena
                .get(source_id)
                .ok_or(TreeError::NodeNotFound(source_id))?;
            (
                Arc::<str>::clone(&src_node.text),
                src_node.order_weight,
                src_node.comments().clone(),
                src_node.is_leaf(),
            )
        };
        let tags = self.tags(source_id);
        let instances = if merged {
            vec![Instance {
                id: u64::from(source_id.index),
                comments: comments.clone(),
                tags: tags.clone(),
            }]
        } else {
            Vec::new()
        };

        let new_id = self.add_child(parent_id, &text, true, merged)?;

        let target_node = &mut self.arena[new_id];
        target_node.order_weight = order_weight;
        target_node.comments_mut().extend(comments);
        if merged {
            target_node.instances_mut().extend(instances);
        }
        if is_leaf {
            target_node.tags_mut().extend(tags);
        }

        Ok(new_id)
    }

    /// Recursively adds a deep copy of a node and all its children.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] under the same conditions as [`Tree::add_shallow_copy_of`],
    /// for the first node in the subtree that cannot be copied.
    pub fn add_deep_copy_of(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
        merged: bool,
    ) -> Result<NodeId, TreeError> {
        self.add_deep_copy_of_with(parent_id, source_tree, source_id, merged, &mut |_, _| {})
    }

    /// [`Tree::add_deep_copy_of`] that reports every copied node as
    /// `(new_id, source_id)` in preorder, immediately after it is copied.
    ///
    /// Nodes copied before an error are still reported, so callers can keep
    /// side tables in step with a partially completed copy.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] under the same conditions as [`Tree::add_deep_copy_of`].
    pub fn add_deep_copy_of_with(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
        merged: bool,
        on_copy: &mut impl FnMut(NodeId, NodeId),
    ) -> Result<NodeId, TreeError> {
        if merged {
            return self
                .deep_copy_merged(parent_id, source_tree, source_id, on_copy)
                .map(|(new_child, _)| new_child);
        }
        let new_child =
            self.copy_node_from(parent_id, source_tree, source_id, false, BTreeSet::new())?;
        on_copy(new_child, source_id);
        for child_id in source_tree.arena[source_id].children.iter() {
            self.add_deep_copy_of_with(new_child, source_tree, child_id, false, on_copy)?;
        }
        Ok(new_child)
    }

    /// Copies all ancestors in `source_tree` along the lineage down to `source_id`
    /// into this tree under `parent_id`. Existing matching children follow the driver's
    /// duplicate policy, just like non-merged shallow copies.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if any ancestor cannot be added or copied.
    pub fn add_ancestor_copy_of(
        &mut self,
        parent_id: NodeId,
        source_tree: &Self,
        source_id: NodeId,
    ) -> Result<NodeId, TreeError> {
        let lineage = source_tree.lineage(source_id);
        let mut curr = parent_id;
        for ancestor in lineage {
            curr = self.add_shallow_copy_of(curr, source_tree, ancestor, false)?;
        }
        Ok(curr)
    }

    /// Copies all ancestors in this tree along the lineage down to `source_id`
    /// under `parent_id`, following the driver's duplicate policy.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if any ancestor cannot be added or copied.
    pub fn add_ancestor_copy_within(
        &mut self,
        parent_id: NodeId,
        source_id: NodeId,
    ) -> Result<NodeId, TreeError> {
        let lineage = self.lineage(source_id);
        let mut curr = parent_id;
        for ancestor in lineage {
            curr = self.add_shallow_copy_within(curr, ancestor, false)?;
        }
        Ok(curr)
    }

    /// Merges all top-level children from `other` into this tree with `merged: true`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if copying any node fails.
    pub fn merge(&mut self, other: &Self) -> Result<(), TreeError> {
        let child_ids: Vec<NodeId> = other.arena[other.root].children.iter().collect();
        for child_id in child_ids {
            self.add_deep_copy_of(self.root, other, child_id, true)?;
        }
        Ok(())
    }

    /// Moves a child from its current parent to `new_parent_id`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError::NodeNotFound`] if `child_id` is the root or either node is
    /// missing from the arena.
    pub fn move_child(&mut self, child_id: NodeId, new_parent_id: NodeId) -> Result<(), TreeError> {
        if child_id == self.root {
            return Err(TreeError::NodeNotFound(child_id));
        }
        let old_parent = self
            .arena
            .get(child_id)
            .ok_or(TreeError::NodeNotFound(child_id))?
            .parent
            .ok_or(TreeError::NodeNotFound(child_id))?;
        for id in [old_parent, new_parent_id] {
            if !self.arena.contains(id) {
                return Err(TreeError::NodeNotFound(id));
            }
        }

        let text = Arc::<str>::clone(&self.arena[child_id].text);
        let mut old_children = std::mem::take(&mut self.arena[old_parent].children);
        old_children.delete_by_id(child_id, &self.arena);
        self.arena[old_parent].children = old_children;

        self.arena[child_id].parent = Some(new_parent_id);
        self.arena[new_parent_id]
            .children
            .append(&text, child_id, true);
        Ok(())
    }

    /// Deletes a child and all its descendants.
    pub fn delete_child(&mut self, child_id: NodeId) {
        if child_id == self.root || !self.arena.contains(child_id) {
            return;
        }
        if let Some(parent_id) = self.arena[child_id].parent
            && self.arena.contains(parent_id)
        {
            let mut parent_children = std::mem::take(&mut self.arena[parent_id].children);
            parent_children.delete_by_id(child_id, &self.arena);
            self.arena[parent_id].children = parent_children;
        }
        self.delete_subtree(child_id);
    }

    fn delete_subtree(&mut self, node_id: NodeId) {
        if !self.arena.contains(node_id) {
            return;
        }
        let children: Vec<NodeId> = self.arena[node_id].children.iter().collect();
        for child_id in children {
            self.delete_subtree(child_id);
        }
        self.arena.remove(node_id);
    }

    /// Rebuilds the text->NodeId mapping for children of `parent_id`.
    pub fn rebuild_children_mapping(&mut self, parent_id: NodeId) {
        if !self.arena.contains(parent_id) {
            return;
        }
        let mut children = std::mem::take(&mut self.arena[parent_id].children);
        children.rebuild_mapping(&self.arena);
        self.arena[parent_id].children = children;
    }

    /// Creates a child node unattached to `parent_id`'s children collection.
    pub fn create_child_unattached(&mut self, parent_id: NodeId, text: &str) -> NodeId {
        let node = Node::new(text, Some(parent_id));
        self.arena.insert(node)
    }

    /// Sets the child at `index` under `parent_id` to `new_child_id`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError::InvalidParent`] if `parent_id` is missing, or
    /// [`TreeError::NodeNotFound`] if `new_child_id` is missing,
    /// or if `index` is out of range for the parent's children.
    pub fn set_child_at(
        &mut self,
        parent_id: NodeId,
        index: usize,
        new_child_id: NodeId,
    ) -> Result<Option<NodeId>, TreeError> {
        if !self.arena.contains(parent_id) {
            return Err(TreeError::InvalidParent(parent_id));
        }
        if !self.arena.contains(new_child_id) {
            return Err(TreeError::NodeNotFound(new_child_id));
        }
        let mut children = std::mem::take(&mut self.arena[parent_id].children);
        let old_id = children.set_index(index, new_child_id, &self.arena);
        self.arena[parent_id].children = children;
        if let Some(old) = old_id {
            if let Some(node) = self.arena.get_mut(new_child_id) {
                node.parent = Some(parent_id);
            }
            Ok(Some(old))
        } else {
            Err(TreeError::NodeNotFound(new_child_id))
        }
    }

    /// Compares two nodes for equality based on text, tags, and recursively sorted children.
    pub fn node_equals(&self, a: NodeId, other_tree: &Self, b: NodeId) -> bool {
        let (node_a, node_b) = match (self.arena.get(a), other_tree.arena.get(b)) {
            (Some(na), Some(nb)) => (na, nb),
            (None, None) => return true,
            _ => return false,
        };
        if node_a.text != node_b.text {
            return false;
        }
        if self.tags(a) != other_tree.tags(b) {
            return false;
        }
        let a_children = self.sorted_children(a);
        let b_children = other_tree.sorted_children(b);
        if a_children.len() != b_children.len() {
            return false;
        }
        for (&ca, &cb) in a_children.iter().zip(b_children.iter()) {
            if !self.node_equals(ca, other_tree, cb) {
                return false;
            }
        }
        true
    }

    /// Returns the number of descendant nodes under `node_id`.
    pub fn node_count(&self, node_id: NodeId) -> usize {
        self.descendants(node_id).count()
    }

    /// Returns an iterator over all descendant `NodeId`s in pre-order insertion order.
    pub fn descendants(&self, node_id: NodeId) -> Descendants<'_> {
        Descendants::new(self, node_id)
    }

    /// Returns an iterator over all descendant `NodeId`s in pre-order, sorted by `order_weight` at each level.
    pub fn descendants_sorted(&self, node_id: NodeId) -> DescendantsSorted<'_> {
        DescendantsSorted::new(self, node_id)
    }

    /// Returns all descendant `NodeId`s recursively in insertion order.
    pub fn all_children(&self, node_id: NodeId) -> Vec<NodeId> {
        let mut result = Vec::new();
        if self.arena.contains(node_id) {
            result.reserve(self.traversal_size_hint(node_id));
            result.extend(self.descendants(node_id));
        }
        result
    }

    /// Returns sorted children for a node based on `order_weight` (stable sort).
    pub fn sorted_children(&self, node_id: NodeId) -> Vec<NodeId> {
        if let Some(node) = self.arena.get(node_id) {
            let mut list: Vec<NodeId> = node.children.iter().collect();
            list.sort_by_key(|&id| self.arena.get(id).map_or(0, |n| n.order_weight));
            list
        } else {
            Vec::new()
        }
    }

    /// Estimates how many descendants a full traversal of `node_id` will yield.
    ///
    /// A whole-tree walk visits every node, so the arena length is exact there. For a
    /// subtree we only use the direct child count, because reserving the whole arena
    /// would over-allocate badly for the many small-subtree traversals that
    /// remediation performs.
    fn traversal_size_hint(&self, node_id: NodeId) -> usize {
        if node_id == self.root {
            self.arena.len()
        } else {
            self.arena
                .get(node_id)
                .map_or(0, |n| n.children.as_slice().len())
        }
    }

    /// Returns true when `children` is already in non-decreasing `order_weight` order.
    ///
    /// `order_weight` is left at its default on the overwhelming majority of nodes, so
    /// this lets the recursive walk iterate the existing slice instead of building and
    /// sorting a throwaway `Vec` at every level.
    pub(crate) fn children_already_ordered(&self, children: &[NodeId]) -> bool {
        let mut previous = i32::MIN;
        for &id in children {
            let weight = self.arena.get(id).map_or(0, |n| n.order_weight);
            if weight < previous {
                return false;
            }
            previous = weight;
        }
        true
    }

    /// Returns all descendant `NodeId`s recursively, sorted by `order_weight` at each level.
    pub fn all_children_sorted(&self, node_id: NodeId) -> Vec<NodeId> {
        let mut result = Vec::new();
        if self.arena.contains(node_id) {
            result.reserve(self.traversal_size_hint(node_id));
            result.extend(self.descendants_sorted(node_id));
        }
        result
    }

    /// Computes the union of tags on all leaf nodes under `node_id`.
    pub fn tags(&self, node_id: NodeId) -> BTreeSet<String> {
        if let Some(node) = self.arena.get(node_id) {
            if node.is_leaf() && node_id != self.root {
                return node.tags().clone();
            }
            let mut all_tags = BTreeSet::new();
            for child_id in node.children.iter() {
                all_tags.extend(self.tags(child_id));
            }
            all_tags
        } else {
            BTreeSet::new()
        }
    }

    /// Sets tags on leaf nodes under `node_id`.
    pub fn set_tags(&mut self, node_id: NodeId, tags: BTreeSet<String>) {
        if self.arena[node_id].is_leaf() && node_id != self.root {
            let node = &mut self.arena[node_id];
            if tags.is_empty() {
                // Avoid materialising an extras block just to store nothing.
                if node.extras().is_some() {
                    node.tags_mut().clear();
                    node.shrink_extras();
                }
            } else {
                *node.tags_mut() = tags;
            }
        } else {
            let children: Vec<NodeId> = self.arena[node_id].children.iter().collect();
            for child_id in children {
                self.set_tags(child_id, tags.clone());
            }
        }
    }

    /// Adds tags to all leaf nodes under `node_id`.
    pub fn tags_add(&mut self, node_id: NodeId, tags: &[&str]) {
        if self.arena[node_id].is_leaf() && node_id != self.root {
            for tag in tags {
                self.arena[node_id].tags_mut().insert((*tag).to_string());
            }
        } else {
            let children: Vec<NodeId> = self.arena[node_id].children.iter().collect();
            for child_id in children {
                self.tags_add(child_id, tags);
            }
        }
    }

    /// Removes tags from all leaf nodes under `node_id`.
    pub fn tags_remove(&mut self, node_id: NodeId, tags: &[&str]) {
        if self.arena[node_id].is_leaf() && node_id != self.root {
            for tag in tags {
                self.arena[node_id].tags_mut().remove(*tag);
            }
        } else {
            let children: Vec<NodeId> = self.arena[node_id].children.iter().collect();
            for child_id in children {
                self.tags_remove(child_id, tags);
            }
        }
    }

    /// Returns a new `Tree` containing only nodes matching the given tags.
    ///
    /// For each child of a node, if `tags` is a subset of the child's aggregated tags,
    /// that child is shallow-copied into the new tree and recursion continues.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if copying any node fails.
    pub fn with_tags(&self, tags: &BTreeSet<String>) -> Result<Self, TreeError> {
        let mut new_tree = Self::new(self.driver.clone());
        let new_root = new_tree.root;
        self.with_tags_recursive(self.root, &mut new_tree, new_root, tags)?;
        Ok(new_tree)
    }

    fn with_tags_recursive(
        &self,
        src_parent: NodeId,
        dst_tree: &mut Self,
        dst_parent: NodeId,
        tags: &BTreeSet<String>,
    ) -> Result<(), TreeError> {
        let child_ids: Vec<NodeId> = self.arena[src_parent].children.iter().collect();
        for cid in child_ids {
            let child_tags = self.tags(cid);
            if tags.is_subset(&child_tags) {
                let new_child = dst_tree.add_shallow_copy_of(dst_parent, self, cid, false)?;
                self.with_tags_recursive(cid, dst_tree, new_child, tags)?;
            }
        }
        Ok(())
    }

    /// Tests whether a node should be included according to include/exclude tags.
    pub fn line_inclusion_test(
        &self,
        node_id: NodeId,
        include_tags: &[&str],
        exclude_tags: &[&str],
    ) -> bool {
        let tags = self.tags(node_id);
        let mut include_line = false;

        if !include_tags.is_empty() {
            include_line = include_tags.iter().any(|t| tags.contains(*t));
        }

        if !exclude_tags.is_empty() && (include_line || include_tags.is_empty()) {
            return !exclude_tags.iter().any(|t| tags.contains(*t));
        }

        include_line
    }

    /// Yields all children recursively that match include/exclude tags.
    pub fn all_children_sorted_by_tags(
        &self,
        node_id: NodeId,
        include_tags: &[&str],
        exclude_tags: &[&str],
    ) -> Vec<NodeId> {
        let mut result = Vec::new();
        if node_id == self.root {
            for child_id in self.sorted_children(self.root) {
                self.collect_children_by_tags(child_id, include_tags, exclude_tags, &mut result);
            }
        } else {
            self.collect_children_by_tags(node_id, include_tags, exclude_tags, &mut result);
        }
        result
    }

    fn collect_children_by_tags(
        &self,
        node_id: NodeId,
        include_tags: &[&str],
        exclude_tags: &[&str],
        out: &mut Vec<NodeId>,
    ) -> bool {
        let node = &self.arena[node_id];
        if node.is_leaf() {
            if self.line_inclusion_test(node_id, include_tags, exclude_tags) {
                out.push(node_id);
                true
            } else {
                false
            }
        } else {
            let start_len = out.len();
            // placeholder for branch node
            out.push(node_id);
            let mut any_included = false;
            for child_id in self.sorted_children(node_id) {
                if self.collect_children_by_tags(child_id, include_tags, exclude_tags, out) {
                    any_included = true;
                }
            }
            if any_included {
                true
            } else {
                // If no children were included, prune branch
                out.truncate(start_len);
                false
            }
        }
    }

    /// Applies tag rules to descendant nodes matching each rule's match criteria.
    pub fn apply_tag_rules(&mut self, rules: &[TagRule]) {
        for rule in rules {
            let matching_ids = self.get_children_deep(self.root, &rule.match_rules);
            let tag_refs: Vec<&str> = rule.apply_tags.iter().map(String::as_str).collect();
            for node_id in matching_ids {
                self.tags_add(node_id, &tag_refs);
            }
        }
    }

    /// Formats all children (or filtered by tags) into a single Cisco-style text string.
    pub fn rendered_text_by_tags(&self, include_tags: &[&str], exclude_tags: &[&str]) -> String {
        let node_ids = if include_tags.is_empty() && exclude_tags.is_empty() {
            self.all_children_sorted(self.root)
        } else {
            self.all_children_sorted_by_tags(self.root, include_tags, exclude_tags)
        };
        let mut buffer = String::with_capacity(node_ids.len() * 32);
        for (i, &node_id) in node_ids.iter().enumerate() {
            if i > 0 {
                buffer.push('\n');
            }
            buffer.push_str(&self.cisco_style_text(node_id, TextStyle::WithoutComments, None));
        }
        buffer
    }

    /// Looks up a direct child of `parent_id` by its exact text.
    pub fn get_child_by_text(&self, parent_id: NodeId, text: &str) -> Option<NodeId> {
        self.arena[parent_id].children.get(text)
    }

    /// Finds children of `parent_id` matching a `MatchRule`.
    pub fn get_children(&self, parent_id: NodeId, rule: &MatchRule) -> Vec<NodeId> {
        self.arena[parent_id]
            .children
            .iter()
            .filter(|&id| rule.is_match(&self.arena[id].text))
            .collect()
    }

    /// Finds the first child of `parent_id` matching a `MatchRule`.
    pub fn get_child(&self, parent_id: NodeId, rule: &MatchRule) -> Option<NodeId> {
        self.arena[parent_id]
            .children
            .iter()
            .find(|&id| rule.is_match(&self.arena[id].text))
    }

    /// Recursively finds children matching a sequence of `MatchRule`s.
    pub fn get_children_deep(&self, parent_id: NodeId, rules: &[MatchRule]) -> Vec<NodeId> {
        if rules.is_empty() {
            return Vec::new();
        }
        let first_rule = &rules[0];
        let remaining_rules = &rules[1..];
        let mut result = Vec::new();

        for child_id in self.get_children(parent_id, first_rule) {
            if remaining_rules.is_empty() {
                result.push(child_id);
            } else {
                result.extend(self.get_children_deep(child_id, remaining_rules));
            }
        }

        result
    }

    /// Returns indentation spaces for `node_id`.
    pub fn indentation(&self, node_id: NodeId) -> String {
        let depth = self.depth(node_id);
        if depth == 0 {
            String::new()
        } else {
            " ".repeat(self.driver.rules.indentation * (depth - 1))
        }
    }

    /// Sets the text of a node and updates its parent's text mapping.
    pub fn set_text(&mut self, node_id: NodeId, new_text: &str) {
        let shared: Arc<str> = Arc::from(new_text.trim());
        let old_text = std::mem::replace(&mut self.arena[node_id].text, Arc::clone(&shared));
        if let Some(parent_id) = self.arena[node_id].parent {
            let mut parent_children = std::mem::take(&mut self.arena[parent_id].children);
            parent_children.retext(node_id, &old_text, &shared, &self.arena);
            self.arena[parent_id].children = parent_children;
        }
    }

    /// Sets `order_weight` on all descendant nodes based on driver ordering rules.
    pub fn set_order_weight(&mut self) {
        let all_nodes = self.all_children(self.root);
        for node_id in all_nodes {
            for rule in &self.driver.rules.ordering {
                if self.is_lineage_match(node_id, &rule.match_rules) {
                    self.arena[node_id].order_weight = rule.weight;
                }
            }
        }
    }

    /// Finds top-level children that are defined objects with no references across the config.
    ///
    /// # Panics
    ///
    /// Panics for invalid rule regexes; use [`Self::try_unused_objects`] to handle errors.
    pub fn unused_objects(&self) -> Vec<NodeId> {
        self.try_unused_objects()
            .expect("invalid unused_objects rule")
    }

    /// Finds unused objects without silently skipping invalid regexes.
    ///
    /// # Errors
    ///
    /// Returns invalid object-name or reference-pattern errors.
    pub fn try_unused_objects(&self) -> Result<Vec<NodeId>, TreeError> {
        let mut unused = Vec::new();
        for rule in &self.driver.rules.unused_objects {
            let mut seen_names = std::collections::HashSet::new();
            let re =
                crate::regex_cache::rule_regex(&rule.name_re).map_err(TreeError::InvalidRegex)?;
            for definition_id in self.get_children_deep(self.root, &rule.match_rules) {
                let text = &self.arena[definition_id].text;
                let Some(caps) = re.captures(text) else {
                    continue;
                };
                let Some(name) = caps.name("name").map(|m| m.as_str()) else {
                    if !re.capture_names().any(|name| name == Some("name")) {
                        return Err(TreeError::InvalidRegex(format!(
                            "object-name regex {:?} has no named capture 'name'",
                            rule.name_re
                        )));
                    }
                    continue;
                };
                if !seen_names.insert(name.to_string()) {
                    continue;
                }

                if !self.try_is_object_referenced(name, &rule.reference_locations)? {
                    unused.push(definition_id);
                }
            }
        }

        Ok(unused)
    }

    /// Checks whether an object name is referenced anywhere matching the given reference locations.
    ///
    /// # Panics
    ///
    /// Panics for invalid reference regexes; use [`Self::try_is_object_referenced`] instead.
    pub fn is_object_referenced(
        &self,
        name: &str,
        locations: &[crate::models::ReferenceLocation],
    ) -> bool {
        self.try_is_object_referenced(name, locations)
            .expect("invalid object reference rule")
    }

    /// Checks references while reporting invalid patterns.
    ///
    /// # Errors
    ///
    /// Returns an error for unsupported or invalid reference patterns.
    pub fn try_is_object_referenced(
        &self,
        name: &str,
        locations: &[crate::models::ReferenceLocation],
    ) -> Result<bool, TreeError> {
        let escaped = regex::escape(name);
        for loc in locations {
            let pattern = expand_reference_re(&loc.reference_re, &escaped);
            // The object name is interpolated into the pattern, so each distinct name
            // yields a unique pattern that would never be a cache hit. Routing these
            // through the shared cache would evict reusable patterns, so compile
            // these one-off expressions without caching.
            let re = crate::regex_cache::compile_uncached(&pattern).ok_or_else(|| {
                TreeError::InvalidRegex(format!(
                    "invalid or unsupported object reference regex {pattern:?}"
                ))
            })?;
            for section_id in self.get_children_deep(self.root, &loc.match_rules) {
                for child_id in self.all_children(section_id) {
                    if re.is_match(&self.arena[child_id].text) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Determines if self.text is an idempotent command change.
    pub fn is_idempotent_command(
        &self,
        node_id: NodeId,
        other_tree: &Self,
        other_children: &[NodeId],
    ) -> bool {
        let avoid_rules = if self.driver.rules.idempotent_commands_avoid.is_empty() {
            &other_tree.driver.rules.idempotent_commands_avoid
        } else {
            &self.driver.rules.idempotent_commands_avoid
        };
        for rule in avoid_rules {
            if self.is_lineage_match(node_id, &rule.match_rules) {
                return false;
            }
        }

        self.idempotent_for(node_id, other_tree, other_children)
            .is_some()
    }

    fn fortios_idempotent_for(
        &self,
        node_id: NodeId,
        other_tree: &Self,
        other_children: &[NodeId],
    ) -> Option<NodeId> {
        let text = &self.arena[node_id].text;
        let decl = if self.driver.declaration_prefix.is_empty() {
            &other_tree.driver.declaration_prefix
        } else {
            &self.driver.declaration_prefix
        };
        if !decl.is_empty() && text.starts_with(decl) {
            // Compare the object name (second word) without collecting each
            // sibling's words: this runs once per sibling for every candidate.
            if let Some(name) = text.split_whitespace().nth(1) {
                for &other_id in other_children {
                    let other_text = &other_tree.arena[other_id].text;
                    if other_text.starts_with(decl)
                        && other_text.split_whitespace().nth(1) == Some(name)
                    {
                        return Some(other_id);
                    }
                }
            }
        }
        None
    }

    fn ciscoxr_idempotent_for(
        &self,
        node_id: NodeId,
        other_tree: &Self,
        other_children: &[NodeId],
    ) -> Option<NodeId> {
        let text = &self.arena[node_id].text;
        if let Some(parent_id) = self.arena[node_id].parent
            && parent_id != self.root
        {
            let parent_text = &self.arena[parent_id].text;
            if (parent_text.starts_with("ipv4 access-list ")
                || parent_text.starts_with("ipv6 access-list "))
                && let Some(self_sn) = text.split_whitespace().next()
            {
                for &other_id in other_children {
                    let other_text = &other_tree.arena[other_id].text;
                    if let Some(other_sn) = other_text.split_whitespace().next()
                        && self_sn == other_sn
                    {
                        return Some(other_id);
                    }
                }
            }
        }
        None
    }

    /// Finds matching child in `other_children` that is idempotent for `node_id`.
    pub fn idempotent_for(
        &self,
        node_id: NodeId,
        other_tree: &Self,
        other_children: &[NodeId],
    ) -> Option<NodeId> {
        let platform = if self.driver.platform == Platform::Generic {
            other_tree.driver.platform
        } else {
            self.driver.platform
        };
        match platform {
            Platform::FortinetFortios => {
                if let Some(found) =
                    self.fortios_idempotent_for(node_id, other_tree, other_children)
                {
                    return Some(found);
                }
            }
            Platform::CiscoXr => {
                if let Some(found) =
                    self.ciscoxr_idempotent_for(node_id, other_tree, other_children)
                {
                    return Some(found);
                }
            }
            _ => {}
        }

        self.base_idempotent_for(node_id, other_tree, other_children)
    }

    fn base_idempotent_for(
        &self,
        node_id: NodeId,
        other_tree: &Self,
        other_children: &[NodeId],
    ) -> Option<NodeId> {
        let (rules, driver) = if self.driver.rules.idempotent_commands.is_empty() {
            (
                &other_tree.driver.rules.idempotent_commands,
                &other_tree.driver,
            )
        } else {
            (&self.driver.rules.idempotent_commands, &self.driver)
        };
        if rules.is_empty() {
            return None;
        }

        let mut self_path_refs = Vec::new();
        self.path_refs(node_id, &mut self_path_refs);
        let mut other_path_refs = Vec::new();
        let (mut self_key, mut other_key) = (Vec::new(), Vec::new());

        for rule in rules {
            if !self.is_lineage_match(node_id, &rule.match_rules) {
                continue;
            }

            driver
                .try_idempotency_key_into(&self_path_refs, &rule.match_rules, &mut self_key)
                .expect("invalid idempotency rule");

            for &other_id in other_children {
                if !other_tree.is_lineage_match(other_id, &rule.match_rules) {
                    continue;
                }
                other_tree.path_refs(other_id, &mut other_path_refs);
                driver
                    .try_idempotency_key_into(&other_path_refs, &rule.match_rules, &mut other_key)
                    .expect("invalid idempotency rule");

                if !self_key.is_empty() && self_key == other_key {
                    return Some(other_id);
                }
            }
        }
        None
    }

    /// Computes the negation string for a node.
    ///
    /// # Panics
    ///
    /// Panics if a negation rule is invalid. Use [`Self::try_compute_negation`]
    /// for dynamically supplied rules.
    pub fn compute_negation(&self, node_id: NodeId) -> String {
        self.try_compute_negation(node_id)
            .expect("invalid negation rule")
    }

    /// Computes a node's negation without suppressing rule errors.
    ///
    /// # Errors
    ///
    /// Reports invalid regexes and replacement templates.
    pub fn try_compute_negation(&self, node_id: NodeId) -> Result<String, TreeError> {
        if let Some(with_cmd) = self.try_negate_with(node_id)? {
            return Ok(with_cmd);
        }
        let text = &self.arena[node_id].text;
        self.driver
            .try_compute_negation(text, |rules| self.is_lineage_match(node_id, rules))
            .map_err(TreeError::InvalidRegex)
    }

    /// Returns the custom negation string if defined by a `negate_with` rule.
    ///
    /// # Panics
    ///
    /// Panics for invalid rule regexes; use [`Self::try_negate_with`] to handle errors.
    pub fn negate_with(&self, node_id: NodeId) -> Option<String> {
        self.try_negate_with(node_id)
            .expect("invalid negate_with rule")
    }

    /// Returns a custom negation following unified-before-legacy rule order.
    ///
    /// # Errors
    ///
    /// Reports invalid regexes and replacement templates.
    pub fn try_negate_with(&self, node_id: NodeId) -> Result<Option<String>, TreeError> {
        for rule in &self.driver.rules.negation {
            if rule.strategy == crate::models::NegationStrategy::Replace
                && self.is_lineage_match(node_id, &rule.match_rules)
            {
                return Driver::try_expand_negate_with(
                    &self.arena[node_id].text,
                    &rule.as_default_with(),
                )
                .map(Some)
                .map_err(TreeError::InvalidRegex);
            }
        }
        for rule in &self.driver.rules.negate_with {
            if self.is_lineage_match(node_id, &rule.match_rules) {
                return Driver::try_expand_negate_with(&self.arena[node_id].text, rule)
                    .map(Some)
                    .map_err(TreeError::InvalidRegex);
            }
        }

        Ok(None)
    }

    /// Reports whether a node at `depth` could match a `sectional_overwrite` rule
    /// and a `sectional_overwrite_no_negate` rule, respectively.
    ///
    /// A lineage rule list of length N matches only nodes at depth N, so remediation
    /// asks once per parent rather than evaluating every rule for every child.
    pub fn sectional_overwrite_candidates(&self, depth: usize) -> (bool, bool) {
        let rules = &self.driver.rules;
        (
            rules
                .sectional_overwrite
                .iter()
                .any(|r| r.match_rules.len() == depth),
            rules
                .sectional_overwrite_no_negate
                .iter()
                .any(|r| r.match_rules.len() == depth),
        )
    }

    /// Checks if a node should use sectional overwrite with negation.
    pub fn use_sectional_overwrite(&self, node_id: NodeId) -> bool {
        for rule in &self.driver.rules.sectional_overwrite {
            if self.is_lineage_match(node_id, &rule.match_rules) {
                return true;
            }
        }
        false
    }

    /// Checks if a node should use sectional overwrite without negation.
    pub fn use_sectional_overwrite_without_negation(&self, node_id: NodeId) -> bool {
        for rule in &self.driver.rules.sectional_overwrite_no_negate {
            if self.is_lineage_match(node_id, &rule.match_rules) {
                return true;
            }
        }
        false
    }

    /// Formats a node's line in Cisco-style.
    pub fn cisco_style_text(&self, node_id: NodeId, style: TextStyle, tag: Option<&str>) -> String {
        let Some(node) = self.arena.get(node_id) else {
            return String::new();
        };
        let mut comments = Vec::new();

        match style {
            TextStyle::WithoutComments => {}
            TextStyle::Merged => {
                let mut instance_count = 0;
                let mut instance_comments = BTreeSet::new();
                for instance in node.instances() {
                    if tag.is_none_or(|t| instance.tags.contains(t)) {
                        instance_count += 1;
                        instance_comments.extend(instance.comments.clone());
                    }
                }
                let word = if instance_count == 1 {
                    "instance"
                } else {
                    "instances"
                };
                comments.push(format!("{instance_count} {word}"));
                comments.extend(instance_comments);
            }
            TextStyle::WithComments => {
                comments.extend(node.comments().clone());
            }
        }

        let comments_str = if comments.is_empty() {
            String::new()
        } else {
            comments.sort();
            format!(" !{}", comments.join(", "))
        };

        format!("{}{}{}", self.indentation(node_id), node.text, comments_str)
    }

    /// Returns the sectional exit text for a node if configured.
    pub fn sectional_exit(&self, node_id: NodeId) -> Option<String> {
        let node = self.arena.get(node_id)?;
        let has_children = !node.children.is_empty();
        self.driver
            .sectional_exit(has_children, |rules| self.is_lineage_match(node_id, rules))
    }

    /// Checks if the exit command should be at parent indentation level.
    pub fn sectional_exit_text_parent_level(&self, node_id: NodeId) -> bool {
        if !self.arena.contains(node_id) {
            return false;
        }
        for rule in &self.driver.rules.sectional_exiting {
            if self.is_lineage_match(node_id, &rule.match_rules) {
                return rule.exit_text_parent_level;
            }
        }
        false
    }

    /// Deletes a potential redundant sectional exit node at the end of `node_id`'s children.
    pub fn delete_sectional_exit(&mut self, node_id: NodeId) {
        if !self.arena.contains(node_id) {
            return;
        }
        let Some(last_id) = self.arena[node_id].children.as_slice().last().copied() else {
            return;
        };
        let is_exit = self.arena.contains(last_id)
            && self
                .driver
                .sectional_exit_line(true, |rules| self.is_lineage_match(node_id, rules))
                .is_some_and(|(exit_text, _)| self.arena[last_id].text.as_ref() == exit_text);
        if is_exit {
            self.delete_child(last_id);
        }
    }

    /// Generates rendered configuration lines.
    pub fn lines(&self, node_id: NodeId, sectional_exiting: bool) -> Vec<String> {
        if !self.arena.contains(node_id) {
            // A stale id renders as one empty line, as `cisco_style_text` does.
            return vec![String::new()];
        }
        let mut out = Vec::with_capacity(self.traversal_size_hint(node_id) + 1);
        let depth = self.depth(node_id);
        let exits = match self.arena[node_id].parent {
            Some(parent_id) if sectional_exiting => self.exit_rule_candidates(parent_id, depth),
            _ => ExitCandidates::Bits(0),
        };
        if sectional_exiting {
            self.collect_lines::<true>(node_id, depth, exits, &mut out);
        } else {
            self.collect_lines::<false>(node_id, depth, exits, &mut out);
        }
        out
    }

    /// Sectional-exit rules that could match a child of `parent_id` at
    /// `child_depth`.
    ///
    /// A rule matches only nodes as deep as it has match rules, and every match
    /// rule except the last one is decided by the shared parent lineage. Resolving
    /// that prefix once per parent leaves each child to test only its own text
    /// against the last rule, instead of re-walking its ancestors for every rule.
    fn exit_rule_candidates(&self, parent_id: NodeId, child_depth: usize) -> ExitCandidates {
        let rules = &self.driver.rules.sectional_exiting;
        if rules.len() > u64::BITS as usize {
            return ExitCandidates::Unindexed;
        }
        let mut bits = 0u64;
        for (index, rule) in rules.iter().enumerate() {
            if let Some((_, prefix)) = rule.match_rules.split_last()
                && rule.match_rules.len() == child_depth
                && self.is_lineage_match(parent_id, prefix)
            {
                bits |= 1 << index;
            }
        }
        ExitCandidates::Bits(bits)
    }

    /// Renders `node_id` and its subtree, carrying `depth` down the walk so no
    /// line re-walks its ancestors.
    fn collect_lines<const SECTIONAL_EXITING: bool>(
        &self,
        node_id: NodeId,
        depth: usize,
        exits: ExitCandidates,
        out: &mut Vec<String>,
    ) {
        let node = &self.arena[node_id];
        let is_root = node_id == self.root;
        let indentation = self.driver.rules.indentation;
        if !is_root {
            out.push(indented(indentation * depth.saturating_sub(1), &node.text));
        }

        let children = node.children.as_slice();
        let child_exits = if SECTIONAL_EXITING && !children.is_empty() {
            self.exit_rule_candidates(node_id, depth + 1)
        } else {
            ExitCandidates::Bits(0)
        };
        if self.children_already_ordered(children) {
            for &child_id in children {
                self.collect_lines::<SECTIONAL_EXITING>(child_id, depth + 1, child_exits, out);
            }
        } else {
            for child_id in self.sorted_children(node_id) {
                self.collect_lines::<SECTIONAL_EXITING>(child_id, depth + 1, child_exits, out);
            }
        }

        if is_root || !SECTIONAL_EXITING {
            return;
        }
        let has_children = !children.is_empty();
        let exit = match exits {
            ExitCandidates::Bits(bits) => {
                self.driver
                    .sectional_exit_line_where(has_children, |index, rules| {
                        bits & (1 << index) != 0
                            && rules.last().is_some_and(|rule| rule.is_match(&node.text))
                    })
            }
            ExitCandidates::Unindexed => self
                .driver
                .sectional_exit_line(has_children, |rules| self.is_lineage_match(node_id, rules)),
        };
        if let Some((exit_text, parent_level)) = exit {
            let exit_depth = if parent_level {
                depth.saturating_sub(1)
            } else {
                depth
            };
            out.push(indented(indentation * exit_depth, exit_text));
        }
    }

    /// Computes the remediation configuration to get from `self` to `target`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if the remediation tree cannot be assembled.
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Platform, Tree};
    ///
    /// let running = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "vlan 10\n  name Marketing\nvlan 20\n  name Engineering\n",
    /// )?;
    /// let intended = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "vlan 10\n  name Marketing\n",
    /// )?;
    ///
    /// let remediation = running.config_to_get_to(&intended)?;
    /// assert_eq!(remediation.dump_simple(false), vec!["no vlan 20"]);
    /// # Ok::<(), hier_config_core::TreeError>(())
    /// ```
    pub fn config_to_get_to(&self, target: &Self) -> Result<Self, TreeError> {
        crate::remediation::config_to_get_to(self, target)
    }

    /// Computes the future configuration after applying `config` to `self`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if the predicted tree cannot be assembled.
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Platform, Tree};
    ///
    /// let running = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "interface GigabitEthernet0/1\n  shutdown\n",
    /// )?;
    /// let remediation = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "interface GigabitEthernet0/1\n  no shutdown\n  description Production Link\n",
    /// )?;
    ///
    /// let future = running.future(&remediation, true)?;
    /// assert_eq!(
    ///     future.dump_simple(false),
    ///     vec![
    ///         "interface GigabitEthernet0/1",
    ///         "  description Production Link",
    ///     ]
    /// );
    /// # Ok::<(), hier_config_core::TreeError>(())
    /// ```
    pub fn future(&self, config: &Self, prune_empty_branches: bool) -> Result<Self, TreeError> {
        crate::remediation::future(self, config, prune_empty_branches)
    }

    /// Computes the difference between `self` and `target`.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if the difference tree cannot be assembled.
    pub fn difference(&self, target: &Self) -> Result<Self, TreeError> {
        crate::remediation::difference(self, target)
    }

    /// Computes unified diff lines between `self` and `target`.
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Platform, Tree};
    ///
    /// let running = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "interface GigabitEthernet0/1\n  shutdown\n",
    /// )?;
    /// let intended = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "interface GigabitEthernet0/1\n  no shutdown\n",
    /// )?;
    ///
    /// let diff = running.unified_diff(&intended);
    /// assert!(!diff.is_empty());
    /// # Ok::<(), hier_config_core::TreeError>(())
    /// ```
    pub fn unified_diff(&self, target: &Self) -> Vec<String> {
        crate::remediation::unified_diff(self, target)
    }

    /// Serializes configuration tree to `Dump`.
    pub fn dump(&self) -> Dump {
        let mut lines = Vec::with_capacity(self.arena.len());
        self.dump_children(self.root, 1, &mut lines);
        Dump { lines }
    }

    /// Appends the sorted subtree below `node_id` to `out` in pre-order and
    /// returns the union of its leaf tags, so each node's tags are computed
    /// once from its children instead of by a fresh walk per node.
    fn dump_children(
        &self,
        node_id: NodeId,
        depth: usize,
        out: &mut Vec<DumpLine>,
    ) -> BTreeSet<String> {
        let mut union = BTreeSet::new();
        let children = self.arena[node_id].children.as_slice();
        let sorted;
        let ordered = if self.children_already_ordered(children) {
            children
        } else {
            sorted = self.sorted_children(node_id);
            &sorted
        };
        for &child_id in ordered {
            let node = &self.arena[child_id];
            let index = out.len();
            out.push(DumpLine {
                depth,
                text: String::from(&*node.text),
                tags: BTreeSet::new(),
                comments: node.comments().clone(),
                new_in_config: node.new_in_config,
            });
            let tags = if node.is_leaf() {
                node.tags().clone()
            } else {
                self.dump_children(child_id, depth + 1, out)
            };
            if !tags.is_empty() {
                union.extend(tags.iter().cloned());
                out[index].tags = tags;
            }
        }
        union
    }

    /// Reconstructs the tree structure from a [`Dump`].
    ///
    /// Rebuilds nodes and parent-child hierarchy in O(N) using the dump's
    /// depth numbers and a stack of ancestor [`NodeId`]s.
    ///
    /// # Errors
    ///
    /// Returns [`TreeError`] if a node cannot be created or has an invalid parent.
    pub fn load_from_dump(&mut self, dump: &Dump) -> Result<(), TreeError> {
        let mut stack = vec![self.root];
        for line in &dump.lines {
            if line.depth == 0 {
                continue;
            }
            if line.depth <= stack.len() {
                stack.truncate(line.depth);
            }
            let parent_id = *stack.last().unwrap_or(&self.root);
            let child_id = self.add_child(parent_id, &line.text, true, false)?;
            {
                let node = &mut self.arena[child_id];
                if !line.tags.is_empty() {
                    node.tags_mut().clone_from(&line.tags);
                }
                if !line.comments.is_empty() {
                    node.comments_mut().clone_from(&line.comments);
                }
                node.new_in_config = line.new_in_config;
                node.shrink_extras();
            }
            stack.push(child_id);
        }
        Ok(())
    }

    /// Returns rendered lines without comments.
    ///
    /// # Example
    ///
    /// ```
    /// use hier_config_core::{Platform, Tree};
    ///
    /// let tree = Tree::from_str(
    ///     Platform::CiscoIos,
    ///     "interface GigabitEthernet0/1\n  description Uplink\n",
    /// )?;
    ///
    /// assert_eq!(
    ///     tree.dump_simple(false),
    ///     vec!["interface GigabitEthernet0/1", "  description Uplink"]
    /// );
    /// # Ok::<(), hier_config_core::TreeError>(())
    /// ```
    pub fn dump_simple(&self, sectional_exiting: bool) -> Vec<String> {
        self.lines(self.root, sectional_exiting)
    }

    /// Deep structural equality comparison between two subtrees across trees.
    pub fn node_eq(&self, id_a: NodeId, other_tree: &Self, id_b: NodeId) -> bool {
        let node_a = &self.arena[id_a];
        let node_b = &other_tree.arena[id_b];

        if node_a.text != node_b.text || self.tags(id_a) != other_tree.tags(id_b) {
            return false;
        }

        self.children_eq(id_a, other_tree, id_b)
    }

    /// Structural equality comparison for children of two nodes.
    pub fn children_eq(&self, id_a: NodeId, other_tree: &Self, id_b: NodeId) -> bool {
        let children_a = &self.arena[id_a].children;
        let children_b = &other_tree.arena[id_b].children;

        if children_a.is_empty() && children_b.is_empty() {
            return true;
        }
        if children_a.len() != children_b.len() {
            return false;
        }

        // Compare key sets
        let keys_a: BTreeSet<&str> = children_a.keys().collect();
        let keys_b: BTreeSet<&str> = children_b.keys().collect();
        if keys_a != keys_b {
            return false;
        }

        let sorted_a = self.sorted_children(id_a);
        let sorted_b = other_tree.sorted_children(id_b);

        sorted_a
            .into_iter()
            .zip(sorted_b)
            .all(|(ca, cb)| self.node_eq(ca, other_tree, cb))
    }
}

#[derive(Clone, Copy)]
enum ExitCandidates {
    Bits(u64),
    Unindexed,
}

/// Pre-order depth-first iterator over descendant [`NodeId`]s in insertion order.
#[derive(Debug)]
pub struct Descendants<'a> {
    tree: &'a Tree,
    stack: Vec<std::slice::Iter<'a, NodeId>>,
}

impl<'a> Descendants<'a> {
    pub(crate) fn new(tree: &'a Tree, root: NodeId) -> Self {
        let mut stack = Vec::with_capacity(8);
        if let Some(node) = tree.arena.get(root) {
            let slice = node.children.as_slice();
            if !slice.is_empty() {
                stack.push(slice.iter());
            }
        }
        Self { tree, stack }
    }
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(top) = self.stack.last_mut() {
            if let Some(&child_id) = top.next() {
                if let Some(child_node) = self.tree.arena.get(child_id) {
                    let child_slice = child_node.children.as_slice();
                    if !child_slice.is_empty() {
                        self.stack.push(child_slice.iter());
                    }
                }
                return Some(child_id);
            }
            self.stack.pop();
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.tree.arena.len()))
    }
}

#[derive(Debug)]
enum SortedFrame<'a> {
    Slice(std::slice::Iter<'a, NodeId>),
    Vec(std::vec::IntoIter<NodeId>),
}

/// Pre-order depth-first iterator over descendant [`NodeId`]s sorted by `order_weight` at each level.
#[derive(Debug)]
pub struct DescendantsSorted<'a> {
    tree: &'a Tree,
    stack: Vec<SortedFrame<'a>>,
}

impl<'a> DescendantsSorted<'a> {
    pub(crate) fn new(tree: &'a Tree, root: NodeId) -> Self {
        let mut stack = Vec::with_capacity(8);
        if let Some(frame) = Self::frame_for_node(tree, root) {
            stack.push(frame);
        }
        Self { tree, stack }
    }

    fn frame_for_node(tree: &'a Tree, node_id: NodeId) -> Option<SortedFrame<'a>> {
        let node = tree.arena.get(node_id)?;
        let children = node.children.as_slice();
        if children.is_empty() {
            None
        } else if tree.children_already_ordered(children) {
            Some(SortedFrame::Slice(children.iter()))
        } else {
            Some(SortedFrame::Vec(tree.sorted_children(node_id).into_iter()))
        }
    }
}

impl Iterator for DescendantsSorted<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(top) = self.stack.last_mut() {
            let next_id = match top {
                SortedFrame::Slice(it) => it.next().copied(),
                SortedFrame::Vec(it) => it.next(),
            };
            if let Some(child_id) = next_id {
                if let Some(child_frame) = Self::frame_for_node(self.tree, child_id) {
                    self.stack.push(child_frame);
                }
                return Some(child_id);
            }
            self.stack.pop();
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.tree.arena.len()))
    }
}

fn indented(width: usize, text: &str) -> String {
    let mut line = String::with_capacity(width + text.len());
    line.extend(std::iter::repeat_n(' ', width));
    line.push_str(text);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_duplicate_children_allowed_at_root_by_empty_rule() {
        // A rule with no match_rules describes root's (empty) lineage, so it
        // must permit duplicates directly under root. See netdevops/hier_config#215.
        let mut tree = Tree::for_platform(Platform::Generic);
        tree.driver.rules.parent_allows_duplicate_child.push(
            crate::models::ParentAllowsDuplicateChildRule {
                match_rules: Vec::new(),
            },
        );

        assert!(tree.is_duplicate_child_allowed(tree.root));
        tree.add_child(tree.root, "vlan 10", true, false).unwrap();
        tree.add_child(tree.root, "vlan 10", true, false).unwrap();
        assert_eq!(tree.arena[tree.root].children.len(), 2);
    }

    #[test]
    fn test_duplicate_children_rejected_at_root_without_a_rule() {
        let mut tree = Tree::for_platform(Platform::Generic);
        assert!(!tree.is_duplicate_child_allowed(tree.root));
        tree.add_child(tree.root, "vlan 10", true, false).unwrap();
        assert!(matches!(
            tree.add_child(tree.root, "vlan 10", true, false),
            Err(TreeError::DuplicateChild { .. })
        ));
    }

    #[test]
    fn test_tree_add_child_and_hierarchy() {
        let mut tree = Tree::for_platform(Platform::Generic);
        let iface = tree
            .add_child(tree.root, "interface GigabitEthernet0/1", true, false)
            .unwrap();
        let ip = tree
            .add_child(iface, "ip address 192.168.1.1 255.255.255.0", true, false)
            .unwrap();

        assert_eq!(tree.depth(iface), 1);
        assert_eq!(tree.depth(ip), 2);
        assert_eq!(
            tree.path(ip),
            vec![
                "interface GigabitEthernet0/1",
                "ip address 192.168.1.1 255.255.255.0"
            ]
        );

        let rendered = tree.dump_simple(false);
        assert_eq!(
            rendered,
            vec![
                "interface GigabitEthernet0/1",
                "  ip address 192.168.1.1 255.255.255.0",
            ]
        );
    }

    #[test]
    fn append_shared_child_skips_duplicate_check_and_keeps_first_indexed() {
        let mut tree = Tree::for_platform(Platform::Generic);
        let parent = tree
            .add_child(tree.root, "interface Gi1", true, false)
            .unwrap();
        let first = tree.add_child(parent, "shutdown", true, false).unwrap();

        let shared: Arc<str> = Arc::from("shutdown");
        let second = tree.append_shared_child(parent, &shared).unwrap();
        assert!(Arc::ptr_eq(&tree.arena[second].text, &shared));
        assert_eq!(tree.arena[parent].children.len(), 2);
        assert_eq!(tree.arena[parent].children.get("shutdown"), Some(first));
        assert_eq!(tree.path(second), ["interface Gi1", "shutdown"]);
        assert_eq!(
            tree.arena[second].real_indent_level,
            tree.arena[parent].real_indent_level + 1
        );

        let padded = tree
            .append_shared_child(parent, &Arc::from("  description a "))
            .unwrap();
        assert_eq!(tree.arena[padded].text.as_ref(), "description a");
        assert_eq!(
            tree.arena[parent].children.get("description a"),
            Some(padded)
        );
        assert!(matches!(
            tree.append_shared_child(parent, &Arc::from("   ")),
            Err(TreeError::EmptyText)
        ));
        assert_eq!(tree.arena[parent].children.len(), 3);
    }

    #[test]
    fn add_parsed_child_rejects_stale_parents_and_empty_text() {
        let mut tree = Tree::for_platform(Platform::Generic);
        let stale = tree.add_child(tree.root, "gone", true, false).unwrap();
        tree.delete_child(stale);
        assert_eq!(
            tree.add_parsed_child(stale, 0, |_| Arc::from("x")),
            Err(TreeError::InvalidParent(stale))
        );
        assert_eq!(
            tree.add_parsed_child(tree.root, 0, |_| Arc::from("")),
            Err(TreeError::EmptyText)
        );
        assert!(tree.arena[tree.root].children.is_empty());
    }

    #[test]
    fn reserved_node_storage_shrinks_only_after_a_large_overestimate() {
        let mut tree = Tree::for_platform(Platform::Generic);
        tree.reserve_nodes(1_000);
        let child = tree
            .add_parsed_child(tree.root, 0, |_| Arc::from("hostname a"))
            .unwrap();
        assert_eq!(tree[child].text.as_ref(), "hostname a");
        assert!(tree.arena().capacity() >= 1_000);
        tree.shrink_node_storage();
        assert_eq!(tree.storage_len(), 2);
        assert!(tree.arena().capacity() <= 2 * tree.storage_len());
    }

    #[test]
    fn sectional_overwrite_candidates_reflect_rule_depths() {
        let mut tree = Tree::for_platform(Platform::CiscoXr);
        // XR's overwrite rules are all top-level.
        assert_eq!(tree.sectional_overwrite_candidates(1), (true, true));
        assert_eq!(tree.sectional_overwrite_candidates(2), (false, false));

        tree.driver.rules.sectional_overwrite.clear();
        tree.driver
            .rules
            .sectional_overwrite
            .push(crate::models::SectionalOverwriteRule {
                match_rules: vec![MatchRule::startswith("route-policy"), MatchRule::new()],
            });
        assert_eq!(tree.sectional_overwrite_candidates(1), (false, true));
        assert_eq!(tree.sectional_overwrite_candidates(2), (true, false));
    }

    #[test]
    fn test_tree_duplicate_child_error() {
        let mut tree = Tree::for_platform(Platform::Generic);
        tree.add_child(tree.root, "hostname Router1", true, false)
            .unwrap();
        let err = tree.add_child(tree.root, "hostname Router1", true, false);
        assert_eq!(
            err,
            Err(TreeError::DuplicateChild(vec![
                "hostname Router1".to_owned()
            ]))
        );
    }

    #[test]
    fn depth_at_least_zero_holds_for_every_node() {
        let tree = Tree::for_platform(Platform::Generic);
        assert!(tree.depth_at_least(tree.root, 0));
        assert!(!tree.depth_at_least(tree.root, 1));
    }

    #[test]
    fn test_load_from_dump_round_trip() {
        let mut tree = Tree::for_platform(Platform::CiscoIos);
        let iface = tree
            .add_child(tree.root, "interface GigabitEthernet0/1", true, false)
            .unwrap();
        let ip = tree
            .add_child(iface, "ip address 192.168.1.1 255.255.255.0", true, false)
            .unwrap();
        tree.arena[ip].tags_mut().insert("safe".to_string());
        tree.arena[ip]
            .comments_mut()
            .insert("configured by automation".to_string());
        tree.arena[ip].new_in_config = true;

        let dump = tree.dump();
        assert_eq!(dump.lines.len(), 2);
        assert_eq!(dump.lines[0].depth, 1);
        assert_eq!(dump.lines[1].depth, 2);

        let mut restored = Tree::for_platform(Platform::CiscoIos);
        restored.load_from_dump(&dump).unwrap();

        assert_eq!(restored.dump(), dump);
        assert_eq!(restored.dump_simple(false), tree.dump_simple(false));
    }

    #[test]
    fn test_descendants_iterators_and_node_count() {
        let mut tree = Tree::for_platform(Platform::CiscoIos);
        assert_eq!(tree.node_count(tree.root), 0);
        assert_eq!(tree.descendants(tree.root).count(), 0);
        assert_eq!(tree.descendants_sorted(tree.root).count(), 0);

        let iface = tree
            .add_child(tree.root, "interface GigabitEthernet0/1", true, false)
            .unwrap();
        let ip = tree
            .add_child(iface, "ip address 192.168.1.1 255.255.255.0", true, false)
            .unwrap();
        let desc = tree
            .add_child(iface, "description Test Link", true, false)
            .unwrap();
        let vlan = tree.add_child(tree.root, "vlan 10", true, false).unwrap();

        assert_eq!(tree.node_count(tree.root), 4);
        assert_eq!(tree.node_count(iface), 2);
        assert_eq!(tree.node_count(ip), 0);

        let desc_ids: Vec<NodeId> = tree.descendants(tree.root).collect();
        assert_eq!(desc_ids, tree.all_children(tree.root));
        assert_eq!(desc_ids, vec![iface, ip, desc, vlan]);

        let desc_sorted_ids: Vec<NodeId> = tree.descendants_sorted(tree.root).collect();
        assert_eq!(desc_sorted_ids, tree.all_children_sorted(tree.root));

        // Test non-trivial ordering
        tree.arena[desc].order_weight = -10;
        let desc_sorted_weighted: Vec<NodeId> = tree.descendants_sorted(tree.root).collect();
        assert_eq!(desc_sorted_weighted, tree.all_children_sorted(tree.root));
        assert_eq!(desc_sorted_weighted, vec![iface, desc, ip, vlan]);
    }

    #[test]
    fn test_tree_merge() {
        let mut tree1 = Tree::for_platform(Platform::CiscoIos);
        tree1
            .add_children_deep(tree1.root, &["interface GigabitEthernet0/1", "shutdown"])
            .unwrap();

        let mut tree2 = Tree::for_platform(Platform::CiscoIos);
        tree2
            .add_children_deep(
                tree2.root,
                &["interface GigabitEthernet0/1", "description uplink"],
            )
            .unwrap();
        tree2
            .add_children_deep(tree2.root, &["vlan 10", "name USERS"])
            .unwrap();

        tree1.merge(&tree2).unwrap();

        let dumped = tree1.dump_simple(false);
        assert_eq!(
            dumped,
            vec![
                "interface GigabitEthernet0/1",
                "  shutdown",
                "  description uplink",
                "vlan 10",
                "  name USERS",
            ]
        );
    }

    #[test]
    fn test_tree_with_tags() {
        let mut tree = Tree::for_platform(Platform::CiscoIos);
        let iface = tree
            .add_child(tree.root, "interface GigabitEthernet0/1", true, false)
            .unwrap();
        tree.arena[iface].tags_mut().insert("prod".to_string());
        let desc = tree
            .add_child(iface, "description link", true, false)
            .unwrap();
        tree.arena[desc].tags_mut().insert("prod".to_string());
        let shut = tree.add_child(iface, "shutdown", true, false).unwrap();
        tree.arena[shut].tags_mut().insert("maint".to_string());

        let mut tags = BTreeSet::new();
        tags.insert("prod".to_string());

        let filtered = tree.with_tags(&tags).unwrap();
        let dumped = filtered.dump_simple(false);
        assert_eq!(
            dumped,
            vec!["interface GigabitEthernet0/1", "  description link"]
        );
    }

    #[test]
    fn test_tree_add_ancestor_copy_of() {
        let mut src = Tree::for_platform(Platform::CiscoIos);
        let ip = src
            .add_children_deep(
                src.root,
                &["interface Vlan2", "ip address 192.168.1.1 255.255.255.0"],
            )
            .unwrap();

        let mut dst = Tree::for_platform(Platform::CiscoIos);
        let copied = dst.add_ancestor_copy_of(dst.root, &src, ip).unwrap();

        assert_eq!(dst.depth(copied), 2);
        assert_eq!(
            dst.dump_simple(false),
            vec!["interface Vlan2", "  ip address 192.168.1.1 255.255.255.0"]
        );
    }
}
