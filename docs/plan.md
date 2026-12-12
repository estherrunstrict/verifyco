# Verify.co phase 0 plan

Phase 0 ships a free couple calculator. Each partner types their own numbers. Both see one shared report, and neither sees the other's numbers.
The point of phase 0 is one measurement, the share of invited partners who join within 7 days. 간편인증, payment, and the Clean Pass wait for phase 1.
The rule the program holds is that no partner's raw numbers outlive the request that computes the report, and no shared figure lets one partner work out the other's numbers.
The app is Rust, built in a new repository, with modules copied from `/Volumes/ORICO/soksem` where the brief says so.
The PRs are V0, V1, V2, V3, V4, V5, in that order, then V6, which the operator added on 2026-12-11. `docs/brief.md` is the product brief.

## How to read this

One box is one unit of work. Every box names the evidence that checks it. A nested box is a sub-step of the box above it. Check a box only when its evidence exists, a file, a log line, a screenshot, a test run, or a SHA. The body is a how-to. The appendices explain and record.

The program runs `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`. The operator lands every PR. V4, V5, and V6 change an interaction and stop at merge-ready for the operator's review.

Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

## Program checklist

### Arm the program

- [ ] State the protocol and this plan to the operator, then stop. Start execution only on the operator's explicit go.
- [ ] Create the GitHub repository `verifyco` under the `estherrunstrict` account. If `gh auth status` shows another account, the operator first runs `gh auth login` as `estherrunstrict`.
  - [ ] Commit `docs/brief.md` and `docs/plan.md` as the first commit on `main`, and push.
  - [ ] Protect `main` so that a PR merges only when the `check` job passes.
- [ ] Confirm the tools. `rustup`, `postgresql@17`, `cargo-nextest`, and `cargo-deny` are already installed for `soksem`. Run `cargo nextest --version`, `cargo deny --version`, and `psql --version`, and install only what fails.
- [ ] Read these at program start. Re-read them at every tick.
  - [ ] `git show origin/main:docs/plan.md` and `git show origin/main:docs/brief.md`
  - [ ] `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`
  - [ ] `~/.claude/skills/swarm/SKILL.md`
  - [ ] `~/.claude/skills/ego-browser/SKILL.md`. This skill drives the web UI, because `control-ui` is not installed.
  - [ ] `~/.claude/skills/poteto-mode/playbooks/opening-a-pr.md`
  - [ ] `~/.claude/skills/architect/SKILL.md` and `~/.claude/skills/show-me-your-work/SKILL.md`
- [ ] On the operator's go, arm the audit tick as `/loop 1h` with the tick prompt below. Never leave the cadence to memory.
- [ ] Use this tick prompt, verbatim. "Re-read the execution playbook at `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`. Audit the operation against it and fix drift in this tick. Probe every active lane and judge progress by side effects only. Stand down a stuck lane and dispatch its replacement now. Then post a short status message to the operator in chat only when the audit found a tracked change that no earlier status message reported, such as a PR opened, a code-ready head, a round launched or closed, a verdict, a stuck agent and the action taken, a blocker added or cleared, or a decision only the operator can make. Name every such change and nothing else. Do not repeat a table or an unchanged blocker. If the audit found none, end the turn with no reply text. Either way, log this tick's row in your decision trail. The row names the items reported, or none."
- [ ] On the operator's hold or stand-down, send every owner a zero-writes order at once.

### Spawn owners

- [ ] Spawn one owner per PR with the full lifecycle the execution playbook names. Use the `opus` model for every owner. V1 and V3 set the core types and run `~/.claude/skills/architect/SKILL.md` first.
- [ ] Follow this dependency graph. Base each PR on its parent branch, because the execution playbook stacks.
  - [ ] V0 is first and branches from `main`.
  - [ ] V1 and V3 after V0. They are independent of each other.
  - [ ] V2 after V1.
  - [ ] V4 after V2 and V3. Base V4 on V3 and merge the V2 branch into the stack below it first.
  - [ ] V5 after V4.
  - [ ] V6 after V5. It branches from `main` after V5 merged.
- [ ] Hold the file boundaries.
  - [ ] V1 and V2 touch only `crates/engine/**`, `fixtures/engine/**`, `fixtures/mdis/**`, `tables/**`, and `crates/app/src/cli/**`. `crates/engine/Cargo.toml` lists no dependency other than `serde`, so the engine cannot reach the database or the network.
  - [ ] V3 touches only `crates/app/src/rooms/**`, `crates/app/src/cli/**`, and `migrations/**`.
  - [ ] V4 and V5 do not change `crates/engine/**` or `crates/app/src/rooms/state.rs`.
  - [ ] V6 touches only the engine table, types, and report code and its tests, `crates/app/src/table/**`, `crates/app/src/cli/table.rs`, `crates/app/src/http/room.rs`, `crates/app/templates/**`, `crates/app/tests/**`, `tables/**`, and `docs/**`. It does not change `crates/app/src/rooms/**` or `migrations/**`.
- [ ] Hold the review gate. V4, V5, and V6 change an interaction. They wait for the operator's review in chat with screenshots and a video before merge.

### PR mechanics, for every PR

- [ ] Resolve the forge once. Default to `gh`; if `command -v origin` succeeds and Origin can resolve the repository, use `origin pr` for every PR operation. Record any fallback to `gh`. Never require `gt`.
- [ ] Open the PR ready, never draft, per **Opening a PR**. Use `gh pr create --base <base-branch>`. A stack child targets its parent branch.
- [ ] Run `scripts/check.sh` once before the PR-facing push. Push with hooks on.
- [ ] Add a crate only when Appendix D lists its repository. To add another crate, measure its stars, last push, and license with `gh api repos/<owner>/<name>` that day, add the row to Appendix D in the same PR, and pass `cargo deny check`.
- [ ] Count a PR as verified only when the `check` job on GitHub Actions passed at its head SHA. A local pass is not enough.
- [ ] Reread the diff and cut filler before each commit, because `/deslop` is not installed. Run `/no-comments` before review.
- [ ] Triage every review-bot comment per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebase onto the parent branch before the code-ready report and babysit. Keep that merge base in fix rounds. Rebase again only at merge prep, on a `git merge-tree` conflict, on a CI failure that comes from a change below, or when a known concurrent change to the same files lands.
- [ ] Never commit `.env`, an MDIS microdata file, or a table built from real microdata. `fixtures/mdis/` holds synthetic rows only.
- [ ] Put `CARGO_TARGET_DIR` under `/Volumes/ORICO/.verifyco-build/`, never on the internal disk, and delete it when the PR merges.

### Verdict and merge, for every PR

- [ ] A full swarm runs once, at the code-ready head. Another full swarm runs only for new behavior, a redesign, or a large new diff. A rebase, a merge-conflict resolution, or a minor fix gets a single verifier at the new head, and a wording-only change gets none. Run each full swarm per `~/.claude/skills/swarm/SKILL.md`. One gates lane. The ten live lanes from the PR's **Verify, live** block. The perf lane from its **Verify, perf** block. Two or more audit lanes, each with its own focus, that read the diff and the receipts and distrust the PR body. The root audits the receipts in the merge-ready report before the verdict.
- [ ] Judge every finding by the execution playbook's blocking rule. The verdict is clean when none blocks. A failure on trunk behavior in a lane marked `Regression lane against trunk.` is recorded against trunk and does not block the PR. A new head gets a fresh verdict, except for results that stay valid under the patch-id rule in `~/.claude/skills/poteto-mode/playbooks/shipping.md`.
- [ ] Stop at verified. Hand each PR to the operator with its verdict. After the handoff, nobody pushes without the operator's go. A restack that leaves a PR's `git patch-id` unchanged keeps its verdict.

### Boot recipe, for every live lane

Each live lane runs in its own git worktree at the PR head, with its own Postgres database so that lanes do not share state. Drive web pages through `ego-browser` and commands through a shell.

- [ ] Build once per head. Run `CARGO_TARGET_DIR=/Volumes/ORICO/.verifyco-build/target cargo build --release` and copy the binary to `/Volumes/ORICO/.verifyco-build/<head SHA>/verify`. Every lane of that head runs that binary.
- [ ] `git fetch origin <head-branch> && git worktree add /Volumes/ORICO/.verifyco-build/wt-<pr-id>-l<n> <head SHA>`.
- [ ] `createdb verify_<pr-id>_l<n>`, set `DATABASE_URL` to that database, then run `verify migrate` and `verify serve --port <free port>`. Wait until `/api/health` returns 200.
- [ ] Load the synthetic table with `TABLE_PATH=fixtures/mdis/synthetic-table.json`. No lane uses real microdata.
- [ ] Deliver input only through the browser page or the CLI named in the lane. Read-only diagnostics are `psql` queries and the server log.
- [ ] Save every screenshot to `/Volumes/ORICO/.verifyco-build/swarm-<pr-id>/worker-<n>/<slug>.png` and return the paths with the report. A CLI lane saves a capture of its terminal output.
- [ ] Run `dropdb verify_<pr-id>_l<n>` and remove the worktree when the lane ends.

## Set up the Rust workspace and CI (V0)

**Depends on.** None.

**Files.**

- [ ] Create `Cargo.toml` as a workspace, `rust-toolchain.toml`, and `deny.toml`. Copy the last two from `/Volumes/ORICO/soksem`.
- [ ] Create `crates/engine/Cargo.toml` and `crates/engine/src/lib.rs`. The crate is empty.
- [ ] Create `crates/app/Cargo.toml`, `crates/app/src/main.rs`, `crates/app/src/config.rs`, `crates/app/src/http/health.rs`.
- [ ] Create `scripts/check.sh`. Copy it from `soksem`.
- [ ] Create `.github/workflows/ci.yml` with a `postgres` service. Start from the `soksem` file.
- [ ] Create `.env.example` and `.gitignore`. The ignore list holds `.env`, `target`, and `mdis/`.

**Build.**

- [ ] Build the `verify` binary with `clap`. The first subcommands are `serve` and `migrate`.
- [ ] `verify serve` starts an `axum` server. `GET /api/health` pings Postgres through `sqlx` and returns the result as JSON.
- [ ] `scripts/check.sh` runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo nextest run`, and `cargo deny check`, in that order.
- [ ] Put `#![forbid(unsafe_code)]` at the top of both crates.
- [ ] CI runs `scripts/check.sh` on every PR.

**You see.**

- [ ] After `createdb verify && cargo run -q -- serve`, `curl localhost:3000/api/health` prints `{"db":"ok"}`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/health.rs` checks the healthy response and the database-down response. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no app. Record that, then run `scripts/check.sh` and `cargo run -q -- serve` in a fresh clone at the head. Save `v0-l1-fresh-clone.png`. Pass when `scripts/check.sh` exits 0 and `/api/health` returns 200 with `db ok`.
- [ ] Lane 2. Stop Postgres and call `/api/health`. Save `v0-l2-db-down.png`. Pass when the response is 503 and the body marks `db` as failed.
- [ ] Lane 3. Add a GPL-licensed crate as a temporary dependency and run `cargo deny check`. Save `v0-l3-deny-license.png`. Pass when the exit code is not 0 and the output names that crate.
- [ ] Lane 4. Add a git-sourced dependency temporarily and run `cargo deny check`. Save `v0-l4-deny-source.png`. Pass when the exit code is not 0.
- [ ] Lane 5. Add one unused variable temporarily and run `scripts/check.sh`. Save `v0-l5-clippy.png`. Pass when the exit code is not 0 and the output prints the file and line.
- [ ] Lane 6. Add a failing test temporarily and run `scripts/check.sh`. Save `v0-l6-test-fail.png`. Pass when the exit code is not 0.
- [ ] Lane 7. Run `cargo build --release`, then the release binary with `serve`. Save `v0-l7-release.png`. Pass when `/api/health` returns 200.
- [ ] Lane 8. Run `verify serve` without `DATABASE_URL`. Save `v0-l8-no-env.png`. Pass when the app prints the missing variable name and exits with a non-zero code.
- [ ] Lane 9. Create `mdis/sample.csv` and `.env`, then run `git status --ignored`. Save `v0-l9-ignored.png`. Pass when `.env`, `mdis/`, and `target` are all listed as ignored.
- [ ] Lane 10. Open the PR's GitHub Actions run. Save `v0-l10-ci.png`. Pass when the `check` job passed at the PR head SHA.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The run time of `scripts/check.sh` with a warm build cache, and the response time of `/api/health`. Trunk has no app, so measure absolute values at the head only.
- [ ] Probe. Run `time scripts/check.sh` 3 times and `curl -w "%{time_total}" localhost:3000/api/health` 20 times.
- [ ] Baseline. Record first that trunk has no app.
- [ ] Rule. Fail when the median of `scripts/check.sh` exceeds 120 seconds or the health p95 exceeds 50 ms.

**Review gate.** None. V0 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto current trunk after the verdict, patch-id unchanged.
- [ ] The root appends V0 to the stack and the operator lands it bottom-up.

## Build the tier and synergy engine (V1)

**Depends on.** V0.

**Files.**

- [ ] Create `crates/engine/src/types.rs`, `crates/engine/src/table.rs`, `crates/engine/src/report.rs`, `crates/engine/src/band.rs`.
- [ ] Create `fixtures/mdis/synthetic-table.json`, `fixtures/engine/couple-a.json`, and `fixtures/engine/couple-a.expected.json`.
- [ ] Create `crates/app/src/cli/engine.rs` and `crates/app/src/cli/bench.rs`.

**Build.**

- [ ] Define `PartnerInput`, `PercentileTable`, `PrivateResult`, and `SharedReport` in `crates/engine/src/types.rs`. Money is `Won(i64)`. No floating-point money.
- [ ] `PartnerInput` holds net assets, monthly take-home pay, monthly card and cash spending, sex, birth year, and the three multiple-choice answers from the brief. Each answer is an enum of the brief's ranges, not a number.
- [ ] `PercentileTable` holds the survey year, the reference date, the source line, and one sorted cutoff list per segment. Segments are single-person households by sex and 5-year age band, and two-person households by householder age band.
- [ ] `private_result(&input, &table)` returns the partner's percentile in their own single-person segment. It is shown only to that partner.
- [ ] `shared_report(&a, &b, &table)` returns the household tier (`PREMIER` top 10%, `PRIME` 11 to 30%, `STABLE` 31 to 60%, `GROWTH` below 60%) against the two-person segment, and the synergy figures. The multiple-choice answers count at the midpoint of their range.
- [ ] Every synergy figure in `SharedReport` is a band, never an exact amount or an exact ratio. `crates/engine/src/band.rs` owns the band edges.
- [ ] `verify engine <fixture>` prints `PrivateResult` for each partner and the `SharedReport` as JSON.

**You see.**

- [ ] `cargo run -q -- engine fixtures/engine/couple-a.json` prints a `tier` field and two `private` fields that match `couple-a.expected.json`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/engine/tests/report.rs` compares every field of the fixture output with `couple-a.expected.json`. Run `scripts/check.sh`.
- [ ] `crates/engine/tests/no_inversion.rs` holds the reverse-calculation property. For each of 10,000 generated couples, it fixes partner A's input and the `SharedReport`, then searches every partner B input in the generator's range that yields the same report. The test fails when the set of B net-asset values that remain spans less than one tier width, or the set of B take-home values spans less than the narrowest band.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no engine. Record that, then run `verify engine` on `couple-a.json` at the head. Save `v1-l1-example.png`. Pass when the output equals `couple-a.expected.json`.
- [ ] Lane 2. Swap partner A and partner B in the fixture. Save `v1-l2-swap.png`. Pass when `SharedReport` is identical and each `PrivateResult` follows its partner.
- [ ] Lane 3. Raise partner B's net assets by one won at a time across a tier edge in the two-person segment. Save `v1-l3-edge.png`. Pass when the tier changes exactly at the table cutoff and never before it.
- [ ] Lane 4. Give partner A a net worth in the top 3% of their single segment and partner B a net worth in the bottom 30%. Save `v1-l4-gap.png`. Pass when the shared output holds no number from which either amount follows. Write down the reasoning in the lane report.
- [ ] Lane 5. Set every multiple-choice answer to its highest range. Save `v1-l5-allowance.png`. Pass when the savings band drops compared with the fixture.
- [ ] Lane 6. Give a negative net worth for one partner. Save `v1-l6-negative.png`. Pass when the engine accepts it and places that partner in the lowest percentile of their segment.
- [ ] Lane 7. Give a birth year outside every table segment. Save `v1-l7-no-segment.png`. Pass when the CLI prints which segment is missing and exits with a non-zero code.
- [ ] Lane 8. Run the CLI twice on the same fixture and `diff` the outputs. Save `v1-l8-deterministic.png`. Pass when `diff` prints nothing.
- [ ] Lane 9. Read `crates/engine/Cargo.toml`. Save `v1-l9-deps.png`. Pass when `serde` is the only dependency.
- [ ] Lane 10. Run `cargo nextest run -p engine no_inversion` with the generator seed printed. Save `v1-l10-inversion.png`. Pass when the test passes and prints the seed and the number of couples checked.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The run time of `private_result` for two partners plus `shared_report`. Trunk has no engine, so measure the absolute value at the head only.
- [ ] Probe. `cargo run --release -q -- bench engine` runs the fixture 10,000 times and prints p95.
- [ ] Baseline. Record first that trunk has no engine.
- [ ] Rule. Fail when p95 exceeds 1 ms.

**Review gate.** None. V1 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends V1 to the stack and the operator lands it bottom-up.

## Build and check the MDIS percentile table (V2)

**Depends on.** V1.

**Files.**

- [ ] Create `crates/app/src/cli/table.rs` and `crates/app/src/table/build.rs`.
- [ ] Create `fixtures/mdis/synthetic-microdata.csv`, `fixtures/mdis/layout.toml`, and `fixtures/mdis/published.toml`.
- [ ] Create `tables/README.md`.

**Build.**

- [ ] `verify table build <microdata.csv> --layout <layout.toml> --out <table.json>` reads the microdata, applies the household weight column, and writes one `PercentileTable` with weighted 1% cutoffs per segment. `layout.toml` names the columns for net assets, weight, household size, householder sex, and householder birth year, so a column rename in a new survey year needs no code change.
- [ ] `verify table check <microdata.csv> --layout <layout.toml> --published <published.toml>` computes the weighted mean net assets, the share of households below ₩300M, and the share at or above ₩1B, and compares each with `published.toml`. It exits non-zero when any value misses by more than the tolerance in that file.
- [ ] `verify table build` refuses to write a table when `verify table check` fails for the same inputs.
- [ ] `published.toml` for the real survey holds the KOSIS figures, each with the KOSIS table id and the date it was read. `fixtures/mdis/published.toml` holds the figures the synthetic microdata produces.
- [ ] `tables/README.md` states the yearly procedure from the brief and that real tables are built locally and never committed until 국가데이터처 approves commercial use.

**You see.**

- [ ] `cargo run -q -- table build fixtures/mdis/synthetic-microdata.csv --layout fixtures/mdis/layout.toml --out /tmp/t.json` prints `check passed` and the three aggregates, then writes the table.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/table_build.rs` builds the synthetic table and compares it with `fixtures/mdis/synthetic-table.json`. Run `scripts/check.sh`.
- [ ] The same file checks that a wrong weight column fails `table check` and blocks `table build`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no table command. Record that, then build the synthetic table at the head. Save `v2-l1-build.png`. Pass when the output equals `fixtures/mdis/synthetic-table.json`.
- [ ] Lane 2. Point `layout.toml` at a non-weight column for the weight. Save `v2-l2-bad-weight.png`. Pass when `table check` fails, names the aggregate that missed, and `table build` writes no file.
- [ ] Lane 3. Change one value in `published.toml` by more than the tolerance. Save `v2-l3-published.png`. Pass when `table check` exits non-zero and prints the expected and actual value.
- [ ] Lane 4. Rename the net-assets column in a copy of the CSV and update only `layout.toml`. Save `v2-l4-rename.png`. Pass when the build succeeds with no code change.
- [ ] Lane 5. Remove the column `layout.toml` names for birth year. Save `v2-l5-missing-col.png`. Pass when the CLI names the missing column and exits non-zero.
- [ ] Lane 6. Build the table, then run `verify engine` on `couple-a.json` with that table. Save `v2-l6-engine.png`. Pass when the output equals `couple-a.expected.json`.
- [ ] Lane 7. Compute the weighted median of net assets by hand with a short script over the synthetic CSV and compare it with the 50th cutoff in the all-households segment. Save `v2-l7-median.png`. Pass when the two values match.
- [ ] Lane 8. Run `git status` after a build into `mdis/`. Save `v2-l8-ignored.png`. Pass when no file under `mdis/` shows as untracked.
- [ ] Lane 9. Feed a CSV with a segment of fewer than 30 sample households. Save `v2-l9-thin.png`. Pass when the build prints a warning that names the segment and its sample count.
- [ ] Lane 10. Read `tables/README.md`. Save `v2-l10-readme.png`. Pass when it states the approval gate and the yearly procedure in numbered steps.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The wall time of `verify table build` on a synthetic CSV of 20,000 rows, the size of one survey year. Trunk has no table command, so measure the absolute value at the head only.
- [ ] Probe. Generate the 20,000-row CSV with the fixture generator and run the build 3 times.
- [ ] Baseline. Record first that trunk has no table command.
- [ ] Rule. Fail when the median exceeds 10 seconds.

**Review gate.** None. V2 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends V2 to the stack and the operator lands it bottom-up.

## Build the room state machine with sealed inputs (V3)

**Depends on.** V0.

**Files.**

- [ ] Create `crates/app/src/rooms/state.rs`, `crates/app/src/rooms/repo.rs`, `crates/app/src/rooms/seal.rs`.
- [ ] Create `migrations/0001_rooms.sql`.
- [ ] Create `crates/app/src/cli/room.rs`.

**Build.**

- [ ] Define `RoomStatus` as `CREATED`, `WAITING_FOR_PARTNER`, `OPENED`, `EXPIRED`, and `RoomEvent` as `FIRST_SUBMITTED`, `SECOND_SUBMITTED`, `TTL_EXPIRED`. `transition(&room, event)` is a pure function returning `Result<(RoomStatus, Vec<Effect>), TransitionError>`.
- [ ] Each partner gets a participant token. The room key is 32 random bytes that live only in the invite link's URL fragment, so the server never stores it.
- [ ] When the first partner submits, the server encrypts that partner's `PartnerInput` with the room key (`aes-gcm`), stores the ciphertext, and drops the key and the plain input when the request ends.
- [ ] When the second partner submits with the key from the fragment, the server decrypts the first input, computes both `PrivateResult`s and the `SharedReport` in memory, stores only those results, and deletes the ciphertext in the same transaction.
- [ ] A room that stays `WAITING_FOR_PARTNER` for 7 days becomes `EXPIRED`, and its ciphertext is deleted in the same transaction.
- [ ] The room stores a `verification_level` chosen at creation, per brief decision 6. A level is a base level plus a set of modules. Phase 0 has one base level, `SELF_TYPED`, and no modules. Each submit carries the level and modules it completed, and `transition` rejects a submit whose base level or module set differs from the room's with `TransitionError::LevelMismatch`, leaving the room unchanged. Later levels (`VERIFIED`) and modules (`HEALTH_CHECKUP`, `MARRIAGE_HISTORY`, once the brief's gates clear) add enum variants, not new rules.
- [ ] `room_events` records each transition with a timestamp and no amounts. V5 reads it for the success metric.
- [ ] Copy the link-token pattern from `/Volumes/ORICO/soksem/migrations/0005_link_tokens.sql` and the `FOR UPDATE` event pattern from `soksem`'s `orders/repo.rs`.

**You see.**

- [ ] `verify room create`, then `verify room submit <id> --partner a fixtures/engine/couple-a.json` and the same for `b`, prints `WAITING_FOR_PARTNER -> OPENED`, and `psql` shows no row holding ciphertext for that room.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/src/rooms/state.rs` tests every allowed transition and rejects every other one, including a second submit at a different `verification_level`, which returns `LevelMismatch` for both partner orders. Run `scripts/check.sh`.
- [ ] `crates/app/tests/rooms_repo.rs` checks on real Postgres that a second submit deletes the ciphertext, that a wrong key fails without changing the room, and that two concurrent second submits open the room once.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no rooms. Record that, then run create, submit `a`, submit `b` at the head. Save `v3-l1-happy.png`. Pass when the room is `OPENED`, both results exist, and `SELECT count(*) FROM sealed_inputs` is 0.
- [ ] Lane 2. After submit `a`, dump the whole database with `pg_dump` and search it for the fixture's net-assets value in plain text. Save `v3-l2-no-plaintext.png`. Pass when the value is not found.
- [ ] Lane 3. Submit `b` with a key that differs by one byte. Save `v3-l3-wrong-key.png`. Pass when the command fails, the room stays `WAITING_FOR_PARTNER`, and the ciphertext remains.
- [ ] Lane 4. Submit `b` twice from two shells at once. Save `v3-l4-concurrent.png`. Pass when one succeeds, the other is rejected, and `room_events` has one `SECOND_SUBMITTED` row.
- [ ] Lane 5. Move the room's `created_at` back 7 days with `psql` and run `verify room expire`. Save `v3-l5-expire.png`. Pass when the room is `EXPIRED` and its ciphertext is gone.
- [ ] Lane 6. Submit `b` to an `EXPIRED` room. Save `v3-l6-expired-submit.png`. Pass when it is rejected.
- [ ] Lane 7. Submit `a` twice with the same participant token. Save `v3-l7-resubmit.png`. Pass when the second submit replaces the ciphertext and `room_events` has one `FIRST_SUBMITTED` row.
- [ ] Lane 8. Read the server log at debug level for the happy path. Save `v3-l8-log.png`. Pass when no input amount and no key appears in the log.
- [ ] Lane 9. Run `verify migrate` twice on an empty database. Save `v3-l9-migrate.png`. Pass when the second run succeeds with no change.
- [ ] Lane 10. Read `room_events` after the happy path. Save `v3-l10-events.png`. Pass when it holds three rows with timestamps and no amount column exists in the table.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The time of the second submit, which decrypts, computes, stores, and deletes. Trunk has no rooms, so measure the absolute value at the head only.
- [ ] Probe. `cargo run --release -q -- bench room` opens 500 rooms on local Postgres and prints the p95 of the second submit.
- [ ] Baseline. Record first that trunk has no rooms.
- [ ] Rule. Fail when p95 exceeds 30 ms.

**Review gate.** None. V3 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends V3 to the stack and the operator lands it bottom-up.

## Build the couple calculator web pages (V4)

**Depends on.** V2 and V3.

**Files.**

- [ ] Create `crates/app/src/http/room.rs` and `crates/app/templates/{start,invite,join,input,private,report,waiting}.html`.
- [ ] Create `crates/app/static/room.js`. It reads the room key from `location.hash` and sends it in the request body, never in the URL path or query.

**Build.**

- [ ] `/` starts a room. The invite screen shows the link with its fragment and a copy button. The wording follows the brief's invite card. No word in it says 검증 or 자산 확인.
- [ ] `/r/<token>#<key>` is the invited partner's landing. It says first that the other partner has already joined, then lists what stays hidden, then names the verification level B must complete, which is the level A completed (brief decision 6).
- [ ] The input page asks for the fields in `PartnerInput`. The three multiple-choice answers are radio groups.
- [ ] After submitting, a partner sees their own `PrivateResult` once. The page says the number is shown only to them.
- [ ] The shared report shows the tier and the synergy bands, with the table's source line at the bottom. It never shows a single-person percentile.
- [ ] A partner who opens the report before both have submitted sees the waiting page, which says the result is valid for 7 days. No reminder is sent.

**You see.**

- [ ] In two browser pages, partner A starts a room and submits, partner B opens the copied link and submits, and both pages show the same tier.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/room_http.rs` checks each route's status and that the key never appears in a server log line or a stored row. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no web pages. Record that, then run the full flow with two ego-browser pages at the head. Save `v4-l1-flow.png`. Pass when both pages show the same tier and source line.
- [ ] Lane 2. Screenshot partner B's landing page. Save `v4-l2-landing.png`. Pass when the first line says partner A has joined and the page lists the hidden items.
- [ ] Lane 3. Open the invite link with the fragment removed. Save `v4-l3-no-key.png`. Pass when the page explains the link is incomplete and the submit button is disabled.
- [ ] Lane 4. Open the shared report as partner A before partner B submits. Save `v4-l4-waiting.png`. Pass when the waiting page shows the 7-day line and no figure.
- [ ] Lane 5. Read the page source and network log of the shared report. Save `v4-l5-source.png`. Pass when no single-person percentile and no input amount from either partner appears.
- [ ] Lane 6. Reload partner A's private result page after leaving it. Save `v4-l6-private-once.png`. Pass when the percentile is no longer shown.
- [ ] Lane 7. Run the flow at a 375 px wide viewport. Save `v4-l7-mobile.png`. Pass when every page fits without horizontal scroll.
- [ ] Lane 8. Submit the input form with net assets left empty. Save `v4-l8-empty.png`. Pass when the field shows an error and no request is stored.
- [ ] Lane 9. Search every template for 검증, 자산 확인, and 탈락. Save `v4-l9-words.png`. Pass when none appears.
- [ ] Lane 10. Open a room whose status is `EXPIRED`. Save `v4-l10-expired.png`. Pass when the page says the room has ended and offers a new one.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. Time from partner B's submit click to the shared report being visible. Trunk has no pages, so measure the absolute value at the head only.
- [ ] Probe. Run the two-page flow 20 times through ego-browser and read `performance.now()` around the submit.
- [ ] Baseline. Record first that trunk has no pages.
- [ ] Rule. Fail when p95 exceeds 1 second on localhost.

**Review gate.** The operator reviews before merge.

- [ ] Copy the lane 1 and lane 2 screenshots into `docs/media/v4-review-flow.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/v4-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends V4 to the stack and the operator lands it bottom-up.

## Count the funnel and collect verified-pass interest (V5)

**Depends on.** V4.

**Files.**

- [ ] Create `crates/app/src/cli/stats.rs` and `migrations/0002_interest.sql`.
- [ ] Edit `crates/app/templates/report.html`.

**Build.**

- [ ] `verify stats --since <date>` prints rooms created, rooms where the second partner submitted within 7 days, the accept rate, and median hours to the second submit. It reads only `room_events`.
- [ ] The shared report gains one button for the verified Clean Pass. A click records one `interest` row with the room id and a timestamp, and nothing about the person.

**You see.**

- [ ] After three test rooms, two of them opened, `verify stats` prints `accept_rate 0.67`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/stats.rs` checks the counts and the rate on seeded events, including rooms still inside their 7 days. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk is V4 and has no stats. Record that, then run three rooms through the browser, two to the end, and run `verify stats` at the head. Save `v5-l1-stats.png`. Pass when it prints 3 created, 2 opened, and `accept_rate 0.67`.
- [ ] Lane 2. Click the Clean Pass button on a shared report. Save `v5-l2-interest.png`. Pass when one `interest` row exists and it has no column other than id, room id, and timestamp.
- [ ] Lane 3. Click the button twice. Save `v5-l3-double.png`. Pass when the room has one `interest` row.
- [ ] Lane 4. Seed a room that opened after 8 days. Save `v5-l4-late.png`. Pass when it does not count toward the accept rate.
- [ ] Lane 5. Seed a room created 2 days ago and still waiting. Save `v5-l5-pending.png`. Pass when the output lists it as pending and leaves it out of the rate.
- [ ] Lane 6. Run `verify stats` on an empty database. Save `v5-l6-empty.png`. Pass when it prints zeros and no division error.
- [ ] Lane 7. Run `verify stats --since` with a future date. Save `v5-l7-future.png`. Pass when it prints zeros.
- [ ] Lane 8. Read the `stats` source. Save `v5-l8-source.png`. Pass when it queries only `room_events` and `interest`.
- [ ] Lane 9. Screenshot the shared report with the new button at 375 px. Save `v5-l9-mobile.png`. Pass when the button fits and the tier stays above the fold.
- [ ] Lane 10. Check the median hours on seeded events with known gaps of 1, 5, and 30 hours. Save `v5-l10-median.png`. Pass when it prints 5.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The run time of `verify stats` on 100,000 seeded rooms. Trunk has no stats, so measure the absolute value at the head only.
- [ ] Probe. Seed with `verify room seed 100000` and run `time verify stats` 3 times.
- [ ] Baseline. Record first that trunk has no stats.
- [ ] Rule. Fail when the median exceeds 2 seconds.

**Review gate.** The operator reviews before merge.

- [ ] Copy the lane 1 and lane 2 screenshots into `docs/media/v5-review-button.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/v5-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends V5 to the stack and the operator lands it bottom-up.

## Build the table from published KOSIS figures (V6)

**Depends on.** V5. The operator added this PR on 2026-12-11 as design D2. It branches from `main` after V5 merged.

**Files.**

- [ ] Create `tables/published/2026.toml`. It holds the published 2026 figures, each with its KOSIS table id or release table, URL, and read date.
- [ ] Create `crates/app/src/table/published.rs`, `crates/app/tests/table_published.rs`, and `tables/kosis-2026.json`, the table built from the TOML.
- [ ] Edit `crates/engine/src/table.rs`, `crates/engine/src/types.rs`, `crates/engine/src/report.rs`, `crates/app/src/cli/table.rs`, `crates/app/src/http/room.rs`, `crates/app/templates/private.html`, and `crates/app/templates/report.html`.
- [ ] Edit `tables/README.md` and `docs/brief.md`.

**Build.**

- [ ] `PercentileTable` gains a `method` field, `microdata` or `published-scaled`. A table without the field is `microdata`, and a `microdata` table writes no field, so `fixtures/mdis/synthetic-table.json` stays valid byte for byte.
- [ ] `PrivateResult` and `SharedReport` carry the table's method. For `published-scaled`, `private_result` rounds the percentile down to a multiple of 5, so the private page shows 상위 5, 10, 15 and so on.
- [ ] `verify table published <toml> --out <json>` builds the national curve. It interpolates the quantile function as a monotone cubic (PCHIP) through the P10 to P90 boundaries and the bracket shares. The lowest bracket starts at the assumed `floor_manwon`, -1억 for 2026, which places its 0.1% of households at -1억. Above P90 it fits a Pareto tail to the top-decile mean. It writes 99 cutoffs per segment in whole 만원.
- [ ] Each segment curve is `a + b * Q(p)`, with `a` and `b` solved so that the segment's published median and mean hold exactly on the curve. The 1인 curve fills the single-person segments for both sexes and all ages. The couple segments are the householder age bands 29세 이하, 30대, 40대, 50대, and 60세 이상, chosen by the older partner's age.
- [ ] The command writes nothing when the curve misses the published mean by more than its tolerance in the TOML or a quintile mean by more than 5% of that quintile's published value, when the knots are out of order, when a segment's `b` is not positive, or when a couple tier is narrower than ₩10M.
- [ ] For a `published-scaled` table, the private page says 1인 가구 중 with no sex or age. The shared report says 가구주 30대 가구 중, shows 추정(공표통계 기반), and prints a Korean source line with the six-part KOSIS attribution. It never shows a single-person percentile.
- [ ] `tables/README.md` and `docs/brief.md` describe both table paths and name the 통계데이터센터 custom table (₩150,000 per table, commercial use UNCONFIRMED) as the upgrade.

**You see.**

- [ ] `cargo run -q -- table published tables/published/2026.toml --out /tmp/k.json` prints `check passed`, the mean and quintile means beside the published values, the tail exponent, P95, and P99, and writes a file equal to `tables/kosis-2026.json`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/table_published.rs` rebuilds `tables/kosis-2026.json` byte for byte, checks each segment's median against its published value, and checks that a mean miss beyond the tolerance writes no file. Run `scripts/check.sh`.
- [ ] `crates/engine/tests/no_inversion.rs` runs the reverse-calculation property on `tables/kosis-2026.json` as well as on the synthetic table. `crates/app/tests/room_http.rs` checks the published wording on both pages.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes 3, 4, 5, and 6 use `TABLE_PATH=tables/kosis-2026.json`, which holds published figures only.

- [ ] Lane 1. Regression lane against trunk. Trunk has no `table published` command. Record that, then build the table at the head. Save `v6-l1-build.txt`. Pass when the output prints `check passed` and the file equals `tables/kosis-2026.json`.
- [ ] Lane 2. Raise the mean in a copy of the TOML by more than its tolerance. Save `v6-l2-mean-miss.txt`. Pass when the command exits non-zero, prints the expected and actual mean, and writes no file.
- [ ] Lane 3. Run the two-page flow with the published table, partner A born 1994. Save `v6-l3-private.png`. Pass when A's private page says 1인 가구 중, names no sex or age, and shows a multiple of 5.
- [ ] Lane 4. Open the shared report of that room with both partners born in the 1990s. Save `v6-l4-report.png`. Pass when it says 가구주 30대 가구 중, shows 추정(공표통계 기반) and the six-part source line, and the word 부부 does not appear.
- [ ] Lane 5. Read the page source and network log of the shared report from lane 4. Save `v6-l5-source.txt`. Pass when no single-person percentile and no input amount appears.
- [ ] Lane 6. Run `verify engine` with the published table for a partner whose net assets equal the 1인 median, 8,100만원. Save `v6-l6-median.txt`. Pass when the private percentile is 50.
- [ ] Lane 7. Run the flow with the synthetic table. Save `v6-l7-synthetic.png`. Pass when the pages keep the V4 wording with sex, age, and 부부 가구, and show no 추정(공표통계 기반) line.
- [ ] Lane 8. Set the 29세 이하 mean in a copy of the TOML to its median plus 100만원. Save `v6-l8-narrow.txt`. Pass when the command refuses, names the narrow tier, and writes no file.
- [ ] Lane 9. Swap two decile boundaries in a copy of the TOML. Save `v6-l9-knots.txt`. Pass when the command refuses and names the knot out of order.
- [ ] Lane 10. Run `cargo nextest run -p engine no_inversion --no-capture`. Save `v6-l10-inversion.txt`. Pass when the property passes on both tables and the output prints the seed and the number of couples.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The wall time of `verify table published`, and the p95 of `verify bench engine` with each table.
- [ ] Probe. Run the release build of `verify table published` 3 times. Run `verify bench engine` at trunk and at the head.
- [ ] Baseline. Record first that trunk has no published command, then record trunk's engine p95.
- [ ] Rule. Fail when the build median exceeds 1 second or the engine p95 exceeds 1 ms.

**Review gate.** The operator reviews before merge, because the private page and the shared report change.

- [ ] Take screenshots of the private result and the shared report at 390 px with the published table. Save them under `/Volumes/ORICO/.verifyco-build/swarm-v6/review/` and copy them into `docs/media/v6-review-private.png` and `docs/media/v6-review-report.png`.
- [ ] Record a short video of the flow with the published table. Save it as `docs/media/v6-review.mp4`.
- [ ] Post the screenshots and the video to the operator. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto current trunk after the verdict, patch-id unchanged.
- [ ] The operator lands V6.

## Close the program

- [ ] Every box above is checked with its evidence.
- [ ] Reply to the operator with the report the execution playbook names.
- [ ] Before any real couple uses the calculator, the operator has an answer from 국가데이터처 on commercial use of the microdata, and `published.toml` for the real survey year passes `verify table check`.

## Appendix A. Prototype evidence

No prototype ran for this plan. Two questions stay unproven.

- Whether the reverse-calculation property in V1 can hold while the shared report still feels useful. If the bands must be very wide to pass, the synergy section may say little. V1's owner reports the band widths the test forces, and the operator decides before V4.
- Whether a URL fragment survives KakaoTalk's in-app browser when the link is shared. V4 lane 3 covers the missing-fragment case, but the KakaoTalk path is checked by hand by the operator on a phone before the first real test.

## Appendix B. Alternatives rejected

- **Store each partner's input in plain form until the room opens.** Simplest, but it breaks the brief's promise that raw numbers do not outlive the request. The fragment key keeps the stored copy unreadable to the server.
- **Compute everything in the browser.** It keeps numbers off the server, but the second partner's browser would need the first partner's numbers, which breaks hiding between partners.
- **Show exact synergy amounts, as the Gemini draft did ("연 1,440만 원", "1.7배").** A partner who knows their own numbers can work out the other's from an exact combined figure. V1 bands every shared figure and tests that this cannot happen.
- **Copy the whole `soksem` app and delete what does not fit.** The order, payment, and collection code is built around 30-day retention and restaurant data. Copying the few patterns the brief lists is less work than deleting the rest.

## Appendix C. Risks

- **MDIS terms.** The KOSIS and MDIS terms forbid commercial use without prior approval. Lands in V2 and the close-out box. The operator owns the request to 국가데이터처.
- **Thin segments.** A sex by 5-year age band of single households may have few sample rows, which makes the private percentile noisy. V2 lane 9 warns. V1's owner may widen the band to 10 years if the real table shows thin segments.
- **Lost fragment.** If a messenger strips the fragment, partner B cannot join. V4 shows a clear error. Appendix A tracks the KakaoTalk check.
- **One-sided verification.** If one partner could verify less than the other, the room becomes a test of one person. V3 stores the room's level and rejects a submit at another level. V4 shows the level on the invite before B authenticates.
- **Clean Pass scope.** The brief limits the Clean Pass to public records (decision 7). No PR in this plan reads credit-bureau data. A phase 1 plan must confirm that CODEF serves the personal 국세 and 지방세 납세증명 with 간편인증 before building on them.
- **Health data.** 국가건강검진 results are 민감정보 under 개인정보보호법 article 23. The brief's health checkup module stays out of every PR in this plan until its legal review and batch check clear.
- **Marriage history data.** 법원행정처 moved in 2026 to block scraping of 전자가족관계등록시스템. The brief's marriage history module stays out of every PR in this plan until its gate clears.
- **Published-figure curve.** V6 builds the table from published aggregates, not from microdata. The curve between published knots is a monotone cubic, the lowest bracket's start is assumed at -1억, the tail above P90 is a Pareto fit, and each segment is a linear rescale of the national curve. The private percentile is shown in 5-point bands and the report says 추정(공표통계 기반). The 통계데이터센터 custom table is the upgrade once its commercial use is confirmed.
- **Synergy model.** Savings capacity from self-typed numbers is a guess. The report labels it an estimate, per the brief.
- **Three-year inputs.** Brief decision 8 moves income-based figures to a three-year average with variation and trend from phase 1. No PR in this plan changes for it: phase 0 keeps one self-typed year, labelled 예상치. The phase 1 plan must (a) confirm with CODEF that one 간편인증 session returns three 귀속 years from 홈택스 and 건보, (b) add the variation, trend, and weak-year fields to the engine's shared report as bands, and (c) extend `no_inversion` so a partner's own three years plus the report cannot narrow the other's yearly income below the band width.

## Appendix D. Links and reading list

The crates come from the `soksem` Appendix D table, which was measured on 2026-11-30 and 2026-12-01. Phase 0 uses this subset. An owner who adds a crate measures it on that day and adds a row here.

| Repository | Use |
|---|---|
| `tokio-rs/axum` | HTTP server |
| `tokio-rs/tokio` | Async runtime |
| `transact-rs/sqlx` | Postgres and migrations |
| `serde-rs/serde`, `serde-rs/json` | Serialization |
| `askama-rs/askama` | HTML templates |
| `RustCrypto/AEADs` | `aes-gcm` for sealed inputs |
| `RustCrypto/hashes` | `sha2` for participant token hashes. Measured on 2026-12-11 with 2,454 stars, last push 2026-12-10, crate license MIT OR Apache-2.0 (GitHub reports none at the repository root). Added in V3. |
| `rust-random/rand` | Tokens and room keys |
| `toml-rs/toml` | `toml` for `layout.toml` and `published.toml`. Measured on 2026-12-11 with 1,099 stars, last push 2026-12-01, license Apache-2.0 (crate MIT OR Apache-2.0). Added in V2. |
| `BurntSushi/rust-csv` | `csv` for the microdata file. Measured on 2026-12-11 with 1,970 stars, last push 2026-08-04, license Unlicense (crate Unlicense OR MIT). Added in V2. |
| `clap-rs/clap` | `verify` subcommands |
| `time-rs/time`, `uuid-rs/uuid` | Times and ids |
| `dtolnay/thiserror` | Error types |
| `tokio-rs/tracing`, `tower-rs/tower-http` | Logs and static files |
| `nextest-rs/nextest`, `mitsuhiko/insta`, `EmbarkStudios/cargo-deny` | Tests and checks |

- `docs/brief.md` is the product brief. Every owner reads it first.
- The Gemini conversation that shaped the brief is at <https://gemini.google.com/app/a84740a1d04181d4>.
- `/Volumes/ORICO/soksem/docs/plan.md` is the plan this one copies its structure from.
- V1 and V3 run `~/.claude/skills/architect/SKILL.md` first. V3 runs `~/.claude/skills/interrogate/SKILL.md` before review, because it handles the sealed inputs.
- Every owner keeps a decision trail per `~/.claude/skills/show-me-your-work/SKILL.md`.
