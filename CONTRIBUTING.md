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

- **Scope** is optional. Use the component the change belongs to, which is the crate name without the `botd-` prefix: `domain`, `config`, `store`, `provider`, `engine`, `protocol`, `server`, `client`, `tui`, `cli`. Use `spec` for `.ael/`.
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

## Releasing

Releases need the maintainer's go-ahead. Each one is a version PR, and merging it releases.

1. Run `.github/scripts/version.sh`, with the version as its argument for the first release. It needs [git-cliff](https://git-cliff.org). It sets the version in `Cargo.toml` and `Cargo.lock` and writes `CHANGELOG.md` from the commits. Without an argument, git-cliff picks the next version: before 1.0, a breaking change bumps the minor version and anything else the patch.
2. Commit the result as `chore: version X.Y.Z` and open a pull request with that title.
3. Merge it. `.github/workflows/release.yml` tags `vX.Y.Z`, builds `bot`, `botd` and `botmemd` for macOS and Linux on Intel and Arm, and creates the GitHub release.
4. Approve the `release` environment in the run. Its jobs then push `Formula/botd.rb` to [odonckers/homebrew-tap](https://github.com/odonckers/homebrew-tap), and publish every crate to crates.io with `.github/scripts/publish-crates.sh`, through trusted publishing.

crates.io trusts only crates that exist, so the first release reaches it by hand. Once the run has made the `v0.1.0` tag:

1. `git checkout v0.1.0`, then `cargo login` with a token that can publish new crates.
2. Run `.github/scripts/publish-crates.sh`. crates.io lets an account publish only a few new crates at once, so the script waits and resumes until all 15 are up. That can take about two hours.
3. On crates.io, add a trusted publisher to each crate: repository `odonckers/botd`, workflow `release.yml`, environment `release`. Then revoke the token.

The `release` environment and its `TAP_DEPLOY_KEY` secret come from [odonckers/infra](https://github.com/odonckers/infra). `CHANGELOG.md` is never edited by hand.
