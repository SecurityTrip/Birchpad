# Contributing to Birchpad

English · [Русский](CONTRIBUTING.ru.md)

Thanks for your interest in Birchpad!

## Before you start

- For anything bigger than a small fix, open an issue or a discussion first so we can agree on
  the approach.
- Architecture decisions are recorded in [`docs/adr`](docs/adr). If your change contradicts one,
  propose a new ADR instead of silently diverging.

## Development

Use Rust 1.100, pinned in `rust-toolchain.toml`. Rustup selects it in this checkout.

```bash
cargo fmt --all
cargo clippy --workspace --all-targets
cargo nextest run --workspace
```

For a local build with smaller debug files, run
`cargo run -p birchpad --profile dev-lean`. This keeps file and line information for
stack traces, as in CI. Use the default development profile to inspect local variables.
Cargo stores the two profiles in separate directories, so the first build compiles dependencies again.

[`cargo-nextest`](https://nexte.st) (`cargo install cargo-nextest --locked`) runs each test in a
process of its own, as many at once as there are cores; `cargo test --workspace` runs the same
tests more slowly, one test binary after another. The crates have no doctests, which nextest
would not run; examples are tests.
Its settings are in `.config/nextest.toml`. Debug builds optimize the dependencies
(`[profile.dev.package."*"]` in `Cargo.toml`): the window's tests spend most of their time in
GPUI, and the test window turns motion off (`set_reduce_motion`), so no test waits for a dialog
to slide in.

CI runs the same commands with warnings treated as errors, in four workflows that start together
on every push to `main` and every pull request, each job of them side by side:

- **Linux** (`.github/workflows/linux.yml`): Clippy, the tests and the end-to-end tests on
  Ubuntu, and the tests in Debian trixie and bookworm containers, against Debian's own libraries;
- **Windows** (`windows.yml`): Clippy and the tests on x64 and ARM64, the end-to-end tests on x64;
- **macOS** (`macos.yml`): Clippy, the tests and the end-to-end tests;
- **Checks** (`checks.yml`): formatting,
  [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny) for licenses and advisories,
  coverage and fuzzing.

The jobs' names (`test (ubuntu-latest)`, `e2e (windows-latest)`, ...) are the checks the `main`
branch's ruleset requires: a job renamed without the ruleset leaves a pull request waiting for a
check that never comes.

Clippy runs in a job of its own beside the tests, and CI builds keep only line numbers as debug
information (`CARGO_PROFILE_DEV_DEBUG=line-tables-only`), so test binaries link and cache faster.

The update transport uses Rustls with the non-FIPS AWS-LC backend. On Windows ARM64/MSVC
install the ARM64 Visual C++ build tools and ClangCL; on Windows x64, the upstream crate
can use bundled NASM objects when NASM is not installed. See the
[AWS-LC Windows build requirements](https://aws.github.io/aws-lc-rs/requirements/windows).

### Ground rules for the code

- `birchpad-core` must never depend on UI crates. Everything in it is testable without a window.
- Logic that needs no window goes to the crate of its kind (`core`, `io`, `config`, `tools`,
  ...), not to the application. What parts of the window share (the command registry, the
  application's settings, dialog buttons, messages to the user) is in `birchpad-ui`; a command
  handler is registered for the view that runs it (`CommandTarget`), not in the registry. The
  editor (`birchpad-editor`) asks the application for anything else through `EditorHooks`; see
  ADR 0041 for the layers, and ADRs 0058 and 0069 for the parts of the window in crates of their
  own.
- Positions in the text model are **byte offsets** into the rope. Convert to chars, UTF-16 or
  visual columns only at the edges (rendering, LSP, status bar).
- No tests in `src`: a crate's tests are in its `tests` folder and test it through its public
  interface (ADR 0043). Most are in one test binary, `tests/integration`, whose `main.rs`
  names a module for each part of `src` (`src/pane.rs` → `tests/integration/pane/tests.rs`);
  the others (properties, timings, the end-to-end tests) are files directly in `tests`. What
  only tests need is behind the crate's `test-support` feature, which its tests turn on; the
  application is a library (`src/lib.rs`) and a program that runs it, so that its tests can
  drive its parts.
- Test fixtures under `tests/fixtures` are committed byte-for-byte (see `.gitattributes`);
  never let an editor "fix" their encoding or line endings.
- No `unsafe` without a comment explaining why it is sound, and a reviewer who agrees.

### Tests

Birchpad has no testers: its tests are its quality assurance. For every function or feature a
change touches, the tests cover:

- **the positive scenario**: it does what it should with ordinary input;
- **the negative scenario**: invalid input, a missing or wrong argument, a refused action (a
  read-only document, a file that cannot be read or written), an error path. It fails cleanly,
  without a panic and without changing what it must not;
- **boundary values**: empty text, the first and the last line or character, the end of the
  text without a final line break, zero, one and the maximum, each limit and one past it, CRLF,
  wide and combining characters, very long lines.

A bug fix comes with a test that fails without the fix. `cargo llvm-cov --workspace` shows the
code no test runs yet; cover that first. CI fails when a crate's share of lines run falls under
its floor in `.github/coverage-floors.toml`, and floors only rise: raise one in the change whose
tests lift the crate well over it.

Syntax highlighting is compared with snapshots (`crates/syntax/tests/snapshots`). A grammar or
query change that alters the colors fails the test and writes the new snapshot beside the old one
as `.snap.new`; once the difference is reviewed, accept the new ones with:

```bash
BIRCHPAD_BLESS=1 cargo nextest run -p birchpad-syntax --test highlights
```

A new dependency is the last resort: check `cargo tree --duplicates` first, prefer what the
workspace or GPUI already builds, and turn off default features it does not need.
`.github/dependabot.yml` holds a few crates at the versions GPUI uses, so that one copy is built.

Everything that reads input from outside (files and their encodings, settings, the state file,
sessions and Notepad++'s `session.xml`, `.workspace` files, the keymap, the text's context menu
(`context-menu.toml`), the command line and the message that hands it to a running instance, the
update manifest and the online catalog, plugins' `plugin.toml`, the JSON, XML and hex dumps the
built-in tools read, JSON paths, XPath expressions, DTDs and XML Schemas, Hunspell dictionaries, search queries and Find in Files' filters, the calls plugins make into
Birchpad, and Rhai scripts) is fuzzed. The checks live in `crates/fuzz`: each takes any bytes and checks more than "no
panic" (what reads cleanly writes back the same). `cargo test -p birchpad-fuzz` runs them over
the seeds in `fuzz/seeds`, every cut of each seed and a few hundred mutants of it
(`BIRCHPAD_FUZZ_MUTANTS=20000` for more); CI also runs them under libFuzzer for a minute each.
To fuzz longer, with a nightly toolchain and `cargo install cargo-fuzz`:

```bash
cargo +nightly fuzz run session fuzz/corpus/session fuzz/seeds/session
```

An input that crashes a check becomes a seed once the bug is fixed; seeds named `reject-*` must
be refused, the others accepted.

End-to-end tests start the built application in a real window, as a portable copy in a folder
of its own, and drive it with a script of keystrokes, typed text and commands (the `e2e`
feature, `crates/app/src/e2e.rs`); the test then checks the application's reports and the files
on disk, and starts it again to see the session come back. Windows briefly appear while they
run; on Linux, run them under `xvfb-run`:

```bash
cargo test -p birchpad --features e2e --test e2e
```

To inspect real windows interactively, run a debug build with GPUI Kit's driver in a
separate instance. Enter one command per line in the terminal. Try `windows`, `type Birchpad`,
`key ctrl-a` and `quit`. Each command returns JSON. The driver is off by default and ignores
the environment variable in release builds. Windows supports input but lacks screenshot
and recording support. Start this build without administrator privileges on Windows.

```powershell
$env:GPUI_KIT_DRIVER = "stdin"
try {
    cargo run -p birchpad --features ui-driver -- -multiInst -nosession -noPlugin -settingsDir=target/driver-profile
} finally {
    Remove-Item Env:GPUI_KIT_DRIVER
}
```

Timing checks are tests marked `#[ignore = "... run in release"]`: each prints what it measured
and fails past its limit (`birchpad_core::timing::within`). The Performance workflow runs them
every night; to run them yourself:

```bash
cargo test --release -p birchpad-core -p birchpad-io -p birchpad-view -p birchpad-editor -- --ignored --nocapture --test-threads=1
```

Mutation testing checks the tests themselves: [cargo-mutants](https://mutants.rs) changes the
code of the crates without a window a little at a time (`.cargo/mutants.toml`), and a change no
test notices is a gap in them. The Mutants workflow runs it every night, a crate per job, and
fails when a crate's tests catch fewer mutants than its floor in `.github/mutants-floors.toml`;
those floors only rise too. A mutant that survives gets a test, or, if it changes nothing that
matters, an exclusion in `.cargo/mutants.toml` that says why. For one crate:

```bash
cargo mutants --package birchpad-core
```

What no automated test sees (input methods, screen readers, displays, installers and updates)
is checked by hand before each release: [docs/release-checklist.md](docs/release-checklist.md).

### Documentation in two languages

The documents for users and contributors are in English and in Russian, side by side: README,
CONTRIBUTING, SECURITY, PRIVACY, the code of conduct, [writing plugins and
scripts](docs/plugins.md), the [release checklist](docs/release-checklist.md) and the
[roadmap](docs/ROADMAP.md), each with its `*.ru.md` next to it, linked from each other at the
top. A change to one changes the other in the same commit. ADRs and the changelog are in English
only.

### Versions

The workspace version in `Cargo.toml` is the application's: the version of the release, set
when the release's branch opens, taken by `birchpad` and by the tools that ship with it
(`birchpad-fuzz`, `birchpad-release-tool`). Every other crate has a version of its own, and it
rises in a release only if the crate changed in it:

- a crate whose folder changed since the last release (its code, its tests, its
  `Cargo.toml` other than the version) takes a version above the one it had, the release's
  version as a rule, once, in the change that first touches it in the release;
- a crate that did not change keeps its version, even when a crate it depends on rose;
- the workspace's dependency on it (`[workspace.dependencies]`) names the same version.

```bash
cargo run -p birchpad-release-tool -- crate-versions
```

checks this against the latest release's tag (or `--since TAG`); the release workflow runs it
before it builds.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:`,
  `refactor:`, `test:`, `ci:`, `chore:`). The changelog is generated from them.
- Keep pull requests focused; one logical change per PR.

## Licensing and third-party code

Birchpad is dual-licensed under MIT OR Apache-2.0. By contributing you agree that your
contribution is licensed the same way.

Do **not** copy code from GPL-licensed projects (including Notepad++ and Zed's editor crates) or
from MPL-licensed projects (such as Helix).
Compatibility with Notepad++ *file formats* (themes, user-defined languages, API files) is welcome.

### Clean room

Birchpad reimplements what Notepad++ does without its code. So that nothing of it slips in,
even rewritten:

- **Do not read the source** of Notepad++, Scintilla, Lexilla or of a Notepad++ plugin
  (ComparePlus, JSON Viewer, XML Tools, Hex Editor, DSpellCheck...) while working on Birchpad,
  nor of another GPL or MPL editor for the feature at hand. Someone who has studied a part of it
  leaves that part to someone else.
- **Work from the outside:** the user manual (npp-user-manual.org), the program's menus, dialogs
  and behavior as a user sees them, and the files it reads and writes. Describe what to build in
  your own words first (the roadmap, an ADR), then write the code from that description.
- **File formats are fine to follow:** element and attribute names (`tabColourId`,
  `WidgetStyle`), keys and values of `session.xml`, `stylers.xml`, `langs.xml`, UDL and API
  files, `nativeLang` files and the command line's options, so that Birchpad reads what users
  already have.
- **Data is not ours to bundle:** Notepad++'s themes, API files, UDL collection, translations
  and keyword lists are covered by its license. Birchpad reads them from the user's own files
  and ships only data it wrote itself or that has a license compatible with MIT and Apache-2.0
  (noted in `deny.toml` or next to the file).
- **Names of menu items and settings** may match Notepad++'s, so that its users find their way;
  longer texts (descriptions, help, messages) are written anew. Icons and images are drawn for
  Birchpad or come under a compatible license, with that license kept.
- **Code and data from elsewhere** under a permissive license keeps its license and copyright
  notice, and the change says where it comes from. Code written with an AI assistant is held to
  the same rules: ask for it from the description, never by pointing at the GPL source.

A pull request that touches a Notepad++ feature says what it was built from (manual, behavior,
file samples).
