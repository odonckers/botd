[package]
name = "botd"
edition = "v0.13.3"
version = "0.1.0"

[dependencies]
ael = { path = ".gen/ael" }
packs = { path = ".gen/packs" }

[ael]
# The folders before botd-loop moved to its own repository, the adapter was
# renamed to botd-harness-botd, botmemd moved to botd-mem, and botd-tui moved to botui. ael binds the
# base revision's files with this revision's globs, so the deleted files
# would read as unowned. Remove this table in the next pull request.
ignore = ["crates/botd-harness-bitloop/**", "crates/bitloop/**", "crates/bitloop-tools/**", "crates/botmemd/**", "crates/botd-tui/**", ".ael/tui/**"]
