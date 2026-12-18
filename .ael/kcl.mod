[package]
name = "botd"
edition = "v0.13.3"
version = "0.1.0"

[dependencies]
ael = { path = ".gen/ael" }
packs = { path = ".gen/packs" }


[ael]
# The crates' folders before they were renamed to botd-harness*. ael binds the
# base revision's files with this revision's globs, so the deleted files would
# read as unowned. Remove this table in the next pull request.
ignore = ["crates/botd-provider/**", "crates/botd-provider-*/**"]
