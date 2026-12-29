(() => {
  "use strict";
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));
  const COOKIE_ACK_KEY = "vc_cookie_ack_v1";

  function formatShortEokSim(man) {
    const abs = Math.abs(Math.round(Number(man || 0)));
    if (abs >= 10000) {
      const eok = abs / 10000;
      return (Number.isInteger(eok) ? String(eok) : eok.toFixed(1).replace(/\.0$/, "")) + "억";
    }
    return abs.toLocaleString("ko-KR") + "만";
  }

  const COUPLE_REGIONS_2026 = {
    mapo: { name: "서울 마포·성동", jeonse: 65000, buy: 135000 },
    seoul: { name: "서울 평균(24평)", jeonse: 54000, buy: 108000 },
    metro: { name: "수도권 주요 역세권", jeonse: 40000, buy: 74000 },
  };

  const HOME_DENSE_NET_EDGES = [
    0, 3000, 6000, 9000, 12000, 15000, 18000, 21000, 24000, 27000, 30000,
    35000, 40000, 45000, 50000, 55000, 60000, 65000, 70000, 75000, 80000,
    85000, 90000, 95000, 100000, 110000, 120000, 130000, 140000,
  ];
  const HOME_SAVINGS_EDGES = [0, 100, 200, 300, 500, 700, 1000];
  const HOME_GROSS_EDGES = [4000, 6000, 7500, 8500, 10000, 13000, 16000, 20000, 25000];
  const HOME_DSR_EDGES = [10000, 20000, 30000, 40000, 50000, 60000, 75000, 90000, 110000, 140000];
  const HOME_P40 = 12384;
  const HOME_P50 = 15460;
  const HOME_P70 = 25920;
  const HOME_P90 = 57595;
  const HOME_SINGLE_P25 = 1087;
  const HOME_SINGLE_P50 = 8100;
  const HOME_SINGLE_MEAN = 19601;
  const HOME_SINGLE_P75 = 23421;
  const HOME_SINGLE_P90 = 50890;

  function homeFmtCompactAsset(man) {
    if (man === 0) return "0";
    const sign = man < 0 ? "-" : "";
    const abs = Math.abs(Math.round(man));
    if (abs < 10000) return sign + abs.toLocaleString("ko-KR") + "만";
    const hundredths = Math.round(abs / 100);
    const whole = Math.floor(hundredths / 100);
    const frac = hundredths % 100;
    if (frac === 0) return sign + whole + "억";
    if (frac % 10 === 0) return sign + whole + "." + (frac / 10) + "억";
    return sign + whole + "." + String(frac).padStart(2, "0") + "억";
  }

  function homeFmtEditorialMan(man) {
    const abs = Math.abs(Math.round(man));
    const sign = man < 0 ? "-" : "";
    if (abs === 0) return "0원";
    const eok = Math.floor(abs / 10000);
    const rem = abs % 10000;
    if (eok === 0) return sign + rem.toLocaleString("ko-KR") + "만 원";
    if (rem === 0) return sign + eok.toLocaleString("ko-KR") + "억 원";
    return sign + eok.toLocaleString("ko-KR") + "억 " + rem.toLocaleString("ko-KR") + "만 원";
  }

  function homeFmtEok2(man) {
    const hundredths = Math.round(Math.abs(man) / 100);
    const whole = Math.floor(hundredths / 100);
    const frac = String(hundredths % 100).padStart(2, "0");
    return whole + "." + frac + "억";
  }

  function homeFmtAllocRange(lo, hi, openLow, pct) {
    const round10 = (v) => Math.round(v / 10) * 10;
    const loS = round10((lo * pct) / 100);
    const hiS = hi === null ? null : round10((hi * pct) / 100);
    if (openLow && hiS !== null) {
      return hiS >= 10000
        ? "~" + homeFmtCompactAsset(hiS) + " 원"
        : "~" + hiS.toLocaleString("ko-KR") + "만 원";
    }
    if (hiS !== null) {
      if (hiS >= 10000) return homeFmtCompactAsset(loS) + "~" + homeFmtCompactAsset(hiS) + " 원";
      return loS.toLocaleString("ko-KR") + "만~" + hiS.toLocaleString("ko-KR") + "만 원";
    }
    return loS >= 10000
      ? homeFmtCompactAsset(loS) + " 원 이상"
      : loS.toLocaleString("ko-KR") + "만 원 이상";
  }

  function homeBandOn(edges, val) {
    let k = 0;
    while (k < edges.length && edges[k] <= val) k += 1;
    const lo = k > 0 ? edges[k - 1] : null;
    const hi = k < edges.length ? edges[k] : null;
    return { lo, hi };
  }

  function homeFmtMoneyBandMan(band) {
    if (band.lo !== null && band.hi !== null) {
      return homeFmtCompactAsset(band.lo) + "~" + homeFmtCompactAsset(band.hi) + " 원";
    }
    if (band.lo !== null) return homeFmtCompactAsset(band.lo) + " 원 이상";
    if (band.hi !== null) return "~" + homeFmtCompactAsset(band.hi) + " 원";
    return "산출 중";
  }

  function homeDenseNetBand(combinedNet) {
    let tier = "Growth";
    let tierRange = "하위 40% 구간";
    let tierBounds = [null, HOME_P40];
    if (combinedNet >= HOME_P90) {
      tier = "Premier";
      tierRange = "상위 10% 구간";
      tierBounds = [HOME_P90, null];
    } else if (combinedNet >= HOME_P70) {
      tier = "Prime";
      tierRange = "상위 11~30% 구간";
      tierBounds = [HOME_P70, HOME_P90];
    } else if (combinedNet >= HOME_P40) {
      tier = "Stable";
      tierRange = "상위 31~60% 구간";
      tierBounds = [HOME_P40, HOME_P70];
    }

    const minGap = 1500;
    const internal = HOME_DENSE_NET_EDGES.filter(
      (e) =>
        (tierBounds[0] === null || e - tierBounds[0] >= minGap) &&
        (tierBounds[1] === null || tierBounds[1] - e >= minGap),
    );
    let lo = 0;
    let hi = null;
    if (tierBounds[0] === null && tierBounds[1] !== null) {
      const cuts = internal.concat([tierBounds[1]]);
      const clamped = Math.min(combinedNet, tierBounds[1] - 1);
      let k = 0;
      while (k < cuts.length && cuts[k] <= clamped) k += 1;
      lo = k > 0 ? cuts[k - 1] : 0;
      hi = cuts[Math.min(k, cuts.length - 1)];
    } else if (tierBounds[0] !== null && tierBounds[1] !== null) {
      const cuts = [tierBounds[0]].concat(internal, [tierBounds[1]]);
      const clamped = Math.max(tierBounds[0], Math.min(combinedNet, tierBounds[1] - 1));
      let k = 0;
      while (k < cuts.length && cuts[k] <= clamped) k += 1;
      const idx = Math.min(Math.max(0, k - 1), cuts.length - 2);
      lo = cuts[idx];
      hi = cuts[idx + 1];
    } else {
      const cuts = [tierBounds[0]].concat(internal);
      const clamped = Math.max(tierBounds[0], combinedNet);
      let k = 0;
      while (k < cuts.length && cuts[k] <= clamped) k += 1;
      const idx = Math.max(0, k - 1);
      lo = cuts[idx];
      hi = idx + 1 < cuts.length ? cuts[idx + 1] : null;
    }

    const openLow = lo <= 0;
    const mid = hi !== null ? Math.round((lo + hi) / 2) : lo + 15000;
    const full =
      hi !== null
        ? openLow
          ? "~" + homeFmtCompactAsset(hi) + " 원"
          : homeFmtCompactAsset(lo) + "~" + homeFmtCompactAsset(hi) + " 원"
        : homeFmtCompactAsset(lo) + " 원 이상";
    const short =
      hi !== null
        ? openLow
          ? "~" + homeFmtCompactAsset(hi)
          : homeFmtCompactAsset(lo) + "~" + homeFmtCompactAsset(hi)
        : homeFmtCompactAsset(lo) + "+";
    return { tier, tierRange, lo, hi, openLow, mid, full, short };
  }

  function homeGaugePctCouple(mid) {
    const lerp = (x, x0, x1, y0, y1) =>
      x1 <= x0 ? y1 : Math.round(y0 + ((Math.max(0, Math.min(x - x0, x1 - x0)) * (y1 - y0)) / (x1 - x0)));
    if (mid <= 0) return 10;
    if (mid < HOME_P40) return lerp(mid, 0, HOME_P40, 12, 40);
    if (mid < HOME_P50) return lerp(mid, HOME_P40, HOME_P50, 40, 50);
    if (mid < HOME_P70) return lerp(mid, HOME_P50, HOME_P70, 50, 70);
    if (mid < HOME_P90) return lerp(mid, HOME_P70, HOME_P90, 70, 88);
    return lerp(mid, HOME_P90, HOME_P90 + 100000, 88, 95);
  }

  function homeApplyGauge(svg, peerPct, userPct, peerLabel, userLabel) {
    if (!svg) return;
    const toX = (p) => Math.round(8 + (Math.max(5, Math.min(95, p)) * 344) / 100);
    const peerX = toX(peerPct);
    const userX = toX(userPct);
    const fillW = Math.max(6, userX - 8);
    let peerLblX = Math.max(56, Math.min(304, peerX));
    let userLblX = Math.max(56, Math.min(304, userX));
    if (Math.abs(userLblX - peerLblX) < 114) {
      const mid = Math.round((peerLblX + userLblX) / 2);
      if (userX >= peerX) {
        peerLblX = Math.max(52, mid - 58);
        userLblX = Math.min(308, peerLblX + 116);
        peerLblX = Math.max(52, userLblX - 116);
      } else {
        userLblX = Math.max(52, mid - 58);
        peerLblX = Math.min(308, userLblX + 116);
        userLblX = Math.max(52, peerLblX - 116);
      }
    }
    const fill = one("[data-g-fill]", svg);
    const tick = one("[data-g-tick]", svg);
    const dot = one("[data-g-dot]", svg);
    const peerEl = one("[data-g-peer]", svg);
    const userEl = one("[data-g-user]", svg);
    if (fill) fill.setAttribute("width", String(fillW));
    if (tick) tick.setAttribute("x", String(peerX));
    if (dot) dot.setAttribute("cx", String(userX));
    if (peerEl) {
      peerEl.setAttribute("x", String(peerLblX));
      peerEl.textContent = peerLabel;
    }
    if (userEl) {
      userEl.setAttribute("x", String(userLblX));
      userEl.textContent = userLabel;
    }
  }

  function homeEstSingleGrossMan(monthlyMan) {
    const annual = Math.max(0, monthlyMan) * 12;
    const mult = monthlyMan < 350 ? 114 : monthlyMan < 550 ? 118 : monthlyMan < 850 ? 123 : 128;
    return Math.round(((annual * mult) / 100) / 10) * 10;
  }

  function homeTasisTopPercent(grossMan, basis) {
    const cuts =
      basis === "all"
        ? [
            [8920, 10],
            [6350, 20],
            [5005, 30],
            [3420, 50],
            [2050, 70],
            [780, 90],
          ]
        : [
            [10319, 10],
            [7850, 20],
            [6395, 30],
            [5380, 40],
            [4608, 50],
            [3920, 60],
            [3360, 70],
            [2880, 80],
            [2473, 90],
          ];
    for (const [cut, top] of cuts) {
      if (grossMan >= cut) return top;
    }
    return 95;
  }

  function homeSinglePercentile(netMan) {
    const pts = [
      [0, 10],
      [HOME_SINGLE_P25, 25],
      [HOME_SINGLE_P50, 50],
      [HOME_SINGLE_P75, 75],
      [HOME_SINGLE_P90, 90],
      [90000, 96],
    ];
    if (netMan <= 0) return 10;
    for (let i = 1; i < pts.length; i += 1) {
      const [x0, y0] = pts[i - 1];
      const [x1, y1] = pts[i];
      if (netMan <= x1) {
        return Math.round(y0 + ((netMan - x0) * (y1 - y0)) / (x1 - x0));
      }
    }
    return 96;
  }

  function homeSavingsBand(monthlyMan) {
    const b = homeBandOn(HOME_SAVINGS_EDGES, monthlyMan);
    const label =
      b.lo !== null && b.hi !== null
        ? (b.lo === 0 ? "0~" : b.lo.toLocaleString("ko-KR") + "만~") + b.hi.toLocaleString("ko-KR") + "만 원"
        : b.lo !== null
          ? b.lo.toLocaleString("ko-KR") + "만 원 이상"
          : "0원 미만";
    const accum = (months) => {
      if (b.lo !== null && b.hi !== null) {
        return homeFmtEok2(b.lo * months).replace("억", "") + "~" + homeFmtEok2(b.hi * months);
      }
      if (b.lo !== null) return homeFmtEok2(b.lo * months) + "+";
      return "0억";
    };
    return { lo: b.lo, hi: b.hi, label, accum1y: accum(12), accum3y: accum(36) };
  }

  function homeRateBand(rate) {
    if (rate < 10) return { label: "0~10%", obj: "0~10%를", mid: 5, badge: "평균 대비 형성권" };
    if (rate < 20) return { label: "10~20%", obj: "10~20%를", mid: 15, badge: "평균 대비 형성권" };
    if (rate < 30) return { label: "20~30%", obj: "20~30%를", mid: 25, badge: "전국 평균권 (27.3%)" };
    if (rate < 40) return { label: "30~40%", obj: "30~40%를", mid: 35, badge: "▲ 평균(27.3%) 상회" };
    if (rate < 50) return { label: "40~50%", obj: "40~50%를", mid: 45, badge: "▲ 상위 고저축(40%+)" };
    return { label: "50% 이상", obj: "50% 이상을", mid: 58, badge: "▲ 상위 고저축(40%+)" };
  }

  function homeQualifyBadge(el, status) {
    if (!el) return;
    el.className =
      status === "couple"
        ? "ed-tint-badge ed-badge-green"
        : status === "solo"
          ? "ed-tint-badge"
          : status === "watch"
            ? "ed-tint-badge ed-badge-amber"
            : "ed-tint-badge ed-badge-gray";
    el.textContent =
      status === "couple"
        ? "2인 합산 적격"
        : status === "solo"
          ? "1인 소득 특례 적격"
          : status === "watch"
            ? "순자산 경계 확인"
            : "상한 초과";
  }

  function initHome() {
    const meNetInput = one('[data-sim-input="me_net"]');
    const partnerNetInput = one('[data-sim-input="partner_net"]');
    const meInput = one('[data-sim-input="me"]');
    const partnerInput = one('[data-sim-input="partner"]');
    const rateInput = one('[data-sim-input="rate"]');
    const meNetOut = one('[data-sim-out="me_net"]');
    const partnerNetOut = one('[data-sim-out="partner_net"]');
    const meOut = one('[data-sim-out="me"]');
    const partnerOut = one('[data-sim-out="partner"]');
    const rateOut = one('[data-sim-out="rate"]');
    const sumOut = one("[data-sim-sum]");
    const privacyTip = one("[data-sim-privacy-tip]");
    const barLabel = one("[data-sim-bar-label]");
    const noteOut = one("[data-sim-note]");
    const ctaLink = one("[data-sim-cta]");

    let activeMode = "verified";
    let activeView = "couple";
    let activeRegion = "mapo";
    let activeTasisBasis = "full";

    const updateSim = () => {
      if (!meInput || !partnerInput || !rateInput) return;
      const readNum = (el, fallback) => {
        if (!el) return fallback;
        const v = Number(el.value);
        return Number.isFinite(v) ? v : fallback;
      };
      const meNet = readNum(meNetInput, 16000);
      const partnerNet = readNum(partnerNetInput, 16000);
      const me = readNum(meInput, 420);
      const partner = readNum(partnerInput, 380);
      const rate = readNum(rateInput, 40);

      const combinedNet = meNet + partnerNet;
      const combinedIncome = me + partner;
      const combinedSaving = Math.round((combinedIncome * rate) / 100);
      const meSaving = Math.round((me * rate) / 100);
      const meSpend = Math.max(0, me - meSaving);

      if (meNetOut) meNetOut.textContent = homeFmtEditorialMan(meNet);
      if (partnerNetOut) partnerNetOut.textContent = homeFmtEditorialMan(partnerNet);
      if (meOut) meOut.textContent = me.toLocaleString("ko-KR") + "만 원";
      if (partnerOut) partnerOut.textContent = partner.toLocaleString("ko-KR") + "만 원";
      if (rateOut) rateOut.textContent = rate + "%";

      const fmtSumNet = (v) => (v === 0 ? "0원" : homeFmtCompactAsset(v));
      if (sumOut) {
        sumOut.textContent =
          activeView === "couple"
            ? "합산 순자산 " +
              fmtSumNet(combinedNet) +
              " · 월 실수령 " +
              combinedIncome.toLocaleString("ko-KR") +
              "만 · 월 저축 " +
              combinedSaving.toLocaleString("ko-KR") +
              "만"
            : "내 순자산 " +
              fmtSumNet(meNet) +
              " · 월 실수령 " +
              me.toLocaleString("ko-KR") +
              "만 · 월 저축 " +
              meSaving.toLocaleString("ko-KR") +
              "만";
      }
      if (privacyTip) {
        privacyTip.textContent =
          activeView === "couple"
            ? "내·상대 개별 숫자는 비공개로 가려지고, 실제 리포트에는 넓은 합산 구간만 열려요."
            : activeMode === "verified"
              ? "간편인증 1인 리포트는 원본 금액을 즉시 소거하고 내 분위·구간과 공공 확인 결과만 나에게 보여줘요."
              : "무료 계산 1인 리포트는 내 순자산·저축률·TASIS 근로소득 분위를 나만 보는 화면으로 정리해요.";
      }
      if (barLabel) {
        barLabel.textContent =
          activeView === "couple"
            ? "실제 2인 결혼 준비 리포트 미리보기 · 아래로 스크롤해 전체 항목을 보세요"
            : "실제 1인 자산 리포트 미리보기 · 아래로 스크롤해 전체 항목을 보세요";
      }

      // === 1. Update 2-Person Couple Report Preview ===
      const dense = homeDenseNetBand(combinedNet);
      const isVer = activeMode === "verified";
      const bVer = one("[data-sim-c-badge-verified]");
      const bFree = one("[data-sim-c-badge-free]");
      const bPub = one("[data-sim-c-badge-pub]");
      if (bVer) bVer.hidden = !isVer;
      if (bFree) bFree.hidden = isVer;
      if (bPub) bPub.hidden = isVer;

      const cHeroVal = one("[data-sim-c-hero-val]");
      const cTier = one("[data-sim-c-tier]");
      const cHeroLead = one("[data-sim-c-hero-lead]");
      const cHeroAccent = one("[data-sim-c-hero-accent]");
      if (cHeroVal) cHeroVal.textContent = dense.full;
      if (cTier) cTier.textContent = dense.tier;

      const savBand = homeSavingsBand(combinedSaving);
      const diffMed = dense.mid - HOME_P50;
      if (cHeroLead && cHeroAccent) {
        if (diffMed >= 1500) {
          cHeroLead.textContent = dense.tierRange + "이에요 · 동일 연령대 중앙값(1.55억)보다 ";
          cHeroAccent.textContent = "약 +" + homeFmtCompactAsset(diffMed) + " 높은 구간이에요";
        } else if (diffMed <= -1500) {
          cHeroLead.textContent = dense.tierRange + "이에요 · 동일 연령대 중앙값(1.55억)까지 ";
          cHeroAccent.textContent = "약 " + homeFmtCompactAsset(Math.abs(diffMed)) + " 남았어요 (3년 저축 +" + savBand.accum3y + ")";
        } else {
          cHeroLead.textContent = dense.tierRange + "이에요 · 동일 연령대 중앙값(1.55억)과 ";
          cHeroAccent.textContent = "나란한 안정 출발선이에요";
        }
      }
      homeApplyGauge(
        one("[data-sim-c-gauge]"),
        50,
        homeGaugePctCouple(dense.mid),
        "연령 중앙 1.55억",
        "우리 " + dense.short,
      );

      // Policy Loans & DSR
      const loTh = Math.min(me, partner);
      const hiTh = Math.max(me, partner);
      const loGross = homeEstSingleGrossMan(loTh);
      const hiGross = homeEstSingleGrossMan(hiTh);
      const combinedGross = loGross + hiGross;
      const grossBand = homeBandOn(HOME_GROSS_EDGES, combinedGross);

      const capStatus = (capMan) => {
        if (dense.lo > capMan) return "above";
        if (dense.hi !== null && dense.hi <= capMan) return "within";
        return "near";
      };
      const qualify = (coupleOk, soloOk, assetSt) => {
        if (!coupleOk && !soloOk) return "exceeds";
        if (assetSt === "above") return "exceeds";
        if (assetSt === "near") return "watch";
        return coupleOk ? "couple" : "solo";
      };
      const beotQ = qualify(combinedGross <= 7500, loGross <= 5000, capStatus(34500));
      const didimQ = qualify(combinedGross <= 8500, loGross <= 6000, capStatus(51100));
      const bogQ = qualify(combinedGross <= 8500, loGross <= 7000, "within");
      const newbQ = qualify(combinedGross <= 20000 && hiGross <= 13000, false, capStatus(51100));

      homeQualifyBadge(one('[data-sim-loan="beotimmok"]'), beotQ);
      homeQualifyBadge(one('[data-sim-loan="didimdol"]'), didimQ);
      homeQualifyBadge(one('[data-sim-loan="bogeumjari"]'), bogQ);
      homeQualifyBadge(one('[data-sim-loan="newborn"]'), newbQ);
      const beotRateEl = one('[data-sim-loan-rate="beotimmok"]');
      if (beotRateEl) {
        beotRateEl.textContent =
          beotQ === "solo" ? "최대 2.5억 · 연 2.20~3.60%" : "최대 2.5억 · 연 1.90~3.30%";
      }
      const soloUnlocked = beotQ === "solo" || didimQ === "solo" || bogQ === "solo";
      const soloBadge = one("[data-sim-c-solo-badge]");
      if (soloBadge) soloBadge.hidden = !soloUnlocked;

      const grossEl = one("[data-sim-c-gross]");
      if (grossEl) grossEl.textContent = homeFmtMoneyBandMan(grossBand);

      const recTitleEl = one("[data-sim-c-rec-title]");
      if (recTitleEl) {
        if (didimQ === "couple" || didimQ === "solo") {
          recTitleEl.textContent = "1순위 추천 · 신혼전용 디딤돌 구입자금 (최대 3.2억)";
        } else if (beotQ === "couple" || beotQ === "solo") {
          recTitleEl.textContent = "1순위 추천 · 신혼전용 버팀목 전세자금 (수도권 최대 2.5억)";
        } else if (bogQ === "couple" || bogQ === "solo" || bogQ === "watch") {
          recTitleEl.textContent = "1순위 추천 · 보금자리론 생애최초·신혼 (최대 4.2억 · 순자산 무제한)";
        } else if (newbQ === "couple" || newbQ === "watch") {
          recTitleEl.textContent = "1순위 추천 · 출산 계획 연계 신생아 특례 (최대 4.0억 · 주택 9억 이하)";
        } else {
          recTitleEl.textContent = "1순위 추천 · 시중은행 5년 주기형 주담대 (스트레스 DSR 3단계 최적화)";
        }
      }

      const dsrAnnualCap = Math.round(combinedGross * 0.4);
      const periodicMan = Math.min(300000, Math.round((dsrAnnualCap * 10000) / 673.8));
      const variableMan = Math.min(300000, Math.round((dsrAnnualCap * 10000) / 814.5));
      const pBand = homeBandOn(HOME_DSR_EDGES, periodicMan);
      const vBand = homeBandOn(HOME_DSR_EDGES, variableMan);
      const dsrPerEl = one("[data-sim-c-dsr-periodic]");
      const dsrVarEl = one("[data-sim-c-dsr-variable]");
      if (dsrPerEl) dsrPerEl.textContent = homeFmtMoneyBandMan(pBand);
      if (dsrVarEl) dsrVarEl.textContent = homeFmtMoneyBandMan(vBand);
      const dsrMidMan =
        pBand.lo !== null && pBand.hi !== null
          ? Math.round((pBand.lo + pBand.hi) / 2)
          : pBand.lo !== null
            ? pBand.lo + 5000
            : 25000;

      // Housing Reality (2026 Regions)
      const reg = COUPLE_REGIONS_2026[activeRegion] || COUPLE_REGIONS_2026.mapo;
      const ownCap = Math.max(1500, Math.round(dense.mid * 0.85));
      const jeonseLoanCap = Math.min(35000, Math.max(15000, dsrMidMan));
      const buyLoanCap = Math.max(20000, dsrMidMan);
      const jPct = Math.min(100, Math.max(6, Math.round((ownCap / reg.jeonse) * 100)));
      const bPct = Math.min(100, Math.max(4, Math.round((ownCap / reg.buy) * 100)));
      const jNeed = Math.max(0, reg.jeonse - ownCap);
      const bNeed = Math.max(0, reg.buy - ownCap);

      const cHousH = one("[data-sim-c-housing-h]");
      if (cHousH) {
        if (ownCap + buyLoanCap >= reg.buy && ownCap >= Math.round(reg.buy * 0.28)) {
          cHousH.innerHTML = reg.name + "에서<br>24평 매매·전세 모두 사정권이에요";
        } else if (ownCap + jeonseLoanCap >= reg.jeonse) {
          cHousH.innerHTML = reg.name + "에서<br>전세 24평까지 바로 가능해요";
        } else {
          cHousH.innerHTML = reg.name + " 진입을 위해<br>전세대출·종잣돈 보강을 병행해요";
        }
      }
      const cJMeta = one("[data-sim-c-jeonse-meta]");
      const cJPct = one("[data-sim-c-jeonse-pct]");
      const cJBar = one("[data-sim-c-jeonse-bar]");
      if (cJMeta) {
        cJMeta.textContent =
          jNeed === 0
            ? "예상 필요 ~" + formatShortEokSim(reg.jeonse) + " 원 · 대출 없이 자기자본 충당 가능"
            : "예상 필요 ~" + formatShortEokSim(reg.jeonse) + " 원 · 전세대출 ~" + formatShortEokSim(jNeed) + " 필요";
      }
      if (cJPct) cJPct.textContent = jPct + "% 준비됨";
      if (cJBar) cJBar.setAttribute("width", String(Math.round((320 * jPct) / 100)));

      const cBMeta = one("[data-sim-c-buy-meta]");
      const cBPct = one("[data-sim-c-buy-pct]");
      const cBBar = one("[data-sim-c-buy-bar]");
      if (cBMeta) {
        cBMeta.textContent =
          bNeed <= buyLoanCap
            ? "예상 필요 ~" + formatShortEokSim(reg.buy) + " 원 · 주기형 주담대 ~" + formatShortEokSim(bNeed) + " 활용 가능"
            : "예상 필요 ~" + formatShortEokSim(reg.buy) + " 원 · 대출 외 추가 자금 ~" + formatShortEokSim(bNeed - buyLoanCap) + " 필요";
      }
      if (cBPct) cBPct.textContent = bPct + "% 준비됨";
      if (cBBar) cBBar.setAttribute("width", String(Math.round((320 * bPct) / 100)));

      // Liquidity 80 / 10 / 10
      const cA80 = one("[data-sim-c-alloc-80]");
      const cA10a = one("[data-sim-c-alloc-10a]");
      const cA10b = one("[data-sim-c-alloc-10b]");
      const alloc80 = homeFmtAllocRange(dense.lo, dense.hi, dense.openLow, 80);
      const alloc10 = homeFmtAllocRange(dense.lo, dense.hi, dense.openLow, 10);
      if (cA80) cA80.textContent = alloc80;
      if (cA10a) cA10a.textContent = alloc10;
      if (cA10b) cA10b.textContent = alloc10;

      // Couple Cashflow
      const rBand = homeRateBand(rate);
      const cRateObj = one("[data-sim-c-rate-obj]");
      const cVsLead = one("[data-sim-c-vs-lead]");
      const cVsAccent = one("[data-sim-c-vs-accent]");
      const cSplitMeta = one("[data-sim-c-split-meta]");
      const cSplitSav = one("[data-sim-c-split-sav]");
      const cSplitSpend = one("[data-sim-c-split-spend]");
      const cBand = one("[data-sim-band]");
      const cRate = one("[data-sim-c-rate]");
      const cAccum1y = one("[data-sim-c-accum1y]");
      const cSpendShare = one("[data-sim-c-spend-share]");
      const cSpendSub = one("[data-sim-c-spend-sub]");
      const cRateBadge = one("[data-sim-c-rate-badge]");
      const cRateVal = one("[data-sim-c-rate-val]");
      const cRateBar = one("[data-sim-c-rate-bar]");
      const cAccum3y = one("[data-sim-c-accum3y]");
      const cCleanBox = one("[data-sim-c-clean-box]");
      const cAct2 = one("[data-sim-c-action2]");

      if (cRateObj) cRateObj.textContent = rBand.obj;
      if (cVsLead && cVsAccent) {
        if (rBand.mid >= 31) {
          cVsLead.textContent = "전국 가구 평균(27.3%)보다 ";
          cVsAccent.textContent = "약 " + (rBand.mid - 27) + "%p 더 높아요";
        } else if (rBand.mid >= 24) {
          cVsLead.textContent = "전국 가구 평균(27.3%)과 ";
          cVsAccent.textContent = "비슷한 균형 구간이에요";
        } else {
          cVsLead.textContent = "전국 가구 평균(27.3%) 대비 ";
          cVsAccent.textContent = "고정 지출 비중을 먼저 점검해 보세요";
        }
      }
      const cSpendPct = 100 - rBand.mid;
      const cSavW = Math.max(16, Math.min(341, Math.round((357 * rBand.mid) / 100)));
      if (cSplitMeta) cSplitMeta.textContent = "저축 약 " + rBand.mid + "% · 지출 약 " + cSpendPct + "%";
      if (cSplitSav) cSplitSav.setAttribute("width", String(cSavW));
      if (cSplitSpend) {
        cSplitSpend.setAttribute("x", String(cSavW + 3));
        cSplitSpend.setAttribute("width", String(Math.max(0, 360 - (cSavW + 3))));
      }
      if (cBand) cBand.textContent = savBand.label;
      if (cRate) cRate.textContent = rBand.label;
      if (cAccum1y) cAccum1y.textContent = "현재 속도면 1년간 +" + savBand.accum1y + " 추가";
      if (cSpendShare) cSpendShare.textContent = "실수령의 약 " + cSpendPct + "%";
      if (cSpendSub) {
        cSpendSub.textContent = isVer
          ? "연말정산 카드·현금영수증 및 고정 이체 반영"
          : "직접 입력한 월 지출 및 고정 이체 반영";
      }
      if (cRateBadge) cRateBadge.textContent = rBand.badge;
      if (cRateVal) cRateVal.textContent = rBand.label;
      if (cRateBar) cRateBar.setAttribute("width", String(Math.max(8, Math.round((320 * rBand.mid) / 100))));
      if (cAccum3y) cAccum3y.textContent = "3년간 +" + savBand.accum3y + " 규모의 주거·결혼 자금";
      if (cCleanBox) cCleanBox.hidden = !isVer;
      if (cAct2) {
        cAct2.textContent =
          "월 " + savBand.label + " 저축 흐름에서 주거용과 예식·비상금 계좌를 나누면 예산 초과를 막을 수 있어요.";
      }

      // === 2. Update 1-Person Private Report Preview (mirrors templates/private.html) ===
      const singlePct = homeSinglePercentile(meNet);
      const topPct = Math.max(5, Math.min(95, Math.round((100 - singlePct) / 5) * 5));
      const mBadge = one("[data-sim-m-badge]");
      const mHead = one("[data-sim-m-headline]");
      const mHeroVal = one("[data-sim-m-hero-val]");
      const mHeroLead = one("[data-sim-m-hero-lead]");
      const mHeroAccent = one("[data-sim-m-hero-accent]");

      let bracketLabel = "1인 ~0.11억 구간";
      let brLo = 0;
      let brHi = HOME_SINGLE_P25;
      let brOpenLow = true;
      if (singlePct >= 90) {
        bracketLabel = "1인 상위 10%(5.09억+) 구간";
        brLo = HOME_SINGLE_P90;
        brHi = null;
        brOpenLow = false;
      } else if (singlePct >= 75) {
        bracketLabel = "1인 2.34~5.09억 구간";
        brLo = HOME_SINGLE_P75;
        brHi = HOME_SINGLE_P90;
        brOpenLow = false;
      } else if (singlePct >= 50) {
        bracketLabel = "1인 0.81~2.34억 구간";
        brLo = HOME_SINGLE_P50;
        brHi = HOME_SINGLE_P75;
        brOpenLow = false;
      } else if (singlePct >= 25) {
        bracketLabel = "1인 0.11~0.81억 구간";
        brLo = HOME_SINGLE_P25;
        brHi = HOME_SINGLE_P50;
        brOpenLow = false;
      }

      if (isVer) {
        if (mBadge) mBadge.textContent = "나만 보는 1인 분석";
        if (mHead) mHead.textContent = "나의 현재 순자산 위치는";
        if (mHeroVal) mHeroVal.textContent = "상위 " + topPct + "%";
        if (mHeroLead) mHeroLead.textContent = bracketLabel + " · ";
        if (mHeroAccent) {
          mHeroAccent.textContent =
            singlePct >= 75
              ? "1인 평균(1.96억)을 크게 웃돌아요"
              : singlePct >= 50
                ? "1인 중앙값(0.81억) 이상 구간이에요"
                : "자산을 본격적으로 넓혀가는 구간이에요";
        }
        homeApplyGauge(one("[data-sim-m-gauge]"), 50, singlePct, "1인 중앙 0.81억", "내 위치 상위 " + topPct + "%");
      } else {
        if (mBadge) mBadge.textContent = "상위 " + topPct + "%";
        if (mHead) mHead.textContent = "나의 현재 순자산은";
        if (mHeroVal) mHeroVal.textContent = homeFmtEditorialMan(meNet);
        if (mHeroLead) mHeroLead.textContent = "상위 " + topPct + "% 수준이에요 · 1인 평균(1.96억)보다 ";
        if (mHeroAccent) {
          mHeroAccent.textContent =
            meNet >= HOME_SINGLE_MEAN + 10
              ? "+" + homeFmtEditorialMan(Math.round((meNet - HOME_SINGLE_MEAN) / 10) * 10) + " 많아요"
              : meNet >= HOME_SINGLE_P50
                ? "1인 중앙값을 웃돌아요"
                : "차근차근 자산을 쌓아가는 구간이에요";
        }
        const mUserShort = meNet >= 10000 ? "나 " + homeFmtCompactAsset(meNet) : "나 상위 " + topPct + "%";
        homeApplyGauge(one("[data-sim-m-gauge]"), 50, singlePct, "1인 중앙 0.81억", mUserShort);
      }

      // 1-Person Cashflow + TASIS / Verified Clean Pass
      const mCfKicker = one("[data-sim-m-cf-kicker]");
      const mCfH = one("[data-sim-m-cf-h]");
      const mCfSubLead = one("[data-sim-m-cf-sub-lead]");
      const mCfSubAccent = one("[data-sim-m-cf-sub-accent]");
      const mSplitLeft = one("[data-sim-m-split-left]");
      const mSplitRight = one("[data-sim-m-split-right]");
      const mSplitSav = one("[data-sim-m-split-sav]");
      const mSplitSpend = one("[data-sim-m-split-spend]");
      const mR1T = one("[data-sim-m-r1-title]");
      const mR1S = one("[data-sim-m-r1-sub]");
      const mR1A = one("[data-sim-m-r1-amt]");
      const mR1P = one("[data-sim-m-r1-pct]");
      const mR2T = one("[data-sim-m-r2-title]");
      const mR2S = one("[data-sim-m-r2-sub]");
      const mR2A = one("[data-sim-m-r2-amt]");
      const mR2P = one("[data-sim-m-r2-pct]");
      const mCmpTitle = one("[data-sim-m-cmp-title]");
      const mCmpLbl = one("[data-sim-m-cmp-lbl]");
      const mCmpBadge = one("[data-sim-m-cmp-badge]");
      const mCmpRate = one("[data-sim-m-cmp-rate]");
      const mCmpBar = one("[data-sim-m-cmp-bar]");
      const mCmpPre = one("[data-sim-m-cmp-pre]");
      const mCmpStrong = one("[data-sim-m-cmp-strong]");
      const mCmpSuf = one("[data-sim-m-cmp-suf]");
      const mTasisBox = one("[data-sim-m-tasis]");
      const mCleanBox = one("[data-sim-m-clean-box]");

      if (isVer) {
        if (mCfKicker) mCfKicker.textContent = "1인 가구 현금흐름 · 저축 기준";
        if (mCfH) mCfH.innerHTML = "1인 평균 저축 여력은 39%<br>수준으로 집계돼요";
        if (mCfSubLead) mCfSubLead.textContent = "원본 소득·지출은 즉시 소거되어 ";
        if (mCfSubAccent) mCfSubAccent.textContent = "KOSIS 1인 가구 평균 기준선으로 보여 드려요";
        if (mSplitLeft) mSplitLeft.textContent = "1인 월 처분가능 평균";
        if (mSplitRight) mSplitRight.textContent = "278만 원";
        if (mSplitSav) mSplitSav.setAttribute("width", "139");
        if (mSplitSpend) {
          mSplitSpend.setAttribute("x", "142");
          mSplitSpend.setAttribute("width", "218");
        }
        if (mR1T) mR1T.textContent = "1인 평균 월 저축 여력";
        if (mR1S) mR1S.textContent = "연간 약 +1,308만 원 축적 기준";
        if (mR1A) mR1A.textContent = "109만 원";
        if (mR1P) mR1P.textContent = "39%";
        if (mR2T) mR2T.textContent = "1인 평균 월 소비지출";
        if (mR2S) mR2S.textContent = "1인 자산 비중: 금융 34.1% · 실물 65.9%";
        if (mR2A) mR2A.textContent = "169만 원";
        if (mR2P) mR2P.textContent = "61%";
        if (mCmpTitle) mCmpTitle.textContent = "국가통계 저축률 기준선";
        if (mCmpLbl) mCmpLbl.textContent = "1인 평균 저축률";
        if (mCmpBadge) mCmpBadge.textContent = "KOSIS 기준";
        if (mCmpRate) mCmpRate.textContent = "39%";
        if (mCmpBar) mCmpBar.setAttribute("width", "125");
        if (mCmpPre) mCmpPre.textContent = "상대와 함께 마친 2인 합산 리포트에서는 ";
        if (mCmpStrong) mCmpStrong.textContent = "두 사람의 실제 3개년 합산 저축률과 월 순저축 구간";
        if (mCmpSuf) mCmpSuf.textContent = "을 바로 확인할 수 있어요.";
        if (mTasisBox) mTasisBox.hidden = true;
        if (mCleanBox) mCleanBox.hidden = false;
      } else {
        const spendPct = 100 - rate;
        const savW = Math.max(16, Math.min(341, Math.round((357 * rate) / 100)));
        if (mCfKicker) mCfKicker.textContent = "월 현금흐름 · 저축 체력";
        if (mCfH) mCfH.innerHTML = "월 소득의 " + rate + "%를<br>저축하고 있어요";
        if (mCfSubLead && mCfSubAccent) {
          if (rate > 27) {
            mCfSubLead.textContent = "전국 평균(27.3%)보다 ";
            mCfSubAccent.textContent = (rate - 27) + "%p 더 높아요";
          } else if (rate >= 25) {
            mCfSubLead.textContent = "전국 평균(27.3%)과 ";
            mCfSubAccent.textContent = "비슷한 수준이에요";
          } else {
            mCfSubLead.textContent = "전국 평균(27.3%) 대비 ";
            mCfSubAccent.textContent = "지출 비중이 높은 편이에요";
          }
        }
        if (mSplitLeft) mSplitLeft.textContent = "내 월 실수령액";
        if (mSplitRight) mSplitRight.textContent = homeFmtEditorialMan(me);
        if (mSplitSav) mSplitSav.setAttribute("width", String(savW));
        if (mSplitSpend) {
          mSplitSpend.setAttribute("x", String(savW + 3));
          mSplitSpend.setAttribute("width", String(Math.max(0, 360 - (savW + 3))));
        }
        if (mR1T) mR1T.textContent = "월 저축·투자";
        if (mR1S) mR1S.textContent = "현재 속도면 1년간 +" + homeFmtEditorialMan(meSaving * 12) + " 추가";
        if (mR1A) mR1A.textContent = homeFmtEditorialMan(meSaving);
        if (mR1P) mR1P.textContent = rate + "%";
        if (mR2T) mR2T.textContent = "월 소비·지출";
        if (mR2S) mR2S.textContent = "고정이체 · 카드·생활비 합산";
        if (mR2A) mR2A.textContent = homeFmtEditorialMan(meSpend);
        if (mR2P) mR2P.textContent = spendPct + "%";
        if (mCmpTitle) mCmpTitle.textContent = "또래 대비 저축률 비교";
        if (mCmpLbl) mCmpLbl.textContent = "내 저축률";
        if (mCmpBadge) mCmpBadge.textContent = rate >= 45 ? "상위 고저축" : rate >= 30 ? "평균 상회" : "형성 구간";
        if (mCmpRate) mCmpRate.textContent = rate + "%";
        if (mCmpBar) mCmpBar.setAttribute("width", String(Math.max(8, Math.round((320 * rate) / 100))));
        if (mCmpPre) mCmpPre.textContent = "지금의 저축률을 유지하면 ";
        if (mCmpStrong) mCmpStrong.textContent = "3년간 +" + homeFmtEditorialMan(meSaving * 36) + " 규모의 결혼·주거 종잣돈";
        if (mCmpSuf) mCmpSuf.textContent = "을 혼자서도 더 쌓을 수 있어요.";
        if (mTasisBox) mTasisBox.hidden = false;
        if (mCleanBox) mCleanBox.hidden = true;

        const grossMan = homeEstSingleGrossMan(me);
        const tGross = one("[data-sim-m-tasis-gross]");
        const tBasis = one("[data-sim-m-tasis-basis]");
        const tTop = one("[data-sim-m-tasis-top]");
        if (tGross) tGross.textContent = homeFmtEditorialMan(grossMan);
        if (tBasis) {
          tBasis.textContent =
            activeTasisBasis === "all"
              ? "전체 근로소득자(중위 3,420만 원) 기준"
              : "1년 만근 직장인(중위 4,608만 원) 기준";
        }
        if (tTop) tTop.textContent = String(homeTasisTopPercent(grossMan, activeTasisBasis));
      }

      // 1-Person Recommended Budget Allocation (80/10/10)
      const mAllocEye = one("[data-sim-m-alloc-eyebrow]");
      const mAlloc80 = one("[data-sim-m-alloc-80]");
      const mAlloc10a = one("[data-sim-m-alloc-10a]");
      const mAlloc10b = one("[data-sim-m-alloc-10b]");
      const mAct1T = one("[data-sim-m-act1-t]");
      const mAct1B = one("[data-sim-m-act1-b]");
      const mAct2B = one("[data-sim-m-act2-b]");

      if (isVer) {
        if (mAllocEye) mAllocEye.textContent = bracketLabel + " 기준";
        const a80 = homeFmtAllocRange(brLo, brHi, brOpenLow, 80);
        const a10 = homeFmtAllocRange(brLo, brHi, brOpenLow, 10);
        if (mAlloc80) mAlloc80.textContent = a80;
        if (mAlloc10a) mAlloc10a.textContent = a10;
        if (mAlloc10b) mAlloc10b.textContent = a10;
        if (mAct1T) mAct1T.textContent = "2인 합산 리포트에서 주택 예산 확정";
        if (mAct1B) mAct1B.textContent = "두 사람의 합산 저축 체력과 순자산 구간을 기준으로 전세·매매 한도를 맞춰 보세요.";
        if (mAct2B) mAct2B.textContent = "주거 기여분(80%), 예식·혼수(10%), 비상금(10%) 계좌를 미리 나누면 예산 초과를 막을 수 있어요.";
      } else {
        const basisMan = meNet > 0 ? meNet : Math.max(HOME_SINGLE_P25, meSaving * 36);
        const r10 = (v) => Math.round(v / 10) * 10;
        if (mAllocEye) {
          mAllocEye.textContent =
            meNet > 0
              ? "내 순자산 " + homeFmtEditorialMan(meNet) + " 기준"
              : "3년 예상 저축 " + homeFmtEditorialMan(basisMan) + " 기준";
        }
        const a80 = homeFmtEditorialMan(r10((basisMan * 80) / 100));
        const a10 = homeFmtEditorialMan(r10((basisMan * 10) / 100));
        if (mAlloc80) mAlloc80.textContent = a80;
        if (mAlloc10a) mAlloc10a.textContent = a10;
        if (mAlloc10b) mAlloc10b.textContent = a10;
        if (mAct1T) mAct1T.textContent = "청년·신혼 주거 정책자금 조건 확인";
        if (mAct1B) mAct1B.textContent = "상대와 합산하기 전 내 소득·순자산 구간에서 가능한 우대 한도를 확인해 보세요.";
        if (mAct2B) {
          mAct2B.textContent =
            "월 " + homeFmtEditorialMan(meSaving) + " 저축액 중 주거용과 예식·비상금 계좌를 미리 분리하면 목표 관리가 훨씬 쉬워져요.";
        }
      }
    };

    for (const input of [meNetInput, partnerNetInput, meInput, partnerInput, rateInput]) {
      if (input) input.addEventListener("input", updateSim);
    }

    const viewBtns = all("[data-home-view]");
    const viewPanels = all("[data-view-panel]");
    const partnerControls = all("[data-partner-control]");
    for (const btn of viewBtns) {
      btn.addEventListener("click", () => {
        activeView = btn.dataset.homeView || "couple";
        for (const b of viewBtns) {
          const active = b === btn;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-selected", active ? "true" : "false");
        }
        for (const p of viewPanels) {
          const show = p.dataset.viewPanel === activeView;
          p.hidden = !show;
          if (show) p.scrollTop = 0;
        }
        for (const c of partnerControls) {
          c.classList.toggle("is-partner-dim", activeView === "mine");
        }
        updateSim();
      });
    }

    const modeBtns = all("[data-home-mode]");
    for (const btn of modeBtns) {
      btn.addEventListener("click", () => {
        activeMode = btn.dataset.homeMode || "verified";
        for (const b of modeBtns) b.classList.toggle("is-active", b === btn);
        if (noteOut) {
          noteOut.textContent = activeMode === "verified"
            ? "2인 커플 할인(1인당 4,950원) · 파트너 미참여 시 4,000원 자동 환불"
            : "가계금융복지조사 공표통계 기준 · 가입 없음";
        }
        if (ctaLink) {
          ctaLink.href = activeMode === "verified" ? "./start.html?mode=verified" : "./start.html?mode=free";
          ctaLink.textContent = activeMode === "verified"
            ? "간편인증 시작 · " + btn.textContent.split("·")[1].trim()
            : "무료 계산 시작 · 0원";
          ctaLink.classList.toggle("wp-btn-orange", activeMode === "verified");
          ctaLink.classList.toggle("wp-btn-dark", activeMode !== "verified");
        }
        updateSim();
      });
    }

    const regionBtns = all("[data-sim-region]");
    for (const btn of regionBtns) {
      btn.addEventListener("click", () => {
        activeRegion = btn.dataset.simRegion || "mapo";
        for (const b of regionBtns) b.classList.toggle("is-on", b === btn);
        updateSim();
      });
    }

    const tasisBtns = all("[data-sim-tasis-btn]");
    for (const btn of tasisBtns) {
      btn.addEventListener("click", () => {
        activeTasisBasis = btn.dataset.simTasisBtn || "full";
        for (const b of tasisBtns) b.classList.toggle("is-on", b === btn);
        updateSim();
      });
    }

    const records = [
      {
        icon: "./icon-doc.png",
        see: "최근 3개년 세후 소득 평균",
        wipe: "연도별 · 개인별 원본 금액",
      },
      {
        icon: "./icon-chart.png",
        see: "연말정산 지출 · 건보료 기반 저축 여력",
        wipe: "개별 카드 · 현금영수증 내역",
      },
      {
        icon: "./icon-shield.png",
        see: "국세 · 지방세 · 건보료 체납 여부",
        wipe: "민간 신용점수 · 대출 조회 없음",
      },
      {
        icon: "./icon-home.png",
        see: "보유 주택 여부 · 공시가격 구간",
        wipe: "상세 주소 · 등기 원본 정보",
      },
    ];
    const recBtns = all("[data-record-tab]");
    const recIcon = one("[data-record-icon]");
    const recSee = one("[data-record-see]");
    const recWipe = one("[data-record-wipe]");
    for (const btn of recBtns) {
      btn.addEventListener("click", () => {
        const idx = Number(btn.dataset.recordTab) || 0;
        const item = records[idx] || records[0];
        for (const b of recBtns) {
          const active = b === btn;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-selected", active ? "true" : "false");
        }
        if (recIcon) recIcon.src = item.icon;
        if (recSee) recSee.textContent = item.see;
        if (recWipe) recWipe.textContent = item.wipe;
      });
    }

    const steps = [
      { title: "01 · 방 열기 · 동의", desc: "1회 결제로 두 자리를 열고 조회 항목에 동의해요." },
      { title: "02 · 휴대폰 승인", desc: "카톡·네이버·PASS 앱에서 본인 서명을 승인해요." },
      { title: "03 · 내 결과 봉인", desc: "내 결과를 먼저 확인하고 구간 토큰으로 봉인해요." },
      { title: "04 · 카톡 초대 · 공개", desc: "상대도 마치면 합산 리포트가 동시에 열려요." },
    ];
    const stepBtns = all("[data-step-tab]");
    const stepFill = one("[data-step-fill]");
    const stepTitle = one("[data-step-title]");
    const stepDesc = one("[data-step-desc]");
    for (const btn of stepBtns) {
      btn.addEventListener("click", () => {
        const idx = Number(btn.dataset.stepTab) || 0;
        const item = steps[idx] || steps[0];
        for (const b of stepBtns) {
          const active = b === btn;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-selected", active ? "true" : "false");
        }
        if (stepFill) stepFill.dataset.step = String(idx);
        if (stepTitle) stepTitle.textContent = item.title;
        if (stepDesc) stepDesc.textContent = item.desc;
      });
    }

    const trustCards = all("[data-trust-card]");
    for (const card of trustCards) {
      card.addEventListener("click", () => {
        for (const c of trustCards) c.classList.toggle("is-active", c === card);
      });
    }

    updateSim();
  }

  function boot() {
    const notice = one("[data-cookie-notice]");
    if (notice) notice.hidden = true;
    const ackBtn = one("[data-action=\"ack-cookie\"]");
    if (ackBtn) {
      ackBtn.addEventListener("click", () => {
        try { localStorage.setItem(COOKIE_ACK_KEY, "1"); } catch {}
        if (notice) notice.hidden = true;
      });
    }
    initHome();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot);
  else boot();
})();
