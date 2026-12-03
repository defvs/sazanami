# Rules for agents working on Sazanami

Peer-to-peer sharing of music libraries by audio hash, with signed provenance records. Read docs/DESIGN.md (what and
why), docs/SPEC.md (exact formats, the contract between crates) and docs/PLAN.md (MVP scope and phases) before
starting. Keep the docs you touch current; a format change goes into SPEC.md in the same commit, and a changed golden
vector (`tests/vectors/`, SPEC Appendix A) is a format change.

## Layout

- Main repo: /workspace/sazanami/repo (branches `main` and `dev`). Worktrees: /workspace/sazanami/wt/<name>.
- Owner's samples: /workspace/sazanami/samples (`cd/`, `digital/`), read-only. Copy what you need to mutate into
  your scratch folder. Never commit audio, logs, cues or scans from there (they are the owner's music).
- Where data goes (/workspace is an NFS share; SQLite's locking does not work on it):

  | What | Where |
  |---|---|
  | SQLite databases, and node data dirs (`--data-dir`) that hold them, for tests and the multi-node harness | local disk: `/home/dev/.cache/sazanami/<your-name>/` |
  | Temporary databases in unit tests | the system temp dir (`tempfile`), which is local |
  | GB-size data: download outputs, test libraries, mutated copies of samples, large fixtures | `/workspace/sazanami/scratch/<your-name>/` |
  | Cargo build folders | `/home/dev/.cache/cargo-targets/sazanami-<worktree-name>` |

  Never put a SQLite database or a node data dir under /workspace. Node data dirs also hold the download store and
  caches: keep the cache size settings low in tests, delete data dirs when done, and keep 30 GB free on `/` (`df -h
  /`).

## Git

- Branches: `main` holds releases (a tag `v*` on it builds a GitHub release); `dev` holds the work in progress (built
  every night). Work in your own worktree on your own branch from `dev`:
  `git -C /workspace/sazanami/repo worktree add /workspace/sazanami/wt/<name> -b <branch> dev`.
- Commit under the owner's identity (already set in the repo config): `Daniel THIRION <defvs.daniel@gmail.com>`.
- End every commit message with exactly: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No model names
  anywhere else (code, comments, docs, messages).
- Never push, force, rewrite history or delete branches. The main session merges.
- No audio files in git except small synthetic fixtures under `tests/fixtures/` or generated at test time. No file
  over 20 MB (a pre-commit hook checks).

## Builds

- Cargo build folders go on the VM disk, one per worktree:
  `export CARGO_TARGET_DIR=/home/dev/.cache/cargo-targets/sazanami-<worktree-name>`. Remove it with your worktree.
- `cargo fmt`, `cargo clippy`, and `cargo test` for your crates pass before you report. Use the system toolchain's
  binaries: `/usr/bin/cargo-fmt --all` and `/usr/bin/cargo-clippy clippy --workspace --all-targets -- -D warnings`
  (plain `cargo fmt`/`cargo clippy` hit rustup proxies in `~/.cargo/bin` that want a missing nightly). Fuzzing:
  `RUSTC_BOOTSTRAP=1 cargo fuzz run <target>`.

## Machine (shared dev VM, 10 cores, 47 GB)

- Every job runs under a memory cap: `systemd-run --user --scope -q -p MemoryMax=<N>G -p MemorySwapMax=0 -- <cmd>`;
  jobs over about 2 GB: `heavy run --mem <N>G --label sazanami-<you>:<what> -- <cmd>`.
- No CPU or thread caps.
- Kill only by PID, never `pkill -f`. Use run_in_background or until-loops, not foreground sleep loops.
- Large data goes under /workspace, not /home/dev or /tmp (Cargo targets, SQLite databases and node data dirs
  excepted; see Layout). Check `df -h /workspace` before writing more than 2 GB; keep 15 GB free.
- The owner's email is never sent anywhere (User-Agent headers included); use a generic client name. Never print, log
  or commit secrets.

## Report (your final message)

Plain prose, they/them for the owner. What was done and why, what was checked and how (numbers, commands, paths),
what is left or uncertain. Note any SPEC.md `(verify)` items you settled and how.
