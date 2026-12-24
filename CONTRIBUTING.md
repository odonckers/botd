# Contributing to botd

## Commit messages

Commits follow [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/):

```
<type>(<scope>): <summary>

<body>

<footers>
```

- **Type** is one of:

  | Type | Use it for |
  | --- | --- |
  | `feat` | A new capability. |
  | `fix` | A bug fix. |
  | `docs` | Documentation in `docs/` and the architecture spec in `.ael/`. |
  | `refactor` | A change that neither fixes a bug nor adds a capability. |
  | `perf` | A change that makes something faster or smaller. |
  | `test` | Tests only. |
  | `build` | Cargo manifests, the toolchain and dependencies. |
  | `ci` | Workflows and the scripts under `.github/`. |
  | `chore` | Anything else that does not change behavior, such as relocking the spec. |

- **Scope** is optional. Use the component the change belongs to, which is the crate name without the `botd-` prefix: `domain`, `config`, `store`, `harness`, `engine`, `protocol`, `server`, `client`, `cli`. Use `spec` for `.ael/`.
- **Summary** is in the imperative mood, starts in lower case and has no period at the end.
- **Body** says why the change was made. Leave it out when the summary says everything.
- **Breaking changes** put `!` before the colon and add a `BREAKING CHANGE:` footer that says what breaks. A change to the stored event format or the wire protocol is breaking.

For example:

```
fix(store): refuse a command id that was used on another stream

A client that reused an id was told its command was accepted, although
it never ran.
```

Pull request titles follow the same format, because a squash merge turns the title into the commit summary.

## Before you open a pull request

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
.github/scripts/crate-edges.sh
ael check
```

When you change `docs/` or `site/`, build the docs site too. It needs Node.

```sh
cd site
npm ci
npm run build
npm run check
```

`ael check` needs [AEL](https://ael.sh) 0.3.0, the version CI pins. Install it with `brew install 0xff-ai/tap/ael` or from the [release](https://github.com/0xff-ai/ael/releases/tag/v0.3.0).

The architecture spec in `.ael/` is read-only for ordinary changes. `ael check` fails when code crosses a boundary the spec forbids. `.ael/ael.pins` pins the signatures and bound tests the spec names, so `ael check` also fails when one of them changes. A change to the spec or its pins, including a run of `ael pin`, needs the maintainer's approval.

## Blood checks

Rust remains the release and fallback path. The [pinned Linux job](./.github/workflows/botd-ci.yml) tests the compiler with a small fixture. With Blood 0.0.22 installed, run this from the repository root.

```sh
(cd .github/blood && blood check && blood test --engine vm)
```

As each [port](https://github.com/odonckers/botd/issues/192) lands, reuse the checksum-verified installer and run both commands in its package directory. Keep Rust, AEL, platform and release checks. Test from a clean checkout without sibling repositories and record the revision, commands, results and rollback path. Use synthetic or copied data and keep credentials, TLS and database authentication on trusted Rust paths during evaluation.

## Releasing

Releases need the maintainer's go-ahead. There is no release pull request: the release commit goes straight to `main`.

1. Run the Release workflow from `main` (Actions > Release > Run workflow). Give the version for a first release, or leave it empty: git-cliff then picks the next one, and before 1.0 a breaking change bumps the minor version and anything else the patch.
2. Approve the `release` environment. The first job runs `.github/scripts/version.sh`, which sets the version in `Cargo.toml` and `Cargo.lock` and writes `CHANGELOG.md` from the commits. It commits that to `main` as `chore(release): vX.Y.Z`, tags `vX.Y.Z`, and pushes both with the `RELEASE_DEPLOY_KEY` deploy key, the only key `main`'s rules let through.
3. From the tag, the workflow builds `botd` for macOS and Linux on Intel and Arm, and creates the GitHub release.
4. Approve the `release` environment again. Its jobs then push `Formula/botd.rb` to [odonckers/homebrew-tap](https://github.com/odonckers/homebrew-tap), and publish every crate to crates.io with `.github/scripts/publish-crates.sh`. crates.io lets an account publish only a few new crates at a time, so a release that adds crates, such as the first, waits and resumes; the first takes about two hours. The script skips what is already published, so a rerun is safe.

The `release` environment and its `RELEASE_DEPLOY_KEY`, `TAP_DEPLOY_KEY` and `CARGO_REGISTRY_TOKEN` secrets come from [odonckers/infra](https://github.com/odonckers/infra). `CHANGELOG.md` is never edited by hand.
