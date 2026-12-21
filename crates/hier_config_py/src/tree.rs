//! Shared tree state and handle interning cache.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use hier_config_core::{NodeId, Platform, Tree};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PySet, PyString, PyWeakrefMethods, PyWeakrefReference};
use rustc_hash::FxHashMap;

/// Lock poisoning is an error, not permission to continue with damaged state.
pub(crate) trait PyRwLockExt<T> {
    fn read_py(&self) -> PyResult<RwLockReadGuard<'_, T>>;
    fn write_py(&self) -> PyResult<RwLockWriteGuard<'_, T>>;
}

impl<T> PyRwLockExt<T> for RwLock<T> {
    fn read_py(&self) -> PyResult<RwLockReadGuard<'_, T>> {
        self.read().map_err(|_| {
            pyo3::exceptions::PyRuntimeError::new_err("configuration lock is poisoned")
        })
    }

    fn write_py(&self) -> PyResult<RwLockWriteGuard<'_, T>> {
        self.write().map_err(|_| {
            pyo3::exceptions::PyRuntimeError::new_err("configuration lock is poisoned")
        })
    }
}

pub(crate) fn ensure_live(tree: &Tree, node_id: NodeId) -> PyResult<()> {
    if tree.get(node_id).is_some() {
        Ok(())
    } else {
        Err(pyo3::exceptions::PyValueError::new_err(
            "configuration node has been deleted",
        ))
    }
}

/// Per-node Python-visible mutable state.
///
/// Every field is created on first access. Iterating a large configuration
/// materializes a handle per node but almost never touches these, so allocating
/// them eagerly would cost two Python objects per node for nothing.
///
/// Comments are deliberately absent: they live only in the Rust arena and are
/// exposed through the live [`crate::comments::PyNodeComments`] view, so there
/// is exactly one source of truth for them.
#[derive(Debug, Default)]
pub struct NodePyData {
    pub facts: Option<Py<PyDict>>,
    pub instances: Option<Py<PyList>>,
}

#[derive(Debug)]
pub struct SharedTree {
    pub tree: RwLock<Tree>,
    pub platform: Platform,
    // Keyed by internal arena ids rather than configuration text, so the
    // unseeded Fx hasher cannot be flooded by crafted input.
    pub node_data: RwLock<FxHashMap<NodeId, NodePyData>>,
    pub intern_cache: RwLock<FxHashMap<NodeId, Py<PyWeakrefReference>>>,
    /// Set whenever a non-exact `HConfigChild` subclass handle is inserted into
    /// `intern_cache` (via cross-tree `move()`), so native copy/merge fast paths
    /// can skip scanning `intern_cache` in the common case.
    pub has_non_exact_interned: AtomicBool,
    /// Weak handle to the owning `HConfig`.
    ///
    /// A strong `Py<PyAny>` here would close a reference cycle through the Rust
    /// `Arc<SharedTree>`, which `CPython`'s cycle collector cannot see, so no
    /// configuration would ever be freed. The same weak-handle pattern as
    /// `intern_cache` keeps the handle cheap to re-materialize instead.
    pub root_handle: RwLock<Option<Py<PyWeakrefReference>>>,
    pub driver_obj: RwLock<Option<Py<PyAny>>>,
    /// What the driver's rules looked like when this tree's Rust rules were
    /// last set. It always describes the rules the Rust tree holds, so a tree
    /// whose rules were cloned from another can share that tree's fingerprint.
    pub synced: RwLock<Option<Arc<RulesFingerprint>>>,
}

/// The state of a driver's rules at the moment they were synced into Rust.
///
/// `HConfigDriverRules` is frozen, so once a rules object exists only the
/// contents of its list fields can change. Holding the rules object, every
/// field value and every list item (rather than their `id()`s) makes the
/// identity comparisons sound: a freed object's address can be reused, a live
/// reference cannot. Every field is recorded, not just the lists, so a rules
/// subclass that is not frozen is covered too.
#[derive(Debug)]
pub struct RulesFingerprint {
    rules: Py<PyAny>,
    fields: Vec<FieldFingerprint>,
    /// `None` for a test double whose prefixes are not strings.
    prefixes: Option<(String, String)>,
    /// Hash of [`Self::same_content`]'s inputs, to rule most entries out cheaply.
    content_hash: u64,
}

#[derive(Debug)]
struct FieldFingerprint {
    name: Py<PyString>,
    value: Py<PyAny>,
    /// The items of a list field, in order.
    items: Option<Vec<Py<PyAny>>>,
}

fn content_hash(
    rules: &Bound<'_, PyAny>,
    fields: &[FieldFingerprint],
    prefixes: Option<&(String, String)>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    rules.get_type().as_ptr().hash(&mut hasher);
    prefixes.hash(&mut hasher);
    for field in fields {
        match &field.items {
            Some(items) => items
                .iter()
                .for_each(|item| item.as_ptr().hash(&mut hasher)),
            None => field.value.as_ptr().hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// Rules already read from Python, shared by every tree whose driver holds the
/// same rule objects.
///
/// `get_hconfig(platform, ...)` builds a new driver per call, but its rules
/// reuse the same frozen rule objects, so without this each parse would
/// serialise and re-validate an identical rule set. Entries hold their rule
/// objects, which keeps the identity comparisons sound.
struct SharedRules {
    fingerprint: Arc<RulesFingerprint>,
    rules: hier_config_core::DriverRules,
}

fn shared_rules() -> &'static std::sync::Mutex<Vec<SharedRules>> {
    static SHARED: std::sync::OnceLock<std::sync::Mutex<Vec<SharedRules>>> =
        std::sync::OnceLock::new();
    SHARED.get_or_init(Default::default)
}

/// Bounds [`shared_rules`]; drivers with per-instance rules each add an entry.
const SHARED_RULES_CAPACITY: usize = 32;

fn rule_cache_poisoned<T>(_: T) -> PyErr {
    pyo3::exceptions::PyRuntimeError::new_err("driver rule cache poisoned")
}

/// The core rules for `rules_obj`, from [`shared_rules`] when a driver with the
/// same rule objects was read before, otherwise read from Python and shared.
///
/// Returns `Ok(None)` for the `MagicMock` shape, as [`build_driver_rules`] does.
fn read_rules(
    py: Python<'_>,
    rules_obj: &Bound<'_, PyAny>,
    fingerprint: &Arc<RulesFingerprint>,
) -> PyResult<Option<hier_config_core::DriverRules>> {
    if let Some(shared) = shared_rules()
        .lock()
        .map_err(rule_cache_poisoned)?
        .iter()
        .find(|shared| shared.fingerprint.same_content(fingerprint, py))
    {
        return Ok(Some(shared.rules.clone()));
    }
    let Some(driver_rules) = build_driver_rules(py, rules_obj)? else {
        return Ok(None);
    };
    let mut shared = shared_rules().lock().map_err(rule_cache_poisoned)?;
    if shared.len() >= SHARED_RULES_CAPACITY {
        shared.clear();
    }
    shared.push(SharedRules {
        fingerprint: Arc::clone(fingerprint),
        rules: driver_rules.clone(),
    });
    Ok(Some(driver_rules))
}

/// The driver's `negation_prefix` and `declaration_prefix`, or `None` when a
/// test double returns something other than strings.
fn driver_prefixes(driver: &Bound<'_, PyAny>) -> PyResult<Option<(String, String)>> {
    let negation = driver.getattr("negation_prefix")?.extract::<String>();
    let declaration = driver.getattr("declaration_prefix")?.extract::<String>();
    Ok(match (negation, declaration) {
        (Ok(negation), Ok(declaration)) => Some((negation, declaration)),
        _ => None,
    })
}

impl RulesFingerprint {
    fn capture(rules: &Bound<'_, PyAny>, prefixes: Option<(String, String)>) -> PyResult<Self> {
        let mut fields = Vec::new();
        // A test double has no pydantic fields to record; its rules are never
        // read into Rust, so the rules object's identity is all that matters.
        if prefixes.is_some()
            && let Ok(model_fields) = rules.get_type().getattr("model_fields")
            && let Ok(names) = model_fields.try_iter()
        {
            for name in names {
                let name = name?.cast_into::<PyString>()?;
                let value = rules.getattr(&name)?;
                let items = value
                    .cast::<PyList>()
                    .ok()
                    .map(|list| list.iter().map(Bound::unbind).collect());
                fields.push(FieldFingerprint {
                    name: name.unbind(),
                    value: value.unbind(),
                    items,
                });
            }
        }
        let content_hash = content_hash(rules, &fields, prefixes.as_ref());
        Ok(Self {
            rules: rules.clone().unbind(),
            fields,
            prefixes,
            content_hash,
        })
    }

    /// Whether `other` holds the same rule objects, not necessarily in the
    /// same rules object or the same lists.
    ///
    /// Fresh drivers of a platform build new lists around one shared set of
    /// frozen rule objects, so this is what lets them share parsed rules.
    fn same_content(&self, other: &Self, py: Python<'_>) -> bool {
        self.content_hash == other.content_hash
            && self.prefixes == other.prefixes
            && self
                .rules
                .bind(py)
                .get_type()
                .is(other.rules.bind(py).get_type())
            && self.fields.len() == other.fields.len()
            && self.fields.iter().zip(&other.fields).all(|(mine, theirs)| {
                mine.name.bind(py).is(theirs.name.bind(py))
                    && match (&mine.items, &theirs.items) {
                        (Some(mine), Some(theirs)) => {
                            mine.len() == theirs.len()
                                && mine
                                    .iter()
                                    .zip(theirs)
                                    .all(|(a, b)| a.bind(py).is(b.bind(py)))
                        }
                        (None, None) => mine.value.bind(py).is(theirs.value.bind(py)),
                        _ => false,
                    }
            })
    }

    /// Whether `driver` still has exactly the rules this fingerprint recorded.
    fn matches(&self, driver: &Bound<'_, PyAny>, rules: &Bound<'_, PyAny>) -> PyResult<bool> {
        let py = driver.py();
        if !rules.is(self.rules.bind(py)) || driver_prefixes(driver)? != self.prefixes {
            return Ok(false);
        }
        for field in &self.fields {
            let value = rules.getattr(field.name.bind(py))?;
            if !value.is(field.value.bind(py)) {
                return Ok(false);
            }
            if let Some(items) = &field.items {
                let list = value.cast::<PyList>()?;
                if list.len() != items.len()
                    || !items
                        .iter()
                        .zip(list.iter())
                        .all(|(recorded, current)| current.is(recorded.bind(py)))
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

impl SharedTree {
    pub(crate) fn read_node(&self, node_id: NodeId) -> PyResult<RwLockReadGuard<'_, Tree>> {
        let tree = self.tree.read_py()?;
        ensure_live(&tree, node_id)?;
        Ok(tree)
    }

    pub(crate) fn write_node(&self, node_id: NodeId) -> PyResult<RwLockWriteGuard<'_, Tree>> {
        let tree = self.tree.write_py()?;
        ensure_live(&tree, node_id)?;
        Ok(tree)
    }

    pub fn new(tree: Tree, platform: Platform) -> Self {
        Self {
            tree: RwLock::new(tree),
            platform,
            node_data: RwLock::new(FxHashMap::default()),
            intern_cache: RwLock::new(FxHashMap::default()),
            has_non_exact_interned: AtomicBool::new(false),
            root_handle: RwLock::new(None),
            driver_obj: RwLock::new(None),
            synced: RwLock::new(None),
        }
    }

    /// Resolves the weak root handle, or `None` when the `HConfig` is gone.
    ///
    /// `upgrade` is a C-level dereference; routing through Python's
    /// `weakref.ref.__call__` would cost a full interpreter call on a path that
    /// runs for every `parent`/`root` access.
    pub(crate) fn root_handle(&self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        let guard = self.root_handle.read_py()?;
        let Some(weak) = guard.as_ref() else {
            return Ok(None);
        };
        Ok(weak.bind(py).upgrade().map(Bound::unbind))
    }

    /// Records `obj` as the owning `HConfig` without keeping it alive.
    pub(crate) fn set_root_handle(&self, obj: &Bound<'_, PyAny>) -> PyResult<()> {
        let weak = PyWeakrefReference::new(obj)?;
        *self.root_handle.write_py()? = Some(weak.unbind());
        Ok(())
    }

    pub fn set_driver(&self, driver: Py<PyAny>) -> PyResult<()> {
        *self.driver_obj.write_py()? = Some(driver);
        Ok(())
    }

    /// Re-synchronizes the Rust rules only when the driver's rules changed.
    ///
    /// [`Self::sync_rules`] serializes the whole rule set to JSON, which is far too
    /// expensive to repeat on every property read. Checking the recorded
    /// [`RulesFingerprint`] catches both `driver.rules` reassignments and in-place
    /// mutations of rule lists (such as `sectional_exiting.clear()`) without
    /// re-serializing unchanged rules.
    pub fn sync_rules_if_stale(&self, py: Python<'_>) -> PyResult<()> {
        let driver_opt = {
            let guard = self.driver_obj.read_py()?;
            guard.as_ref().map(|d| d.clone_ref(py))
        };
        let Some(driver) = driver_opt else {
            return Ok(());
        };
        let driver_bound = driver.bind(py);
        let Ok(rules_obj) = driver_bound.getattr("rules") else {
            return Ok(());
        };
        if let Some(previous) = self.synced.read_py()?.clone()
            && previous.matches(driver_bound, &rules_obj)?
        {
            return Ok(());
        }
        self.sync_rules(py)
    }

    /// Re-synchronizes only when `driver.rules` itself was replaced.
    ///
    /// Rendering without `sectional_exiting` reads only immutable scalar fields
    /// (such as `indentation`), which can change only by reassigning
    /// `driver.rules`. Skipping list-level inspection here avoids re-validating
    /// unrelated mutable rule lists during plain rendering.
    pub fn sync_rules_if_reassigned(&self, py: Python<'_>) -> PyResult<()> {
        let driver_opt = {
            let guard = self.driver_obj.read_py()?;
            guard.as_ref().map(|d| d.clone_ref(py))
        };
        let Some(driver) = driver_opt else {
            return Ok(());
        };
        let Ok(rules_obj) = driver.bind(py).getattr("rules") else {
            return Ok(());
        };
        {
            let guard = self.synced.read_py()?;
            if let Some(previous) = guard.as_ref()
                && previous.rules.bind(py).is(&rules_obj)
            {
                return Ok(());
            }
        }
        self.sync_rules(py)
    }

    /// Adopts `source`'s sync record for a tree whose Rust rules were just
    /// cloned from `source`, when both use the same driver object.
    ///
    /// The fingerprint then still describes this tree's rules, so the next
    /// [`Self::sync_rules`] can skip re-reading them. With different drivers
    /// nothing is adopted and the usual sync runs.
    ///
    /// Returns whether a fingerprint was adopted.
    pub fn inherit_sync(&self, source: &Self) -> PyResult<bool> {
        let same_driver = match (&*self.driver_obj.read_py()?, &*source.driver_obj.read_py()?) {
            (Some(mine), Some(theirs)) => mine.as_ptr() == theirs.as_ptr(),
            _ => false,
        };
        if !same_driver {
            return Ok(false);
        }
        let fingerprint = source.synced.read_py()?.clone();
        let adopted = fingerprint.is_some();
        *self.synced.write_py()? = fingerprint;
        Ok(adopted)
    }

    /// Settles the rules of a tree whose Rust rules were cloned from `source`.
    ///
    /// Equivalent to a fresh sync, but when `source`'s record still matches the
    /// driver it costs a fingerprint check instead of re-serialising the rules.
    pub fn sync_rules_from(&self, py: Python<'_>, source: &Self) -> PyResult<()> {
        if self.inherit_sync(source)? {
            self.sync_rules(py)
        } else {
            self.sync_rules_if_stale(py)
        }
    }

    pub fn sync_rules(&self, py: Python<'_>) -> PyResult<()> {
        let driver_opt = {
            let guard = self.driver_obj.read_py()?;
            guard.as_ref().map(|d| d.clone_ref(py))
        };
        let Some(driver) = driver_opt else {
            return Ok(());
        };
        let driver_bound = driver.bind(py);

        let rules_obj = driver_bound.getattr("rules")?;
        // Serialising the rules is the expensive part of a sync, and they rarely
        // change between operations, so skip it when nothing has.
        if let Some(previous) = self.synced.read_py()?.clone()
            && previous.matches(driver_bound, &rules_obj)?
        {
            return Ok(());
        }
        // A test double (`MagicMock(spec=HConfigDriverBase)`) satisfies every
        // `getattr` but returns mocks instead of a `str`/JSON document. That shape
        // is not a misconfigured driver, so fall back to the platform defaults and
        // skip the sync rather than failing construction. A real driver whose JSON
        // is malformed still raises below.
        let prefixes = driver_prefixes(driver_bound)?;
        let fingerprint = Arc::new(RulesFingerprint::capture(&rules_obj, prefixes.clone())?);
        let Some((np_str, dp_str)) = prefixes else {
            *self.synced.write_py()? = Some(fingerprint);
            return Ok(());
        };
        let Some(driver_rules) = read_rules(py, &rules_obj, &fingerprint)? else {
            *self.synced.write_py()? = Some(fingerprint);
            return Ok(());
        };
        {
            let mut tree = self.tree.write_py()?;
            tree.driver.negation_prefix = np_str;
            tree.driver.declaration_prefix = dp_str;
            tree.driver.rules = driver_rules;
        }
        *self.synced.write_py()? = Some(fingerprint);
        Ok(())
    }

    /// Retrieves an existing cached `PyHConfigChild` handle or instantiates and caches a new one.
    pub fn get_or_create_child(
        self_arc: &Arc<Self>,
        py: Python<'_>,
        node_id: NodeId,
        parent_handle: Option<Py<PyAny>>,
    ) -> PyResult<Py<crate::child::PyHConfigChild>> {
        drop(self_arc.read_node(node_id)?);
        // 1. Check intern cache. `upgrade` is a C-level dereference; going through
        //    Python's `weakref.ref.__call__` here would cost a full interpreter
        //    call on a path that runs once per node per traversal.
        {
            let cache = self_arc.intern_cache.read_py()?;
            if let Some(weak) = cache.get(&node_id)
                && let Some(alive) = weak.bind(py).upgrade()
                && let Ok(child) = alive.extract::<Py<crate::child::PyHConfigChild>>()
            {
                return Ok(child);
            }
        }

        // 2. Create new PyHConfigChild
        let child = Py::new(
            py,
            (
                crate::child::PyHConfigChild { parent_handle },
                crate::base::PyHConfigBase {
                    tree: Arc::clone(self_arc),
                    node_id,
                },
            ),
        )?;

        // 3. Store weakref in cache
        let weak_ref = PyWeakrefReference::new(child.bind(py))?;
        {
            let mut cache = self_arc.intern_cache.write_py()?;
            cache.insert(node_id, weak_ref.unbind());
        }

        Ok(child)
    }

    /// Returns `true` when `intern_cache` holds a live handle that is a Python
    /// subclass of `HConfigChild` (for example after a cross-tree `move()`).
    pub(crate) fn has_live_non_exact_handle(&self, py: Python<'_>) -> PyResult<bool> {
        if !self.has_non_exact_interned.load(Ordering::Acquire) {
            return Ok(false);
        }
        let cache = self.intern_cache.read_py()?;
        Ok(cache.values().any(|weak| {
            weak.bind(py)
                .upgrade()
                .is_some_and(|alive| !alive.is_exact_instance_of::<crate::child::PyHConfigChild>())
        }))
    }

    /// Materializes handles for many nodes at once.
    ///
    /// Bulk traversals deliberately bypass the intern cache. Interning costs a lock,
    /// a hash, a weakref allocation and an upgrade per node, and whole-tree walks are
    /// the dominant iteration cost. Handles are value-comparable (`__eq__`/`__hash__`
    /// are derived from the node, not the wrapper) and all mutable state lives in the
    /// shared tree keyed by `NodeId`, so equality, hashing, set/dict membership and
    /// mutation visibility are unaffected.
    ///
    /// The trade-off is that two handles for the same node obtained from *different*
    /// bulk traversals are no longer the same Python object, so `is` / `id()` no
    /// longer match across traversals. Single-node lookups such as
    /// [`Self::get_or_create_child`] still intern, which keeps the identity guarantees
    /// that `children.get()`, `get_or_create_child` and the config views rely on.
    pub fn get_or_create_children_batch(
        self_arc: &Arc<Self>,
        py: Python<'_>,
        node_ids: &[NodeId],
    ) -> PyResult<Vec<Py<PyAny>>> {
        // Validate the batch under one read guard, then release it before `Py::new`,
        // which can run Python (GC) that re-enters the tree lock. A node deleted after
        // validation yields a handle that raises on first access.
        {
            let tree = self_arc.tree.read_py()?;
            for &node_id in node_ids {
                ensure_live(&tree, node_id)?;
            }
        }
        let mut out = Vec::with_capacity(node_ids.len());
        for &node_id in node_ids {
            let child = Py::new(
                py,
                (
                    crate::child::PyHConfigChild {
                        parent_handle: None,
                    },
                    crate::base::PyHConfigBase {
                        tree: Arc::clone(self_arc),
                        node_id,
                    },
                ),
            )?;
            out.push(child.into_any());
        }
        Ok(out)
    }

    pub fn get_node_facts(&self, py: Python<'_>, node_id: NodeId) -> PyResult<Py<PyDict>> {
        let _tree = self.read_node(node_id)?;
        let mut data_map = self.node_data.write_py()?;
        let entry = data_map.entry(node_id).or_default();
        Ok(entry
            .facts
            .get_or_insert_with(|| PyDict::new(py).unbind())
            .clone_ref(py))
    }

    /// Returns a live, mutable view over the node's comments in the Rust arena.
    ///
    /// The view holds no copy of its own, so `add`/`discard` are immediately
    /// visible to `dump()`, `deep_copy()`, rendering and every other reader.
    pub fn node_comments(
        self_arc: &Arc<Self>,
        node_id: NodeId,
    ) -> PyResult<crate::comments::PyNodeComments> {
        drop(self_arc.read_node(node_id)?);
        Ok(crate::comments::PyNodeComments {
            tree: Arc::clone(self_arc),
            node_id,
        })
    }

    pub fn get_node_instances(&self, py: Python<'_>, node_id: NodeId) -> PyResult<Py<PyList>> {
        let _tree = self.read_node(node_id)?;
        let mut data_map = self.node_data.write_py()?;
        let entry = data_map.entry(node_id).or_default();
        Ok(entry
            .instances
            .get_or_insert_with(|| PyList::empty(py).unbind())
            .clone_ref(py))
    }

    pub fn clear_node_cache(&self, node_id: NodeId) -> PyResult<()> {
        let mut cache = self.intern_cache.write_py()?;
        cache.remove(&node_id);
        let mut data = self.node_data.write_py()?;
        data.remove(&node_id);
        Ok(())
    }
}

/// Deserializes a Python `HConfigDriverRules` into the core rule set.
///
/// Returns `Ok(None)` when `model_dump_json` does not yield a JSON string, which
/// is the `MagicMock` shape rather than a misconfigured driver; a real driver
/// whose JSON is malformed still raises.
fn build_driver_rules(
    py: Python<'_>,
    rules_obj: &Bound<'_, PyAny>,
) -> PyResult<Option<hier_config_core::DriverRules>> {
    let kwargs = PyDict::new(py);
    let exclude_set = PySet::new(
        py,
        ["post_load_callbacks", "remediation_transform_callbacks"],
    )?;
    kwargs.set_item("exclude", exclude_set)?;
    let Ok(json_str) = rules_obj
        .getattr("model_dump_json")?
        .call((), Some(&kwargs))?
        .extract::<String>()
    else {
        return Ok(None);
    };
    let mut driver_rules = serde_json::from_str::<hier_config_core::DriverRules>(&json_str)
        .map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "failed to sync driver rules from Python driver: {e}"
            ))
        })?;
    driver_rules
        .validate_regexes()
        .map_err(pyo3::exceptions::PyValueError::new_err)?;
    // `post_load_callbacks` is excluded from the JSON above because it holds
    // Python callables, so carry the surviving names across separately: the
    // core skips any callback the caller removed on the Python side (#286).
    driver_rules.enabled_post_load = Some(callback_names(rules_obj)?);
    Ok(Some(driver_rules))
}

/// Collects the `__name__` of every callback still on `rules.post_load_callbacks`.
///
/// Callbacks without a `__name__` (partials, lambdas, callable objects) are
/// necessarily Python-only, so they are skipped rather than treated as an
/// error.
fn callback_names(rules: &Bound<'_, PyAny>) -> PyResult<Vec<String>> {
    let mut names = Vec::new();
    for callback in rules.getattr("post_load_callbacks")?.try_iter()? {
        if let Ok(name) = callback?
            .getattr("__name__")
            .and_then(|n| n.extract::<String>())
        {
            names.push(name);
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::SharedTree;
    use hier_config_core::tree::Tree;
    use hier_config_core::{Driver, Platform};
    use pyo3::ffi::c_str;
    use pyo3::prelude::*;
    use std::sync::Arc;

    fn shared_tree() -> SharedTree {
        let platform = Platform::Generic;
        SharedTree::new(Tree::new(Driver::for_platform(platform)), platform)
    }

    /// A weakref-able stand-in for the owning `HConfig`.
    fn owner(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
        py.eval(c_str!("type('Owner', (object,), {})()"), None, None)
    }

    #[test]
    fn root_handle_is_none_before_it_is_set() {
        Python::initialize();
        Python::attach(|py| {
            assert!(shared_tree().root_handle(py).unwrap().is_none());
        });
    }

    #[test]
    fn root_handle_resolves_while_the_owner_is_alive() {
        Python::initialize();
        Python::attach(|py| {
            let tree = shared_tree();
            let owner = owner(py).unwrap();
            tree.set_root_handle(&owner).unwrap();

            let resolved = tree.root_handle(py).unwrap().expect("owner is still alive");

            assert!(resolved.bind(py).is(&owner));
        });
    }

    /// The whole point of the weak handle: the tree must not keep the config
    /// alive, and reading the handle afterwards must report absence rather
    /// than panic or resurrect a dangling pointer.
    #[test]
    fn root_handle_is_none_once_the_owner_is_dropped() {
        Python::initialize();
        Python::attach(|py| {
            let tree = shared_tree();
            let owner = owner(py).unwrap();
            tree.set_root_handle(&owner).unwrap();
            drop(owner);

            assert!(tree.root_handle(py).unwrap().is_none());
        });
    }

    /// Bulk handle materialization validates the whole batch: a deleted node must
    /// raise instead of handing back a handle that only fails later, and an empty
    /// batch is simply empty.
    #[test]
    fn children_batch_rejects_a_deleted_node() {
        Python::initialize();
        Python::attach(|py| {
            let mut shared = shared_tree();
            let root = shared.tree.get_mut().unwrap().root;
            let ids = shared
                .tree
                .get_mut()
                .unwrap()
                .add_children(root, &["a", "b"])
                .unwrap();
            let shared = Arc::new(shared);

            assert!(
                SharedTree::get_or_create_children_batch(&shared, py, &[])
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                SharedTree::get_or_create_children_batch(&shared, py, &ids)
                    .unwrap()
                    .len(),
                2
            );

            shared.tree.write().unwrap().delete_child(ids[1]);
            let err = SharedTree::get_or_create_children_batch(&shared, py, &ids)
                .expect_err("a deleted node in the batch must raise");
            assert!(err.is_instance_of::<pyo3::exceptions::PyValueError>(py));
            assert!(err.to_string().contains("has been deleted"));
        });
    }
}
