# Seek: notes for Claude

Spotlight-style launcher for Windows, in Rust. Read README.md, CONTRIBUTING.md and ROADMAP.md
before larger changes. Workspace: `crates/seek-core` (engine), `crates/seek-app` (Tauri 2 shell,
`ui/` is plain HTML/CSS/JS), `crates/seek-sign` (release signing).

## Project rules (from CONTRIBUTING.md)

- Speed: a few ms per keystroke. Touching `search.rs`, `index.rs` or `engine.rs`: run the bench before and after.
- Memory: no unbounded caches or lists; engine changes need soak-test numbers.
- Robustness: file readers must survive damaged, huge or hostile input; add a test with a bad file.
- No blocking: Tauri commands are `async`; no disk access while holding the index or history lock.
- Privacy: nothing leaves the PC except the GitHub update check.
- Small: think twice before adding a dependency.
- Checks: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p seek-core`.
- Comments explain why, not what. UI text is short and plain.

## Design principles

Apply these when designing or reviewing code
(source: https://rust-unofficial.github.io/patterns/additional_resources/design-principles.html).

SOLID
- **Single Responsibility:** one responsibility per unit; only changes to one part of the spec should affect it.
- **Open/Closed:** open for extension, closed for modification.
- **Liskov Substitution:** a subtype can replace its supertype without breaking correctness.
- **Interface Segregation:** many client-specific interfaces beat one general-purpose interface.
- **Dependency Inversion:** depend on abstractions, not concretions.

Other
- **Composition over inheritance:** reuse and polymorphism through composition.
- **DRY:** every piece of knowledge has one authoritative representation.
- **KISS:** keep it simple; avoid unnecessary complexity.
- **Law of Demeter:** assume as little as possible about the structure of other things.
- **Design by contract:** precise, verifiable preconditions, postconditions and invariants.
- **Encapsulation:** keep data with the methods that use it; hide internal state.
- **Command-Query Separation:** queries have no side effects; only commands change state.
- **Least astonishment:** behave the way users expect.
- **Linguistic modular units:** modules correspond to syntactic units of the language.
- **Self-documentation:** everything about a module lives in the module itself.
- **Uniform access:** a service's notation doesn't reveal whether it is stored or computed.
- **Single choice:** only one module knows the exhaustive list of a set of alternatives.
- **Persistence closure:** storing an object stores its dependents; loading it loads them too.
