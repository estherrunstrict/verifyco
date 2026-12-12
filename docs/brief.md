# Verify.co: project brief

| Status | Date | Owner | Name |
|---|---|---|---|
| Draft | 2026-12-11 | estherrunstrict | Verify.co |

## Summary

- **What.** Two partners each sign in once with 간편인증, and both see one shared report: a Clean Pass, a wide wealth tier for the couple as a household, and cash-flow synergy. Neither partner sees the other's salary, balances, or debts.
- **Who.** Couples who already date and are moving toward marriage. Dating apps and 결혼정보회사 come second, as B2B buyers of the same check.
- **Why now.** Couples already want this check and ask for it the hard way, by showing bank statements. Private AI agents (피클, like Duet or Dots) give a new front door. The agent suggests the check, and the person runs it.

## Problem

Before marriage, people want to know two things about a partner: whether hidden debt or late payments exist, and roughly where the two of them stand together. Asking directly feels like an interrogation, and showing bank statements exposes more than either person wants to share. Today the choice is between awkward full disclosure and not knowing.

> "결혼 혹은 자산매입등에 실제 dd하기전 대략적인 증명서를 통한 확인절차를 대리하는 서비스입니다. 보안이 중요할 것으로 보여 해당 주요 정보는 각 개인이 하되 확인되어 상대방에게 연결하는 정보 정도만 전달하도록." (operator, first prompt)

## Decisions

These were settled by the operator on 2026-12-11. The name is Verify.co. The code lives in its own repository and copies the modules it reuses from `soksem`. Phase 0 starts now, before the MDIS approval and the legal review come back.

1. **피클 is each person's private AI agent**, such as Duet or Dots. The service is a tool the agent calls. It is not an agent of its own.
2. **The couple tool ships first.** B2B for dating apps and 결혼정보회사 follows on the same engine.
3. **Raw data is computed in memory and discarded.** Nothing the scraper returns is written to disk or a database. Only the signed result token outlives the request.
4. **The AI suggests, and the user acts.** The agent proposes the check and explains it. The person taps 간편인증 and the final consent. The agent never authenticates for the person.
5. **The percentile table is updated every year and verified** before any report uses it. Phase 0 builds it from published KOSIS figures; the MDIS microdata table replaces it once its use is approved. See "Percentile data".
6. **Both partners verify at the same level.** The partner who creates the room picks the verification level. The invited partner sees that level before joining and must complete the same level. The shared report opens only when both have. A partner cannot join at a lower level, and nobody can ask the other for a level they did not take themselves. Added 2026-12-11.
7. **The Clean Pass uses public records only.** It checks 국세 체납, 지방세 체납, and 건강보험료 체납. It does not check credit-bureau data such as 카드론, 현금서비스, or loan arrears, because a startup cannot lawfully gather that without a 본인신용정보관리업 licence or a licensed partner. Decided 2026-12-11 after the research in `docs/research-2026-12.md`.
8. **Income-based figures use the last three years.** The same 간편인증 session fetches the three most recent 귀속 years from 홈택스 and 건보. Take-home pay, spending, and savings capacity are computed as a three-year average, and the report adds how much the couple's combined figure moved from year to year and which way it is heading. These are shown only for the couple combined and only as bands, never one partner's figure for one year. The wealth tier stays on current net assets. Phase 0 keeps one self-typed year, labelled 예상치. Decided 2026-12-12. See "Three-year view".

## Goals and non-goals

| Goals | Non-goals |
|---|---|
| Both partners see the shared report only after both have joined. | Showing either partner's exact amounts, now or on request. |
| A Clean Pass from public records (tax and 건보료 arrears) that a risky partner sees privately first, with the choice to disclose. | Matching strangers. This is not a dating app. |
| Tier and synergy figures computed from verified 간편인증 data and the percentile table. | Storing raw Hometax, 건보, or credit data, even encrypted. |
| One engine that serves the couple tool and a B2B API. | Full on-device proofs (zkPDF) in v1. |
| A callable tool surface for private agents (MCP or A2A). | Letting the agent run 간편인증 itself. |
| Both partners verified at the same level before the report opens. | A one-sided check, where one partner verifies the other. |

## Success metrics

The operator sets the targets after the first experiment, as `soksem` did with E1 to E5.

| Metric | Target | Measurement |
|---|---|---|
| Invite accept rate (partner joins within 7 days) | TBD | Room state `joined` over `invited` |
| Free-to-verified upgrade rate | TBD | Paid verified rooms over free rooms |
| 간편인증 completion after the consent sheet | TBD | Started over finished sessions |
| Report reopen after 24 hours | TBD | Token refresh requests |

## User stories

- As a partner who wants to talk about money, I want to send one invite link, so that we see our combined position without either of us opening a bank app.
- As the invited partner, I want to see that my numbers stay hidden before I authenticate, so that the request does not feel like a test.
- As a partner with an unpaid tax or premium, I want to see the finding privately first, so that I can explain it myself before the report opens.
- As the partner who creates the room, I want my partner to verify at the same level I did, so that neither of us is checked more than the other.
- As a person with a private AI agent, I want the agent to suggest the check and prepare it, so that I only tap 간편인증 and approve.
- As a 결혼정보회사 operator (phase 2), I want a verified badge through an API, so that my staff stop handling original documents.

## Flow

1. Partner A creates a room, picks the verification level, completes it, and sends a KakaoTalk invite. A's agent can draft the message. The invite shows the level B must complete.
2. Each partner signs in with 간편인증 and answers two or three multiple-choice questions (allowance to parents, rent paid by transfer, other regular transfers).
3. A stateless enclave scrapes the last three 귀속 years of Hometax and 건보 through CODEF, computes the Clean Pass, tier, and estimated savings capacity (a three-year average with its variation and trend) in memory, signs a 24-hour token bound to the room, and zeroes the memory.
4. When both tokens exist, the shared report opens. If one partner fails the Clean Pass, the other sees a neutral hold, and the flagged partner sees the reason and chooses.
5. The room expires after 7 days without the second partner. A paid room is refunded then.

## Percentile data

The tier and the private percentile come from a lookup table. There are two ways to build it. Phase 0 uses the first, because published KOSIS figures may be used commercially and the microdata may not yet.

**Published figures (V6, in use).** `tables/published/<year>.toml` holds the published 가계금융복지조사 figures, each with its KOSIS table id or release table, URL, and read date. `verify table published` fits a national curve and writes `tables/kosis-<year>.json`.

- The national curve runs as a monotone cubic through the P10 to P90 boundaries and the net-asset bracket shares, with a Pareto tail above P90 fitted to the top-decile mean. If the curve misses the published mean or a quintile mean by more than the stated tolerance, no table is written.
- Each segment is the national curve rescaled so that the segment's published median and mean hold exactly.
- The private percentile compares a partner with all 1인 가구, without sex or age, in 5-point steps (상위 5, 10, 15 and so on).
- The shared tier compares the couple's combined net assets with all households whose householder is in the older partner's age band (가구주 29세 이하, 30대, 40대, 50대, 60세 이상). The published tables used here give no householder-age breakdown for two-person or married households, so the report says "가구주 30대 가구 중", not 부부 가구.
- Both pages say 추정(공표통계 기반), and every report carries the six-part KOSIS attribution: producer, survey, compilation date, read date, table title, and URL (KOSIS terms, article 8). One short line names the producer, survey, and year and links the KOSIS table id to the URL; the other parts are in a 출처 자세히 disclosure under it.

**Microdata (V2, waiting for approval).** `verify table build` applies the household weights to the MDIS microdata and writes weighted 1% cutoffs per segment: single-person households by sex and 5-year age band, and two-person households by householder age band. The KOSIS and MDIS terms of use (`kosis.kr/serviceInfo/useClause.do`, read directly) forbid commercial use and redistribution of microdata results without prior approval. Gemini said attribution alone is enough. That is wrong for microdata. Get written approval from 국가데이터처 before a paid report uses such a table.

**Upgrade.** The 통계데이터센터 custom table (맞춤형 통계) can return the exact cutoffs we need, such as two-person households by householder age, for about ₩150,000 per table. Whether its output may be used commercially is UNCONFIRMED. Ask 국가데이터처 together with the microdata question.

**What was checked on 2026-12-11.**

- The 2026 가계금융복지조사 results were published on 2026-12-03. Every figure in `tables/published/2026.toml` was read from KOSIS (`DT_1HDAAA21`, `DT_1HDAAA04`, `DT_1HDAAA06`, `DT_1HDAAD03`, 자료갱신일 2026-12-03) and the release (표 1-2, 표 1-3) on 2026-12-11. Mean net assets ₩497.99M, median ₩242.6M, 56.4% of households below ₩300M, 12.7% at or above ₩1B.
- The decile cutoffs Gemini gave (top 10% from about ₩1.1B) were wrong. KOSIS gives P90 ₩1,195M and P50 ₩242.56M.
- The release date of the 2026 microdata on MDIS was not found.

**Yearly update and verification.**

1. Read the new published figures from KOSIS into a new `tables/published/<year>.toml` and build the table. A curve that misses the published figures is not written.
2. When microdata is approved for use, download it after MDIS publishes it and build the table with the script that applies the household weights. Commit the script, not the raw file.
3. Before release, the microdata build reproduces published KOSIS aggregates from the same microdata (mean net assets, share below ₩300M, share at or above ₩1B). A table that misses them is not released.
4. Every table carries its survey year and reference date (assets as of March 31), and every report prints that source line.

## Three-year view

One year of income can mislead: a bonus, a job change, or parental leave moves it a lot. From phase 1 the income-based figures use the three most recent 귀속 years, fetched in the same 간편인증 session as the rest (decision 8).

| Figure | How it is computed | What the report shows |
|---|---|---|
| Combined take-home and savings capacity | The mean of the three years, per partner, then combined | A band, as today |
| Year-to-year variation | The combined yearly figure's largest distance from its three-year mean, as a share of the mean | One of three words: 작아요, 보통, 커요 |
| Trend | The sign and size of the change from the first year to the third | One of three words: 늘고 있어요, 비슷해요, 줄고 있어요, with bars that carry no amounts |
| Savings in a weak year | Savings capacity in the lowest of the three years | A band, next to the average |

- **Privacy.** Every figure is for the couple combined and banded. The report never shows a per-year amount, and no figure belongs to one partner. The `no_inversion` test grows to cover the new fields: knowing your own three years and the report must not narrow the other partner's yearly income beyond the band width.
- **Variation thresholds.** Provisionally ±10% and ±25% of the mean. The phase 1 plan sets them from the KOSIS income-mobility figures or a first sample, and records the source.
- **Missing years.** A partner with fewer than three years of income (a recent graduate, say) gets the mean of the years that exist, and the report says how many years it used. It does not say which partner.
- **Net assets.** The wealth tier stays on current net assets, compared with the published table. Only income-based figures use three years.
- **Phase 0.** Self-typed numbers stay one year and are labelled 예상치. Nothing in phase 0 changes.

## Scope

| Phase | Ships | Gate |
|---|---|---|
| 0. Free calculator | Self-typed numbers, the table built from published KOSIS figures, a two-person room, an invite link. No 간편인증, no payment. | Invite accept rate measured with real couples. MDIS commercial-use approval requested. |
| 1. Verified couple report | 간편인증 through CODEF in a stateless enclave, three years of income data per partner, the public-records Clean Pass, signed tokens, payment, refund on expiry. | Legal review of the 개인정보보호법 and scraping position. CODEF confirms the Clean Pass products work with 간편인증. MDIS question answered, or the table stays on published KOSIS boundaries. |
| Later. Credit Clean Pass | Adds 카드론, 현금서비스, and loan arrears. | A licensed MyData partner, or a legal opinion on the display-interface exception. |
| 2. Agent surface | An MCP or A2A tool that a private agent calls to propose and prepare a check. The person still authenticates. | One agent completes the flow end to end with a real person tapping 간편인증. |
| 3. B2B | Badge API for dating apps and 결혼정보회사, priced per check. | First paying partner. |
| Optional. Health checkup | 국가건강검진 recency and, if both choose, an area summary, at the same level for both partners. | The gate in "Health checkup module". Earliest with phase 1. |
| Conditional. Marriage history | 혼인관계증명서 (상세) match, at the same level for both partners. | The gate in "Marriage history module". Not scheduled. |

## Clean Pass

The Clean Pass answers one question: does either partner have an unpaid public debt the other should know about before they combine finances. It reads public records only (decision 7).

| Check | Source | 간편인증 | Status |
|---|---|---|---|
| 국세 체납 없음 | 홈택스 납세증명서 | Yes for 홈택스 products. The personal 납세증명서 with 간편인증 is UNCONFIRMED. | Ask CODEF |
| 지방세 체납 없음 | 위택스 or 정부24 지방세 납세증명 | UNCONFIRMED | Ask CODEF |
| 건강보험료 체납 없음 | 건보공단 납부확인서 or 보험료 부과내역 | Yes, and it can share the approval with other 건보 calls | Subject to the vendor's 건보 agreement |

**What it does not check.** 카드론, 현금서비스, loan arrears, and credit scores. These are credit data under 신용정보법. Gathering them needs a 본인신용정보관리업 licence, and the 2023-06-29 FSC/FSS interpretation finds combining them without one likely unlawful even with consent. They come back only through a licensed MyData partner, or after a legal opinion that a stateless enclave the operator cannot read counts as a pure display interface.

**How it shows.** Pass shows one line per check. A failed check follows the existing path: the partner sees it privately first, and the other partner sees a neutral hold. Amounts and dates never show.

**Why this is enough to start.** Unpaid taxes and premiums are serious, recorded publicly, and reachable today. The report must not claim more than it checked, so its line reads "국세·지방세·건강보험료 체납 없음", never "no risky debt".

## Health checkup module (optional, phase 1 or later)

The module adds 국가건강검진 results from 국민건강보험공단 to the room's level. It follows decision 6: the creator includes it only after completing it, and the invited partner must complete it too. Added 2026-12-11.

**Why it can meet the batch condition.** The records come from 건보공단, which the verified flow already reaches for 건강보험료. Hyphen and Tilko both advertise checkup APIs over 간편인증 (Tilko: the last 10 years of results). Whether the same session returns both the premium and the checkup records was not confirmed. Hyphen notes that some of its checkup products need a 건강in membership, which would add a step.

**What the shared report would show.** By default, one line: both partners had a national checkup within the last two years. A summary by area (blood pressure, blood sugar, liver, kidney) in the official 판정 terms shows only when both partners choose to show it, and then only for both. Diagnoses, test values, and anything about cancer screening never show. A partner sees their own result privately first, as in the Clean Pass path, and can stop before anything is shared.

**Legal position.** Health data is 민감정보 under 개인정보보호법 article 23. It needs a consent separate from every other consent, naming the items, purpose, and retention. A consent bundled into sign-up was sanctioned by 개인정보위 in published cases. Compute-and-discard (decision 3) still applies, so nothing beyond the shown line is kept.

**Gate.** Legal review of the article 23 consent and of scraping health records for a non-medical purpose. A provider confirms the checkup records come in the same 간편인증 batch as the 건보 premium. Until both clear, the module stays out of every PR in the plan.

**Risk.** Health screening between partners can feel like a test of one person's body, and the summary can reveal conditions that partner has not told anyone. That is why it is optional, both-sided, private first, and never more detailed than the official summary.

## Marriage history module (conditional)

The module would show whether each partner's marriage and divorce record matches what that partner declared. It follows decision 6: the creator includes it in the room's level only after completing it, and the invited partner then must complete it too.

**What it would read.** Only 혼인관계증명서 (상세) shows past marriages and divorces. 일반 shows only the current marriage, and 특정 shows one chosen marriage, so neither can be accepted. 주민등록 등본 and 초본 are address records and are not used. Since 2026-10-29 their 일반 form also no longer shows the relationship to the head of household.

**What the shared report would show.** By default, one line: the record matches what the partner declared. The count shows only when both partners choose to show it. Dates, former spouses, and children never show. A mismatch follows the Clean Pass path: the partner sees it privately first, and the other partner sees a neutral hold.

**Why it is conditional.** The module is worth building only if the record arrives in the same 간편인증 batch as the financial data. A separate upload step would not be worth it. As of 2026-12-11, that batch is not available:

- 법원행정처 announced in July 2026 that it would block scraping of 전자가족관계등록시스템 from 2026-08-20. It argued that family records are not covered by the 본인전송요구권 and that the 가족관계등록법 does not allow issuance through an agent online. It then granted a temporary deferral to financial institutions that applied by 2026-08-31. 개인정보위 favours allowing scraping after prior consultation, while the court holds that its system should not be scraped at all. Sources: 머니투데이 2026-07-22, 뉴시스 2026-08-12, 디지털타임스 2026-08. Whether the block took effect on 2026-09-01 was not confirmed.
- Hyphen and Coocon advertise 혼인관계증명서 APIs, and CODEF lists 가족관계등록부 발급. None of them was confirmed to work after the court's block.
- The scraping APIs found (Tilko, Hyphen) authenticate each institution separately. Coocon 위브릿지 and NICE oneclick collect documents from several institutions through one link, but one 간편인증 for all of them was not confirmed.
- The fallback is the user issuing the certificate and sending it through the 정부24 전자문서지갑, or uploading a PDF whose 16-digit 발행번호 can be checked for three months. Both add a second step, so neither meets the batch condition.

**Gate.** The module opens when either the court's records become available through 공공 마이데이터 or an official API, or a scraping provider shows a route agreed with the court. Then the legal review must also clear it.

**Risk.** The 2026 change to 일반 등·초본 was made to stop needless exposure of family history. A service that effectively requires the 상세 certificate could be criticised as working against it. That is one more reason the module stays optional and both-sided.

## Reuse from soksem

`soksem` has the same shape. One side sends a link, the other connects through 간편인증, and a report opens under access control.

| soksem | Here |
|---|---|
| `crates/qoe` (pure engine, `serde` only) | Same pattern for the tier, savings, and Clean Pass rules. The restaurant rules do not carry over. |
| `orders/state.rs`, `OWNER_REVIEW` | Room state machine. Owner review becomes the private hold for a flagged partner. |
| `0005_link_tokens.sql`, `http/connect.rs` | Invite link and 간편인증 step. |
| `DataSource` trait, `collect/worker.rs` | Keep the trait. Replace storage with compute and discard. |
| `payments/toss.rs`, refund on expiry | Payment and the 7-day refund. |
| `notify/solapi.rs` | KakaoTalk notices. No automatic reminders to the invited partner. |
| `report/*`, `admin/*` | Report access with 24-hour expiry, back office. The PDF likely drops. |

Not reused: the 30-day retention, the restaurant data sources (여신금융협회, delivery apps), and the restaurant P&L rules.

## Open questions

The research of 2026-12-11 answers several of these and adds new ones. See `docs/research-2026-12.md`. The phase 1 plan, `docs/plan-phase1.md`, names the external gates for each and the PR that waits on it.


- **[operator]** Ask 국가데이터처 for commercial use of the MDIS microdata. Phase 1 does not wait on the answer: it stays on the published KOSIS table, per the Scope gate, and only a report built from microdata waits.
- **[operator]** Ask CODEF whether the personal 국세 납세증명서 and the 지방세 납세증명 work with 간편인증, since the Clean Pass depends on them.
- **[operator]** Legal review of the 신용정보법 position and of CODEF scraping under the 2027-02-20 본인전송요구권 rules noted in `docs/motivation-risks.md`.
- **[agent]** Which private agents (Duet, Dots, others) can call an external MCP or A2A tool today, and how they show a consent step.
- **[operator]** Ask CODEF, Hyphen, and Coocon two questions in writing. Does 전자가족관계등록시스템 issuance still work after 2026-09-01, and on what agreement with the court? Can one 간편인증 cover Hometax, 건보, and the court in one batch?
- **[operator]** Add health checkup to the legal review: article 23 separate consent, and scraping 건보공단 checkup records for a non-medical purpose.
- **[operator]** Ask the same providers whether 건보공단 premium and checkup records come back in one 간편인증 session, and whether a 건강in membership is needed.
- **[agent]** Check the 전자가족관계등록시스템 notice board and 개인정보위 announcements for the status of the scraping block after 2026-08-31.
- **[operator]** Ask CODEF whether one 간편인증 session returns three 귀속 years of 홈택스 소득금액증명 and 연말정산 지급명세서 and of 건보 납부내역, and at what price per year fetched (decision 8).
- **[agent]** Set the three-year variation thresholds from KOSIS income-mobility figures before the phase 1 plan; ±10% and ±25% are placeholders.
- **[agent]** Answered 2026-12-11. The free calculator starts from published KOSIS figures (V6). The microdata table and the 통계데이터센터 custom table remain upgrades.
