# Percentile tables

The tier and the private percentile come from a `PercentileTable`: 99 net-asset cutoffs per segment. A table is built one of two ways, and its `method` field says which.

| Method | Built from | Command | May a paid report use it? |
|---|---|---|---|
| `published-scaled` | Published KOSIS figures in [`published/`](published/) | `verify table published` | Yes, with the six-part attribution it prints |
| `microdata` (the default when the field is absent) | 가계금융복지조사 microdata from MDIS | `verify table build` | Not until 국가데이터처 approves |

The committed tables are [`kosis-2026.json`](kosis-2026.json), built from published figures, and the synthetic fixture in [`fixtures/mdis/`](../fixtures/mdis/). No table built from real microdata is committed.

## Published figures (in use)

[`published/2026.toml`](published/2026.toml) holds the 2026 figures, each with its KOSIS table id or release table, URL, and read date: the P10 to P90 boundaries, the net-asset bracket shares, the mean and quintile means, the top-decile mean and share, and the mean and median of each segment.

```sh
verify table published tables/published/2026.toml --out tables/kosis-2026.json
TABLE_PATH=tables/kosis-2026.json verify serve
```

How the table is built:

- **National curve.** The quantile function runs through the decile boundaries and the bracket edges as a monotone cubic (PCHIP), so every published boundary and bracket share holds exactly and the density changes smoothly between them. A straight line between knots would spread each bracket evenly, which puts the -1억~0 bracket's average at -5,000만원 and the lowest quintile 7.8% under its published mean (9.7% with the earlier -2억 floor). The lowest bracket (below -1억, 0.1% of households) is open, so `floor_manwon` assumes where it starts. **This is an assumption, not a published figure.** For 2026 it is -1억, the bracket's own edge, so those households are all placed at -1억. Above P90 a Pareto tail is fitted to the top-decile mean, which gives alpha 2.04, P95 16.8억 and P99 36.9억 for 2026. The 1인 curve's P1 is -5,252만원.
- **Check.** The curve must reproduce the published mean within `tolerance.mean_manwon`, each quintile mean within `tolerance.quintile_mean_permille` of its own published value (50, so 5%, which is also the cap), and the top-decile share within `tolerance.top_decile_share_permille`. Otherwise the command prints each miss and writes nothing. For 2026 the largest miss is quintile 1, 1,251만원 against the published 1,287만원 (2.8% under); the others are within 1%, and the mean is 49,856만원 against 49,799만원.
- **Segments.** Each segment curve is `a + b * Q(p)`, with `a` and `b` solved so that the segment's published median and mean hold exactly. The 1인 curve fills the single-person segments for both sexes and ages 20 to 120, so the private page compares with all 1인 가구. The other segments are all households by householder age (29세 이하, 30대, 40대, 50대, 60세 이상), and the engine picks one by the older partner's age as it does for couples. The shared report therefore says "가구주 30대 가구 중", not 부부 가구.
- **Display.** The private percentile is shown in 5-point steps, both pages say 추정(공표통계 기반), and the source carries the attribution: producer, survey, compilation date, read date, table title, and URL. The table JSON keeps these parts in its `attribution` field, with the KOSIS table id taken from the URL's `tblId`. The pages show one short line, such as "출처 · 국가데이터처 「가계금융복지조사」 2026 · KOSIS DT_1HDAAA21", where the table id links to the URL, and put every part in a 출처 자세히 disclosure under it.
- **Tier width.** The ₩10M minimum below applies here too, so a segment whose mean sits close to its median is refused.

Yearly:

1. Copy the TOML to `published/<year>.toml`. Read every figure again from KOSIS and the release, and update `read_on` and the attribution dates.
2. Build `kosis-<year>.json` with `verify table published`.
3. Check the assumed lowest-bracket start, `floor_manwon` (-1억 for 2026), against the new year's quintile-1 fit. The build prints quintile 1's fitted mean beside its published value; for 2026 it is 1,251만원 against 1,287만원, 2.8% under. If the miss has grown, or the share below -1억 has changed, build again with other starts, keep the one that fits quintile 1 best, and write the choice and the misses in the TOML comment above `floor_manwon`.
4. Commit the TOML and the table.

**Upgrade.** The 통계데이터센터 custom table (맞춤형 통계) could give the cutoffs directly, such as two-person households by householder age and single-person households by sex and age, for about ₩150,000 per table. Whether its output may be used in a paid product is UNCONFIRMED. Ask 국가데이터처 before ordering one.

## Microdata

### Approval gate

Real microdata, and any table built from it, stay on the operator's machine under `mdis/` (ignored by git). Do not commit them, and do not use them in a paid report, until 국가데이터처 answers in writing that this commercial use is allowed.

- **Published KOSIS tables** may be used commercially (KOSIS terms, article 8). Every use carries a six-part attribution: the producer, the survey name, the compilation date, the retrieval date, the table title, and the URL. Reselling an unprocessed table is not allowed (article 5).
- **Microdata** is limited to its stated statistical purpose (통계법 article 31; MDIS user rules: "통계목적 이외의 사용 금지"). No page settles whether a paid consumer product may use tables derived from it. Ask 국가데이터처 first.

Sources and dates are in [`docs/research-2026-12.md`](../docs/research-2026-12.md), section 1. The questions to send are at the end of that file.

### Yearly procedure

Run these steps once a year, after MDIS publishes the new microdata.

1. Download the new public microdata from MDIS into `mdis/<year>/`. Do not commit it.
2. Convert the file to UTF-8 if it is in CP949: `iconv -f CP949 -t UTF-8 raw.csv > mdis/<year>/microdata.csv`. `verify table` refuses a file that is not UTF-8.
3. Copy [`fixtures/mdis/layout.toml`](../fixtures/mdis/layout.toml) to `mdis/<year>/layout.toml`. Set `survey_year`, `reference_date` (March 31 of the survey year), `source`, `amount_unit_won` (10000 when amounts are in 만원), the column names, the sex codes, and the age bands. A renamed column needs only this file changed.
4. Write `mdis/<year>/published.toml` from the KOSIS release: the mean net assets in 만원, and the shares of households below ₩300M and at or above ₩1B in basis points. Give each figure its KOSIS table id, the date you read it, and a tolerance.
5. Run `verify table check mdis/<year>/microdata.csv --layout mdis/<year>/layout.toml`. It compares the weighted figures with `published.toml` beside the layout and exits non-zero on any miss. Fix the layout, not the figures, until it passes.
6. Run `verify table build mdis/<year>/microdata.csv --layout mdis/<year>/layout.toml --out mdis/<year>/table.json`. The build runs the same check first and writes nothing when it fails.
7. Read the thin-segment warnings (segments with fewer than 30 sample households). If many segments are thin, or the build refuses a narrow couple tier, widen the age bands in the layout to 10 years and build again. The check covers all households, so it does not catch a wrong sex code or household-size column: compare the segment sample counts with the survey documentation.
8. Point `TABLE_PATH` at the new table. Every report prints its source line with the survey year and the reference date.
9. Keep the table local until the approval gate clears. After that, release it as the operator decides.

### How a microdata table is built

- **Weights.** Each household counts with its survey weight. The k-th cutoff is the smallest net-asset value at which the cumulative weight reaches k% of the segment's total. Weights and amounts are integers throughout, so the same inputs always give the same bytes.
- **Segments.** Single-person households by sex and age band, and two-person households by age band. Age is the survey year minus the birth year. For a two-person household the older of the two members sets the age band, as the engine does for a couple. The layout's `spouse_birth_year` column names the second member; without it, the householder's year is used.
- **Other households** (three or more people, or ages outside every band) count toward the published figures but fall in no segment.
- **Tier width.** A couple segment whose STABLE or PRIME tier is narrower than ₩10M is refused, when the table is built and when it is loaded, because the shared tier would then reveal the other partner's net assets almost exactly. Thin couple segments are the usual cause.
- `verify table check` and `verify table build` also print the weighted median over all households. It is not a table segment.

## The 2026 survey, for reference only

- Published 2026-12-03 by 국가데이터처, 금융감독원, and 한국은행. Assets as of 2026-03-31.
- Mean net assets ₩497.99M. 56.4% of households below ₩300M. 12.7% at or above ₩1B. Source: korea.kr briefing of 2026-12-03, read 2026-12-11.
- The KOSIS tables used are `DT_1HDAAA21` (boundaries, quintile means), `DT_1HDAAA04` (by household size), `DT_1HDAAA06` (by householder age), and `DT_1HDAAD03` (decile shares), read on 2026-12-11. [`published/2026.toml`](published/2026.toml) holds the figures used.
- MDIS has not posted a release date for the 2026 microdata. The 2024 microdata came about 10 weeks after its results, so late February 2027 is likely.

## Synthetic fixtures

[`fixtures/mdis/`](../fixtures/mdis/) holds invented data only. `synthetic-microdata.csv` is generated from `synthetic-table.json` so that building it gives that table back byte for byte, and `published.toml` holds the figures the synthetic file produces. To regenerate both:

```sh
verify table synth --from fixtures/mdis/synthetic-table.json --layout fixtures/mdis/layout.toml \
  --rows 4000 --seed 2026 --out fixtures/mdis/synthetic-microdata.csv \
  --published-out fixtures/mdis/published.toml
```

`crates/app/tests/table_build.rs` fails if the committed files differ from what this command writes.

## National benchmark registry (`benchmarks/`)

[`benchmarks/2026.toml`](benchmarks/2026.toml) holds the official national reference indicators rendered on the 1-person and 2-person report scorecards (KOSIS `DT_1HDAAA21`, `DT_1HDAAA04`, `DT_1HDAAA06`, `DT_1NW1001`, and national household surplus rate), each with its `table_id`, `url`, `compiled_on`, and `read_on`.

- By default, `verify` embeds `tables/benchmarks/2026.toml` via `NationalBenchmarks::embedded()`.
- To hot-swap updated annual statistics without recompiling, set `BENCHMARK_PATH=tables/benchmarks/<year>.toml` alongside `TABLE_PATH=tables/kosis-<year>.json`.

## Monthly housing & policy market registry (`market/`)

[`market/current.toml`](market/current.toml) is the monthly source of truth for the report's core housing, mortgage/jeonse regulation, policy-loan, and progressive budget-allocation suggestions:

- **6 Seoul & Capital-Metro zones (`전용 59㎡ · 24평`):** `강남3구·용산`, `마포·성동`, `영등포·동작·강동`, `분당·과천·광명`, `노원·강서·관악`, and `수도권 역세권(6억↓)`.
- **3 starter & stepping-stone tracks (`[[starter_tracks]]`):** For couples below the 24평 apartment Jeonse equity threshold (~7,210만 원), automatically promotes (1) 인서울·수도권 소형(15~18평) 안전 전세 (HUG 공시가격 126% 반환보증 필수), (2) SH·LH 신혼·신생아 매입·전세임대 Ⅱ형 · 미리내집, or (3) 보증부 월세·반전세 징검다리, together with a monthly-savings countdown to 24평 apartment entry.
- **Active regulation & closing costs:** Capital-Metro first-time LTV (`70%`), price-tier mortgage caps (`≤15억 → 6억`, `15~25억 → 4억`, `>25억 → 2억`), Stress DSR Stage 3 (`5년 주기형` vs `변동형`), Jeonse LTV (`80%`) & commercial guarantee caps, and cash closing-cost deductions (acquisition tax, brokerage, registration, moving).
- **2026 policy loans & progressive budget allocation:** Income/net-asset/price/deposit caps and interest-rate ranges for 신혼 버팀목, 신혼 디딤돌, 보금자리론, and 신생아 특례, plus progressive marginal wedding/emergency-reserve caps so housing equity scales monotonically without flat 80/10/10 distortion.

### Monthly update procedure (once a month)

1. In the first week of each month, review the latest 국토교통부 실거래가 공개시스템 / 한국부동산원 monthly apartment figures (`전용 59㎡`) and 금융위원회 / 주택도시기금 / HF rate and cap notices.
2. Update `[meta]` (`edition = "YYYY.MM"`, `updated_on`, `next_review_on` +1 month), `[[regions]]`, `[regulation]`, and `[policy_loans]` in [`market/current.toml`](market/current.toml).
3. Validate schema, copy discipline, monotonicity, and the asset-tier × 6-region realism matrix:

```sh
verify table market-check tables/market/current.toml
```

4. Deploy:
   - **Live hot-reload (no restart or recompile):** When `MARKET_PATH` points to `tables/market/current.toml` on the host, `verify` checks file `mtime` every 60 seconds and atomically swaps in the validated snapshot, updating both SSR HTML and interactive JS simulators (`data-market-json`).
   - **Release commit:** Commit the updated `tables/market/current.toml` so the embedded default stays current across new builds.
