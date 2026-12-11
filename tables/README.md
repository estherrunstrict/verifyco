# Percentile tables

The tier and the private percentile come from a `PercentileTable`: weighted 1% cutoffs of household net assets per segment, built from the 가계금융복지조사 microdata. This folder describes how a table is built each year and when one may be used.

No real table exists in this repository. The only committed table is the synthetic fixture in [`fixtures/mdis/`](../fixtures/mdis/).

## Approval gate

Real microdata, and any table built from it, stay on the operator's machine under `mdis/` (ignored by git). Do not commit them, and do not use them in a paid report, until 국가데이터처 answers in writing that this commercial use is allowed.

- **Published KOSIS tables** may be used commercially (KOSIS terms, article 8). Every use carries a six-part attribution: the producer, the survey name, the compilation date, the retrieval date, the table title, and the URL. Reselling an unprocessed table is not allowed (article 5).
- **Microdata** is limited to its stated statistical purpose (통계법 article 31; MDIS user rules: "통계목적 이외의 사용 금지"). No page settles whether a paid consumer product may use tables derived from it. Ask 국가데이터처 first.

Sources and dates are in [`docs/research-2026-12.md`](../docs/research-2026-12.md), section 1. The questions to send are at the end of that file.

## Yearly procedure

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

## How a table is built

- **Weights.** Each household counts with its survey weight. The k-th cutoff is the smallest net-asset value at which the cumulative weight reaches k% of the segment's total. Weights and amounts are integers throughout, so the same inputs always give the same bytes.
- **Segments.** Single-person households by sex and age band, and two-person households by age band. Age is the survey year minus the birth year. For a two-person household the older of the two members sets the age band, as the engine does for a couple. The layout's `spouse_birth_year` column names the second member; without it, the householder's year is used.
- **Other households** (three or more people, or ages outside every band) count toward the published figures but fall in no segment.
- **Tier width.** A couple segment whose STABLE or PRIME tier is narrower than ₩10M is refused, when the table is built and when it is loaded, because the shared tier would then reveal the other partner's net assets almost exactly. Thin couple segments are the usual cause.
- `verify table check` and `verify table build` also print the weighted median over all households. It is not a table segment.

## The 2026 survey, for reference only

These figures are documentation. They are not test fixtures, and no committed file holds them.

- Published 2026-12-03 by 국가데이터처, 금융감독원, and 한국은행. Assets as of 2026-03-31.
- Mean net assets ₩497.99M. 56.4% of households below ₩300M. 12.7% at or above ₩1B. Source: korea.kr briefing of 2026-12-03, read 2026-12-11.
- The KOSIS table ids were not confirmed. `DT_1HDAAD01` is listed on data.go.kr. Read the ids from KOSIS before writing a real `published.toml`.
- MDIS has not posted a release date for the 2026 microdata. The 2024 microdata came about 10 weeks after its results, so late February 2027 is likely.

## Synthetic fixtures

[`fixtures/mdis/`](../fixtures/mdis/) holds invented data only. `synthetic-microdata.csv` is generated from `synthetic-table.json` so that building it gives that table back byte for byte, and `published.toml` holds the figures the synthetic file produces. To regenerate both:

```sh
verify table synth --from fixtures/mdis/synthetic-table.json --layout fixtures/mdis/layout.toml \
  --rows 4000 --seed 2026 --out fixtures/mdis/synthetic-microdata.csv \
  --published-out fixtures/mdis/published.toml
```

`crates/app/tests/table_build.rs` fails if the committed files differ from what this command writes.
