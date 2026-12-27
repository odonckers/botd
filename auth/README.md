# Local operator checks

Call `auth.operator(pid: i32, uid: u32) -> bool` before local hello and
again before each protected request. Only pass kernel credentials from the
accepted Unix socket. Use SO_PEERCRED on Linux. On macOS use the peer UID
and obtain the PID separately with SOL_LOCAL / LOCAL_PEERPID. Reject short
results and errors. Never accept identities from the request body. False
does not grant an observer or agent role.

For a Git dependency, pin this repository by full revision with
`path: "blood/auth"`, `caps: [.Env, .Fs]` and `allow_ffi: true`.
The caller needs `auth.Darwin, std.sys.Fs, std.sys.Env, std.os.Libc`.
Use `provide { auth.Darwin } { ... }` in the entry on both systems.
Only the macOS build calls proc_pidinfo and sysctl.

## Ledger and identity

The daemon owns the private directory
`$XDG_STATE_HOME/botd/processes`, falling back to
`$HOME/.local/state/botd/processes` for absent, empty or relative state
roots. Create it with mode 0700 before accepting peers. Hold the ledger's
owner.lock for its lifetime. Keep the data directory's server.lock separate.
Publish entries durably before releasing harnesses. This reader never
creates, locks, reaps or changes records.

Each .json or .tmp file contains a single record like this one.

```json
{"pid":42,"pgid":42,"start_time":"linux:synthetic:123","server":"00000000-0000-4000-8000-000000000001","program":"/fixture"}
```

The optional thread is a UUID or null. Check all servers, including probes
without threads. Compare the group and the whole ancestry against leaders.
Start time in the ledger is for reaping. A stale record cannot clear a
group match. Ignore unrelated files. A missing directory, unreadable or
ambiguous record, unsafe permissions or file larger than 64 KiB denies
access. This is stricter than skipping malformed entries.

The peer must belong to the effective account. Inspect up to 64 processes,
stopping before PID 1. Deny the daemon and its descendants, inaccessible
or foreign ancestors, exact BOTD_AGENT=1 environment entries, and changes
in process start time, parent or group during the check. On Linux each
inspected process
must have at least one NUL-terminated `NAME=value` entry in
`/proc/<pid>/environ`. The name must be nonempty. The value may be empty.
On 64-bit macOS the executable path ends at an eight-byte boundary
relative to the byte after argc. Count exactly argc strings from there.
Reject an empty first argument, missing NAME=value evidence, padding alone
and an Apple vector beginning with pfz in place of environment evidence.
An exact marker in a verified argument remains an argument.
macOS can withhold the environment even when it returns arguments. Such a
chain fails closed, which can also exclude legitimate clients launched
through protected programs.

The two integers alone cannot detect PID reuse between calls or delegation
of an open socket. A process which loses all marked ancestors, leaves the
group and clears its own marker can also lose its association with a
harness. Same-account process inspection cannot contain arbitrary shell
access. Enforce tool and shell permissions separately.

## Linux and macOS checks

Use an unprivileged account, Blood 0.0.22, Clang 16+ and Python 3.
On macOS use a user-installed Python whose environment is visible to
same-account processes. From a fresh checkout run

```sh
cd blood/auth
blood --version
./qualify.sh
```

Expect 11 tests each on VM and native and 25 shared socket checks.
Linux also verifies that peers with empty environments or parents with
empty environments are classified
as observers and denied access.
On macOS seven additional checks launch the probe with controlled argv
and environment vectors. They read KERN_PROCARGS2 for each owned child
and verify the requested layout before checking the authorization result. The
script builds a release probe in a disposable directory. The live tests
use private synthetic state and Unix sockets. Peers wait for reparenting
to PID 1 before connecting so no invoking shell is inspected. A subreaper
can prevent the fixture from connecting. Report the failing label or
timeout and OS version without environment dumps.

## Compare Python clients

Put Homebrew Python first on PATH on macOS, then run
`./qualify.sh --python-probe` from this directory. The test driver uses
both /usr/bin/python3 (system) and the Python selected by PATH (selected).
Each starts its own synthetic process under PID 1 and tests both the Python
peer and a Blood child, with HOME alone and with an explicit XDG state
directory. A marked child must always be refused. The diagnostic prints
fixed labels only. It never follows the invoking shell's ancestry.

An operator has complete, clear evidence. A known marker or ledger match
with verified identity identifies an agent. Missing evidence yields a local
observer, refused at hello. Neither denial grants any privileges. The
diagnostic distinguishes peer and parent evidence from ledger failures.
For example, `parent-missing-environment` on a Blood child means its
Python parent's environment could not be established. A protected system
interpreter can produce observer results even for a clean synthetic peer.
This comparison is diagnostic. The regular qualification still requires
positive operator controls.
