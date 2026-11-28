# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

### Added

- Coverage-completion tests for native formats, tree guards, Unicode, views,
  and Python boundary contracts, plus a coverage-gaps report. Restored
  reference assertions cover banner error precedence, `from_strings` dump and
  remediation parity, `splitlines` boundaries, `str`-subclass overrides,
  per-platform driver deserialization, and copy/duplicate arena guards.
- Final-stack string-load, future/rollback/scaling, render/dump, comparison and
  merge benchmarks, with measured release-build results.
- A Criterion benchmark harness for core workflows: `cargo bench -p hier_config_core --bench workflows`. `criterion` and `mimalloc` are dev-dependencies only.

### Changed

- Raise the Rust-core line coverage floor to 99% and Python statement coverage
  to 100%. Simplify unreachable JSON-number and XML character-data handling
  while preserving structured-format output and error contracts.
- Borrow section names while converting hierarchical configs to set
  commands, avoiding a `String` allocation per section with unchanged output.
- Restore safe PyO3 `cast_exact` / `to_str` tuple loading: the experimental
  unsafe UTF-8 fast path was rejected. Subclasses and invalid items keep their
  extraction and error messages; the smaller fast-load margin is an accepted
  benchmark repeatability caveat, with the 1.1x assertion unchanged.
- Remove the inherited `unsafe` `generic_setattr` / `generic_new` dump helpers:
  the Python binding now contains no `unsafe` code. `dump()` builds models
  through Pydantic's slot descriptors in batched C-level passes and skips the
  recursive tag union when no dumped node is tagged. Dump output and equality
  are unchanged. Safe `dump()` measured 0.633 calibration units on the Linux
  CI runner, above the 0.53 ceiling set for the removed unsafe helpers, so the
  dump ceiling is deliberately raised to 0.70: keeping no `unsafe` code was
  chosen over the faster unsafe construction path.
- Restore `pytest-benchmark` as a development-only dependency for the
  plugin-based benchmarks in `tests/benchmarks/test_perf_benchmark.py`.
- Copy cross-tree subtrees and merge stock configs natively, sharing unchanged
  text and computing recursive merge tags bottom-up. Render lines and dumps
  without repeated ancestor/tag walks, and materialize traversal handles in
  batches. Python signatures and dump shapes are unchanged; equal frozen
  `Instance` records may share identity, while each node retains its own mutable
  instance list. Subclass merge dispatch and same-tree copies remain supported.
  See `docs/dev/benchmarks.md` for this layer's measurements against v3.7.0.
- Speed up rule handling and remediation. Python driver rules are now
  re-synced only when their content changes, and derived trees share the
  synced rules. Compiled match regexes and lineage lookups are reused.
  Remediation and diffs use positional matching and build deltas
  incrementally. The duplicate Python pass that split VLAN lists on
  ARUBA_AOSCX and CISCO_IOS was removed, because the core already performs
  it. Tuples of exact `str` lines skip the general per-item type check.
  Python signatures and custom-driver contracts are unchanged. See
  `docs/dev/benchmarks.md` for measurements against v3.7.0.
- Reduce Python loading overhead by passing built-in inputs to the native
  fast loader and parsing workflow inputs concurrently. String splitting,
  subclass iteration and running-config error precedence remain compatible.
- Reduce parser overhead with fused line scanning, cached prepared substitutions,
  bounded arena reservation, and a conservative prefilter for matching-only
  backtracking regexes. A prefilter-proven nonmatch can now avoid an error that
  previously hit the backtracking limit; possible matches still report limit
  failures. Python signatures are unchanged. See `docs/dev/benchmarks.md` for
  measurements against v3.7.0.
- Faster parsing, remediation, `future()`, rollback and diffs. The 4.0 Python API is unchanged. Speedups over 4.0.0 are 1.1-2.0x, measured in `docs/dev/benchmarks.md`. Tree storage is now private to the core crate. Child lookup uses a `foldhash`-indexed map, and the arena reserves capacity before bulk inserts.

### Fixed

- The v4 docs now match the 4.0.0 release. `all_children()` keeps its name, and `descendants()` does not exist. Install v4 without `--pre`, or pin `'hier-config<4'` to stay on v3. (#318)
- Corrected the 4.0.0 release notes. Wheels are for CPython 3.11-3.14, not 3.10-3.14, and `all_children()` was not renamed. (#318)

## [4.0.0] - 2026-11-25

v4 design decisions, for the record:

- `HConfig.remediation()` stays public (#223): it was deliberately renamed
  from `config_to_get_to()` in #216 as the tree-level primitive;
  `WorkflowRemediation` remains the recommended workflow API and already
  validates driver compatibility (`IncompatibleDriverError`).
- Drivers remain declaratively-configured with sanctioned imperative
  extension points (#222): #220 removed the negation-related override needs.
  The Rust core now resolves
  `idempotent_for()`, `negate_with()`, `sectional_exit()`, and
  `swap_negation()` itself, so those four hooks no longer exist on
  `HConfigDriverBase` and defining one raises `TypeError`. Custom
  `config_preprocessor()` is the fifth rejected override: preprocess text
  explicitly before construction. Stock built-in helpers stay callable. (#302)
- Config trees stay mutable (#224): full immutability would break the
  callback/plugin mutation model for marginal benefit. The remediation
  algorithms are guaranteed (and now tested) not to mutate their input
  configs.

### Added

- `HConfigChild` now supports `<=`, `>` and `>=`. They compare `order_weight`, the
  same as `<`. Before, `<=` and `>=` raised `TypeError`. (#311)

- `NodeComments`, a public set-like view over one node's comments, returned by
  `HConfigChild.comments`. It exposes the full mutable-set API (`add`,
  `discard`, `remove`, `pop`, `update`, `clear`, `copy`, the algebra operators
  and their in-place forms, and the subset/superset/disjoint predicates). (#302)
- `HConfigChildren.append()` accepts `update_mapping` (default `True`) so a
  caller performing a bulk load can defer the per-append mapping refresh. (#302)

- Native behavioral coverage for platform/interface views, tree mutations,
  remediation, workflow caching and structured-format edge cases; enforce
  a 90% Rust-core line coverage floor in CI after the rewrite. (#302)

- `scripts/check_pyo3_advisories.py`, wired into `lint` and `lint-and-test`,
  guards the RUSTSEC-2026-0176 sequence-iterator advisory. It replaces four
  `clippy.toml` `disallowed-methods` entries that could never fire: Clippy
  matches those paths only for inherent associated functions, and `.iter().nth()`
  on a `PyList`/`PyTuple` dispatches through `Iterator`. (#302)
- Lint gates for generated/native stub freshness, `mypy.stubtest`, observed
  return types, and formats-corpus drift. Audited allowlists cover native
  signatures and unobserved return values; stale exemptions fail checks. (#302)

- Workspace Rust formatting, strict Clippy, documentation, MSRV, coverage and
  dependency-policy checks alongside Python gates. (#302)
- Rust core. Parsing, the tree, post-load fixups, and the remediation engine
  are implemented in Rust (`crates/`) and exposed through PyO3 as the
  `_hier_config_rust` extension. There is no pure-Python fallback, so
  hier_config now ships as a compiled wheel rather than a pure-Python one.
  Wheels are published for Linux (x86_64, aarch64), macOS, and Windows on
  CPython 3.11-3.14; other targets build from source and need a Rust
  toolchain. Behavior is covered by a shared JSON case corpus under
  `testdata/cases/` that both the Rust and Python suites execute. Cases preserve
  source-specific rule overrides and constructor selection. See
  [Rust core behavior changes](docs/user/rust-core-changes.md) for the full
  list of differences and
  [Performance & Benchmarks](docs/dev/benchmarks.md) for measurements. (#302)
- Standalone Rust constructors and views for Arista EOS, Aruba AOS-CX,
  Cisco IOS, Cisco NX-OS, Cisco XR and HP ProCurve. Python views now wrap this
  same implementation; the former `testdata/views/` dual-implementation corpus
  was removed, while native and Python boundary tests remain. (#302)
- `core_owned` marks stock preprocessor helpers and built-in post-load
  callbacks already implemented natively. It prevents duplicate callback work,
  but does not dispatch arbitrary Python hooks. (#302)

- Permanent v3 API compatibility (#300). The following v3 names are restored
  as thin delegations to their v4 counterparts, with no
  `DeprecationWarning` and no planned removal: the `get_hconfig*()`
  constructors, `config_to_get_to()`, `dump_simple()`, `cisco_style_text()`,
  `tags_add()`/`tags_remove()`, `use_default_for_negation()`,
  `load_hconfig_v2_options()`, `load_hconfig_v2_tags()`,
  `load_hconfig_v2_options_from_file()`, `HCONFIG_PLATFORM_V2_TO_V3_MAPPING`,
  `hconfig_v2_os_v3_platform_mapper()`, `hconfig_v3_platform_v2_os_mapper()`,
  and the `NegationDefaultWithRule` / `NegationDefaultWhenRule` /
  `NegationSubRule` models together with their `HConfigDriverRules` fields.
  Those fields stay live: passing them to the constructor and appending to them
  afterwards both take effect, so `driver.rules.negate_with.append(...)` — the
  idiom v3's custom-driver docs teach — behaves as it did in v3. Documented in
  `docs/user/v3-compatibility.md`. The `depth` property, the typed exceptions,
  and the completed EOS/NX-OS/XR views remain behavior changes.
- `HConfigDriverRules.all_negation_rules()` resolves the unified `negation`
  list together with the v3 negation fields on every lookup (#300). Nothing is
  folded in at validation, so re-validating a rules model never duplicates
  rules.
- v3-to-v4 integration tests (#300): `tests/integration/v3_scenarios.py`
  mirrors `nautobot_golden_config.models._get_hierconfig_remediation` and runs
  under both major versions. `tests/integration/test_v3_baseline.py` compares
  v4 against a committed v3.7.0 recording on every push, and
  `tests/integration/test_v3_differential.py` (marker `v3_differential`,
  deselected by default) diffs against a live v3 install. Regenerate the
  recording with `./scripts/generate_v3_baseline.py`.
- `notify ecosystem` workflow (`.github/workflows/notify-ecosystem.yml`): on
  release publish, sends a `repository_dispatch` to netdevops/hier-config-ci
  so the downstream app ecosystem (hier-config-gpt, -api, -mcp, -cli) is
  released against the new hier_config version automatically.
- Admin-only `prepare release` workflow (`.github/workflows/prepare-release.yml`):
  run from any branch with a major/minor/patch/alpha/beta/rc bump choice, it bumps
  the version, rotates `CHANGELOG.md` (`scripts/rotate_changelog.py`, skipped
  for prereleases), opens a `chore(release): prepare X.Y.Z` PR, and creates a
  draft GitHub release. The PyPI deploy workflow now triggers on release
  `published` (not `created`) so publishing a draft deploys it.
- `HConfig.future_with_report()` returns the predicted future config together
  with a frozen `FutureReport` listing unresolved negations (negations that
  matched nothing in the running config) and idempotency-tracked negation
  replacements, so change-validation pipelines can assert
  `not report.unresolved_negations` instead of grepping the render for
  `no ` lines (#285).
- Migration guide for v3 → v4 upgrades (`docs/user/migrating-from-v3.md`):
  rename tables for constructors, methods, and utilities, the unified
  negation rule mapping, exception and config-view changes, and behavior
  changes to review.
- `HConfig.future(..., prune_empty_branches=True)` removes sections that a
  change emptied out — matching devices that prune empty stanzas on commit —
  while keeping sections that were already empty (#269).
- Ruckus/Brocade FastIron (ICX) platform driver
  (`Platform.RUCKUS_FASTIRON`), targeting FastIron 08.0.30 (#303).
- `.github/workflows/claude-review.yml`: a GitHub Actions workflow that runs
  the in-repo `hier-config-review` skill against every pull request through
  `anthropics/claude-code-action` and posts the findings as a PR comment. The
  job installs the uv and docs environments first, so the skill's lint,
  test, and `mkdocs build --strict` gates run for real. It is skipped for draft
  and fork pull requests, where `CLAUDE_CODE_OAUTH_TOKEN` is unavailable.
- Aruba AOS-CX platform support (`Platform.ARUBA_AOSCX`): a new driver and
  config view covering AOS-CX's Cisco/EOS-like hierarchical CLI. Because
  `vlan trunk allowed` is additive on AOS-CX rather than declarative, collapsed
  unnamed VLAN headers (`vlan 1,10`) and comma/range trunk lists are split into
  one VLAN per line via `post_load_callbacks`, so remediation adds a missing
  VLAN with `vlan trunk allowed <id>` and removes an extra one with
  `no vlan trunk allowed <id>`. All other sections, including `evpn` and
  `interface vxlan`, are remediated with the standard rule framework. (#289)
- Guidance for AI-assisted contributions: `AGENTS.md` as the canonical
  statement of repo standards, a `hier-config-review` Claude Code skill
  (`.claude/skills/`) that self-reviews a change set against those standards,
  GitHub Copilot review instructions (`.github/copilot-instructions.md`), and
  a pull request template with a self-review checklist (#290).
- Two more Claude Code skills: `hier-config-new-driver` scaffolds in-tree
  platform driver support (characterization checklist, TDD test and driver
  templates, registration and documentation steps), and
  `hier-config-troubleshoot` diagnoses unexpected library behavior via a
  symptom-to-rule table covering negation, idempotency, indentation,
  `DuplicateChildError`, sectional rules, ordering, and `future()` limits
  (#290).
- New developer and maintainer documentation: testing conventions, code style
  and standards, the release process, and CI/infrastructure notes (#290).
- NETCONF `edit-config` remediation rendering (#232):
  `WorkflowRemediation.remediation_netconf_xml()` (and
  `hier_config.formats.hconfig_to_netconf_xml()`) render a remediation
  between `HConfig.from_xml()` trees as a NETCONF payload — deletions become
  `nc:operation="delete"` elements (keyed list entries delete by their key
  leaf, resolved against the running config), additions use the default merge
  operation, and attribute-level changes raise `InvalidConfigError`.
- gNMI-style JSON remediation rendering (#287):
  `WorkflowRemediation.remediation_json()` (and
  `hier_config.formats.hconfig_to_gnmi_json()`) render a remediation between
  `HConfig.from_json()` trees as a gNMI-SetRequest-style structure — added
  and changed values render into an `update` object (modified keyed list
  entries keep their identity leaf), negations become xpath-ish `delete`
  paths with `[key=value]` selectors resolved against the running config,
  and attribute-level changes raise `InvalidConfigError`.

- Structured config ingestion and rendering (#232): `HConfig.from_json()` /
  `HConfig.from_xml()` build config trees from JSON (e.g. OpenConfig) and XML
  (e.g. NETCONF payloads), with OpenConfig-style keyed lists identified via
  `list_keys` (default `("name", "id")`). `HConfig.to_json()` / `to_xml()`
  invert the mapping, so structured configs can be diffed, predicted with
  `future()`, and rendered back in their source format. The format-detection
  error now points at the new constructors. NETCONF `edit-config` operation
  attributes are not yet given remediation semantics.

- Interface view capability mixins (#227): `ConfigViewInterfaceBase` now
  carries only the core interface properties (`name`, `description`,
  `enabled`, `ipv4_interfaces`, `is_loopback`, `is_svi`, `number`,
  `port_number`, `vrf`, plus concrete helpers `ipv4_interface`,
  `is_subinterface`, `parent_name`, `subinterface_number`). Optional
  capabilities moved to new ABC mixins in
  `hier_config.platforms.view_base` — `InterfaceBundleViewMixin`,
  `InterfaceVlanViewMixin` (owns the concrete `dot1q_mode`),
  `InterfaceNACViewMixin`, and `InterfacePhysicalViewMixin` (owns a concrete
  `module_number`) — all exported from the package root. Platform views
  inherit only the mixins they support, and users check capability with
  `isinstance(view, InterfaceVlanViewMixin)` instead of catching
  `NotImplementedError`. `HConfigViewBase.bundle_interface_views` and
  `module_numbers` are now capability-aware.
- Completed the Arista EOS, Cisco NX-OS, and Cisco IOS XR config views (#230):
  all three now implement the full core interface property set plus the VLAN
  and bundle mixins (EOS/NX-OS switchport, trunk, and channel-group parsing;
  XR `encapsulation dot1q`, `ipv4 address x.x.x.x/nn | x.x.x.x y.y.y.y`, and
  `Bundle-Ether`/`bundle id <N>` parsing), along with the root view
  properties `interface_names_mentioned`, `ipv4_default_gw`, `location`,
  `stack_members`, and `vlans`.
- Cisco IOS `bundle_member_interfaces` and HP ProCurve `bundle_id` are now
  implemented (previously `NotImplementedError` stubs) (#230).

- Driver registration system (#226): `register_driver()`, `unregister_driver()`,
  and `get_registered_platforms()`. Custom platforms are registered by string
  name (case-insensitive) and work anywhere a `Platform` is accepted; built-in
  drivers can be overridden and later restored. `HConfigDriverBase` and
  `HConfigDriverRules` are now exported as public API.
- View registration follows driver registration (#187, #229): drivers declare
  their view via the `view_class` attribute, `get_hconfig_view()` resolves it
  from the driver, and registered custom drivers get views without extra
  wiring.
- `HConfig.from_text()`, `HConfig.from_lines()`, and `HConfig.from_dump()`
  classmethod constructors (#218).
- `remediation_transform_callbacks` on `HConfigDriverRules` (#180): drivers can
  transform the remediation config after diff computation, before it is
  returned by `WorkflowRemediation.remediation_config`.
- `RemediationPlugin` ABC (`hier_config.plugins`) and a `plugins` parameter on
  `WorkflowRemediation` (#181): users can package custom remediation
  transforms outside hier_config and apply them per workflow.
- Root-level duplicate children (#215): a `ParentAllowsDuplicateChildRule`
  with empty `match_rules` now applies to the root `HConfig`.
- `NegationRule` validates its per-strategy fields at construction time:
  `REPLACE` requires `use` and `REGEX_SUB` requires `search` (#220).
- Structured config format detection (#232): `HConfig.from_text()` rejects XML
  and JSON input with a clear `InvalidConfigError`; set-style configs remain
  natively supported via the JunOS, VyOS, and Nokia SRL driver preprocessors.
- Custom exception hierarchy: `HierConfigError` base, `DriverNotFoundError`,
  `InvalidConfigError`, `IncompatibleDriverError` (#219). `DuplicateChildError`
  reparented under `HierConfigError`.

### Changed

- `HConfigChild.comments` is now a live view over the node's comments rather
  than a detached copy. Mutating the returned object — `child.comments.add(…)`
  — now updates the configuration, where previously the change was silently
  discarded. Code that relied on the copy semantics should take an explicit
  snapshot with `set(child.comments)`. (#302)
- `HConfig` and `WorkflowRemediation` accept and ignore extra positional and
  keyword arguments in their native constructors. A subclass declaring its own
  `__init__` with additional parameters previously raised `TypeError`, because
  the native `__new__` runs first and received the subclass's arguments. (#302)
- `HConfigChildren.__contains__` returns `False` for a non-`str` operand
  instead of raising `TypeError`, matching how the built-in containers behave
  and how the v3 pure-Python implementation behaved. (#302)
- `HConfig.__reduce__` now carries per-node `facts`, `instances` and
  `order_weight` alongside the driver and dump, so a round-trip through
  `pickle`/`copy` preserves state that the dump alone does not capture. The
  tuple's payload shape has changed; anything that unpacked it directly must be
  updated. `HConfigChild` and `WorkflowRemediation` are now picklable too, which
  they previously were not. (#302)
- `HConfig.dump()` reports the recursive union of a node's tags, so a tag set on
  a section now appears on the dumped lines beneath it. Previously only tags
  applied directly to a line were emitted. Each emitted `DumpLine` has an isolated,
  mutable `__pydantic_fields_set__` to support `model_copy(update=...)` in
  Pydantic v2. (#302)

- Junos negation of a line that starts with neither `set ` nor `delete ` now
  raises instead of emitting the line as its own negation, restoring parity with
  the v3 pure-Python driver; this withdraws 54 native-only netconf/gnmi
  remediation cases whose recorded output omitted `nc:operation="delete"` (#302)
- Post-load callbacks now always run in the order the driver declared them. The
  Rust core applies its built-in callbacks during the parse, so a custom driver
  that inserted a callback *ahead* of a stock one saw it run last. The core's
  pass is now suppressed whenever the declared order would not be preserved,
  and the whole list runs in Python instead. Appending to the stock list — the
  usual case — still takes the core's fast path. (#302)
- `DuplicateChildError`'s message now renders the duplicate path as a JSON-style
  list instead of a Python tuple repr, because the message comes from the Rust
  core's `Display` implementation: `Found a duplicate section: ["hostname r1"]`
  rather than `Found a duplicate section: ('hostname r1',)`. Code that matches
  on the message text needs updating; the leading text is unchanged. (#302)
- `HConfig.from_xml()` accepts only `str`. Passing `bytes` now raises
  `TypeError` instead of being decoded, so decode XML read in binary mode
  before handing it to the constructor. (#302)
- Generate one packaged native type stub from current PyO3 binding metadata
  and documentation instead of recovering signatures from the v3.7 Git
  baseline. Remove duplicate facade/native stubs and repository-only stub
  search paths; preserve public Python re-exports and legacy native imports.
  Validate wheel-installed types with positive and negative consumer checks.
  The generated stub orders classes so every base precedes its subclasses,
  and marks C-slot parameters positional-only, so astroid-backed and
  signature-based checkers analyze it correctly. (#302)

- Regex compatibility is context-dependent: capture-producing rule patterns
  reject syntax outside the Rust `regex` subset with contextual errors;
  matching-only rules retain bounded richer-pattern fallback. Python
  replacement-template support is not complete Python pattern parity. (#302)
- Native config views replace the Python view implementation. Existing class
  names and `HConfigViewBase` / `ConfigViewInterfaceBase` aliases remain;
  capability `isinstance()` checks use native data rather than Python mixin
  implementations. Built-in device-view subclass customization remains
  supported; Generic custom views, direct interface-view/subclass construction,
  and former capability-mixin `issubclass()` relationships are not. (#302)
- **Breaking view values:** IOS/AOS-CX NAC client limits and EOS/NX-OS/XR
  module numbers return `None` instead of raising; ProCurve non-trunk bundle
  members return `()`; IOS automatic speed returns `None`.
  `InterfaceDuplex.value` is `"auto"`/`"full"`/`"half"` rather than numeric
  strings. Unknown IOS NAC host modes return `None`. Migrate exception handlers
  and serialized values. (#302)
- Structured JSON/XML ingestion/rendering and NETCONF/gNMI output now execute
  in `hier_config_core::formats`, shared with standalone Rust and guarded by
  independent IOS/EOS format references and native Junos regression snapshots.
  `InvalidConfigError` is native but retains its
  documented import from `hier_config.exceptions`. (#302)
- `WorkflowRemediation` lazily caches remediation and rollback natively.
  Its input properties are read-only; construct a new workflow to replace
  inputs. Config trees themselves remain mutable. (#302)
- Native parser/diff contexts, transactional constructors, platform-local
  `PlatformOps`, stack-based traversals and root node counts replace Python
  internals. `len(config)` counts descendants without creating Python handles;
  merge, tag filtering, and structured workflows work in standalone Rust. (#302)
- `platform: ClassVar[Platform]` selects native operations for custom drivers;
  drivers without a selector use Generic operations. Python rule data,
  prefixes and callbacks remain extension points; custom preprocessing must
  happen explicitly before `HConfig.from_text()`. Invalid explicit selectors
  raise `ValueError`, rather than selecting a vendor from a class name. (#302)
- PyYAML is optional via `hier-config[yaml]`. The only required Python runtime
  dependency is pydantic; YAML calls without the extra raise an actionable
  `ImportError`, while rule dictionaries and ordinary config parsing work. (#302)
- Migrated packaging and dependency management from Poetry to uv, and build
  backend to maturin for native PyO3 extension compilation. Package metadata
  uses PEP 621 `[project]`, development dependencies use PEP 735
  `[dependency-groups]`, and the build backend is `maturin`. Lockfiles are
  `uv.lock` and `Cargo.lock`; `poetry.lock` was removed. GitHub Actions
  build native artifacts with maturin-action.
  Package metadata carries the README as its long description and an SPDX
  `License-Expression: MIT` (`license-files = ["LICENSE"]`); the setuptools-only
  `MANIFEST.in` was removed, and the unmaintained `pytest-runner` dev dependency
  was dropped. Contributors need a Rust toolchain and must compile via
  `uv run --no-sync maturin develop --release --locked` before running
  Python tests, using `uv run --no-sync` afterward to avoid replacing the fresh
  extension with a cached wheel. The uv migration originated upstream (#301); native
  packaging and release-artifact updates ship with this rewrite. (#302)
- Bulk traversals use native-backed handles rather than interned Python
  objects. Audit `is`/`id()` assumptions and method-specific iterable/iterator
  contracts; see the [migration guide](docs/user/rust-core-changes.md). (#302)
- `HConfig.from_dump()` runs a driver's remediation-transform callbacks after
  the tree is fully built rather than incrementally during the load, so a
  callback observes the complete config. Callbacks that relied on seeing a
  partially-loaded tree will behave differently. (#302)
- Restructured the documentation into User, Administrator, and Developer
  guides (`docs/user/`, `docs/admin/`, `docs/dev/`) with a rewritten landing
  page, new pages for loading configurations and remediation workflows, and
  content refreshed for the v4 API.
- Old readthedocs.io URLs (both the original flat layout and the 3.7 `user/`
  layout) keep working via the mkdocs-redirects plugin; CLAUDE.md was slimmed
  to an overlay that imports `AGENTS.md` (#290).
- Built-in driver post-load callbacks are now public functions exported from
  their driver modules (e.g. `remove_ipv4_acl_remarks` in
  `hier_config.platforms.cisco_ios.driver`), so a built-in callback can be
  removed by identity with `rules.post_load_callbacks.remove(...)` (#286).
- The driver registry is keyed internally on canonical uppercase platform
  names; `Platform` members are converted via their names at the boundary, so
  a member and its name are fully interchangeable in `register_driver`,
  `unregister_driver`, and `get_hconfig_driver`. `get_registered_platforms()`
  returns `Platform` members for enum-known names and uppercase strings for
  custom names (#284).
- Shared interface-view logic hoisted out of the five platform view files into
  concrete defaults on `ConfigViewInterfaceBase`, the capability mixins
  (parameterized by `_bundle_membership_prefix` / `_encapsulation_prefix`
  hooks), `HConfigViewBase`, and a new `parse_ipv4_interface()` helper in
  `hier_config.platforms.functions` — removing ~390 duplicated lines (#227).
- `WorkflowRemediation(plugins=...)` accepts any `Callable[[HConfig], None]`;
  `RemediationPlugin` instances are now callable (#181).
- The structured-format guard (#232) also covers the raw-`str` form of
  `HConfig.from_lines()`, inspects only a bounded prefix of the input, and
  `from_lines()`/`from_dump()` no longer route empty-tree construction through
  the full text-parsing pipeline.
- `HConfig` calls the `tree_algorithms` functions directly; the pass-through
  delegation shims on `HConfigBase` were removed (#217).
- Negation rules are unified into a single `NegationRule` model with a
  `NegationStrategy` enum — `REPLACE` (was `negate_with`), `DEFAULT` (was
  `negation_default_when`), and `REGEX_SUB` (was `negation_sub`) — in one
  ordered `negation` list on `HConfigDriverRules`; first matching rule wins
  (#220). `load_driver_rules()` still accepts the v2 dict keys, and the three
  v3 fields remain live on `HConfigDriverRules` (#300).
- Tree algorithms (difference, remediation, future, with_tags) extracted from
  `HConfigBase` into `hier_config.tree_algorithms` as standalone functions;
  `HConfigBase` retains thin delegating methods (#217).
- `_load_from_string_lines()` refactored into a stateful `_ConfigTextLoader`
  parser class with focused banner/normalize/hierarchy methods (#186).
- Remediation right pass no longer allocates a probe `HConfigChild` for matched
  leaf lines, where the delta subtree is provably empty. Speeds up remediation
  of mostly-identical configs by ~30% and resolves the long-standing TODO in
  `_remediation_right()` (#191).
- `HConfigBase.__len__()` now counts descendants with a generator instead of
  materializing a tuple of every node, avoiding a large temporary allocation on
  big configuration trees (#188).
- `dot1q_mode_from_vlans()` is now a concrete static method on `HConfigViewBase`
  implementing the same semantics as `ConfigViewInterfaceBase.dot1q_mode`
  (`tagged_all` → `TAGGED_ALL`, tagged VLANs → `TAGGED`, untagged only →
  `ACCESS`); the per-platform `NotImplementedError` stubs were removed (#228).
- Changed `style` parameter on `indented_text()` and `RemediationReporter.to_text()` from `str` to `Literal["without_comments", "merged", "with_comments"]` via new `TextStyle` type alias (#189).
- Renamed `load_hconfig_v2_options` to `load_driver_rules`; the v3 name is retained (#221).
- Renamed `load_hconfig_v2_tags` to `load_tag_rules`; the v3 name is retained (#221).
- Renamed `tags_add()`/`tags_remove()` to `add_tags()`/`remove_tags()`; the v3 names are retained (#216).
- Renamed `cisco_style_text()` to `indented_text()`; the v3 name is retained (#216).
- Renamed `dump_simple()` to `to_lines()`; the v3 name is retained (#216).
- Renamed `config_to_get_to()` to `remediation()`; the v3 name is retained (#216).
- Converted `depth()` method to `depth` property (#216). This is the one rename with no compatibility alias; call sites must drop the parentheses.

### Removed

- Support for Python 3.10, which reaches end of life in October 2026. The
  minimum supported version is now Python 3.11: `requires-python` is
  `>=3.11`, the `abi3` wheel baseline moved from `abi3-py310` to
  `abi3-py311`, ruff targets `py311`, and the CI matrix covers
  CPython 3.11-3.14. (#302)
- `HConfigDriverBase.idempotent_for()`, `negate_with()`, `sectional_exit()`,
  and `swap_negation()` plus their private helpers. Defining these overrides
  raises `TypeError`; use rule data and prefixes instead. There is no
  `core_owned` escape hatch for these four hooks. (#302)
- Custom `config_preprocessor()` driver overrides, the fifth removed hook,
  now raise `TypeError` in `__init_subclass__` rather than being silently
  ignored. Move preprocessing to an explicit call before `HConfig.from_text()`;
  this runs before constructor substitutions. Marked stock built-in methods
  remain callable helpers, not override dispatch points. (#302)
- Direct `HConfigChildren()` construction, `HConfigChild.instantiate_child()`,
  and the six `tree_algorithms` functions. Use parent `add_child()`/`children`
  and the public `HConfig` algorithms; see the
  [migration table](docs/user/rust-core-changes.md#removed-helpers). (#302)
- The Python config-text loader. `HConfig.from_text()` and `from_lines()` now
  parse in the core; the Python parsing path they replaced is gone. This is
  internal, but a subclass that overrode a loader helper no longer has an
  effect. (#302)

Every name previously listed under this heading — `get_hconfig()`,
`get_hconfig_fast_load()`, `get_hconfig_from_dump()`,
`get_hconfig_fast_generic_load()`, `HConfigChild.use_default_for_negation()`,
the three v3 negation rule models and their `HConfigDriverRules` fields,
`HCONFIG_PLATFORM_V2_TO_V3_MAPPING`, `hconfig_v2_os_v3_platform_mapper()`,
`hconfig_v3_platform_v2_os_mapper()`, and `load_hconfig_v2_options_from_file()`
— is retained as a permanent, supported compatibility surface (#300). See the
`### Added` entry above.

### Fixed

- The release workflow now builds the Linux aarch64 wheel on a native arm64
  runner. Cross-compilation used an image whose toolchain is GCC 4.8.5, which
  cannot compile the bundled mimalloc allocator, so the v4.0.0b4 release
  published no artifacts at all. (#307)

- Two CI checks no longer fail at random. `test_add_shallow_copy_of` keeps its
  source root alive. The performance gate times fast operations in batches, and
  its ceilings come from 10 runs on the current CI runners. (#311)

- The prepare-release workflow can read the project version again. The Cargo
  version is now `4.0.0-beta.4`; the package version stays `4.0.0b4`. (#312)

- `HConfig` no longer holds a strong reference back to itself through its child
  nodes, so a discarded configuration is reclaimed by reference counting instead
  of waiting for the cyclic garbage collector. The back-reference is now a weak
  reference, and `HConfig` participates in GC traversal. (#302)
- Parsing a configuration nested more deeply than the tree's depth limit now
  raises `RecursionError` instead of exhausting the stack. The same limit guards
  the XML reader. (#302)

- A sectional-exiting rule that explicitly declares `exit_text = "exit"` now
  resolves through the platform's default exit token instead of being emitted
  verbatim, so Huawei VRP renders `quit`. This matches v3, which applies the
  Huawei mapping after the rule lookup returns. Other platforms and any other
  `exit_text`, including the empty string, are unchanged. (#302)
- `module_numbers` now includes module `0`, so an IOS `GigabitEthernet0/0`
  reports `[0]` where it previously reported `[]`. Interfaces on a device's
  first module are no longer silently dropped from the module list. (#302)
- Unblock CI: allow the permissive `CC0-1.0` and `Unicode-DFS-2016` licences
  and ignore the six unmaintained `unic-*` RustSec advisories, all of which
  reach us only through `pyo3-stub-gen`'s build-time `rustpython-parser` and
  never ship in the wheel; disable the uv cache in the `python-tests` jobs,
  which install with pip and so never populate it. (#302)
- Stop stub generation and its tests from requiring git history, so
  `pytest tests/` passes in the shallow clones used by the `python-tests`
  CI jobs. (#302)
- Preserve optional regex capture positions in idempotency keys and ignore
  nonsemantic child bookkeeping when deciding whether a sectional overwrite is
  needed, matching the original Python remediation behavior. (#302)
- Preserve arena handle generations when clearing trees, count only reachable
  descendants, restore indexed child-replacement semantics, and reject invalid
  move/copy/replacement handles before mutating the tree. Tag filtering retains
  custom drivers; unused-object discovery scopes names per rule and reports
  missing named regex captures instead of silently hiding objects. (#302)
- Restore native view parity for separator whitespace in interface descriptions,
  VLAN names and SNMP locations, and prevent VLAN zero from implying access mode
  or entering the inferred VLAN inventory. (#302)
- Restore Python structured-format parity after the Rust rewrite: empty
  `list_keys` uses the default identity keys, malformed XML outside the document
  element is rejected, and XML/NETCONF rendering preserves element and attribute
  namespaces instead of emitting invalid Clark-notation tags. (#302)
- Native substitutions preserve Python replacement escapes and capture
  references; negation `REGEX_SUB` replaces all matches. Regex caches are
  bounded and regex-set cache keys no longer collide. Fallible Rust `try_*`
  APIs expose invalid dynamic-rule errors without convenience-wrapper panics. (#302)
- Format-reference provenance now separates fingerprinted pure-Python
  IOS/EOS/error expectations from frozen native Junos regression snapshots.
  Drift checks preserve both sets without silently regenerating the oracle
  from the implementation under test. (#302)
- Corpus provenance for NX-OS console negation and XR template indentation:
  carry NX-OS's original injected negation rules, both cases' lines-loader
  selection, and exact source-test references in metadata. Expected outputs
  are unchanged; this corrects setup rather than redefining stock platform
  behavior or declaring intentional divergences. (#302)
- Restored iterator contracts for `get_children()`, `get_children_deep()`,
  `lineage()`, `path`, and `unified_diff()`; sorted traversals retain tuples.
  Deleted node methods/properties and child containers raise catchable
  `ValueError`. String `remove_tags()` raises `KeyError` on a missing leaf tag
  (possibly after earlier mutations); iterable input ignores absent tags. (#302)
- Retained native interface views raise `ValueError` on node-backed
  access after deletion, instead of native panics or empty values. (#302)
- `deepcopy()` releases native locks before Python metadata hooks and uses
  the memo dictionary to preserve cycles and shared references. (#302)
- JSON/XML duplicate list identities raise `DuplicateChildError` without
  flattening it into `InvalidConfigError` at the Python boundary. (#302)
- Native keyword signatures match the stubs (`tag` and `match_rules`), and
  the `poe` annotation includes `None`. Published wheels include synchronized
  native `.pyi` metadata for IDEs and type checkers. (#302)
- `future()` falls back to the source platform's idempotency rules when a
  change tree is Generic, preventing duplicate valued commands. (#302)
- Documentation gap sweep: repaired doc examples that no longer ran or showed
  wrong output (getting-started fixture path, tags filtering, the custom ACL
  remediation `delete()` idiom, config-view and hierarchical-JunOS outputs);
  removed the stale prerelease pin from the install page and added `--pre` to
  the README install; propagated Aruba AOS-CX into the architecture and
  config-view docs; documented the built-in post-load callbacks, the formats
  module, `future_with_report()`, and the view data models in the API
  reference and glossary; corrected agent instruction files (branching
  strategy in `AGENTS.md`, the `HConfigDriverRules` mutable-list carve-out,
  review-skill diff base, registry key format, CI Python matrix) and the
  benchmarks per-file lint-ignore path (#297).
- Registering a driver under a `Platform` member's *value* string (e.g. `"3"`,
  the value of `Platform.CISCO_IOS`) no longer silently overwrites that
  platform's built-in registry entry, and value strings no longer resolve in
  platform lookups — platforms are identified by name (#284).
- `future()` negation edge cases (#269): a negation whose positive form exists
  in the running config now removes it without surviving as a literal `no ...`
  child (evaluated before the idempotency rules, which can match the negation
  line itself); shorthand negations (`no description`) remove the valued lines
  they match, as devices do. Negations matching nothing are still kept as a
  did-not-apply-cleanly signal, and idempotency-tracked negated forms (e.g.
  IOS `no logging console`) still replace their counterpart and persist.
- XML ingestion keys an element whenever an identifying `list_keys` child
  exists, not only when the tag repeats among siblings, so configs with
  different list-entry counts diff surgically instead of deleting and
  re-adding surviving entries (#232).
- `port_number` no longer raises `ValueError` on slash-less interface names
  such as `Port-channel10`, `port-channel10`, `Bundle-Ether10`, and `Trk1`;
  it now derives from the letter-stripped `number` property on all platform
  views (IOS, EOS, NX-OS, XR, ProCurve).
- Fortinet FortiOS: hardened `swap_negation()` and `idempotent_for()` against
  `IndexError` on degenerate single-word commands, and documented that dropping
  parameters when negating (`set description "Port 1"` → `unset description`) is
  intentional FortiOS semantics (#225).

---

## [3.6.2] - 2026-07-13

### Fixed

- Cisco IOS-XR: the `indent_adjust` rule no longer misfires on the
  `template data timeout` and `template options timeout` leaves inside a
  `flow exporter-map` version block. Because no `end-template` follows these
  leaves, the parser previously nested every subsequent configuration line
  under them, silently collapsing the tree. Follow-up to #205 (#268).

---

## [3.6.1] - 2026-07-04

### Added

- Nokia SRL platform driver (`Platform.NOKIA_SRL`) (#245)

### Changed

- Renovate bot configuration (`.github/renovate.json`) to automate Poetry and
  GitHub Actions dependency updates, with weekly lock-file maintenance, grouped
  non-major updates, and immediate vulnerability alerts.

### Fixed

- Huawei VRP: parsing configs with multiple `peer-public-key` blocks no longer
  raises `DuplicateChildError`. The closing `peer-public-key end` line (printed
  at the same indent as the opening `rsa/dsa/ecc peer-public-key ...` line) is
  now nested under its opener via an `IndentAdjustRule` (#266).

- Collapsed VLAN lines can produce a destructive `no vlan x,y` remediation in Cisco IOS (#264, #265).

---

## [3.6.0] - 2026-03-26

### Added

- `TextStyle` type alias (`Literal["without_comments", "merged", "with_comments"]`) for
  the `style` parameter on `HConfigChild.cisco_style_text()` and
  `RemediationReporter.to_text()`, replacing the unconstrained `str` type (#189).

- Performance benchmarks for parsing, remediation, and iteration (#202).
  Skipped by default; run with `poetry run pytest -m benchmark -v -s`.

- Added support for Huawei VRP with a new driver and test suite (#238).

### Fixed

- `DuplicateChildError` raised when parsing IOS-XR configs with indented `!` section
  separators (e.g., ` !`, `  !`). The `per_line_sub` regex was changed from `^!\s*$`
  to `^\s*!\s*$` so bare `!` lines at any indentation level are stripped, restoring
  v3.4.2 behavior (#231).

- `__hash__` and `__eq__` inconsistency in `HConfigChild`: `__hash__` included
  `new_in_config` and `order_weight` but `__eq__` excluded them, and `__eq__` checked
  `tags` but `__hash__` did not, violating the Python invariant that `a == b` implies
  `hash(a) == hash(b)`. Both methods now use the same fields: `text`, `tags`, and
  `children` (#185).

---

## [3.5.0] - 2026-03-19

### Added

- Unused object detection framework: `UnusedObjectRule`, `ReferenceLocation` models,
  and `unused_objects()` method on `HConfig`. Not enabled in any driver by default —
  must be explicitly configured via driver extension or `load_hconfig_v2_options` (#15).
- IOS-XR comment preservation: `!` comment lines inside sections are now attached to
  the next sibling's `comments` set instead of being stripped. Top-level `!` delimiters
  and `#` comments are still removed (#30).
- Negation regex substitution: `NegationSubRule` model and `negation_sub` step in
  `negate()` for platform-specific negation transformations such as truncating
  SNMP user removal commands (#101).
- `unused_objects` and `negation_sub` processing in `load_hconfig_v2_options`.
- `post_load_callbacks` now run in `get_hconfig_fast_load` for consistency with
  `get_hconfig`.
- Idempotent command tests and improved `IdempotentCommandsRule` docstring (#61).
- `exit_text_parent_level` on `SectionalExitingRule` for IOS-XR `end-*` exit text
  rendered at parent indentation level (#130).
- `CLAUDE.md` for Claude Code guidance.

### Fixed

- IOS-XR: `DuplicateChildError` when parsing configs with multiple `group`
  blocks (#209).
- IOS-XR: Three tests updated for `exit_text_parent_level` indentation change.
- `pyproject.toml`: Closed author email brackets, removed duplicate pylint
  extension, fixed "Coverred" typos (#190).

---

## [3.4.3] - 2026-03-19

### Fixed

- IOS-XR: `DuplicateChildError` when parsing configs with multiple `group`
  blocks. Added `SectionalExitingRule` for `group` → `end-group` and a
  `PerLineSubRule` to indent `end-group` so it is treated as a section
  terminator rather than a standalone root-level child (issue #209).

---

## [3.4.2] - 2026-03-17

### Fixed

- IOS-XR: `DuplicateChildError` on nested `if/endif` blocks inside `route-policy`
  sections. Added a `parent_allows_duplicate_child` rule at depth 2
  (`route-policy` -> `if`) so duplicate `endif` children are permitted (issue #206).
- IOS-XR: `indent_adjust` rule for `template` incorrectly triggered on
  `template timeout` leaf parameters inside `flow exporter-map` blocks, corrupting
  indentation for all subsequent top-level sections. Narrowed the start expression
  with a negative lookahead (`(?!\s+timeout)`) to exclude leaf uses (issue #205).

---

## [3.4.1] - 2026-01-28

### Added

- `negation_negate_with` support in `load_hconfig_v2_options` utility, allowing
  v2-style option dictionaries to express custom negation strings when migrating
  to v3 drivers (issue #182).

### Changed

- Updated `poetry.lock` to resolve dependency version pins.

---

## [3.4.0] - 2026-01-10

### Added

- **Structural idempotency matching** — `_future()` now derives an identity key
  from a command's full lineage before comparing it against idempotency rules.
  This prevents unrelated lines that share a common prefix (e.g. distinct BGP
  neighbour descriptions) from being collapsed into a single entry during
  `future()` predictions.
- Fortinet FortiOS driver documentation.

### Fixed

- BGP neighbour descriptions with different peer addresses no longer merge into
  one entry when `future()` is called.
- Resolved issue #169.

### Changed

- Internal type annotations updated to PEP 604 union syntax (`X | Y`).

---

## [3.3.0] - 2025-11-05

### Added

- **Config view abstraction** — new `HConfigViewBase` and `ConfigViewInterfaceBase`
  abstract classes providing a structured, typed API over configuration trees
  without modifying the underlying `HConfig` objects.
- Platform-specific view implementations for Cisco IOS, Cisco NX-OS, Cisco IOS XR,
  Arista EOS, and HP ProCurve.

---

## [3.2.2] - 2025-01-14

### Changed

- Removed `snmp-server community` from built-in driver idempotency rules to
  avoid unintended matching across platforms.
- Linting and type annotation cleanup.

---

## [3.2.1] - 2024-12-19

### Fixed

- Corrected an incorrect parent assignment when building a delta subtree during
  `config_to_get_to()`, which could cause child nodes to appear under the wrong
  parent in the remediation output.

### Changed

- Updated `poetry.lock`.

---

## [3.2.0] - 2024-12-18

### Added

- **`RemediationReporter`** — aggregates remediation configs from multiple devices,
  exposing summary statistics, tag-based filtering, and JSON/CSV export (issue #34).

---

## [3.1.1] - 2024-12-11

### Added

- `py.typed` marker file, enabling downstream packages to perform PEP 561
  type-checking against hier_config without additional configuration.

---

## [3.1.0] - 2024-12-09

### Added

- `fast_load` utility for high-performance bulk config loading.
- `get_hconfig_from_dump` — reconstruct an `HConfig` tree from a serialised
  `Dump` object, enabling round-trip serialisation.
- HP ProCurve (Aruba AOSS) driver with post-load callbacks that normalise VLAN
  membership and port-access range expansion.
- HP Comware5 driver with `undo` negation prefix.

---

## [3.0.0] - 2024-11-18

### Breaking Changes

- **`Host` class removed.** The `Host` class that existed in v2 has been deleted.
  Use `get_hconfig(platform, config_text)` and `get_hconfig_driver(platform)`
  instead.
- **Driver system introduced.** OS-specific behaviour is now encoded in typed
  Pydantic driver classes (`HConfigDriverBase` subclasses) rather than plain
  dictionaries.  Each platform has a dedicated module under
  `hier_config/platforms/`.
- **Pydantic v2.** All internal models use Pydantic v2 (`model_config`,
  `ConfigDict`, etc.).  Third-party code that accessed internal model fields
  directly may need updating.
- **`options` / `hconfig_options` dictionaries removed.** Use driver classes
  with `HConfigDriverRules` instead.

### Added

- `get_hconfig(platform, text)` — primary constructor function.
- `get_hconfig_driver(platform)` — retrieve a standalone driver instance.
- `hier_config.utils` — migration helpers including `load_hconfig_v2_options`
  to convert v2 option dicts to v3 driver rule objects.
- `WorkflowRemediation` — replaces the old `Host`-level remediation API.
- Fortinet FortiOS driver.
- Juniper JunOS driver (experimental, set/delete syntax).
- VyOS driver (experimental, set/delete syntax).
- `Platform` enum for type-safe platform selection.

### Changed

- All rule definitions now use immutable Pydantic models (`MatchRule`,
  `SectionalExitingRule`, `IdempotentCommandsRule`, etc.).
- `HConfig` and `HConfigChild` now use `__slots__` for lower memory overhead.

---

[Unreleased]: https://github.com/netdevops/hier_config/compare/v4.0.0...HEAD
[4.0.0]: https://github.com/netdevops/hier_config/compare/v3.7.1...v4.0.0
[3.6.0]: https://github.com/netdevops/hier_config/compare/v3.5.1...v3.6.0
[3.5.1]: https://github.com/netdevops/hier_config/compare/v3.5.0...v3.5.1
[3.5.0]: https://github.com/netdevops/hier_config/compare/v3.4.3...v3.5.0
[3.4.3]: https://github.com/netdevops/hier_config/compare/v3.4.2...v3.4.3
[3.4.2]: https://github.com/netdevops/hier_config/compare/v3.4.1...v3.4.2
[3.4.1]: https://github.com/netdevops/hier_config/compare/v3.4.0...v3.4.1
[3.4.0]: https://github.com/netdevops/hier_config/compare/v3.3.0...v3.4.0
[3.3.0]: https://github.com/netdevops/hier_config/compare/v3.2.2...v3.3.0
[3.2.2]: https://github.com/netdevops/hier_config/compare/v3.2.1...v3.2.2
[3.2.1]: https://github.com/netdevops/hier_config/compare/v3.2.0...v3.2.1
[3.2.0]: https://github.com/netdevops/hier_config/compare/v3.1.1...v3.2.0
[3.1.1]: https://github.com/netdevops/hier_config/compare/v3.1.0...v3.1.1
[3.1.0]: https://github.com/netdevops/hier_config/compare/v3.0.0...v3.1.0
[3.0.0]: https://github.com/netdevops/hier_config/compare/v2.x.x...v3.0.0
