# Verify.co phase 1 plan

Phase 1 turns the free calculator into a verified couple report. Each partner signs in with 간편인증, a stateless enclave fetches three 귀속 years of income and the public arrears records through CODEF, and both partners see one shared report with a Clean Pass. A verified room is paid, and it is refunded when it expires.
The rule the program holds is that nothing the scraper returns outlives the enclave request, only banded couple figures leave the enclave for the shared report, and no shared figure lets one partner work out the other's numbers.
Building starts now against a fake provider, a local enclave stand-in, and a fake payment gateway. The real CODEF provider, the real enclave, the real payment gateway, the deployment, and the legal pages arrive in later PRs, each behind an external gate.
The PRs are P1 to P14. P1 to P9 need no external answer. P10 to P14 each wait on a gate named in **Track the external gates**.
`docs/brief.md` is the product brief, `docs/research-2026-12.md` holds the research, and `docs/plan.md` is the phase 0 plan this one builds on.

## How to read this

One box is one unit of work. Every box names the evidence that checks it. A nested box is a sub-step of the box above it. Check a box only when its evidence exists, a file, a log line, a screenshot, a test run, or a SHA. The body is a how-to. The appendices explain and record.

The program runs `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`. The operator lands every PR. P5, P6, P7, P9, P12, and P14 change an interaction and stop at merge-ready for the operator's review. P10 to P14 also need an operator action before their lanes can run. Each names that action in its **Depends on.** line.

The brief's decisions are cited by number, such as (decision 3), in the box where they constrain the work. Appendix E holds the core types and the enclave boundary that P1 to P4 build. Appendix F lists the questions only the operator can answer.

Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

## Program checklist

### Arm the program

- [ ] State the protocol and this plan to the operator, then stop. Start execution only on the operator's explicit go.
- [ ] Confirm the tools. Phase 0's tools stay (`rustup`, `postgresql@17`, `cargo-nextest`, `cargo-deny`). P11 and P13 add `aws` and `nitro-cli` on the operator's parent instance only. Install nothing else on the build machine.
- [ ] Read these at program start. Re-read them at every tick.
  - [ ] `git show origin/main:docs/plan-phase1.md`, `git show origin/main:docs/brief.md`, and `git show origin/main:docs/research-2026-12.md`
  - [ ] `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`
  - [ ] `~/.claude/skills/swarm/SKILL.md`
  - [ ] `~/.claude/skills/ego-browser/SKILL.md`. This skill drives the web UI, because `control-ui` is not installed.
  - [ ] `~/.claude/skills/poteto-mode/playbooks/opening-a-pr.md`
  - [ ] `~/.claude/skills/architect/SKILL.md`, `~/.claude/skills/interrogate/SKILL.md`, and `~/.claude/skills/show-me-your-work/SKILL.md`
- [ ] On the operator's go, arm the audit tick as `/loop 1h` with the tick prompt below. Never leave the cadence to memory.
- [ ] Use this tick prompt, verbatim. "Re-read the execution playbook at `~/.claude/skills/poteto-mode/playbooks/autopilot-stack.md`. Audit the operation against it and fix drift in this tick. Probe every active lane and judge progress by side effects only. Stand down a stuck lane and dispatch its replacement now. Then post a short status message to the operator in chat only when the audit found a tracked change that no earlier status message reported, such as a PR opened, a code-ready head, a round launched or closed, a verdict, a stuck agent and the action taken, a blocker added or cleared, a gate answered, or a decision only the operator can make. Name every such change and nothing else. Do not repeat a table or an unchanged blocker. If the audit found none, end the turn with no reply text. Either way, log this tick's row in your decision trail. The row names the items reported, or none."
- [ ] On the operator's hold or stand-down, send every owner a zero-writes order at once.

### Spawn owners

- [ ] Spawn one owner per PR with the full lifecycle the execution playbook names. Use the `opus` model for every owner. P1, P3, P4, and P5 set core types and run `~/.claude/skills/architect/SKILL.md` first, against the sketch in Appendix E. P3, P4, and P11 handle keys and tokens and run `~/.claude/skills/interrogate/SKILL.md` before review.
- [ ] Follow this dependency graph. Base each PR on its parent branch, because the execution playbook stacks. A gated PR branches from `main` after its parents merged and its gate cleared.
  - [ ] P1 and P2 are independent and first. Both branch from `main`.
  - [ ] P3 after P1 and P2. Base P3 on P2 and merge the P1 branch into the stack below it first.
  - [ ] P4 after P3. P5 after P4. P6 after P5. P7 after P6. P8 after P7. P9 after P8.
  - [ ] P10 after P6 and gate G1, because its lanes run the verified flow and the return page.
  - [ ] P11 after P6 and gate G4, for the same reason.
  - [ ] P12 after P5 and gate G5.
  - [ ] P13 after P9 and P11, and gate G4.
  - [ ] P14 after P7. Its owner may draft it early, but it merges only after gate G3.
- [ ] Hold the file boundaries.
  - [ ] P1 touches only `crates/engine/**`, `fixtures/engine/**`, `crates/app/src/cli/engine.rs`, and `crates/app/src/cli/bench.rs`. `crates/engine/Cargo.toml` still lists no dependency other than `serde`.
  - [ ] P2 touches only `crates/enclave/**`, `fixtures/provider/**`, the root `Cargo.toml`, `Cargo.lock`, and Appendix D of this plan.
  - [ ] P3 touches only `crates/enclave/**`, `crates/enclave-server/**`, `crates/app/src/enclave/**`, `crates/app/src/config.rs`, `crates/app/src/main.rs`, `crates/app/src/cli/**`, `crates/app/tests/**`, `Cargo.toml`, and `Cargo.lock`.
  - [ ] `crates/enclave` and `crates/enclave-server` never depend on `sqlx`, `tracing`, `log`, or any other logging crate, and never open a file for writing (decision 3). Every PR that touches them keeps this true.
  - [ ] P4 touches only `crates/app/src/rooms/**`, `migrations/**`, `crates/app/src/http/room.rs`, `crates/app/src/cli/room.rs`, `crates/app/src/cli/bench.rs`, `crates/app/src/config.rs`, `crates/app/src/main.rs`, and `crates/app/tests/**`.
  - [ ] P5 touches only `crates/app/src/payments/**`, `crates/app/src/http/pay.rs`, `crates/app/src/http/mod.rs`, `crates/app/src/http/room.rs`, `crates/app/static/room.js`, `crates/app/src/rooms/**`, `crates/app/src/cli/**`, `crates/app/src/main.rs`, `crates/app/src/config.rs`, `crates/app/templates/checkout.html`, `migrations/**`, and `crates/app/tests/**`.
  - [ ] P6 and P7 do not change `crates/engine/**` or `crates/app/src/rooms/state.rs`. P6 adds one migration, `migrations/0005_auth_events.sql`. P7 adds none.
  - [ ] Pages render the Clean Pass check names from `VERIFIED_CHECKS` and the approval count from `APPROVALS_PER_PERSON`, so no template names a check or a count literally.
  - [ ] P10 touches only `crates/enclave/**`, `crates/enclave-server/Cargo.toml`, `fixtures/provider/**`, `crates/app/src/config.rs` (the defaults of `VERIFIED_CHECKS` and `APPROVALS_PER_PERSON`), and `docs/research-2026-12.md`.
  - [ ] P11 and P13 put every cloud file under `deploy/**`. Neither changes `crates/engine/**` or `crates/app/src/rooms/**`.
- [ ] Hold the review gate. P5, P6, P7, P9, P12, and P14 change an interaction. They wait for the operator's review in chat with screenshots and a video before merge.
- [ ] Hold the operator actions. P10 needs a CODEF sandbox key. P11 needs an AWS account in `ap-northeast-2`, a Nitro-capable parent instance, and a KMS key. P12 needs Toss Payments test keys. P13 needs the domain and the AWS environment. P14 needs the lawyer's text. An owner whose action is missing reports it as a blocker and does not build a workaround.

### Track the external gates

Each gate is an answer or an action from outside the program. No PR before P10 waits on any of them.

| Gate | What it settles | What unblocks it | Waits on it |
|---|---|---|---|
| G1. CODEF products | Which products work with 간편인증 (the personal 국세 납세증명서, the 지방세 납세증명, 건보 납부확인서 or 부과내역 with arrears). Whether one session per institution returns three 귀속 years of 소득금액증명, 연말정산 지급명세서 card and cash totals, and 건보 납부내역. Whether 홈택스 and 건보 share one approval. The price per year fetched. Whether CODEF's PIPC 사전협의 and 건보 agreement cover a non-lending purpose. | The operator sends the CODEF questions in `docs/research-2026-12.md` and CODEF answers in writing. CODEF issues a sandbox key. | P10 |
| G2. CODEF contract | The production key, the per-call price, and CODEF's review of a pre-revenue startup. | A signed contract. | Go-live in **Close the program** |
| G3. Legal review | The 개인정보보호법 consent design, the 신용정보법 position of a public-records-only Clean Pass (decision 7), scraping under the 2027-02-20 본인전송요구권 rules and PIPC 사전협의, the 전자상거래법 refund and record terms, and the final consent sheet copy. | A fintech lawyer's written opinion, ordered by the operator. | P14 merge, and go-live |
| G4. Enclave platform and hosting | AWS Nitro Enclaves in Seoul, as Appendix B recommends, or another platform. | The operator approves the platform, creates the AWS account and KMS key, and registers the domain. | P11, P13 |
| G5. Payment provider and refund API | Toss Payments, as Appendix B recommends, with its cancel API for refunds. | Test keys from a free Toss developer account for P12. Live keys after the merchant contract and PG review, which need P14's pages online. | P12 (test keys), go-live (live keys) |
| G7. PIPC and NHIS standing | Whether our use is scraping type 1 under the vendor's 사전협의 (PIPC 온마이데이터), and whether a service that stores nothing can use the 건보 agreed-access procedure (NHIS 빅데이터운영실). | The operator sends the PIPC and NHIS questions in `docs/research-2026-12.md` and gets written answers. | Go-live |
| G0. Phase 0 exit | The brief's phase 0 gate, an invite accept rate measured with real couples. | Real couples use the free calculator and `verify stats` reports the rate. | Go-live. Building does not wait. |
| G6. MDIS answer | Whether a paid report may use a table built from MDIS microdata. | 국가데이터처 answers in writing. | No PR. The report stays on `tables/kosis-2026.json`, per the brief's Scope gate. A microdata table later is a table swap through `verify table check`. |
| Health checkup gate | The brief's "Health checkup module" gate. | Legal review of the article 23 consent, and a provider confirming the checkup records come in the same 건보 batch. | No PR. The module stays out of this plan. |
| Marriage history gate | The brief's "Marriage history module" gate. | Court records through 공공 마이데이터 or an agreed route, then legal review. | No PR. The module stays out of this plan. |

- [ ] Record each gate's answer, with its date and source, in `docs/research-2026-12.md` in the PR that waits on it.
- [ ] When an answer changes what the provider returns, change `fixtures/provider/**` in the same PR, so the fake never serves a product CODEF does not.
- [ ] When G1 drops a Clean Pass check, drop it from `VERIFIED_CHECKS` and from every page that names it. The report never claims a check it did not run (decision 7).

### PR mechanics, for every PR

- [ ] Resolve the forge once. Default to `gh`; if `command -v origin` succeeds and Origin can resolve the repository, use `origin pr` for every PR operation. Record any fallback to `gh`. Never require `gt`.
- [ ] Run every `gh` command as `GH_CONFIG_DIR=/Users/itdowork/.config/gh-estherrunstrict gh ...`, which acts as `estherrunstrict`. Never run `gh auth switch`, because it changes the account for every session on the Mac. `git push` in the repository already authenticates as `estherrunstrict`.
- [ ] Open the PR ready, never draft, per **Opening a PR**. Use `gh pr create --base <base-branch>`. A stack child targets its parent branch.
- [ ] Run `scripts/check.sh` once before the PR-facing push. Push with hooks on.
- [ ] Add a crate only when Appendix D lists its repository. To add another crate, measure its stars, last push, and license with `gh api repos/<owner>/<name>` that day, add the row to Appendix D in the same PR, and pass `cargo deny check`.
- [ ] Count a PR as verified only when the `check` job on GitHub Actions passed at its head SHA. A local pass is not enough.
- [ ] Reread the diff and cut filler before each commit, because `/deslop` is not installed. Run `/no-comments` before review.
- [ ] Triage every review-bot comment per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebase onto the parent branch before the code-ready report and babysit. Keep that merge base in fix rounds. Rebase again only at merge prep, on a `git merge-tree` conflict, on a CI failure that comes from a change below, or when a known concurrent change to the same files lands.
- [ ] Never commit `.env`, a CODEF key, a Toss key, an enclave key or its KMS ciphertext, a real person's scrape, or a recording of one. `fixtures/provider/` holds synthetic persons and CODEF sandbox samples only.
- [ ] Put `CARGO_TARGET_DIR` under `/Volumes/ORICO/.verifyco-build/`, never on the internal disk, and delete it when the PR merges.

### Verdict and merge, for every PR

- [ ] A full swarm runs once, at the code-ready head. Another full swarm runs only for new behavior, a redesign, or a large new diff. A rebase, a merge-conflict resolution, or a minor fix gets a single verifier at the new head, and a wording-only change gets none. Run each full swarm per `~/.claude/skills/swarm/SKILL.md`. One gates lane. The ten live lanes from the PR's **Verify, live** block. The perf lane from its **Verify, perf** block. Two or more audit lanes, each with its own focus, that read the diff and the receipts and distrust the PR body. One audit lane in every PR from P1 to P8 and in P10 to P13 hunts for a privacy hole, meaning raw data written, a per-person figure in the shared report, or an inversion. The root audits the receipts in the merge-ready report before the verdict.
- [ ] Judge every finding by the execution playbook's blocking rule. The verdict is clean when none blocks. A failure on trunk behavior in a lane marked `Regression lane against trunk.` is recorded against trunk and does not block the PR. A new head gets a fresh verdict, except for results that stay valid under the patch-id rule in `~/.claude/skills/poteto-mode/playbooks/shipping.md`.
- [ ] Stop at verified. Hand each PR to the operator with its verdict. After the handoff, nobody pushes without the operator's go. A restack that leaves a PR's `git patch-id` unchanged keeps its verdict.

### Boot recipe, for every live lane

Each live lane runs in its own git worktree at the PR head, with its own Postgres database and its own enclave stand-in, so that lanes do not share state. Drive web pages through `ego-browser` and commands through a shell. P10 to P13 change the provider, the enclave, the gateway, or the host, and their lanes say which part of this recipe they replace.

- [ ] Build once per head. Run `CARGO_TARGET_DIR=/Volumes/ORICO/.verifyco-build/target cargo build --release` and copy `verify` and, from P3 on, `verify-enclave` to `/Volumes/ORICO/.verifyco-build/<head SHA>/`. Every lane of that head runs those binaries.
- [ ] `git fetch origin <head-branch> && git worktree add /Volumes/ORICO/.verifyco-build/wt-<pr-id>-l<n> <head SHA>`.
- [ ] `createdb verify_<pr-id>_l<n>`, set `DATABASE_URL` to that database, then run `verify migrate`.
- [ ] From P3 on, start the stand-in with `verify-enclave serve --listen 127.0.0.1:<port A> --provider fake --keys ephemeral --table fixtures/mdis/synthetic-table.json`. Wait until `/v1/health` returns 200.
- [ ] Run `verify serve --port <port B>` with `ENCLAVE_URL=http://127.0.0.1:<port A>`, `ENCLAVE_ATTESTATION=local`, `PAYMENT_GATEWAY=fake` from P5 on, and `TABLE_PATH=fixtures/mdis/synthetic-table.json`. Wait until `/api/health` returns 200.
- [ ] With the fake provider, the name typed on the identity form picks the persona, such as `테스트 steady`. The stand-in serves `/dev/approve/<handle>` with **승인** and **취소** buttons in place of the KakaoTalk or PASS app. That route does not exist unless `--provider fake` is set.
- [ ] Deliver input only through the browser page or the CLI named in the lane. Read-only diagnostics are `psql` queries, the app server log, and the stand-in's stdout and stderr.
- [ ] Save every screenshot to `/Volumes/ORICO/.verifyco-build/swarm-<pr-id>/worker-<n>/<slug>.png` and return the paths with the report. A CLI lane saves a capture of its terminal output.
- [ ] Stop the stand-in and the server, run `dropdb verify_<pr-id>_l<n>`, and remove the worktree when the lane ends.

## Compute the three-year view and the Clean Pass in the engine (P1)

**Depends on.** None. Decisions that bite here are 3, 6, 7, and 8.

**Files.**

- [ ] Create `crates/engine/src/years.rs` and `crates/engine/src/clean.rs`.
- [ ] Edit `crates/engine/src/types.rs`, `crates/engine/src/band.rs`, `crates/engine/src/report.rs`, and `crates/engine/src/lib.rs`.
- [ ] Create `fixtures/engine/couple-3y.json`, `fixtures/engine/couple-3y.expected.json`, `fixtures/engine/couple-gap.json`, and `fixtures/engine/couple-gap.expected.json`.
- [ ] Create `crates/engine/tests/years.rs`. Edit `crates/engine/tests/no_inversion.rs` and `crates/engine/tests/report.rs`.
- [ ] Edit `crates/app/src/cli/engine.rs` and `crates/app/src/cli/bench.rs`.

**Build.**

- [ ] Define `YearFigures` in `types.rs`. It holds one 귀속 year, the annual take-home pay, and the annual card and cash total. Money stays `Won(i64)`.
- [ ] Define `Years` as one to three `YearFigures` in increasing year order. `Years::new` refuses zero years, more than three, and a repeated year.
- [ ] Define `VerifiedInput` with `Years`, net assets, sex, birth year, the three multiple-choice answers, and `Arrears`. Net assets stay one current value, because the wealth tier stays on current net assets (decision 8). Appendix F Q1 asks where that value comes from.
- [ ] Define `Arrears` in `clean.rs` with one `Check` each for 국세, 지방세, and 건강보험료. `Check` is `Clear`, `Found`, or `NotChecked`. It holds no amount and no date (decision 7).
- [ ] Write `three_year(a, b)` in `years.rs`. Each partner's yearly take-home and card and cash total become monthly values and pass through `band::coarse` before the two partners are combined, as V1 does for one year.
  - [ ] A partner's missing year counts at the mean of that partner's existing years. `years_used` is the fewest years either partner has. The output never says which partner had fewer (decision 8).
  - [ ] `average_savings` is the savings band of the mean of the combined yearly savings. `weak_year_savings` is the savings band of the lowest year.
  - [ ] `variation` is `Small`, `Medium`, or `Large`. It compares the combined take-home's largest distance from its mean with the mean, at 10% and 25%.
  - [ ] `trend` is `Rising`, `Flat`, or `Falling`. It compares the combined take-home of the first and the last year, at plus or minus 5%.
  - [ ] When `years_used` is 1, `variation` and `trend` are `None`.
- [ ] Put the variation and trend thresholds in `band.rs`. Look for a KOSIS 소득이동통계 table that supports them, and record its table id and read date in a comment and in Appendix C. If none fits, keep 10%, 25%, and 5%, mark them provisional in the comment, and leave Appendix F Q6 open.
- [ ] Write `clean_pass(a, b)` in `clean.rs`. It refuses two `Arrears` whose checked sets differ (decision 6). It returns the checks taken, `all_clear`, and each partner's failed checks. Only `checked` and `all_clear` reach `SharedReport`. A partner's failed checks go to that partner's private result only.
- [ ] Write `verified_report(a, b, table)` in `report.rs`. Its `estimated_monthly_savings` and `estimated_savings_rate` come from the three-year mean, not one year (decision 8), and it adds `three_year` and `clean_pass` to `SharedReport`.
- [ ] Round each partner's net assets to the middle of a band `NARROWEST_NET_ASSET_TIER` wide before `verified_report` sums them. A partner who opens room after room with the same other partner and changes the typed value each time can then place the other only within that band, not to the won. Both new fields use `#[serde(default, skip_serializing_if = ...)]`, so stored phase 0 reports parse and self-typed reports serialize as before.
- [ ] Teach `verify engine` and `verify bench engine` to read the `couple-3y.json` shape as well as the phase 0 shape.

**You see.**

- [ ] `cargo run -q -- engine fixtures/engine/couple-3y.json` prints a `three_year` object with `years_used 3`, two money bands, a `variation` word, and a `trend` word, and a `clean_pass` with three checked lines, all equal to `couple-3y.expected.json`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/engine/tests/years.rs` checks the mean, the missing-year fill, `years_used`, the variation and trend edges to the won, the weak year, and that swapping partners leaves the output unchanged. Run `scripts/check.sh`.
- [ ] `crates/engine/tests/no_inversion.rs` gains the three-year property. For each of 10,000 generated couples with one to three years each, it fixes partner A's input and the report, then varies each of B's yearly take-home and card and cash values one at a time. It fails when the remaining values for any of B's years span less than `NARROWEST_MONEY_BAND`. It runs on both tables.
- [ ] `no_inversion.rs` also fixes B and sweeps A's typed net assets across its whole range, as repeated rooms would, and fails when the B net-asset values that stay consistent with every resulting tier span less than `NARROWEST_NET_ASSET_TIER`.
- [ ] `crates/engine/tests/report.rs` checks that a `SharedReport` serialized to JSON has no key that names a partner or a year, and that `couple-a.json` still gives `couple-a.expected.json` byte for byte.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Run `verify engine fixtures/engine/couple-a.json` at trunk and at the head. Trunk has no three-year input, so also run `couple-3y.json` at the head. Save `p1-l1-regression.txt`. Pass when the two `couple-a` outputs are byte-identical and the `couple-3y` output equals its expected file.
- [ ] Lane 2. Swap partner A and partner B in `couple-3y.json`. Save `p1-l2-swap.txt`. Pass when `SharedReport` is identical.
- [ ] Lane 3. Run `couple-gap.json`, where B has one year. Save `p1-l3-gap.txt`. Pass when `years_used` is 1, `variation` and `trend` are absent, and no field names a partner.
- [ ] Lane 4. Raise B's newest take-home one 10만원 step at a time until `variation` moves from `Small` to `Large`. Save `p1-l4-variation.txt`. Pass when the word changes only where the coarse combined figure crosses the edges in `band.rs`.
- [ ] Lane 5. Set A's 지방세 to `Found` and every other check to `Clear`. Save `p1-l5-clean.txt`. Pass when `clean_pass.all_clear` is false, the shared output names no check and no partner, A's private result names 지방세, and B's names nothing.
- [ ] Lane 6. Set A's 지방세 to `NotChecked` and B's to `Clear`. Save `p1-l6-checks.txt`. Pass when the CLI refuses with a message about the check sets and exits non-zero.
- [ ] Lane 7. Give B four years, then two copies of one year. Save `p1-l7-years.txt`. Pass when both are refused and the message names the field.
- [ ] Lane 8. Run the CLI twice on `couple-3y.json` and `diff` the outputs. Save `p1-l8-deterministic.txt`. Pass when `diff` prints nothing.
- [ ] Lane 9. Read `crates/engine/Cargo.toml`. Save `p1-l9-deps.txt`. Pass when `serde` is the only dependency.
- [ ] Lane 10. Run `cargo nextest run -p engine no_inversion --no-capture`. Save `p1-l10-inversion.txt`. Pass when the property passes on both tables and prints the seed, the number of couples, and the number of three-year cases.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The p95 of `verify bench engine` on `couple-a.json` at trunk and head, and on `couple-3y.json` at the head, which trunk cannot read.
- [ ] Probe. Run `verify bench engine` at trunk, then at the head, three times, interleaved. Then run `verify bench engine --fixture fixtures/engine/couple-3y.json` three times at the head.
- [ ] Baseline. Record trunk's `couple-a` p95 first.
- [ ] Rule. Fail when the head's `couple-a` p95 exceeds trunk's by more than 20%, or the `couple-3y` p95 exceeds 1 ms.

**Review gate.** None. P1 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P1 to the stack and the operator lands it bottom-up.

## Define the data provider and its deterministic fake (P2)

**Depends on.** None. Decisions that bite here are 3, 4, 7, and 8.

**Files.**

- [ ] Create `crates/enclave/Cargo.toml`, `crates/enclave/src/lib.rs`, `crates/enclave/src/secret.rs`, `crates/enclave/src/provider/mod.rs`, `crates/enclave/src/provider/fake.rs`, and `crates/enclave/src/provider/scrape.rs`.
- [ ] Create ten personas under `fixtures/provider/`. They are `steady`, `rising`, `falling`, `one-year`, `two-year`, `national-tax`, `local-tax`, `health-premium`, `cancel`, and `timeout`.
- [ ] Create `crates/enclave/tests/provider_fake.rs`, `crates/enclave/tests/provider_contract.rs`, and `crates/enclave/examples/fake_fetch.rs`.
- [ ] Edit the root `Cargo.toml` to add the crate to the workspace.

**Build.**

- [ ] Define the `Provider` trait in `provider/mod.rs` with two async methods. `start(identity, method)` sends the 간편인증 request to the person's phone and returns a `Pending` handle. `fetch(pending, years)` waits for the approval and returns a `Scrape` for the requested 귀속 years.
- [ ] Wrap `Identity` (name, birth date, phone, carrier) in `Secret<T>` in `secret.rs`. `Secret` zeroes its bytes on drop, prints `Secret(..)` under `Debug`, and implements no `Serialize`.
- [ ] Define `Scrape` in `provider/scrape.rs` with, per year, the 소득금액증명 (총급여 or 소득금액, and 결정세액), the 연말정산 카드·현금영수증 합계, and the 건보 납부내역. It also holds the 국세, 지방세, and 건보료 체납 flags, the birth year, and the sex. Every type in it implements `Zeroize` and `ZeroizeOnDrop`, prints no field under `Debug`, and implements no `Serialize` (decision 3).
- [ ] Define `ProviderError` as `Cancelled`, `TimedOut`, `NotFound`, `Unavailable`, and `Malformed`. Each carries a code and at most a field name, never response text.
- [ ] Write `TaxYears::last_three(today)`. It returns the three most recent 귀속 years whose 소득금액증명 is issued by that date (decision 8). P10 confirms the cutover date with CODEF.
- [ ] Write `to_verified_input(scrape, answers, net_assets)` in `scrape.rs`. Take-home is income minus 결정세액 and 지방소득세 (10% of it), minus the 건보 paid, minus 국민연금 at the statutory employee rate, which is a named constant. A year that lacks a document counts as missing. The scrape is dropped, and so zeroed, before the function returns.
- [ ] Write `FakeProvider` in `fake.rs`. The name `테스트 <persona>` picks the fixture, compiled in with `include_str!` so the enclave never reads a file. An unknown name returns `NotFound`. `fetch` waits for `approve(handle)` or `cancel(handle)` up to a timeout, 120 seconds by default.
- [ ] Each fixture holds three years of 소득금액증명, 연말정산 카드·현금영수증 합계, and 건보 납부내역, plus the 국세, 지방세, and 건보료 체납 flags, for a synthetic person whose name ends in `(가상)`.
- [ ] Put the tests every provider must pass in `provider_contract.rs`, written against the trait. P10 runs the same tests against the CODEF sandbox.
- [ ] Keep `crates/enclave/Cargo.toml` to `engine`, `serde`, `serde_json`, `zeroize`, and `tokio` with the `time` feature.

**You see.**

- [ ] `cargo run -q -p enclave --example fake_fetch -- steady` prints the persona's `VerifiedInput` as JSON with three years and three `Clear` checks.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/enclave/tests/provider_fake.rs` converts every persona and checks its expected years and checks, the cancel and timeout paths, and an unknown persona. Run `scripts/check.sh`.
- [ ] `crates/enclave/tests/provider_contract.rs` runs the contract on `FakeProvider`. `secret.rs` tests that `Debug` hides every field and that `zeroize` leaves the buffer zeroed.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. These lanes run the example and the tests, because P2 has no server yet.

- [ ] Lane 1. Regression lane against trunk. Trunk has no provider. Record that, then run `fake_fetch` for all ten personas at the head and `scripts/check.sh`. Save `p2-l1-personas.txt`. Pass when eight personas print a `VerifiedInput`, `cancel` and `timeout` print their error, and `scripts/check.sh` exits 0.
- [ ] Lane 2. Run `fake_fetch -- rising`. Save `p2-l2-rising.txt`. Pass when the years increase and take-home rises each year.
- [ ] Lane 3. Run `fake_fetch -- one-year`. Save `p2-l3-one-year.txt`. Pass when one year is returned without an error.
- [ ] Lane 4. Run `fake_fetch -- local-tax`. Save `p2-l4-local-tax.txt`. Pass when 지방세 is `Found` and the other two checks are `Clear`.
- [ ] Lane 5. Run `fake_fetch -- cancel`. Save `p2-l5-cancel.txt`. Pass when the error is `Cancelled` and the output holds no name, phone, or amount.
- [ ] Lane 6. Run `fake_fetch -- timeout --timeout 2s`. Save `p2-l6-timeout.txt`. Pass when `TimedOut` arrives within 2.2 seconds.
- [ ] Lane 7. Run `fake_fetch -- nobody`, then `rg -n "std::fs|File::create|OpenOptions" crates/enclave/src`. Save `p2-l7-no-files.txt`. Pass when the fetch returns `NotFound` and the search finds nothing.
- [ ] Lane 8. Run `fake_fetch -- steady --debug`, which prints `Identity` and `Scrape` with `{:?}`. Save `p2-l8-debug.txt`. Pass when only `Secret(..)` and `Scrape(..)` appear.
- [ ] Lane 9. Run `cargo tree -p enclave -e normal`. Save `p2-l9-deps.txt`. Pass when no `sqlx`, `tracing`, `log`, or HTTP client crate appears.
- [ ] Lane 10. Change one amount in a copy of `steady` and run it twice. Save `p2-l10-deterministic.txt`. Pass when the two runs are identical and differ from the original only in that year.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The time of a fake fetch with immediate approval plus `to_verified_input`. Trunk has no provider, so measure the absolute value at the head only.
- [ ] Probe. `cargo run --release -q -p enclave --example fake_fetch -- steady --bench 10000` prints the p95.
- [ ] Baseline. Record first that trunk has no provider.
- [ ] Rule. Fail when p95 exceeds 1 ms.

**Review gate.** None. P2 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P2 to the stack and the operator lands it bottom-up.

## Run the partner session in an enclave stand-in and sign the tokens (P3)

**Depends on.** P1 and P2. Decisions that bite here are 3, 4, 6, and 8.

**Files.**

- [ ] Create `crates/enclave/src/session.rs`, `crates/enclave/src/token.rs`, `crates/enclave/src/keys.rs`, and `crates/enclave/src/combine.rs`.
- [ ] Create `crates/enclave-server/Cargo.toml`, `crates/enclave-server/src/main.rs`, `crates/enclave-server/src/api.rs`, `crates/enclave-server/src/local.rs`, and `crates/enclave-server/src/dev.rs`.
- [ ] Create `crates/app/src/enclave/mod.rs` and `crates/app/src/cli/enclave.rs`. Edit `crates/app/src/config.rs` and `crates/app/src/main.rs`.
- [ ] Create `crates/enclave/tests/session.rs`, `crates/enclave/tests/token.rs`, and `crates/app/tests/enclave_client.rs`.

**Build.**

- [ ] Keep pending sessions in memory only, in `session.rs`. Each has a random 32-byte id, the room id, the partner, the level, and an expiry 10 minutes out. A restart drops them, and the person starts again.
- [ ] Serve this API from `crates/enclave-server/src/api.rs`. Appendix E lists what each call takes and returns.
  - [ ] `POST /v1/sessions` from the app opens a session for a room, a partner, a level, and the room's end time, which becomes the partner token's expiry.
  - [ ] `POST /v1/sessions/{id}/auth` from the person's browser takes the identity and the method, and starts 간편인증. The fetch runs after the approval.
  - [ ] `POST /v1/sessions/{id}/answers` from the browser takes the three answers and the net assets, asked while the fetch runs.
  - [ ] `POST /v1/sessions/{id}/finish` from the browser returns the partner's own private preview, including any failed check. A flagged partner then sends a disclosure choice to the same session.
  - [ ] `POST /v1/sessions/{id}/token` returns the partner token, with the disclosure choice sealed in its body, then zeroes and removes the session.
  - [ ] `POST /v1/combine` from the app takes both partner tokens and each partner's disclosure choice, and returns the report token or a hold, with both private results.
  - [ ] `POST /v1/refresh` from the app takes an expired report token and returns the same report with a new 24-hour expiry.
  - [ ] `GET /v1/attestation` returns the attestation document that carries the signing public key.
- [ ] Define `PartnerToken` in `token.rs`. Its header (version, room id, partner, level, checks, issue time, expiry at the room's 7-day end) is readable. Its body is sealed with AES-256-GCM under the enclave's sealing key, with the header as associated data. An Ed25519 signature covers both. The body holds the coarse `VerifiedInput` (monthly flow band midpoints per year, the answers, net assets, birth year, sex, and the three checks) and nothing the scraper returned as is (decision 3).
- [ ] Define `ReportToken` in `token.rs`. It holds the version, the room id, the level, `Open(SharedReport)` or `Held`, the issue time, and an expiry 24 hours later, signed with Ed25519. It holds no per-partner field. The brief's Flow calls each partner's result a 24-hour token. The plan splits it in two, because the other partner may join days later. The partner token lives until the room ends, sealed, and the 24-hour token is the report token. Encode both tokens as base64url JSON, not JWT, so no algorithm field can be swapped.
- [ ] Write `EnclaveKeys` in `keys.rs` with a signing key and a sealing key, both `Zeroizing`. The stand-in makes them at start with `--keys ephemeral`, or reads a dev key file with `--keys file:<path>` so a lane can restart it. P11 replaces both with KMS release.
- [ ] Write `combine` in `combine.rs`. It opens both tokens and checks the room id, that the partners differ, and that level and checks match (decision 6). It then runs `engine::verified_report` and both private results. It returns `Held` while a flagged partner has not disclosed, reading each partner's choice from their token body and from the disclosures the app passes for a held room.
- [ ] Give the enclave server no logging. It has no `tracing` dependency, its panic hook prints `enclave panic` only, its release profile sets `panic = "abort"`, and every error it returns is a fixed code.
- [ ] Serve `/dev/approve/<handle>` from `dev.rs` only when `--provider fake` is set. Add `--report-ttl <duration>` to the stand-in, 24 hours by default, for lanes that test expiry.
- [ ] Define the `EnclaveClient` trait in `crates/app/src/enclave/mod.rs` with `create_session`, `combine`, `refresh`, and `verifying_key`, and implement it as `HttpEnclave`. At start the app fetches `/v1/attestation` and pins the signing key. `ENCLAVE_ATTESTATION=local` accepts the stand-in's self-signed document, and `verify serve` refuses that value when `VERIFY_ENV=production`.
- [ ] Add `verify enclave demo --persona <a> --persona <b>`, which drives the API as two browsers would and approves on the fake page, and `verify enclave verify-token <file>`.

**You see.**

- [ ] With the stand-in running, `verify enclave demo --persona steady --persona rising` prints two partner token headers with `years_used 3` and a report token that `verify enclave verify-token` accepts.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/enclave/tests/session.rs` checks session expiry, an unknown session, and a second `finish`. Run `scripts/check.sh`.
- [ ] `crates/enclave/tests/token.rs` checks that a changed header byte, a changed body byte, and a body moved to another room's header all fail. `crates/app/tests/enclave_client.rs` checks that local attestation is refused in production.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Trunk has no enclave. Record that, run `scripts/check.sh` at trunk and head, then run `verify enclave demo --persona steady --persona rising` at the head. Save `p3-l1-demo.txt`. Pass when both checks pass and the report token verifies and names the demo's room id.
- [ ] Lane 2. Change one byte of the room id in a partner token header and call `combine`. Save `p3-l2-tamper.txt`. Pass when `combine` refuses with a code and no figure.
- [ ] Lane 3. Combine partner A's token from room X with partner B's token from room Y. Save `p3-l3-rooms.txt`. Pass when it is refused.
- [ ] Lane 4. Combine two tokens that both say partner `a`. Save `p3-l4-same-partner.txt`. Pass when it is refused.
- [ ] Lane 5. Mint one token with all three checks and one with 지방세 `NotChecked`, then combine. Save `p3-l5-level.txt`. Pass when it is refused as a level mismatch (decision 6).
- [ ] Lane 6. Restart the stand-in with `--keys ephemeral` between A's `finish` and the `combine`, then repeat with `--keys file:<path>`. Save `p3-l6-restart.txt`. Pass when the first refuses with `unknown_key` and the second succeeds.
- [ ] Lane 7. Capture the stand-in's stdout and stderr across a full demo and search them for the persona names, phones, and every fixture amount. Save `p3-l7-no-log.txt`. Pass when nothing is found and the output holds only the start line.
- [ ] Lane 8. Call `answers` and `token` again on a session whose token was issued. Save `p3-l8-finished.txt`. Pass when both return 404.
- [ ] Lane 9. Start `verify serve` with `ENCLAVE_ATTESTATION=local` and `VERIFY_ENV=production`. Save `p3-l9-prod.txt`. Pass when it exits non-zero and names `ENCLAVE_ATTESTATION`.
- [ ] Lane 10. Decode a report token from lane 1. Save `p3-l10-report-token.txt`. Pass when it holds no net assets, no yearly figure, no birth year, no failed check name, and no partner letter.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The latency of `finish` with immediate fake approval, and of `combine`, over HTTP on localhost. Trunk has no enclave, so measure the absolute value at the head only, plus the whole demo as the end state a couple waits for.
- [ ] Probe. `verify enclave bench --sessions 1000` prints the p95 of `finish`, of `combine`, and of the whole demo.
- [ ] Baseline. Record first that trunk has no enclave.
- [ ] Rule. Fail when `finish` p95 exceeds 20 ms, `combine` p95 exceeds 10 ms, or the whole demo p95 exceeds 100 ms.

**Review gate.** None. P3 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P3 to the stack and the operator lands it bottom-up.

## Open verified rooms from tokens and hold a flagged partner's room (P4)

**Depends on.** P3. Decisions that bite here are 3, 6, and 7.

**Files.**

- [ ] Edit `crates/app/src/rooms/state.rs`, `crates/app/src/rooms/repo.rs`, `crates/app/src/rooms/compute.rs`, and `crates/app/src/rooms/mod.rs`.
- [ ] Create `migrations/0003_verified_rooms.sql`.
- [ ] Edit `crates/app/src/http/room.rs` for the submit, disclose, and report API only, and `crates/app/src/cli/room.rs`.
- [ ] Create `crates/app/tests/verified_rooms.rs`. Edit `crates/app/tests/rooms_repo.rs` and `crates/app/tests/room_http.rs`.

**Build.**

- [ ] Add `BaseLevel::Verified` (`VERIFIED`) and give `VerificationLevel` the set of Clean Pass checks, fixed at creation from `VERIFIED_CHECKS`. A self-typed level has no checks. `transition` keeps rejecting any submit whose level differs, now including the checks (decision 6).
- [ ] In a verified room, only partner A may submit first, and the invite link appears only after A's submit (decision 6 and the Flow). A submit by B before A is `NotAllowed`. Self-typed rooms keep phase 0's order.
- [ ] Replace `Room.sealed_by` with the set of partners whose token is sealed, and key `sealed_inputs` on `(room_id, partner)`, so a held room can keep both tokens.
- [ ] Add `RoomStatus::Held` and the events `HoldRequired`, `Disclosed { by }`, `Reverified { by }`, and `ReportRefreshed`. The transitions for a verified room follow.
  - [ ] `WaitingForPartner` and `SecondSubmitted` seal the second token and combine. An open outcome moves to `Opened` and deletes both sealed tokens. A held outcome records `HoldRequired`, moves to `Held`, and keeps both sealed tokens.
  - [ ] `Held` and `Disclosed` by a flagged partner record the choice. The disclose body carries the room key, because the tokens are sealed under it. When every flagged partner has disclosed, the room combines again and moves to `Opened`.
  - [ ] `Held` and `Reverified` by a flagged partner replace that partner's sealed token and combine again, with the room key in the body. The room opens when the new result is clear.
  - [ ] `Held` and `TtlExpired` move to `Expired` and delete both sealed tokens and the stored notices. The 7 days count from creation, as in phase 0.
  - [ ] A disclose or a re-verify by a partner who is not flagged is `NotAllowed`.
- [ ] Accept a verified submit as the room key plus a `PartnerToken`. The app checks the signature with the pinned key, that the header names this room, this participant's letter, and this room's level and checks, and that it has not expired. It then seals the token bytes with the room key through `seal.rs`, as phase 0 seals an input. A self-typed body to a verified room, or a token to a self-typed room, is `LevelMismatch`.
- [ ] Replace the input in `compute.rs` with `Submission::SelfTyped(PartnerInput)` or `Submission::Verified(PartnerToken)`. Make `Compute::compute` async and return `Outcome::Open(Computed)` or `Outcome::Held { flagged }`. `EngineCompute` keeps the phase 0 path and always opens. `EnclaveCompute` calls `EnclaveClient::combine`.
- [ ] Run the combine under the room's row lock, as phase 0 runs its compute, with a 5-second timeout. Two concurrent second submits still combine once. A timeout rolls the transaction back and the partner submits again.
- [ ] In `0003_verified_rooms.sql`, add `VERIFIED`, `HELD`, and the new events to the checks, add `rooms.checks`, `rooms.report_token`, and `participants.sealed_private`, and rekey `sealed_inputs`. Replace the check `(status = 'OPENED') = (shared_report IS NOT NULL)` with one that allows a stored report only in `OPENED`, so a held room stores none and the retention sweep can clear an opened room's report.
- [ ] Store a verified room's report only as the signed report token, with no plaintext `shared_report` beside it.
- [ ] Seal each verified partner's private result, and a flagged partner's failed check names, with the room key into `participants.sealed_private`. The app opens it only in a request that carries the key, as it opens a sealed input. The check names hold no amount and no date (decision 7).
- [ ] Serve `GET /api/r/{token}/report` only after the stored report token's signature verifies. An expired token returns 410, and `POST /api/r/{token}/report/refresh` asks the enclave for a new one and records `ReportRefreshed`. A room gets at most 10 refreshes a day, and none after the retention sweep. A token that fails its signature is never served and logs `report token invalid room=<id>`.
- [ ] Delete `shared_report`, `report_token`, and the private results `RESULT_RETENTION_DAYS` after a room opens, 7 by default, which leaves room for the 24-hour reopen metric. The brief drops `soksem`'s 30-day retention, so the default stays short. Run this in the sweep `verify serve` already runs every five minutes. Appendix F Q4 asks the operator to confirm the number.
- [ ] Leave self-typed rooms working as before. The migration keeps every existing row valid.

**You see.**

- [ ] `verify room create --level VERIFIED`, then `verify room submit-token` for partner `a` and `b` with tokens from `verify enclave demo --persona steady --persona rising --tokens-only`, prints `WAITING_FOR_PARTNER -> OPENED`, and `psql` shows no row in `sealed_inputs` for that room. With `local-tax` for partner `b` it prints `WAITING_FOR_PARTNER -> HELD`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/src/rooms/state.rs` tests every allowed transition of both levels and rejects every other one, including a disclose by the partner who was not flagged. Run `scripts/check.sh`.
- [ ] `crates/app/tests/verified_rooms.rs` checks on real Postgres that B cannot submit before A in a verified room, that opening deletes both sealed tokens, that a hold keeps them, that expiry deletes them, that a token for another room is refused without changing the room, and that two concurrent second submits combine once.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Tokens come from `verify enclave demo --tokens-only` against the lane's stand-in, and submits go through the HTTP API with `curl`.

- [ ] Lane 1. Regression lane against trunk. Run a self-typed room through create, submit `a`, and submit `b` at trunk and at the head, then a verified room at the head. Save `p4-l1-regression.txt`. Pass when both self-typed rooms reach `OPENED` with identical report JSON and the verified room reaches `OPENED`.
- [ ] Lane 2. After partner A submits a verified token, run `pg_dump` and search it for the persona's yearly amounts, its name, and the token body in base64. Save `p4-l2-dump.txt`. Pass when none is found.
- [ ] Lane 3. Submit partner B's token minted for another room. Save `p4-l3-other-room.txt`. Pass when it is refused and the room is unchanged.
- [ ] Lane 4. Submit a self-typed body to a verified room and a token to a self-typed room. Save `p4-l4-level.txt`. Pass when both return `LevelMismatch` and neither room changes (decision 6).
- [ ] Lane 5. Use persona `local-tax` for B. Save `p4-l5-held.txt`. Pass when the room is `HELD`, both sealed tokens remain, no report is stored, A's report API answers hold with no check name, B's private API with the room key names 지방세, and `participants` holds no readable check name.
- [ ] Lane 6. In lane 5's room, post a disclose as A, then as B. Save `p4-l6-disclose.txt`. Pass when A's is refused, B's opens the room, the report carries the 지방세 line, and no sealed token remains.
- [ ] Lane 7. In a fresh held room, re-verify B with persona `steady`. Save `p4-l7-reverify.txt`. Pass when the room opens with every check clear.
- [ ] Lane 8. Move a held room's `created_at` back 7 days with `psql` and run `verify room expire`. Save `p4-l8-expire.txt`. Pass when the room is `EXPIRED` and its sealed tokens and `flagged_checks` are gone.
- [ ] Lane 9. Restart the stand-in with `--report-ttl 5s`, open a room, wait 6 seconds, and call the report API, then the refresh API. Save `p4-l9-refresh.txt`. Pass when the first returns 410, the refresh returns a valid token, and `room_events` holds one `REPORT_REFRESHED` row.
- [ ] Lane 10. Change one byte of `rooms.report_token` with `psql` and call the report API. Save `p4-l10-bad-token.txt`. Pass when the report is not served and the log line names the room and no figure.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The time of the second submit. Self-typed at trunk and head, and verified at the head, which trunk lacks, including the call to the stand-in.
- [ ] Probe. Run `verify bench room` at trunk and head, interleaved, three times each. Then run `verify bench room --level VERIFIED` three times at the head.
- [ ] Baseline. Record trunk's self-typed p95 first.
- [ ] Rule. Fail when the head's self-typed p95 exceeds trunk's by more than 20% or exceeds 30 ms, or the verified p95 exceeds 60 ms.

**Review gate.** None. P4 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P4 to the stack and the operator lands it bottom-up.

## Take payment for verified rooms and refund them on expiry (P5)

**Depends on.** P4. Decisions that bite here are 3 and 6. One payment by the creator covers both partners at the same level.

**Files.**

- [ ] Create `crates/app/src/payments/mod.rs`, `gateway.rs`, `fake.rs`, and `refund.rs` in that directory. Copy `gateway.rs` and `fake.rs` from `/Volumes/ORICO/soksem/crates/app/src/payments/`.
- [ ] Create `migrations/0004_payments.sql`, `crates/app/src/http/pay.rs`, `crates/app/templates/checkout.html`, and `crates/app/src/cli/refunds.rs`.
- [ ] Edit `crates/app/src/rooms/state.rs`, `crates/app/src/http/mod.rs`, `crates/app/src/main.rs`, and `crates/app/src/config.rs`.
- [ ] Create `crates/app/tests/payments.rs`.

**Build.**

- [ ] Copy the `PaymentGateway` trait with `confirm`, `cancel` under an idempotency key, and `widget`. Copy `soksem`'s `confirm.rs` too, so a confirm checks the amount, refuses an already-paid room, and refuses a mismatched payment key. Copy `FakeGateway` with its fault switch kept in the database, so a lane can make a cancel fail.
- [ ] Add `RoomStatus::PendingPayment`. A verified room starts there, and `PaymentConfirmed` moves it to `Created`. A verified room's 7 days count from the payment, not from creation. A self-typed room never touches payments.
- [ ] Allow one `CONFIRMED` payment per room with a partial unique index. A second confirm for the same room, or a confirm that arrives after the room expired, is refunded at once.
- [ ] Before leaving for checkout, `room.js` copies the room key into `sessionStorage` of the same tab and restores it on return, because a payment redirect drops the fragment. The price is `VERIFIED_PRICE_WON` (Appendix F Q2).
- [ ] Create `payments` with the room id, the provider, the provider's payment key (unique), the amount, the status (`CONFIRMED`, `REFUND_DUE`, `REFUNDED`, `REFUND_FAILED`), the attempt count, the last error code, and times. It has no payer name, email, phone, or card field. Create `payment_webhooks` with the provider's event id (unique) and the received and processed times.
- [ ] Serve `POST /api/pay/webhook`. It checks the signature where the provider signs (the fake does, and P12 records what Toss does), inserts the event id with `ON CONFLICT DO NOTHING`, fetches the payment from the gateway instead of trusting the body, and applies the change in the same transaction. A replay returns 200 and changes nothing.
- [ ] Set `REFUND_DUE` in the same transaction as `TtlExpired` on a paid room, whether it waited for a partner or was held (Appendix F Q3). The five-minute sweep calls `cancel` with the key `refund-<payment id>` under a row lock, retries five times with backoff, then sets `REFUND_FAILED` and logs `refund failed payment=<id> code=<code>`.
- [ ] Add `verify refunds [--failed]`, which lists payments with their status, attempts, and last error code, and `verify refunds retry <payment id>`. That is the operator's view of failed refunds. Phase 1 adds no web admin.
- [ ] Serve the checkout page. It shows the price and says "7일 안에 두 분이 모두 마치지 않으면 자동으로 환불돼요".

**You see.**

- [ ] `verify room create --level VERIFIED` prints a checkout URL. In the browser, the fake checkout's **결제** button leads to the invite page, and `verify refunds` prints the payment as `CONFIRMED`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/payments.rs` checks a webhook replay, a repeated cancel under one key, the fault path to `REFUND_FAILED`, and that expiry sets `REFUND_DUE` in the expiry transaction. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Run the self-typed browser flow at trunk and at the head, then pay for a verified room at the head. Save `p5-l1-regression.png`. Pass when both self-typed flows open with no row in `payments`, and the paid room reaches `CREATED` with its invite page.
- [ ] Lane 2. Send the same signed webhook five times. Save `p5-l2-replay.txt`. Pass when `payment_webhooks` holds one row and the payment changed once.
- [ ] Lane 3. Send a webhook with a wrong signature. Save `p5-l3-signature.txt`. Pass when it returns 401 and nothing changes.
- [ ] Lane 4. Pay, let A verify, move `created_at` back 7 days, and wait for one sweep. Save `p5-l4-refund.txt`. Pass when the payment goes `REFUND_DUE` then `REFUNDED` and the fake gateway logged one cancel.
- [ ] Lane 5. Turn on the cancel fault and expire a paid room. Save `p5-l5-failed.txt`. Pass when the payment reaches `REFUND_FAILED` after five attempts, `verify refunds --failed` lists it with its code, and `verify refunds retry` refunds it after the fault is off.
- [ ] Lane 6. Run two sweeps at once on one `REFUND_DUE` payment. Save `p5-l6-concurrent.txt`. Pass when the fake gateway logged one cancel.
- [ ] Lane 7. Close the checkout tab before paying, then send a confirm for that room after moving its creation back 7 days and running the sweep. Save `p5-l7-late.txt`. Pass when the unpaid room expires with no refund row, and the late confirm is refunded at once.
- [ ] Lane 8. Confirm two payments for one room. Save `p5-l8-double.txt`. Pass when one is `CONFIRMED` and the other is refunded.
- [ ] Lane 9. Run `\d payments` and read the paid row. Save `p5-l9-columns.txt`. Pass when no column holds a name, email, phone, or card.
- [ ] Lane 10. Screenshot the checkout page at 375 px. Save `p5-l10-mobile.png`. Pass when the price and the refund line are visible without horizontal scroll.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The webhook p95, and the sweep time for 1,000 due refunds with the fake gateway. Trunk has no payments, so measure absolute values at the head and record trunk's expiry sweep time for 1,000 rooms as the shared part.
- [ ] Probe. `verify bench pay --webhooks 1000` prints the p95. `verify room seed 1000 --paid --overdue` followed by `time verify room expire` runs at trunk without `--paid` and at the head with it, three times each.
- [ ] Baseline. Record trunk's sweep time first.
- [ ] Rule. Fail when the webhook p95 exceeds 50 ms or the head's sweep with refunds exceeds 10 seconds.

**Review gate.** The operator reviews before merge, because the checkout page is new.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p5-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p5-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P5 to the stack and the operator lands it bottom-up.

## Build the verified sign-up pages (P6)

**Depends on.** P5. Decisions that bite here are 3, 4, 6, 7, and 8.

**Files.**

- [ ] Create `crates/app/templates/level.html`, `crates/app/templates/consent.html`, `crates/app/templates/return.html`, and `migrations/0005_auth_events.sql`. Edit `start.html`, `invite.html`, `join.html`, and `private.html` in that directory.
- [ ] Edit `crates/app/static/room.js`, `crates/app/static/room.css`, and `crates/app/src/http/room.rs`.
- [ ] Create `crates/enclave-server/templates/questions.html`, `identity.html`, and `approve.html` in that directory, plus `crates/enclave-server/static/auth.js` and `auth.css`. Edit `crates/enclave-server/src/api.rs`.
- [ ] Add a `Level.dc.html` board to `/Volumes/ORICO/.verifyco-build/canvas/project/` before building the level page, because the canvas has none yet.

**Build.**

- [ ] Show the level chooser (the new Level board) on `/`. It offers 무료 계산 (직접 입력, 예상치) and 간편인증 리포트 (최근 3년 자료와 클린 체크, with the price). It says the invited partner must complete the same level (decision 6).
- [ ] Show the consent sheet (Consent board) to each partner before 간편인증. Change the board's copy to match the decisions.
  - [ ] The items read 소득금액증명 (최근 3년), 연말정산 카드·현금영수증 합계 (최근 3년), 건강보험료 납부내역 (최근 3년), and 국세·지방세·건강보험료 체납 여부. The board's 연체 item goes (decision 7). Each item is shown once and only the checks in `VERIFIED_CHECKS` appear.
  - [ ] The sheet says the originals are deleted when the calculation ends and stored nowhere (decision 3), and that the other partner sees only the combined result.
  - [ ] It says "AI 비서는 인증을 대신할 수 없어요. 직접 눌러 주세요" (decision 4).
  - [ ] It says how many approvals the person makes, from `APPROVALS_PER_PERSON`, 2 by default for 홈택스 and 건강보험공단. P10 changes the default if G1 says one approval covers both.
  - [ ] It shows one required checkbox per consent item. P14 replaces the text with the lawyer's after G3.
- [ ] Hand off after consent. The app calls `create_session` and redirects to `<ENCLAVE_ORIGIN>/s/<session id>`. Before leaving, `room.js` copies the room key into `sessionStorage` of the same tab, because the fragment does not survive the round trip.
- [ ] Serve the identity form, the approval wait, and then the questions (Questions board) from the enclave origin, so the app never sees identity, answers, or net assets. The questions come after the approval while the fetch runs, as the brief's Flow orders them, so the board's line "카드와 현금영수증 지출은 이미 불러왔어요" stays true.
  - [ ] The questions use the engine's ranges for the three answers. Where the board's ranges differ, the engine's win, because `no_inversion` is proven on them.
  - [ ] The page asks for current net assets, labelled 직접 입력 (Appendix F Q1).
  - [ ] The identity form takes name, birth date, phone, carrier, and 카카오 or PASS.
  - [ ] The approval page says "휴대폰에서 인증을 승인해 주세요" and that 홈택스 and 건강보험공단 ask separately.
  - [ ] The pages load no third-party script, and their CSP allows only the enclave origin.
- [ ] Return to `<app>/r/<participant token>/return#t=<partner token>`. `room.js` reads the token from the fragment and the room key from `sessionStorage`, posts both to the submit API, and clears both. A failure returns to `/r/<participant token>/return?e=<code>` with a retry button. A partner gets three sessions per room, which caps the CODEF cost.
- [ ] Add a nullable `partner` column and a nullable `reason` code to `room_events` in `0005_auth_events.sql`, with the events `AUTH_STARTED` and `AUTH_FAILED` (reason `cancelled`, `timeout`, `provider_error`, or `session_expired`). Record `AUTH_STARTED` when the app opens a session, and read it for the three-session cap. Record `AUTH_FAILED` when the return carries an error code.
- [ ] Name the level on the invite and on the invited partner's landing before any input. The landing says "재훈님이 간편인증 리포트로 방을 만들었어요. 하얀님도 같은 간편인증을 마쳐야 리포트가 열려요" (decision 6).
- [ ] Show the partner's own percentile and own Clean Pass lines on the enclave's preview page before the token is issued, and on the private page after return. P7 builds the notice and hold pages.
- [ ] Show partner A the invite page only after A's verified submit (P4).

**You see.**

- [ ] In two browser pages, partner A pays, consents, answers, approves on the fake page as `테스트 steady`, and sends the invite. Partner B opens it, sees the level first, and completes it as `테스트 rising`. Both pages then show the shared report.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/room_http.rs` checks each new route's status, that the consent sheet names 국세·지방세·건강보험료 체납 and not 연체 or 카드론, and that the submit API refuses unknown fields, so identity cannot be posted to the app. Run `scripts/check.sh`.
- [ ] `crates/enclave-server` template tests check that no page references another origin.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Run the self-typed two-page flow at trunk and at the head, then the verified flow at the head. Save `p6-l1-regression.png`. Pass when both self-typed flows show the same tier and the verified flow opens the report.
- [ ] Lane 2. Screenshot the consent sheet. Save `p6-l2-consent.png`. Pass when it lists the four items with 최근 3년, the deletion line, the AI line, and the two approvals, and shows no 연체, 카드론, or 현금서비스.
- [ ] Lane 3. Screenshot the level chooser at 375 px. Save `p6-l3-level.png`. Pass when both options, the price, and the same-level line fit without horizontal scroll.
- [ ] Lane 4. Open the invite of a verified room as partner B. Save `p6-l4-landing.png`. Pass when the level is named before any input (decision 6).
- [ ] Lane 5. Turn on `log_statement = all` in the lane database and capture the app log during a verified flow, then search both for the persona's name, phone, birth date, answers, and net assets. Save `p6-l5-app-sees-nothing.txt`. Pass when none is found.
- [ ] Lane 6. Tap **취소** on the fake approval page three times. Save `p6-l6-cancel.png`. Pass when the first two returns offer a retry, the third says the limit is reached, and the room is unchanged.
- [ ] Lane 7. Open the return URL with a token fragment from another room. Save `p6-l7-other-room.png`. Pass when the page says the result belongs to another room and nothing is stored.
- [ ] Lane 8. Open the return URL in a fresh tab, so `sessionStorage` is empty. Save `p6-l8-no-key.png`. Pass when the page asks the partner to reopen their invite link and nothing is stored.
- [ ] Lane 9. Search every template on both origins for 검증, 자산 확인, 탈락, 연체, and 카드론. Save `p6-l9-words.txt`. Pass when none appears.
- [ ] Lane 10. Run the verified flow at 375 px through the enclave pages. Save `p6-l10-mobile.png`. Pass when every page fits without horizontal scroll.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. Time from tapping **승인** on the fake page to the return page showing the next step, which trunk lacks, and the start page's time to first byte at trunk and head.
- [ ] Probe. Run the verified flow 20 times through ego-browser and read `performance.now()` around the approval. Fetch `/` 50 times at trunk and head, interleaved.
- [ ] Baseline. Record trunk's start page p95 first.
- [ ] Rule. Fail when the approval-to-next-step p95 exceeds 1.5 seconds on localhost, or the start page p95 exceeds trunk's by more than 20%.

**Review gate.** The operator reviews before merge, because the level chooser, consent sheet, questions, and hand-off pages are new.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p6-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p6-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P6 to the stack and the operator lands it bottom-up.

## Show the Clean Pass hold, the notice, and the three-year card (P7)

**Depends on.** P6. Decisions that bite here are 6, 7, and 8.

**Files.**

- [ ] Create `crates/app/templates/notice.html`, `crates/app/templates/hold.html`, and `crates/enclave-server/templates/notice.html`.
- [ ] Edit `report.html`, `private.html`, and `waiting.html` in `crates/app/templates/`, plus `crates/app/static/room.css`, `crates/app/static/room.js`, and `crates/app/src/http/room.rs`.

**Build.**

- [ ] Show the notice (Notice board) to a flagged partner on the enclave's preview, before the token is issued and before the other partner joins. The choice made there is sealed in the token (P3). The app shows the same notice again from `sealed_private` while the room is held. It names each failed check, such as 지방세 체납, and never an amount or a date. The board's 연체 example is replaced (decision 7). It says the other partner sees only 대기 중.
- [ ] Offer two choices on the notice. **직접 이야기한 뒤 다시 진행하기** keeps the hold and offers a new 간편인증 after the arrears are paid. **지금 상태 그대로 공개하고 진행하기** records `Disclosed`.
- [ ] Show the hold (Hold board) to the other partner. It names no side and no item.
- [ ] Change the report's Clean Pass card (Report board). It reads "국세·지방세·건강보험료 체납 없음", naming only the checks taken, and never claims more. The board's 카드론 and 연체 lines go (decision 7). After a disclosure the card names the disclosed check and says 본인이 공개했어요.
- [ ] Add the three-year card. It shows the average savings band, the weak-year band, the variation word, and the trend word with three bars whose shape is fixed by the trend word, so the bars carry no data. It says "N년 자료로 계산했어요" when `years_used` is below 3 and never names a partner (decision 8).
- [ ] Label the tier line 자산은 직접 입력한 금액 기준 (Appendix F Q1).
- [ ] Show **다시 열기** on a report whose token has expired. It calls the refresh API.
- [ ] Leave out the board's sections that are not in scope, 신혼집 예산권, 5년 뒤 추가 자산, 생활비 절감, AI 비서에게 결과 보내기 (phase 2), and 결과 카드 저장.

**You see.**

- [ ] With `테스트 steady` for A and `테스트 local-tax` for B, B sees the notice naming 지방세 체납 and A sees the neutral hold. After B taps **공개하고 진행하기**, both see the report with the three-year card and the disclosed line.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/room_http.rs` checks that the hold page holds no check name, that the report HTML holds no per-year amount and no bar height from data, and that a self-typed report has no three-year card. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Open a self-typed report at trunk and at the head, then a verified all-clear report at the head. Save `p7-l1-regression.png`. Pass when the self-typed reports hold the same text and the verified report shows the Clean Pass card and the three-year card.
- [ ] Lane 2. Read the page source and network log of A's hold page. Save `p7-l2-hold-source.txt`. Pass when no check name, partner letter, or amount appears.
- [ ] Lane 3. Screenshot B's notice. Save `p7-l3-notice.png`. Pass when it names 지방세 체납 only, shows no amount or date, and offers both choices.
- [ ] Lane 4. B taps **직접 이야기한 뒤 다시 진행하기**, then verifies again as `테스트 steady`. Save `p7-l4-reverify.png`. Pass when A sees the hold until the new result, then both see an all-clear report.
- [ ] Lane 5. B taps **공개하고 진행하기**. Save `p7-l5-disclose.png`. Pass when both pages show the report with the 지방세 line and A's page updates without a reload.
- [ ] Lane 6. Use `테스트 one-year` for B. Save `p7-l6-one-year.png`. Pass when the card says 1년 자료, shows no variation or trend word, and names no partner.
- [ ] Lane 7. Use `테스트 rising` for both. Save `p7-l7-trend.png`. Pass when the trend reads 늘고 있어요 and the bars have no number, no title, and no label holding an amount.
- [ ] Lane 8. Read the report's page source and network log. Save `p7-l8-report-source.txt`. Pass when no per-year figure, no single-person percentile, and no net assets appear.
- [ ] Lane 9. Use `테스트 national-tax` for A and `테스트 health-premium` for B. Save `p7-l9-both-flagged.png`. Pass when each sees only their own notice, and the room holds until both disclose.
- [ ] Lane 10. Screenshot the notice, the hold, and the report at 375 px. Save `p7-l10-mobile.png`. Pass when nothing scrolls sideways and the tier stays above the fold.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. Time from B's return to the report or hold being visible on both pages, and the self-typed report render at trunk and head.
- [ ] Probe. Run the two-page verified flow 20 times through ego-browser with `performance.now()` around B's return. Load a self-typed report 50 times at trunk and head, interleaved.
- [ ] Baseline. Record trunk's self-typed report p95 first.
- [ ] Rule. Fail when the verified p95 exceeds 1 second on localhost or the self-typed p95 exceeds trunk's by more than 20%.

**Review gate.** The operator reviews before merge, because the notice, the hold, and the report change.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p7-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p7-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P7 to the stack and the operator lands it bottom-up.

## Count upgrades, 간편인증 completion, and report reopens (P8)

**Depends on.** P7. Decision 3 bites here, because the counts must not need anything about a person.

**Files.**

- [ ] Edit `crates/app/src/cli/stats.rs` and `crates/app/src/cli/seed.rs`. P8 adds no migration. It reads the events P4, P5, and P6 record.
- [ ] Edit `crates/app/tests/stats.rs`.

**Build.**

- [ ] Read `AUTH_STARTED` and `AUTH_FAILED` from P6, `PAYMENT_CONFIRMED` and `REFUNDED`, which P5 records in `room_events` from its migration, and `REPORT_REFRESHED`, `HOLD_REQUIRED`, and `DISCLOSED` from P4. No event holds an amount or a check name.
- [ ] Extend `verify stats` with the brief's three metrics. It reads only `rooms.base_level`, `rooms.created_at`, `room_events`, `payments.status`, and `interest`.
  - [ ] Free-to-verified upgrade rate is paid verified rooms over free rooms created in the window, as the brief defines it. The V5 interest count prints beside it.
  - [ ] 간편인증 completion after consent is the (room, partner) pairs with a verified submit over the pairs with an `AUTH_STARTED`. A retry does not add a pair. Failure reasons print as counts.
  - [ ] Report reopen after 24 hours is opened verified rooms with a `REPORT_REFRESHED` at least 24 hours after `OPENED`, over opened verified rooms.
  - [ ] The hold rate and the disclose rate print as counts of rooms.
  - [ ] The invite accept rate prints per level, free and verified.
- [ ] Add `verify room seed --verified` for the lanes and the perf probe.

**You see.**

- [ ] After three free rooms and two paid verified rooms, `verify stats` prints `upgrade_rate 0.67`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/stats.rs` checks each new count and rate on seeded events, including retries and refreshes on either side of 24 hours. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes seed rooms with `verify room seed` or drive the browser flow, and read `verify stats`.

- [ ] Lane 1. Regression lane against trunk. Seed the same self-typed rooms at trunk and head and run `verify stats`. Save `p8-l1-regression.txt`. Pass when every line trunk prints is identical at the head and the head adds the new lines.
- [ ] Lane 2. Create three free rooms and pay for two verified rooms through the browser. Save `p8-l2-upgrade.txt`. Pass when `upgrade_rate` prints 0.67.
- [ ] Lane 3. Cancel the approval twice, then complete it, as one partner. Save `p8-l3-retries.txt`. Pass when completion prints 1 of 1 and `cancelled 2`.
- [ ] Lane 4. Seed refreshes at 23 hours and at 25 hours after opening in two rooms. Save `p8-l4-reopen.txt`. Pass when only the second room counts.
- [ ] Lane 5. Run `verify stats` on an empty database. Save `p8-l5-empty.txt`. Pass when it prints zeros and no division error.
- [ ] Lane 6. Read the `stats` source. Save `p8-l6-source.txt`. Pass when it queries only the tables and columns named in **Build.**
- [ ] Lane 7. Run `\d room_events`. Save `p8-l7-columns.txt`. Pass when no column holds an amount, a check name, an address, or a cookie.
- [ ] Lane 8. Fail one session by timeout and one by provider error with the fake provider. Save `p8-l8-reasons.txt`. Pass when both reasons print with count 1.
- [ ] Lane 9. Run one held room to a disclosure and one to expiry. Save `p8-l9-hold.txt`. Pass when the hold count is 2 and the disclose count is 1.
- [ ] Lane 10. Run `verify stats --since` with a future date. Save `p8-l10-future.txt`. Pass when it prints zeros.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The run time of `verify stats` on 100,000 seeded rooms at trunk and head.
- [ ] Probe. Seed with `verify room seed 100000` at trunk and `verify room seed 100000 --verified` at the head, then run `time verify stats` three times each, interleaved.
- [ ] Baseline. Record trunk's median first.
- [ ] Rule. Fail when the head's median exceeds 2 seconds or twice trunk's.

**Review gate.** None. P8 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P8 to the stack and the operator lands it bottom-up.

## Harden the app for the open internet (P9)

**Depends on.** P8. This PR closes the phase 0 open items on the proxy header and on rate limits.

**Files.**

- [ ] Create `crates/app/src/http/limit.rs`, `crates/app/templates/limited.html`, and `crates/app/tests/limit.rs`.
- [ ] Edit `crates/app/src/http/funnel.rs`, `crates/app/src/http/mod.rs`, `crates/app/src/http/room.rs`, `crates/app/src/config.rs`, and `crates/app/src/main.rs`.

**Build.**

- [ ] Limit `POST /api/rooms` to 10 per client address per hour, with 429 and `Retry-After`. Limit enclave sessions to 30 per address per day, beside P6's three per partner per room. Cap all enclave sessions per day at `ENCLAVE_DAILY_CAP`, which guards the CODEF bill. Keep the buckets in memory, because phase 1 runs one instance (P13), and add no crate.
- [ ] Replace the rule in `client_ip` that treats any private peer as a proxy. Read `TRUSTED_PROXIES`, a CIDR list that is empty by default. Take the last `X-Forwarded-For` hop only when the peer is in that list, and the peer otherwise. This settles the V5 note that a client on a private network could set the header.
- [ ] Add `Strict-Transport-Security` when `PUBLIC_ORIGIN` is https, `Referrer-Policy: no-referrer` (the participant token is in the path), `X-Content-Type-Options: nosniff`, and `frame-ancestors 'none'` to every page.
- [ ] Refuse to start when `VERIFY_ENV=production` and the gateway is fake, the attestation is local, or `TRUSTED_PROXIES` is empty.
- [ ] Log a limit hit as `rate limited route=<route>`, with no address.

**You see.**

- [ ] The eleventh `curl -X POST localhost:<port>/api/rooms` within an hour returns `429` with `Retry-After`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/limit.rs` checks each limit and its window, and `funnel.rs` tests check `client_ip` with and without `TRUSTED_PROXIES`. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Create 11 rooms from one address at trunk and at the head. Save `p9-l1-regression.txt`. Pass when trunk accepts all 11 and the head refuses the eleventh with 429.
- [ ] Lane 2. Set `TRUSTED_PROXIES=127.0.0.1/32` and send creates with two different `X-Forwarded-For` values. Save `p9-l2-two-clients.txt`. Pass when each value has its own bucket.
- [ ] Lane 3. Leave `TRUSTED_PROXIES` empty and send a forged `X-Forwarded-For`. Save `p9-l3-forged.txt`. Pass when the peer's bucket is used.
- [ ] Lane 4. Open 31 enclave sessions from one address across rooms. Save `p9-l4-sessions.png`. Pass when the 31st shows the limit page and no session opens.
- [ ] Lane 5. Set `ENCLAVE_DAILY_CAP=1` and start two verified rooms. Save `p9-l5-cap.png`. Pass when the second sees "오늘은 접수가 끝났어요" and a free room still works.
- [ ] Lane 6. Run `curl -I` on the start page and a report. Save `p9-l6-headers.txt`. Pass when every header in **Build.** is present.
- [ ] Lane 7. Start `verify serve` in production mode with the fake gateway. Save `p9-l7-prod.txt`. Pass when it exits non-zero and names the setting.
- [ ] Lane 8. Behind `TRUSTED_PROXIES`, submit both seats from one address and user agent. Save `p9-l8-same-client.txt`. Pass when `verify stats` counts the room as same-client.
- [ ] Lane 9. Read the log after lane 1. Save `p9-l9-log.txt`. Pass when the limit line holds no address.
- [ ] Lane 10. Call `/api/health` 1,000 times. Save `p9-l10-health.txt`. Pass when none returns 429.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The p95 of `POST /api/rooms` at trunk and head.
- [ ] Probe. Send 500 creates from 500 distinct forwarded addresses at trunk and head, interleaved, three times.
- [ ] Baseline. Record trunk's p95 first.
- [ ] Rule. Fail when the head's p95 exceeds trunk's by more than 1 ms.

**Review gate.** The operator reviews before merge, because the limit page is new and the start page shows the daily cap.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p9-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p9-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P9 to the stack and the operator lands it bottom-up.

## Fetch from CODEF in the enclave (P10)

**Depends on.** P3 and gate G1. Operator action is a CODEF sandbox key, given to the owner outside the repository. Decisions that bite here are 3, 6, 7, and 8.

**Files.**

- [ ] Create `crates/enclave/src/provider/codef.rs` and `crates/enclave/src/provider/codef_products.rs`.
- [ ] Create `fixtures/provider/codef-sandbox/` with the sandbox's sample responses. They describe CODEF's sample persons, not real people.
- [ ] Edit `crates/enclave/tests/provider_contract.rs`, `fixtures/provider/**` where G1 changes a product, and `docs/research-2026-12.md` with G1's answers.

**Build.**

- [ ] Implement `Provider` as `CodefProvider`. It gets an OAuth token, encrypts the fields CODEF requires with CODEF's RSA key, and runs the two-step 간편인증 flow, where the first call sends the push and the second continues after the approval.
- [ ] Fetch only the products G1 confirmed, for the years `TaxYears::last_three` names. These are 소득금액증명, the 연말정산 card and cash totals or the product G1 names instead, 건보 납부내역, the personal 국세 납세증명서, the 지방세 납세증명, and the 건보료 arrears record. Within one institution, use 다건 요청 so one approval covers its calls. Plan for one approval at 홈택스 and one at 건보 unless G1 says one covers both.
- [ ] Connect over `reqwest` with `rustls` from inside the enclave. TLS ends inside the enclave, and P11 only forwards bytes.
- [ ] Read CODEF's credentials from the key release (P11), or from `CODEF_*` variables when `VERIFY_ENV` is not production.
- [ ] Parse each response straight into `Scrape`. Hold the raw response in a `Zeroizing` buffer and drop it before the function returns (decision 3). A parse error is `Malformed` with the field name only.
- [ ] Drop a check from `VERIFIED_CHECKS` when G1 says its product does not work with 간편인증, and change the fake fixtures to match. Every room then asks both partners for the same smaller set (decision 6), and the pages name only that set (decision 7).
- [ ] Count CODEF calls per partner in a counter the stand-in prints on exit, with no other content. Record the price per call and per partner in Appendix C.
- [ ] Run the contract tests against the sandbox with `CODEF_ENV=sandbox`, and against the recorded sandbox samples in CI.

**You see.**

- [ ] `verify-enclave serve --provider codef-sandbox` plus `verify enclave demo --live` returns a partner token for the sandbox's sample person with `years_used` equal to what the sandbox serves.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/enclave/tests/provider_contract.rs` runs the same contract on `FakeProvider` and on `CodefProvider` over the recorded samples. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes 2 to 10 run the stand-in with `--provider codef-sandbox` and the operator's sandbox key.

- [ ] Lane 1. Regression lane against trunk. Run the fake-provider verified flow at trunk and at the head, then the sandbox flow at the head. Save `p10-l1-regression.txt`. Pass when both fake flows open the same report and the sandbox flow returns a partner token.
- [ ] Lane 2. Run the contract tests against the live sandbox. Save `p10-l2-contract.txt`. Pass when every test passes.
- [ ] Lane 3. Cancel the approval in the sandbox's cancel scenario. Save `p10-l3-cancel.txt`. Pass when `ProviderError::Cancelled` reaches the return page as `cancelled`.
- [ ] Lane 4. Leave the approval pending past the timeout. Save `p10-l4-timeout.txt`. Pass when `TimedOut` arrives and the session is gone.
- [ ] Lane 5. Capture the stand-in's stdout and stderr across lanes 2 to 4 and search them for the sample names and amounts. Save `p10-l5-no-log.txt`. Pass when nothing is found.
- [ ] Lane 6. Run the stand-in in a Linux container with a read-only root filesystem and no writable mount, and complete one sandbox flow. Save `p10-l6-read-only.txt`. Pass when the flow completes.
- [ ] Lane 7. Point the stand-in at a local proxy that truncates one response. Save `p10-l7-malformed.txt`. Pass when the error is `Malformed` with a field name and no response text.
- [ ] Lane 8. Use the sandbox scenario with fewer than three years. Save `p10-l8-years.txt`. Pass when `years_used` matches the years served.
- [ ] Lane 9. Read the call counter after one partner's flow. Save `p10-l9-calls.txt`. Pass when the count equals the products times the years in **Build.** and the price is recorded in Appendix C.
- [ ] Lane 10. Make one product fail for one partner. Save `p10-l10-same-level.txt`. Pass when that partner gets no token and is asked to retry, rather than a token with fewer checks.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. Wall time of one partner's sandbox fetch for three years after the approval, and the fake flow at trunk and head.
- [ ] Probe. Run the sandbox flow 10 times at the head. Run `verify enclave bench --sessions 1000` at trunk and head, interleaved.
- [ ] Baseline. Record trunk's fake-flow p95 first.
- [ ] Rule. Fail when the sandbox p95 exceeds 20 seconds or the fake-flow p95 exceeds trunk's by more than 20%.

**Review gate.** None. P10 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P10 to the stack and the operator lands it bottom-up.

## Run the enclave on AWS Nitro Enclaves with attestation (P11)

**Depends on.** P3 and gate G4. Operator action is an AWS account in `ap-northeast-2`, one Nitro-capable parent instance, and a KMS key. Decisions that bite here are 3 and 4.

**Files.**

- [ ] Create `deploy/enclave/Dockerfile` and `deploy/enclave/build.sh`, which builds the enclave image file (EIF) with `nitro-cli build-enclave` and prints PCR0, PCR1, and PCR2.
- [ ] Create `crates/enclave-server/src/nitro.rs` and `crates/enclave-server/src/kms.rs`.
- [ ] Create `crates/app/src/enclave/attest.rs`. Edit `crates/app/src/config.rs`.
- [ ] Create `deploy/parent/vsock-proxy.yaml` and `deploy/enclave/README.md`.

**Build.**

- [ ] Build the EIF reproducibly from a pinned base image, so the same commit gives the same PCR0. Record PCR0 to PCR2 in the PR body and pin them in the app as `ENCLAVE_PCR0`, `ENCLAVE_PCR1`, and `ENCLAVE_PCR2`.
- [ ] Listen on two vsock ports, one for the app's API and one for the public auth origin. TLS for the auth origin ends inside the enclave. The enclave makes the key and a CSR. The operator gets the certificate by DNS-01 with that CSR, so the private key never leaves the enclave.
- [ ] At start, ask the Nitro Security Module for an attestation document carrying the enclave's ephemeral key. Call KMS `Decrypt` with it to release the sealing key, the signing key, and the CODEF credentials. The KMS key policy releases them only to matching PCR0 values.
- [ ] Verify the attestation document in the app. Check the chain to the AWS Nitro root certificate, the pinned PCRs, and a fresh nonce, then pin the signing key it carries. Refuse local attestation in production.
- [ ] Allow egress from the parent's vsock proxy to the CODEF API host and the KMS endpoint only.
- [ ] Refuse debug mode. An enclave started with `--debug-mode` has zeroed PCRs, so KMS refuses it.
- [ ] Note in `deploy/enclave/README.md` that the percentile table is built into the image, so the yearly table update is an enclave release with a new PCR0 and the same policy rollover.
- [ ] Add a CAA record that lets one CA issue for `auth.<domain>`, watch certificate-transparency logs for any other certificate on that name, and put the enclave certificate's fingerprint in the attestation document, so a second certificate the operator could obtain is detectable.
- [ ] Write the upgrade step in `deploy/enclave/README.md`. The KMS policy lists the old and the new PCR0 for 7 days, so waiting rooms' sealed tokens stay readable, then the old value is removed.

**You see.**

- [ ] On the parent instance, `nitro-cli describe-enclaves` shows the enclave running without debug mode, and the app's start log prints `enclave attested pcr0=<first 12 hex>`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/src/enclave/attest.rs` tests a recorded attestation document against the AWS root, a wrong PCR, an expired certificate, and a reused nonce. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes run on the operator's parent instance with an EIF built from the head with the fake provider, except where a lane names CODEF.

- [ ] Lane 1. Regression lane against trunk. Run the fake-provider verified flow through the local stand-in at trunk and at the head, then through the Nitro enclave at the head. Save `p11-l1-regression.txt`. Pass when all three open the same report.
- [ ] Lane 2. Start the app with a wrong `ENCLAVE_PCR0`. Save `p11-l2-wrong-pcr.txt`. Pass when it refuses to start and names the mismatch.
- [ ] Lane 3. Start the EIF in debug mode. Save `p11-l3-debug.txt`. Pass when KMS refuses the key release and the enclave exits with its code.
- [ ] Lane 4. As root on the parent, try `nitro-cli console` on the production enclave. Save `p11-l4-console.txt`. Pass when no console is available.
- [ ] Lane 5. Restart the enclave between A's `finish` and the `combine`. Save `p11-l5-restart.txt`. Pass when the combine succeeds with the released keys.
- [ ] Lane 6. Build a second EIF with a changed PCR0 while a room waits, with both PCR0 values in the policy, then remove the old one. Save `p11-l6-upgrade.txt`. Pass when the waiting token opens under the new EIF, and an EIF with only the old value is refused after removal.
- [ ] Lane 7. From a test build, try to reach a host outside the allow-list. Save `p11-l7-egress.txt`. Pass when the proxy refuses it.
- [ ] Lane 8. Replay an earlier attestation document to the app. Save `p11-l8-replay.txt`. Pass when the app refuses it.
- [ ] Lane 9. Build the EIF twice from the head commit. Save `p11-l9-reproducible.txt`. Pass when both PCR0 values are equal.
- [ ] Lane 10. Capture the parent's egress with `tcpdump` during the enclave's start and a fake-provider flow. Save `p11-l10-egress.txt`. Pass when the capture holds only TLS to the KMS host. P10's egress joins this lane once both are merged.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The p95 of `finish` and `combine` through vsock in the enclave and through the local stand-in at trunk and head.
- [ ] Probe. Run `verify enclave bench --sessions 1000` against the stand-in at trunk and head, interleaved, then against the enclave at the head.
- [ ] Baseline. Record trunk's stand-in p95 first.
- [ ] Rule. Fail when the enclave's p95 exceeds twice the head's stand-in p95, or the `combine` p95 exceeds 100 ms.

**Review gate.** None. P11 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P11 to the stack and the operator lands it bottom-up.

## Take payments through Toss Payments (P12)

**Depends on.** P5 and gate G5. Operator action is a Toss Payments developer account with test keys. Live keys wait for go-live.

**Files.**

- [ ] Create `crates/app/src/payments/toss.rs`. Copy it from `/Volumes/ORICO/soksem/crates/app/src/payments/toss.rs`.
- [ ] Edit `crates/app/templates/checkout.html`, `crates/app/src/config.rs`, and `crates/app/tests/payments.rs`.

**Build.**

- [ ] Implement `PaymentGateway` as `TossGateway`. `confirm` calls the payment confirm API. `cancel` calls the cancel API with an `Idempotency-Key` header and the full amount.
- [ ] Load the Toss payment widget on the checkout page with the client key, inside the existing CSP with Toss's origins added.
- [ ] Verify a webhook by fetching the payment by its key with the secret key, and act only on the fetched status.
- [ ] Read the secret key and the client key from `TOSS_SECRET_KEY` and `TOSS_CLIENT_KEY`. Store nothing about the payer.

**You see.**

- [ ] With test keys, paying by a Toss test card leads to the invite page, and the Toss test dashboard lists the payment.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/payments.rs` runs the gateway tests on `TossGateway` against a local mock of the Toss API, including a 5xx on cancel. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes use the Toss test keys.

- [ ] Lane 1. Regression lane against trunk. Run the fake-gateway payment at trunk and at the head, then a Toss test payment at the head. Save `p12-l1-regression.png`. Pass when all three reach the invite page.
- [ ] Lane 2. Pay with a Toss test card that succeeds. Save `p12-l2-success.png`. Pass when `payments` shows `CONFIRMED` with the provider key.
- [ ] Lane 3. Pay with a Toss test card that declines. Save `p12-l3-decline.png`. Pass when the room stays `PENDING_PAYMENT` and the page offers a retry.
- [ ] Lane 4. Expire a paid room. Save `p12-l4-refund.png`. Pass when the payment is `REFUNDED` and the Toss test dashboard shows it cancelled.
- [ ] Lane 5. Call `cancel` twice with the same idempotency key. Save `p12-l5-idempotent.txt`. Pass when Toss shows one cancel.
- [ ] Lane 6. Replay a Toss webhook. Save `p12-l6-replay.txt`. Pass when nothing changes the second time.
- [ ] Lane 7. Post a webhook body that claims a status Toss does not report. Save `p12-l7-forged.txt`. Pass when the fetched status wins and nothing changes.
- [ ] Lane 8. Use a wrong secret key during a refund. Save `p12-l8-failed.txt`. Pass when the payment reaches `REFUND_FAILED` and `verify refunds --failed` lists it.
- [ ] Lane 9. Read the paid row and `\d payments`. Save `p12-l9-columns.txt`. Pass when no payer field exists.
- [ ] Lane 10. Screenshot the checkout with the widget at 375 px. Save `p12-l10-mobile.png`. Pass when the widget, the price, and the refund line fit without horizontal scroll.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The confirm latency with the fake gateway at trunk and head, and with Toss test keys at the head.
- [ ] Probe. Run 20 fake payments at trunk and head, interleaved, then 20 Toss test payments at the head.
- [ ] Baseline. Record trunk's fake p95 first.
- [ ] Rule. Fail when the fake p95 exceeds trunk's by more than 20% or the Toss confirm p95 exceeds 3 seconds.

**Review gate.** The operator reviews before merge, because the checkout page now shows the Toss widget.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p12-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p12-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P12 to the stack and the operator lands it bottom-up.

## Deploy to AWS Seoul behind a load balancer (P13)

**Depends on.** P9, P11, and gate G4. Operator action is the domain, the AWS environment, and the secrets. Decision 3 bites here.

**Files.**

- [ ] Create `deploy/aws/README.md`, `deploy/aws/up.sh`, `deploy/aws/verify.service`, and `deploy/aws/staging.env.example`.
- [ ] Edit `.github/workflows/ci.yml` to build the release binaries and the EIF on tags.

**Build.**

- [ ] Run in `ap-northeast-2`, so no personal data leaves Korea. An Application Load Balancer with an ACM certificate sends HTTPS to the app on the parent instance, which runs `verify serve` under systemd. The security group admits the app port from the load balancer only. `TRUSTED_PROXIES` lists the load balancer's subnets.
- [ ] Route `auth.<domain>` through a Network Load Balancer in TCP passthrough to the parent's vsock proxy and on to the enclave, so TLS for the auth origin ends inside the enclave.
- [ ] Use RDS for PostgreSQL 17 with storage encryption and 7-day automated backups. Backups hold no raw scrape. A sealed token leaves the live database within 7 days and the backups 7 days later, so it can survive up to 14 days, still sealed under both the enclave key and the room key.
- [ ] Keep `DATABASE_URL`, `TOSS_SECRET_KEY`, and the webhook secret in AWS Secrets Manager, read at start into the service's environment. Enclave keys and CODEF credentials reach only the enclave, through KMS (P11).
- [ ] Send logs to CloudWatch with 30-day retention. Add an alarm on `refund failed`.
- [ ] Deploy the binary and the table file together, and roll them back together. The #10 review found that an older binary refuses a newer table file.
- [ ] Set up a staging environment with the fake provider and the fake gateway, and production with CODEF and Toss. Production starts only at go-live.

**You see.**

- [ ] `curl https://staging.<domain>/api/health` prints `{"db":"ok"}`, and `openssl s_client -connect auth.staging.<domain>:443` shows the certificate from the enclave's CSR.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `deploy/aws/up.sh --check` runs `shellcheck` and a dry run that prints every resource it would create. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe. Lanes run against staging.

- [ ] Lane 1. Regression lane against trunk. Deploy trunk's binary to staging and run the self-typed flow, then deploy the head and run the self-typed and the verified flow. Save `p13-l1-regression.png`. Pass when all three open their reports.
- [ ] Lane 2. Call the instance's address on the app port directly. Save `p13-l2-direct.txt`. Pass when the connection is refused.
- [ ] Lane 3. Create rooms from two phones on different networks. Save `p13-l3-client-ip.txt`. Pass when the limiter keeps two buckets and the same-client count sees two clients.
- [ ] Lane 4. Run `openssl s_client` against `auth.staging.<domain>`. Save `p13-l4-tls.txt`. Pass when the certificate's key is the enclave's and the load balancer presents no certificate there.
- [ ] Lane 5. Dump the RDS database after a verified flow and search for the persona's name, phone, and amounts. Save `p13-l5-dump.txt`. Pass when none is found.
- [ ] Lane 6. Search CloudWatch logs for the same values. Save `p13-l6-logs.txt`. Pass when none is found.
- [ ] Lane 7. Roll back to the previous binary and table. Save `p13-l7-rollback.txt`. Pass when the service starts and serves a report.
- [ ] Lane 8. Kill the `verify` process. Save `p13-l8-restart.txt`. Pass when systemd restarts it and `/api/health` returns 200 within 30 seconds.
- [ ] Lane 9. Check who can read the service's environment on the instance. Save `p13-l9-secrets.txt`. Pass when only the service user and root can.
- [ ] Lane 10. On a phone over LTE, open an invite in KakaoTalk's in-app browser on iOS and Android, and complete the verified flow with the fake provider, switching to another app and back while the approval page waits. Save `p13-l10-kakaotalk.png`. Pass when the fragment and `sessionStorage` survive. This closes the phase 0 Appendix A fragment question. The switch to the real KakaoTalk or PASS 간편인증 app is checked in the go-live box.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The start page time to first byte and the verified submit p95 on staging, with trunk's binary and the head's.
- [ ] Probe. From a Seoul network, fetch `/` 100 times and run 20 verified submits, with trunk's binary and then the head's, twice in turn.
- [ ] Baseline. Record trunk's staging values first.
- [ ] Rule. Fail when the start page p95 exceeds 300 ms or the verified submit p95 exceeds 500 ms.

**Review gate.** None. P13 is not review-gated.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P13 to the stack and the operator lands it bottom-up.

## Publish the privacy policy, terms, refund policy, and cookie notice (P14)

**Depends on.** P7 and gate G3. Operator action is the lawyer's text for each page. The owner may build the pages with draft text, but P14 merges only with the lawyer's text.

**Files.**

- [ ] Create `crates/app/templates/privacy.html`, `crates/app/templates/terms.html`, and `crates/app/templates/refund.html`.
- [ ] Edit `crates/app/templates/base.html` for the footer and the cookie notice, `crates/app/templates/consent.html` for the final consent text, `crates/app/src/http/room.rs`, and `crates/app/static/room.js`.

**Build.**

- [ ] Publish the 개인정보처리방침 that 개인정보보호법 article 30 requires. It lists what is processed and where. Identity and the scrape stay in the enclave and are not stored. The partner token is sealed until the room opens or 7 days pass. Results are kept `RESULT_RETENTION_DAYS`. Payment records are kept as 전자상거래법 requires. It names CODEF, AWS, and Toss Payments as 수탁자, states that no data leaves Korea, and names the 개인정보 보호책임자.
- [ ] Publish the 이용약관 and the 환불정책, including the 7-day automatic refund and the rule for a held room (Appendix F Q3).
- [ ] Show a one-time notice for the `vc_client` cookie from V5. It says the cookie only tells whether one browser filled both seats, lasts 8 days, and tracks nothing else. **확인** hides it for good. P14 adds no other cookie.
- [ ] Replace the consent sheet's text with the lawyer's.
- [ ] Link all three documents from the footer of every page. The PG review in G5 needs them online.

**You see.**

- [ ] Every page shows the footer links, and `/privacy` shows the retention days equal to `RESULT_RETENTION_DAYS`.

**Verify, unit.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] `crates/app/tests/room_http.rs` checks that each document route returns 200, that every template includes the footer, and that the retention numbers on `/privacy` come from the configuration. Run `scripts/check.sh`.

**Verify, live.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked. Ten lanes on `opus` at the PR head, per the boot recipe.

- [ ] Lane 1. Regression lane against trunk. Request `/privacy`, `/terms`, and `/refund` at trunk and at the head, then run the verified flow at the head. Save `p14-l1-regression.png`. Pass when trunk returns 404, the head returns 200, and the flow is unchanged.
- [ ] Lane 2. Diff each page's text against the lawyer's file. Save `p14-l2-text.txt`. Pass when the texts are identical.
- [ ] Lane 3. Open the site in a fresh browser, tap **확인**, and reload. Save `p14-l3-cookie.png`. Pass when the notice shows once and the browser holds no cookie other than `vc_client`.
- [ ] Lane 4. Screenshot the consent sheet. Save `p14-l4-consent.png`. Pass when it matches the lawyer's text and still names 국세·지방세·건강보험료 체납 only (decision 7).
- [ ] Lane 5. Visit every template's page. Save `p14-l5-footer.png`. Pass when each shows the three links.
- [ ] Lane 6. Read each document at 375 px. Save `p14-l6-mobile.png`. Pass when nothing scrolls sideways.
- [ ] Lane 7. Set `RESULT_RETENTION_DAYS=14` and reload `/privacy`. Save `p14-l7-retention.png`. Pass when the page says 14.
- [ ] Lane 8. Compare the 수탁자 list with the services the deployment calls, and read the CSP on every page. Save `p14-l8-processors.txt`. Pass when the lists match and no other third-party origin is allowed.
- [ ] Lane 9. Search all templates for 연체, 카드론, and 현금서비스 used as checks. Save `p14-l9-claims.txt`. Pass when none appears.
- [ ] Lane 10. Load each document with JavaScript off. Save `p14-l10-no-js.png`. Pass when each renders in full.

**Verify, perf.** Tests alone are not sufficient verification. A PR is verified only when its unit, live, and perf boxes are all checked.

- [ ] Metric. The start page's size and time to first byte at trunk and head.
- [ ] Probe. Fetch `/` 50 times at trunk and head, interleaved, and record the bytes.
- [ ] Baseline. Record trunk's values first.
- [ ] Rule. Fail when the head's p95 exceeds trunk's by more than 20% or the page grows by more than 10 KB.

**Review gate.** The operator reviews before merge, because every page gains a footer and a cookie notice, and the consent text changes.

- [ ] Copy the screenshots named in the lanes above into `docs/media/p14-review-<slug>.png`.
- [ ] Record a 30 to 60 second video of the change in a lane worktree. Save it as `docs/media/p14-review.mp4`.
- [ ] Post the screenshots and the video in chat. Stop at merge-ready. Wait for the operator's go.

**Merge.**

- [ ] Root's clean verdict at the exact head SHA.
- [ ] Review comments triaged per `~/.claude/skills/poteto-mode/references/bugbot-triage.md`.
- [ ] Rebased onto its parent branch after the verdict, patch-id unchanged.
- [ ] The root appends P14 to the stack and the operator lands it bottom-up.

## Close the program

- [ ] Every box above is checked with its evidence.
- [ ] Reply to the operator with the report the execution playbook names.
- [ ] Close the phase 0 open items, each with its evidence. The KakaoTalk fragment question closes with P13 lane 10. The proxy header and the rate limits close with P9. The privacy policy and the cookie notice close with P14. The table and binary rollback closes with P13 lane 7. The operator confirms the V5 reading that pending rooms stay out of the accept rate (Appendix F Q7).
- [ ] Go live only when every item below holds. The operator runs this box.
  - [ ] G1's answers are recorded and P10 merged. G2's CODEF production contract is signed.
  - [ ] G3's written opinion is in hand and P14 merged with the lawyer's text.
  - [ ] G5's Toss live keys are issued after the PG review.
  - [ ] P11's PCRs are pinned in production and P13's production environment passes its health check.
  - [ ] `VERIFIED_PRICE_WON` and `RESULT_RETENTION_DAYS` are set from Appendix F Q2 and Q4.
  - [ ] G0 holds, meaning the phase 0 accept rate is measured with real couples, and G7's answers are recorded.
  - [ ] The operator and one other person run one verified room end to end on two phones with the real KakaoTalk or PASS 간편인증 app, read the result only through the pages and `verify stats`, and check that the room was refunded when they let a second room expire.
- [ ] Keep the report on `tables/kosis-2026.json` unless G6 approves microdata, per the brief's Scope gate.
- [ ] Leave the health checkup and marriage history modules out. Their gates in the brief are unchanged.

## Appendix A. Prototype evidence

No prototype ran for this plan. These questions stay unproven, and the PR named with each answers it.

- **Whether the three-year bands still say something.** If `no_inversion` forces wide bands, the average and weak-year bands may say little. P1's owner reports the band widths the test allows, and the operator decides before P7.
- **Whether one approval per institution returns three years.** G1 answers this in writing, and P10 lanes 2 and 8 check it in the sandbox.
- **Whether `sessionStorage` survives the switch to the 간편인증 app and back in KakaoTalk's in-app browser.** P6 lane 8 covers the empty case. P13 lane 10 checks it on iOS and Android with an app switch, and the go-live box checks it with the real 간편인증 app.
- **Whether the CSR route for the enclave's TLS certificate is workable for one operator.** P11 proves it or reports the friction.
- **How long CODEF takes for three years of five products.** P10's perf block measures it.

## Appendix B. Alternatives rejected

**Enclave platform.** We recommend AWS Nitro Enclaves in `ap-northeast-2`.

| | AWS Nitro Enclaves | Confidential VM (GCP Confidential Space on AMD SEV, or Azure confidential VMs) | Plain server, no enclave |
|---|---|---|---|
| Who cannot read memory | The parent instance's root user and the operator, as well as AWS | The cloud provider. The operator can still read it unless the image allows no shell and the key policy binds to the image, which Confidential Space does | Nobody is kept out |
| Disk and network | None by construction. vsock to the parent only, so statelessness is enforced by the platform | A full VM with disk and network. Statelessness depends on the image | Full |
| Attestation and key release | NSM attestation document with PCRs, and KMS key policy on PCRs | SEV-SNP report, and with Confidential Space a workload token tied to the container digest and IAM | None |
| Seoul region | UNCONFIRMED for the instance type. G4 checks it | UNCONFIRMED for Confidential Space in `asia-northeast3` and for Azure Korea Central | Yes |
| Work for us | vsock proxy, EIF build, TLS inside the enclave | Container build, workload identity, and a locked image | None |

Nitro wins because the brief's promise, and the lawyer's display-interface question in G3, rest on the operator not being able to read the data. Nitro gives that with no disk and no network in the enclave. Confidential Space is the runner-up and needs less plumbing, but its isolation from the operator depends on how the image is locked down. A plain server breaks decision 3's spirit and gives the legal review nothing to stand on.

**Payment provider.** We recommend Toss Payments. `soksem` already has `PaymentGateway`, the fake, and `toss.rs` with confirm and an idempotent cancel, so P5 and P12 copy working code. PortOne would add a layer between us and the PG for one provider. KakaoPay alone would leave out card payers who do not use it.

**Deployment target.** We recommend AWS Seoul, with one EC2 parent instance running the app and the enclave, RDS for Postgres, and two load balancers. The enclave decides the cloud, and running the app on another cloud would add a cross-cloud hop for every session. Naver Cloud keeps data in Korea too, but no Nitro-like enclave was found there (UNCONFIRMED).

**Enclave boundary.** Four shapes were weighed, per the architect skill's rule to design twice.

- **Chosen.** Each partner's session ends in a sealed partner token that only the enclave can open, and the enclave combines the two tokens when the second partner finishes. The operator holds sealed bytes and banded results only.
- **Rejected.** The enclave returns each partner's bands in the clear and the app computes the report. Simpler, but the operator would hold one person's income bands per year.
- **Rejected.** Keep the first partner's 간편인증 session open until the second partner joins. Provider sessions last minutes, and the second partner may come days later.
- **Rejected.** Compute in the browser. The second partner's browser would need the first partner's figures, which breaks hiding between partners, as phase 0 found.

**Other choices.**

- **An app-served questions page that posts to the enclave across origins.** Rejected, because a script the operator serves could copy identity and answers. The enclave serves those pages itself.
- **JWT for the tokens.** Rejected. Nothing outside the program reads them, and a fixed format leaves no algorithm field to attack.
- **A web admin for refunds.** Rejected for phase 1. A CLI over the operator's own database access adds no new login surface.
- **Storing nothing about a flagged check.** Rejected. The flagged partner must see the reason when they return to a held room. The row keeps the check's name only, and the sweep deletes it.

## Appendix C. Risks

- **Net assets are not verified.** The phase 1 sources carry no asset data, so the tier rests on a typed value. P6 labels the input and P7 labels the tier line. Appendix F Q1 asks the operator to accept this or drop the tier from verified rooms.
- **A product does not work with 간편인증.** If G1 drops the personal 국세 or the 지방세 product, the Clean Pass shrinks. P10 drops the check from `VERIFIED_CHECKS` and from every page, and the report never claims it.
- **What the report still reveals.** "N년 자료로 계산했어요" tells a partner with three years that the other has fewer. The trend word tells a partner who knows their own trend roughly which way the other's went. A neutral hold tells a partner who knows they are clean that the other was flagged. The brief accepts all three. `no_inversion` guards amounts, not these words. P1 and P7 keep each to one word or one line, and the operator reviews them in P7.
- **Enclave key loss.** If the sealing key is lost, waiting rooms cannot open. P11 releases the key from KMS and keeps old PCRs in the policy during an upgrade. A room that still cannot open expires and is refunded.
- **Repeated rooms with a typed net-asset value.** One partner can open many rooms with the same other partner and change their typed value to search the other's net assets. P1 rounds each partner's net assets to a ₩10M band before summing and tests the sweep, so the search stops at that band. The other partner must also verify again for every room.
- **A verified creator who never invites.** Partner A can verify, see their own result, and be refunded at expiry, leaving the CODEF cost with us. Appendix F Q3 asks whether the refund keeps back that cost.
- **A second certificate for the auth origin.** The operator controls DNS, so they could get another certificate and read identity in transit. P11 adds a CAA record, certificate-transparency watching, and the enclave certificate's fingerprint in the attestation document.
- **The table lives in the enclave image.** A yearly table update changes PCR0. P11's README covers it as an enclave release.
- **CODEF cost abuse.** Each session costs CODEF calls (P10 confirmed 7 product calls per partner for 3 귀속 years: 1 `proof-income` + 3 `income-tax-credit` + 1 `nhis-payment` + 1 `national-tax` + 1 `local-tax`; per-call production unit price is 별도 상담 under CODEF `정식버전`, free in Sandbox). P6 caps sessions per partner, and P9 caps sessions per address and per day.
- **Lost room key on return.** If `sessionStorage` is empty on return, the partner token cannot be sealed. P6 lane 8 shows the recovery, and P13 lane 10 checks the real phones.
- **Vendor standing.** Our access is only as lawful as CODEF's PIPC 사전협의 and 건보 agreement. G1 asks, and G3 reviews the answer.
- **PG review.** Toss may question a service that handles income data. G5 starts only with P14's pages online.
- **Provisional thresholds.** The variation and trend thresholds may stay at 10%, 25%, and 5% if no KOSIS source fits. P1 records the source or the placeholder.
- **Canvas drift.** The Consent, Notice, and Report boards predate decisions 7 and 8, and they still show 연체 and 카드론 lines. The Questions board's ranges differ from the engine's. P6 and P7 follow the decisions and the engine, and the canvas has no Level board until P6 adds it.
- **Health and marriage data.** Both modules stay out of every PR in this plan until their gates clear.
- **Agent surface.** Phase 2 points MCP URL-mode elicitation at the same enclave hand-off page. No PR here builds it, and nothing here blocks it.

## Appendix D. Links and reading list

The crates below are new in phase 1. An owner measures each on the day it is added, per **PR mechanics**, and fills in the row.

| Repository | Use | Added in |
|---|---|---|
| `RustCrypto/utils` | `zeroize` for secrets and scrape buffers. Measured 2026-12-12: 700 stars, last push 2026-12-11, crates `Apache-2.0 OR MIT` | P2 |
| `dalek-cryptography/curve25519-dalek` | `ed25519-dalek` for token signatures. Measured 2026-12-15: 1,227 stars, last push 2026-12-09, crate `BSD-3-Clause` | P3 |
| `marshallpierce/rust-base64` | base64url token encoding. Measured 2026-12-15: 747 stars, last push 2026-11-19, license `MIT OR Apache-2.0` | P3 |
| `hyperium/hyper`, `hyperium/hyper-util`, `hyperium/http-body` | Zero-logging HTTP/1.1 enclave server and pooled app enclave client (already in `Cargo.lock` via `axum`). Measured 2026-12-15: `hyper` 16,556 stars (push 2026-12-14), `hyper-util` 186 stars (push 2026-12-11), `http-body` 175 stars (push 2026-11-13), all `MIT` | P3 |
| `seanmonstar/reqwest`, `rustls/rustls` | HTTPS from the enclave to CODEF, from the app to Toss, and TLS for `sqlx` cloud Postgres (`tls-rustls-ring-webpki`). Measured `rustls/rustls` 2026-12-16: 7,940 stars, last push 2026-12-15, crate `Apache-2.0 OR ISC OR MIT`; measured `seanmonstar/reqwest` 2026-12-16: 12,037 stars, last push 2026-12-10, crate `Apache-2.0 OR MIT` | P10, P12, cloud Postgres TLS |
| `aws/aws-nitro-enclaves-nsm-api` | Attestation inside the enclave | P11 |
| `rust-vsock/tokio-vsock` | vsock listener in the enclave | P11 |

- `docs/brief.md` is the product brief. Every owner reads it first, then `docs/research-2026-12.md`.
- `docs/plan.md` is the phase 0 plan. Its Appendix D lists the crates already in use.
- `/Volumes/ORICO/soksem/crates/app/src/payments/` holds the gateway, the fake, and `toss.rs` that P5 and P12 copy.
- `/Volumes/ORICO/soksem/crates/app/src/collect/source.rs` holds the `DataSource` trait that `Provider` follows.
- The canvas boards (Consent, Questions, Notice, Hold, Report, and the Level board P6 adds) are in `/Volumes/ORICO/.verifyco-build/canvas/project/`.
- CODEF's developer documentation, AWS's Nitro Enclaves and KMS attestation documentation, and Toss Payments' confirm, cancel, and webhook documentation are read by the owners of P10, P11, and P12.
- P1, P3, P4, and P5 run `~/.claude/skills/architect/SKILL.md` first. P3, P4, and P11 run `~/.claude/skills/interrogate/SKILL.md` before review.
- Every owner keeps a decision trail per `~/.claude/skills/show-me-your-work/SKILL.md`.

## Appendix E. Core types and the enclave boundary

This is the sketch that P1 to P4 implement. An owner who must change it says so in the PR body.

**Crates.** `crates/engine` stays pure, with `serde` only. `crates/enclave` holds the provider, the session, the tokens, and the keys. Its only I/O is the provider's HTTPS client to CODEF, added in P10. `crates/enclave-server` is the `verify-enclave` binary, with HTTP for the stand-in and vsock in Nitro. `crates/app` talks to it through `EnclaveClient`.

**Types.**

| Type | Crate and file | Holds |
|---|---|---|
| `YearFigures`, `Years`, `VerifiedInput` | `engine`, `types.rs` | One to three years of take-home and card and cash totals, net assets, sex, birth year, answers, `Arrears` |
| `Arrears`, `Check` | `engine`, `clean.rs` | 국세, 지방세, 건보료, each `Clear`, `Found`, or `NotChecked` |
| `ThreeYear` | `engine`, `years.rs` | Two money bands, a variation word, a trend word, `years_used` |
| `Provider`, `Identity`, `Scrape` | `enclave`, `provider/` | The fetch, and the secrets it handles |
| `PartnerToken`, `ReportToken` | `enclave`, `token.rs` | The two signed results |
| `EnclaveClient` | `app`, `enclave/mod.rs` | The app's only door to the enclave |
| `Submission` | `app`, `rooms/compute.rs` | A self-typed input or a partner token |

**What crosses each boundary.**

| From | To | What | Never |
|---|---|---|---|
| App | Enclave | Room id, partner, level, and checks to open a session. Two partner tokens and the disclosure choices to combine. An expired report token to refresh. | Identity, answers, net assets |
| Browser | Enclave origin | The three answers, net assets, the identity, and the method. The approval happens on the person's phone (decision 4). | Anything to the app |
| Enclave | CODEF | The identity and the product calls, over TLS that ends inside the enclave | Anything else |
| Enclave | Browser | The partner token and the partner's own private preview | The other partner's anything |
| Browser | App | The partner token and the room key, in the submit body | Identity, answers, raw figures |
| Enclave | App | The report token with bands only, both private results, and each flagged partner's failed check names | A per-year figure, a per-partner figure in the shared report |
| Nowhere | Disk or log | The scrape, the identity, the CODEF session handle, the answers in the clear | Always (decision 3) |

The enclave zeroes every secret and scrape buffer on drop with `zeroize`, writes no file, has no logger, and prints only its start line and a fixed panic line. In Nitro, the app trusts the signing key only after the attestation document checks out against the pinned PCRs (P11). The stand-in's local attestation is refused in production (P3). The brief's Flow says each partner gets a 24-hour token bound to the room. Here the partner token is sealed and lives until the room ends, because the other partner may join days later, and the 24-hour token is the report token.

## Appendix F. Questions for the operator

- **Q1. Where do net assets come from in a verified room?** The phase 1 sources hold no asset data. The plan's default is a typed value, labelled on the input and the tier line. The other option is to drop the tier from verified rooms until a MyData partner exists.
- **Q2. What does a verified room cost, and who pays?** The plan's default is that the creator pays once for both partners, at a price you set in `VERIFIED_PRICE_WON`.
- **Q3. Is a room that expires while held refunded, and in full?** The plan's default is a full refund, the same as a room the second partner never joined, and also for a partner who used all three sessions. The other option keeps back the CODEF cost when partner A verified but no partner B joined.
- **Q4. How long are results kept after a room opens?** The plan's default is 7 days, because the brief drops `soksem`'s 30-day retention. Payment records follow 전자상거래법, which G3 confirms.
- **Q5. Do you approve the recommendations?** AWS Nitro Enclaves (G4), Toss Payments (G5), and AWS Seoul for hosting.
- **Q6. What thresholds if no KOSIS source fits?** The plan's default keeps 10% and 25% for variation and 5% for trend, marked provisional.
- **Q7. Do pending rooms stay out of the accept rate?** V5 (PR #6) left them out and asked for your reading.
- **Q8. Do you send the written questions now?** G1 and G3 start only when the CODEF, PIPC, NHIS, and lawyer questions in `docs/research-2026-12.md` go out.
- **Q9. What does a disclosed report line say?** The plan's default names the check, such as 지방세 체납, with 본인이 공개했어요. The other option is a line that says only that one item was disclosed.
