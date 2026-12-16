# Research: data, data access, and agent surfaces

Three research passes ran on 2026-12-11 to answer the brief's open questions. Each claim keeps its source and date. UNCONFIRMED marks what the sources did not settle. News and blog sources are labelled; everything else is a primary source (law, terms, developer docs, official notices).

## Summary

| Question | Answer as of 2026-12-11 | Effect on the plan |
|---|---|---|
| Can we use the 가계금융복지조사 for a paid product? | Published KOSIS tables, yes, with attribution. Microdata-derived results, unclear: the MDIS rules forbid use outside statistical purposes. | Start V2 from published boundaries. Ask 국가데이터처 in writing before using microdata. |
| When does the 2026 microdata arrive? | No date posted. The 2024 data came about 10 weeks after its results, so late February 2027 is likely (inference). | V2 does not wait for it. |
| Does one 간편인증 cover all institutions? | Within one institution, yes (CODEF 다건 요청). Across 홈택스 and 건보, UNCONFIRMED. | Design for one approval per institution per person, about 2 per person. |
| Can a startup get the Clean Pass credit data (카드론, 현금서비스, 연체)? | Not directly. Credit-bureau data needs a licensed MyData partner, and combining credit data without a licence is likely unlawful. | The Clean Pass needs a new data source decision before phase 1. |
| Health checkup in the same batch? | Plausible, since 건보 products can share one approval. UNCONFIRMED for the checkup product. 건보공단 now requires agreed access for scrapers. | Module gate unchanged. Add the 건보 agreement question. |
| Marriage history by scraping? | Dead end. The court keeps its block; 공공 마이데이터 carries 가족관계증명서 to insurers since 2026-07. | Gate unchanged. Watch 공공 마이데이터. |
| Which agent surface first? | Kakao PlayMCP, then one remote MCP server listed for Claude and ChatGPT. | Phase 2 targets these. The 간편인증 step maps to MCP URL-mode elicitation. |

## 1. Percentile data (MDIS and KOSIS)

**The 2026 survey.** Published 2026-12-03 by 국가데이터처 with 금융감독원 and 한국은행. Assets as of 2026-03-31, income for 2025. Mean net assets ₩497.99M (+5.6%). 56.4% of households below ₩300M, 12.7% at ₩1B or more. Top-decile share 47.0%, Gini 0.633. Source: [korea.kr briefing, 2026-12-03](https://www.korea.kr/briefing/policyBriefingView.do?newsId=156792169). This confirms the figures in the brief.

- The median ₩242.6M comes from news only ([fn1966](https://www.fn1966.com/news/articleView.html?idxno=44401), [Herald](https://biz.heraldcorp.com/article/10957872), both 2026-12-03).
- Staff said the under-29 group has about 500 sample households, so it swings year to year (same briefing).
- Net-asset quantile boundaries are on p.66 of the press release, per the briefing Q&A. Their values, and whether they split by household size or age, are UNCONFIRMED. The PDF blocked automated download.
- KOSIS table IDs could not be checked (sign-in redirect). `DT_1HDAAD01` is listed on [data.go.kr](https://www.data.go.kr/data/15140145/fileData.do).

**Microdata.** The 2024 microdata went live 2025-02-17 ([MDIS notice](https://mdis.mods.go.kr/bbs/boardDetail.do?boardId=BBSMSTR_000000000003&postId=BI_00000000000113699)). The public-use tier had the household and member files only; the authorised tier added the asset and debt files. The [MDIS schedule](https://mdis.mods.go.kr/mobile/ofrScheduleMainList.do) has no row for the 2026 survey yet. Single-person households by sex and age likely need the authorised tier, and the young cells will be thin (UNCONFIRMED).

**Commercial use.**

- Published KOSIS tables may be used commercially: KOSIS terms art. 8 ([terms](https://kosis.kr/serviceInfo/applicationClause.do), in force since 2013-09-03). Art. 5 and the [use guide](https://stat.kosis.kr/nsistN/kosisUseGuide.do) forbid reselling unprocessed tables. Attribution must name the producer, survey, compilation date, retrieval date, table title, and URL.
- Microdata: 통계법 art. 31(3) and (5) limit use to the stated purpose and forbid passing data on; penalties in art. 39 and 41 ([law.go.kr](https://www.law.go.kr/LSW/lsLinkProc.do?lsNm=통계법&mode=2), in force 2026-07-22). The [MDIS user rules](https://mdis.mods.go.kr/mobile/pageLink.do?link=mdisUser) say "통계목적 이외의 사용 금지". No page explicitly allows or forbids a paid consumer product (UNCONFIRMED).
- Remote access and the data centre need an application, a review of up to 2–3 weeks, and fees (₩10,000 a day, or ₩800,000 / ₩1,600,000 a year; ₩150,000 per custom table) ([fees](https://mdis.mods.go.kr/mobile/pageLink.do?link=mdisCharge)). Only aggregates leave, with no max or min values and small cells masked. The k value is UNCONFIRMED.

**Implication.** V2 builds the curve from the published boundaries, which is allowed commercially and needs no approval. Coarse bands suit both the disclosure rules and our no-inversion rule. Microdata becomes an upgrade, taken only after a written answer from 국가데이터처.

## 2. Data access through 간편인증

**CODEF coverage.** The [2023 brochure](https://codef.io/assets/pdf/202307_CODEF_API_%EC%86%8C%EA%B0%9C%EC%84%9C.pdf) lists 홈택스 소득금액증명, 납세증명서, 납부내역증명, 현금영수증 사용내역; 건보공단 자격득실, 납부확인서, 보험료 부과내역, 건강검진결과; 대법원 가족관계등록부 발급.

- 홈택스 products accept Kakao, PASS, Naver, 삼성패스, KB, and Toss 간편인증 ([dev page](https://developer.codef.io/products/public/each/c/tax-report-details), from search extracts). Some products accept the joint certificate only.
- No product for 연말정산 card and cash totals as such, no personal 국세 체납 product with 간편인증, and none for 신용정보원 (all UNCONFIRMED).
- Pricing: free sandbox, a one-month demo at 100 calls a day, then per-call "별도 상담" ([pricing](https://www.codef.io/pricing/overview)). Hyphen starts at ₩100,000 a month; Tilko's checkup call is ₩300 ([Tilko notice](https://tilko.net/Support/Notice/28)).

**Batch.** CODEF's 다건 요청 lets several calls with the same `id` share one approval, but its example stays within one institution, and the second call must follow within about a second ([easycodef-java](https://github.com/codef-io/easycodef-java)). Across institutions it is UNCONFIRMED. 데이터허브, Coocon 위브릿지 ([Newsis 2026-05-19](https://www.newsis.com/view/NISX20260519_0003635221)), and NICE oneclick claim one identity check for several institutions, but their 간편인증 coverage is unverified.

**Regulation.**

- PIPC classes a user's own data as scraping types 1 and 2, which need prior consultation (사전협의) through 온마이데이터, with a move to secure transmission in 2027–28 ([ZDNet 2026-12-10](https://zdnet.co.kr/view/?no=20261210142452)). A demand survey runs 12-11 to 12-31 ([ddaily 2026-12-07](https://www.ddaily.co.kr/page/view/2026120709280559057)).
- 건보공단 has required agreed access (API, IP registration, or token) for automated agents since 2026-09-28 ([NHIS privacy policy](https://www.nhis.or.kr/nhis/etc/privacy_policy.do)).
- 신용정보법: 본인신용정보관리업 needs an FSC licence, and a 2023-06-29 FSC/FSS interpretation finds combining credit data without one likely unlawful even with consent, except for a pure display interface the operator cannot read ([summary](https://casenote.kr/%EA%B8%88%EC%9C%B5%EC%9C%84%EC%9B%90%ED%9A%8C%C2%B7%EA%B8%88%EC%9C%B5%EA%B0%90%EB%8F%85%EC%9C%84/67d3f1e23d)). No public API gives consent-based NICE or KCB data to a startup.

**Court records.** efamily posted notices on 2026-07-16, 2026-08-12, and 2026-09-11 ("한시적 유예 신청기관별 스크래핑 현황") ([efamily](https://efamily.scourt.go.kr/index.jsp)). The court's view is unchanged ([Newsis 2026-08-12](https://www.newsis.com/view/NISX20260812_0003746823)). 가족관계증명서 has reached insurers through 공공 마이데이터 since 2026-07 ([KB손보 2026-07-21](https://insight.kbinsure.co.kr/20260721-kb-public-mydata-family-relationship-certificate/), company blog).

**Implications.**

1. **The Clean Pass as written needs a decision.** 카드론, 현금서비스, and 연체 are credit data. Three options: (a) partner with a licensed MyData firm; (b) narrow the Clean Pass to public records we can reach, such as 국세 and 지방세 납세증명 (체납 없음) and 건보료 arrears; (c) the enclave as a pure display interface, which needs a legal opinion. Option (b) is the fastest honest version.
2. **Flow.** Plan for one approval per institution per person (홈택스 and 건보: two each). Copy for the consent sheet must say so.
3. **Vendor standing matters.** Our access is only as lawful as the vendor's 사전협의 and 건보 agreement. Ask whether they cover a non-lending purpose.

## 3. Agent surfaces

**Duet and Dots.** Claude Duet (Anthropic) launched in Korea on 2026-12-10 and uses the account's connectors and MCP apps; payments and deletions need user approval ([ZDNet Korea 2026-12-11](https://zdnet.co.kr/view/?no=20261211115141)). dots (OpenAI) are always-on agents in ChatGPT ([Al Jazeera 2026-09-30](https://www.aljazeera.com/economy/2026/9/30/openai-launches-dots-personal-ai-assistant-built-to-handle-everything)); how they use apps is from press only. ChatGPT app permissions have four levels, and financial transactions also need the provider's confirmation ([OpenAI help](https://help.openai.com/en/articles/20001495), about 2026-12-03).

**Where third-party tools can be added.**

| Surface | Protocol | Open to us now? | Note |
|---|---|---|---|
| ChatGPT apps | MCP, OAuth 2.1 | Yes, with review | No government IDs or one-time codes; sensitive data only if strictly necessary ([guidelines](https://developers.openai.com/apps-sdk/app-submission-guidelines)) |
| Claude connectors (Duet) | Remote MCP, OAuth | Yes, directory review | Tools marked read-only or destructive ([submission](https://claude.com/docs/connectors/building/submission)) |
| Kakao PlayMCP | MCP | Yes, free registration | Reaches ChatGPT and Claude through 도구함 ([Kakao 2026-05-01](https://www.kakaocorp.com/page/detail/12012?lang=ENG)); KakaoTalk partner agents in H1 2027 ([IT Daily](https://www.itdaily.kr/news/articleView.html?idxno=242144)) |
| Gemini | MCP, AppFunctions | No | Custom MCP apps US, English, 18+ only ([help](https://support.google.com/gemini/answer/17209137)) |
| Apple App Intents | App Intents | No | Ships spring 2027 (press) |
| SKT 에이닷 | Partner APIs | No | Official partners only; holding back on identity tasks ([eToday 2026-11-30](https://www.etoday.co.kr/news/view/2654829)) |
| Naver Agent N | UNCONFIRMED | UNCONFIRMED | Tool standard claimed for December by one small site |

**The 간편인증 handoff.** MCP spec 2026-07-28 requires URL-mode elicitation for credentials, and the client must show the domain and get consent before opening it ([spec](https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation)). A2A v1.0 has an `AUTH_REQUIRED` task state with out-of-band credentials ([spec](https://a2a-protocol.org/latest/specification/)). Both fit decision 4: the agent prepares, the person authenticates on our own page, and the agent only ever receives bands.

**Implication.** Phase 2 targets Kakao PlayMCP first, then one remote MCP server listed for Claude and ChatGPT. Tools are read-only and return bands and the pass result, never amounts or the other partner's percentile.

- **CODEF Sandbox verification (2026-12-16, P10):** Live OAuth2 (`https://oauth.codef.io/oauth/token`) and Sandbox API (`https://sandbox.codef.io`) probes confirmed five `loginType: "5"` (간편인증) endpoints:
  - `/v1/kr/public/nt/proof-issue/proof-income` (홈택스 소득금액증명, accepts `startYear`/`endYear` multi-year range in 1 call; returns `resPaymentDetailsStatusList` + `resGeneralIncomeTaxList`).
  - `/v1/kr/public/nt/etc-yearend-tax/income-tax-credit` (홈택스 연말정산간소화 소득세액공제자료, 1 call per `searchYear`; `resDeductibleItem` `"5"` 신용카드, `"6"` 체크카드, `"7"` 현금영수증).
  - `/v1/kr/public/pp/nhis-insurance-payment/confirmation` (국민건강보험공단 보험료 납부확인서, `startDate`/`endDate` multi-year range in 1 call; `resPaymentList` with `resPayAmt` and `resNotiAmt`). Note: `/v1/kr/public/pp/si4n-nhis-issue/four-insu-paycert` requires joint certificate (`certParamType`), so NHIS arrears check uses `confirmation` (`resNotiAmt > resPayAmt` / `resArrearsAmt`).
  - `/v1/kr/public/nt/proof-issue/tax-cert-all` (홈택스 국세 납세증명서, `resArrearsList` + `resPaymentTaxStatusCd: "ZZ"`).
  - `/v1/kr/public/mw/localtax-payment-certificate/inquiry` (정부24 지방세 납세증명, `resRespiteList` + `resArrearsList`).
  - Call count per partner for 3 years: **7 product calls** (1 `proof-income` + 3 `income-tax-credit` + 1 `nhis-payment` + 1 `national-tax` + 1 `local-tax`, plus 2-way `CF-03002` continuation when phone approval is required). Responses are URL-percent-encoded JSON. Per-call production pricing remains subject to CODEF `정식버전` 별도 상담.

## Decisions

- 2026-12-11: the Clean Pass uses public records only (국세, 지방세, 건강보험료 arrears). Credit data waits for a licensed partner or a legal opinion. See brief decision 7.
- 2026-12-12: income-based figures use the last three 귀속 years, shown as a combined three-year average with variation and trend bands. See brief decision 8. CODEF must confirm the multi-year fetch.
- Open: whether to send the written questions below now.

## Questions to send

| To | Question |
|---|---|
| MDIS 마이크로데이터 담당 | Is it allowed to show, in a paid consumer service, net-asset band boundaries by household size and age exported from remote access to the authorised tier? Is there a separate process or fee for commercial applicants? When does the 2026 microdata arrive, and which variables are in the public-use file? |
| 통계데이터센터 | What k value applies to exported aggregates from this survey, and can quantiles be exported? |
| 국가데이터처 복지통계과 | What is the KOSIS table ID of the p.66 boundary table, and are boundaries published by household size? |
| CODEF sales | Can one approval cover 홈택스 소득금액증명 and 건보공단 납부확인서 and 건강검진결과 in one session? Which products are under your PIPC 사전협의 and the 건보 agreement, and do they cover a non-lending purpose? Standard price and review for a pre-revenue startup? Can the same session return the last three 귀속 years of 소득금액증명, 연말정산 지급명세서, and 건보 납부내역, and is each year priced as a separate call? |
| Hyphen, Tilko | Does the checkup API need 건강in membership, and can it reuse a 건보료 session? |
| NHIS 빅데이터운영실 | When is the agreement procedure for automated access published, and can a service that stores nothing apply directly? |
| PIPC 온마이데이터 | Is a couple banding service through a scraping vendor type 1, and does the vendor's consultation cover us? |
| Fintech lawyer | Does a banded report built from 건보 and 홈택스 data, with no credit-bureau data, stay outside 본인신용정보관리업? Does the display-interface exception fit a stateless enclave? |
| 법원행정처 가족관계등록과 | What does the 2026-09-11 notice say about deferral end dates, and is a 공공 마이데이터 or API route open to non-financial services? |
| Kakao PlayMCP | Can a tool send the user to an external 간편인증 page through URL-mode elicitation, and is there a policy on tools derived from financial data? |
