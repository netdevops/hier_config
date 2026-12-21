# Coverage Gaps: What Is Not Covered and Why

This page lists the code that the coverage gates do not reach and why no test
reaches it. It also lists the changes that would close each gap. An uncovered
line is often a design signal: a check that cannot fail, a type that permits
invalid states, or a branch two code paths both handle. Fixing the design
usually beats writing a test for it.

Rust coverage was measured with the CI-pinned Rust 1.98.1 toolchain in a fresh
`CARGO_TARGET_DIR`. Python uses CI's default Python 3.12 interpreter.

---

## What the gates measure

| Gate | Command | Metric enforced | Scope | Floor |
|---|---|---|---|---|
| Python | `./scripts/build.py pytest --coverage` (`pytest --cov=hier_config`) | Statement (line); **no branch coverage** | `hier_config/**/*.py` | 100% |
| Rust core | `cargo llvm-cov --package hier_config_core --fail-under-lines 99` | Lines only; regions and functions are reported but not gated | `crates/hier_config_core/src`, including inline `#[cfg(test)]` modules | 99% |
| PyO3 bindings | — | **Not measured** | `crates/hier_config_py` | — |

The only existing exclusion is `# pragma: no cover` on the optional-import
fallback at `hier_config/platforms/driver_base.py:38`.

## Current numbers

| Gate | Covered / total | Percent |
|---|---:|---:|
| Python statements (3.12) | 1366 / 1366 | 100% |
| Rust-core lines (llvm summary) | 9844 / 9924 | 99.19% |
| Rust-core regions | 16589 / 16842 | 98.50% |
| Rust-core functions | 1302 / 1313 | 99.16% |

The llvm summary counts 80 uncovered line entries, including instantiations
of generic code. `cargo llvm-cov report --package hier_config_core
--show-missing-lines` lists 27 distinct uncovered source lines.

These figures are not 100% coverage of the library. The PyO3 crate is not
measured at all, and Python branch coverage is not collected.

## Uncovered lines

| Location | Category | Why no test reaches it |
|---|---|---|
| `arena.rs:207` | Invariant guard | `remove` confirms the slot is occupied before replacing it, so the removed slot cannot be vacant. |
| `tree/mod.rs:317, 2213`; `parser.rs:755` | Tree invariants | These are parentless-node or stale-child handling paths. Test only states the supported API intentionally permits. |
| `driver.rs:302` | Data invariant | Every embedded `rules.json` declares its `platform`, so the `None` path never runs. |
| `parser.rs:1813`; `regex_cache.rs:418` | Test assertion failure | Inline tests panic if their expectations fail. A passing test should not take these paths. |
| `formats/xml.rs:419-420` | Library-impossible | quick-xml rejects an unmatched end tag before this check runs. |
| `formats/xml.rs:425-426, 447-448, 463-464, 505-506, 515-516, 541-542` | Library-impossible | UTF-8 decode errors cannot occur on `&str` input with quick-xml's `encoding` feature off. |
| `formats/xml.rs:554` | Caller invariant | Every caller checks that an element is open first. |
| `platforms/hp_procurve/mod.rs:193, 208` | Redundant guard | Text is trimmed, so a line starting `vlan ` or `untagged `/`tagged ` always has a second word. |
| `view/platforms/hp_procurve.rs:278`; `view/platforms/aruba_aoscx.rs:87` | Redundant guard | Same trimmed-prefix reasoning: the prefix check guarantees the next word exists. |
| `view/platforms/hp_procurve.rs:268` | Infallible | A literal regex always compiles. |

`regex_cache.rs:170` (octal-escape parse) also cannot fail. It shows only in the
per-file totals because the line is inside a closure.

## Recommendations

### High value

1. **Measure the PyO3 crate.** `hier_config_py` is outside both gates and is
   the largest blind spot. Run the Python suite under `cargo llvm-cov show-env`
   to collect coverage for it. Report the number first, and gate on it once it
   is stable.
2. **Turn on Python branch coverage** (`--cov-branch`). Statement coverage
   alone overstates how much is tested. Measure before setting a floor.

### Simplifications that remove dead branches

1. **Use one conversion for XML errors.** Add
   `impl From<quick_xml::Error> for FormatError` and use `?` instead of
   per-site `map_err`. That turns 16 identical error lines into one.
2. **Parse keywords with `strip_prefix`.** For example, take the vlan number
   with `strip_prefix("vlan ")` and the next word. The prefix check then
   guarantees the word exists, so the separate guards at
   `platforms/hp_procurve/mod.rs:193/208` and in the two view files go away.
3. **Compile fixed regexes once.** Use `LazyLock<Regex>` with `expect` for
   literal patterns such as `view/platforms/hp_procurve.rs:268`. Treat the
   octal-escape parse in `regex_cache.rs:170` the same way.
4. **Tighten rules data.** Make `platform` a required field of the embedded
   rules (`driver.rs:302`); an existing test already checks every platform's rules.

### Leave alone

- The `unreachable!` arms in `arena.rs` are a correct, cheap safety net for
  internal invariants.

### Caveat

These simplifications mostly fold a branch into one expression. That removes uncovered
lines without proving anything new, and region coverage would still show the
gap.
