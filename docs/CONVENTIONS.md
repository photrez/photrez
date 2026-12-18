# Native Rust and GPUI Conventions

## State ownership

- crates/core owns canonical document state, pixels, and history.
- GPUI may own transient interface state; views and GPU buffers are derived projections.
- Do not introduce a second authoritative document store or history cursor.

## Rendering resources

Rendered images and GPU buffers are disposable display resources, not document state. Keep document mutations in photrez-core; let GPUI manage its rendering resources.

## Regression evidence

For a behavior change, add a focused regression check that fails against the previous behavior and passes with the change. Prefer the smallest runnable check that exercises the affected contract.

## Code readability

- Name by domain intent: `left`/`right`, `tile_x`, `source_alpha` over `x0`,
  `tx`, `sa`. Avoid generic `tmp`, `val`, `res`, `data`.
- Keep short math shorthands (`x`, `dx`, `r`/`g`/`b`/`a`) inside one tiny loop
  or formula, never across a multi-step function.
- No mystery booleans or opaque tuples in new code: use a two-variant enum, a
  named struct, or separate methods. Do not silence
  `clippy::too_many_arguments`; group the arguments into a named struct.
- Keep control flow flat: early returns over deep nesting, named predicates
  over inline boolean puzzles, named constants over magic numbers.

## Code comment hygiene

- Default to zero comments. Add one only for non-obvious why: invariants, constraints, contracts, security or TOCTOU boundaries, OS/FFI `SAFETY:` proofs, library quirks, performance facts, accessibility, edge cases, legal facts, or measured provenance.
- Hard cap: one physical line, a single `//` or `///` line after `rustfmt`. If it does not fit, improve the naming or delete it.
- Multi-line comments are allowed only for `SAFETY:` proofs, security or TOCTOU contracts, fatal OS or driver quirks, and complex math or render invariants. Put longer rationale in the commit or pull request.
- No `//!` headers on ordinary internal modules. Reserve them for crate roots, wire or file contracts, and security boundaries.
- No changelog or test narration: no `RED`/`GREEN` chronology, bug history, or review stories in source or test comments.
- Remove decorative separators, signature echoes, obvious restatements, workflow narration, empty labels, vague TODOs, and end markers.
- Comment-only cleanup must not alter executable code, identifiers, imports, formatting, control flow, or logic. For non-trivial cleanup, prove the code token stream is unchanged with a string-aware comparison.
- Apply the rule to the owned scope; a wider audit needs explicit scope and its own evidence.

Preserve geometry tables, reference measurements, API contracts, known gaps, and other comments whose facts are not recoverable from the code alone.

## Public documentation

- Public documents use the set listed in `docs/README.md`. Do not add per-crate
  context files; use a crate README or the architecture document.
- A crate `README.md` is optional and short: purpose, owned types, non-goals,
  and the test command. It does not list the file tree.
- Do not hand-maintain module maps. Use rustdoc, `cargo metadata`, or
  `cargo tree`.
- When a public document moves or retires, update every reference in the same
  change.
- Only project documentation belongs in the tracked documentation set.

## File and test layout

- Name files for their domain. Avoid `utils`, `helpers`, `common`, `misc`,
  `manager`, and unqualified `engine`.
- Keep unit tests with their owner. Put integration tests in
  `crates/<package>/tests/` and test data under `tests/`.
- Prefer `foo.rs` plus `foo/` over `foo/mod.rs`.
- Split a source file when it holds a second responsibility that can move
  into its own module. A file that still has one responsibility stays whole.
  Line count is not a reason to split.
- Do not use `#[path]` test indirection or root-level `*_tests.rs` files. Gate
  test-only modules with `#[cfg(test)]`.
- Existing violations are migration debt. Fix them when the file is touched or
  in a dedicated rename; do not spread them.
