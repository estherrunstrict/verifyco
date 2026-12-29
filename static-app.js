(() => {
  "use strict";
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));

  const DEFAULT_LIVE_API_ORIGIN = "https://riverside-pitch-observer-futures.trycloudflare.com";
  let approveTicker = null;
  let approveAutoTimer = null;
  let joinStoryTimer = null;
  let joinStoryBound = false;
  let staticWebOnlyLocked = false;
  let staticHandoffUrl = null;
  let staticCloseTimer = null;
  let staticVisBound = false;

  function isStaticInAppWebView() {
    const ua = navigator.userAgent || "";
    return /KAKAOTALK|NAVER\(inapp|Instagram|FBAN|FBAV|Line\/|DaumApps/i.test(ua);
  }

  function closeStaticInAppBrowser() {
    const ua = navigator.userAgent || "";
    if (/KAKAOTALK/i.test(ua)) {
      if (/iPad|iPhone|iPod/i.test(ua)) {
        window.location.href = ["kakaoweb", "closeBrowser"].join("://");
      } else {
        window.location.href = ["kakaotalk", "inappbrowser/close"].join("://");
      }
      window.setTimeout(() => {
        try { window.close(); } catch {}
      }, 150);
      return;
    }
    if (/NAVER\(inapp/i.test(ua)) {
      window.location.href = "naversearchapp://inappbrowser?action=close";
      return;
    }
    try { window.close(); } catch {}
  }

  function scheduleStaticInAppClose() {
    if (staticCloseTimer !== null) clearTimeout(staticCloseTimer);
    staticCloseTimer = window.setTimeout(() => {
      staticCloseTimer = null;
      closeStaticInAppBrowser();
    }, 750);
    if (!staticVisBound) {
      staticVisBound = true;
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") {
          if (staticCloseTimer !== null) {
            clearTimeout(staticCloseTimer);
            staticCloseTimer = null;
          }
          window.setTimeout(closeStaticInAppBrowser, 160);
        }
      });
    }
  }

  function openStaticExternalBrowser(manualTap) {
    const extUrl = staticHandoffUrl || window.location.href;
    const ua = navigator.userAgent || "";
    try {
      sessionStorage.setItem("verify:webonly_handed_off", "1");
    } catch {}
    if (/KAKAOTALK/i.test(ua)) {
      window.location.href = ["kakaotalk", "web/openExternal?url=" + encodeURIComponent(extUrl)].join("://");
      scheduleStaticInAppClose();
      return true;
    }
    if (/Android/i.test(ua)) {
      const stripped = extUrl.replace(/^https?:\/\//i, "");
      const scheme = /^https:/i.test(extUrl) ? "https" : "http";
      window.location.href =
        "intent://" +
        stripped +
        "#Intent;scheme=" +
        scheme +
        ";S.browser_fallback_url=" +
        encodeURIComponent(extUrl) +
        ";end";
      scheduleStaticInAppClose();
      return true;
    }
    if (manualTap && /iPhone|iPad|iPod/i.test(ua) && /^https:\/\//i.test(extUrl)) {
      window.location.href = extUrl.replace(/^https:\/\//i, "x-safari-https://");
      window.setTimeout(async () => {
        const ok = await writeClipboard(extUrl);
        const note = one("[data-webonly-copied]");
        if (note && ok) note.hidden = false;
      }, 450);
      return true;
    }
    return false;
  }

  function enforceStaticWebOnlyGate() {
    if (!isStaticInAppWebView()) return false;
    if (!staticHandoffUrl) staticHandoffUrl = window.location.href;
    staticWebOnlyLocked = true;
    let alreadyHandedOff = false;
    try {
      alreadyHandedOff = sessionStorage.getItem("verify:webonly_handed_off") === "1";
      history.replaceState(null, "", location.pathname + location.search);
    } catch {}
    const mainEl = one("#fp-app");
    if (mainEl) {
      mainEl.replaceChildren();
      mainEl.hidden = true;
    }
    const gate = one("[data-webonly-gate]");
    if (gate) gate.hidden = false;
    if (alreadyHandedOff) {
      window.setTimeout(closeStaticInAppBrowser, 80);
    }
    return true;
  }
  let liveApiOrigin = null;
  let liveBackendPromise = null;
  let state = {
    mode: "SELF_TYPED",
    partnerA: null,
    mine: null,
    rawMine: null,
    tasisGrossMan: 5800,
    tasisMode: "full",
    inviteUrl: "",
    authMethod: "kakao",
    hasWetax: false,
    approveStep: 1,
    approveTotal: 2,
    approveStartedAt: 0,
  };

  function estimateGrossAnnualMan(monthlyTakeHomeMan) {
    if (monthlyTakeHomeMan <= 0) return 0;
    const factor = monthlyTakeHomeMan >= 700 ? 1.24 : monthlyTakeHomeMan >= 450 ? 1.18 : 1.13;
    return Math.round(monthlyTakeHomeMan * 12 * factor);
  }

  function estimateTasisTopPct(grossMan, mode) {
    const pts = mode === "all"
      ? [[13200, 5], [9600, 10], [6500, 20], [5000, 30], [3400, 50], [2200, 70], [1000, 90]]
      : [[15500, 5], [11300, 10], [8000, 20], [6200, 30], [4400, 50], [3100, 70], [2200, 90]];
    if (grossMan >= pts[0][0]) return pts[0][1];
    for (let i = 0; i < pts.length - 1; i++) {
      const [hiG, hiP] = pts[i];
      const [loG, loP] = pts[i + 1];
      if (grossMan >= loG) {
        const t = (grossMan - loG) / Math.max(1, hiG - loG);
        return Math.max(1, Math.round(loP - t * (loP - hiP)));
      }
    }
    return 95;
  }

  function renderTasisPreview() {
    const gross = state.tasisGrossMan || 5800;
    const mode = state.tasisMode || "full";
    const top = estimateTasisTopPct(gross, mode);
    const grossEl = one("[data-p1-tasis-gross]");
    const rankEl = one("[data-p1-tasis-rank]");
    const cohortEl = one("[data-p1-tasis-cohort]");
    if (grossEl) grossEl.textContent = formatKoreanMan(gross);
    if (rankEl) rankEl.textContent = "상위 " + top + "%";
    if (cohortEl) {
      cohortEl.textContent = mode === "all"
        ? "단기·중도입퇴사 포함 전체 근로소득자 2,107만 명 기준 (중앙값 3,400만 · 평균 4,515만)"
        : "상시 재직 1년 만근 직장인 1,423만 명 기준 (중앙값 4,400만 · 평균 5,302만)";
    }
    for (const b of all("[data-p1-tasis-mode]")) {
      b.classList.toggle("is-active", b.dataset.p1TasisMode === mode);
    }
  }

  function estimateCoupleMortgageLimitMan(annualGrossMan, ratePct) {
    if (annualGrossMan <= 0) return 0;
    const maxAnnualDebtService = annualGrossMan * 0.4;
    const r = ratePct / 100 / 12;
    const n = 360;
    const monthlyPmtFactor = (r * Math.pow(1 + r, n)) / (Math.pow(1 + r, n) - 1);
    return Math.round((maxAnnualDebtService / 12) / monthlyPmtFactor / 100) * 100;
  }

  function updateStaticMarriageSim() {
    const box = one("[data-r2-sim-box]");
    if (!box) return;
    const tierMid = Number(box.dataset.tierMid || "40000");
    const giftMan = Number(one("[data-s-sim-gift-input]", box)?.value || "0");
    const wedMan = Number(one("[data-s-sim-wed-input]", box)?.value || "5900");
    const giftValEl = one("[data-s-sim-gift-val]", box);
    const giftNoteEl = one("[data-s-sim-gift-note]", box);
    const wedValEl = one("[data-s-sim-wed-val]", box);
    const wedNoteEl = one("[data-s-sim-wed-note]", box);

    if (giftValEl) giftValEl.textContent = giftMan === 0 ? "0원" : formatKoreanMan(giftMan);
    if (giftNoteEl) {
      const taxable = Math.max(0, giftMan - 30000);
      const estTax = taxable <= 0 ? 0 : taxable <= 10000 ? Math.round(taxable * 0.1 * 0.97) : Math.round((1000 + (taxable - 10000) * 0.2) * 0.97);
      const afterNet = tierMid + giftMan;
      const capWarn = afterNet > 51100
        ? " · 증여 반영 시 디딤돌 자산상한(5.11억) 초과 가능(잔금·실행 시점 분산 점검)"
        : afterNet > 34500
          ? " · 증여 반영 시 버팀목 자산상한(3.45억) 초과 가능"
          : " · 정책자금 자산 상한 이내";
      giftNoteEl.textContent = estTax === 0
        ? "양가 합산 3.0억 혼인·기본공제 범위 내 예상 증여세 0원" + capWarn
        : "3.0억 공제 초과분 예상 증여세 약 " + formatKoreanMan(estTax) + " (신고세액공제 3% 반영)" + capWarn;
    }

    if (wedValEl) wedValEl.textContent = formatKoreanMan(wedMan) + (wedMan === 5900 ? " (평균)" : "");
    if (wedNoteEl) {
      const diff = 5900 - wedMan;
      wedNoteEl.textContent = diff > 0
        ? "평균 대비 +" + formatKoreanMan(diff) + " 절감 → 신혼집 자기자본 전환 가능"
        : diff < 0
          ? "평균 대비 " + formatKoreanMan(Math.abs(diff)) + " 추가 지출 → 주거 자기자본 감소분 점검"
          : "2026 평균(5,912만 원) 수준 · 주거 예산과 분리 관리 권장";
    }
  }

  function detectLiveBackend(forceRefresh) {
    if (forceRefresh && !liveApiOrigin) {
      liveBackendPromise = null;
    }
    if (liveBackendPromise) return liveBackendPromise;
    liveBackendPromise = (async () => {
      const candidates = [];
      const apiParam = new URLSearchParams(location.search).get("api");
      if (apiParam && /^https:\/\/[a-z0-9.-]+$/i.test(apiParam.trim())) {
        candidates.push(apiParam.trim().replace(/\/+$/, ""));
      }
      if (typeof window.FAIRPROVE_API_ORIGIN === "string" && window.FAIRPROVE_API_ORIGIN.trim()) {
        candidates.push(window.FAIRPROVE_API_ORIGIN.trim().replace(/\/+$/, ""));
      }
      try {
        const epCtrl = new AbortController();
        const epTid = setTimeout(() => epCtrl.abort(), 3500);
        const epRes = await fetch("./live-endpoint.json?t=" + Date.now(), {
          cache: "no-store",
          signal: epCtrl.signal,
        });
        clearTimeout(epTid);
        if (epRes.ok) {
          const epJson = await epRes.json();
          if (epJson && typeof epJson.api_origin === "string" && /^https:\/\/[a-z0-9.-]+$/i.test(epJson.api_origin.trim())) {
            candidates.push(epJson.api_origin.trim().replace(/\/+$/, ""));
          }
        }
      } catch {}
      candidates.push(DEFAULT_LIVE_API_ORIGIN);
      if (location.hostname === "127.0.0.1" || location.hostname === "localhost") {
        candidates.push("http://127.0.0.1:3000");
      }
      for (const origin of candidates) {
        try {
          const ctrl = new AbortController();
          const tid = setTimeout(() => ctrl.abort(), 6500);
          const res = await fetch(origin + "/api/health", { cache: "no-store", signal: ctrl.signal });
          clearTimeout(tid);
          if (res.ok) {
            liveApiOrigin = origin;
            const note = one("[data-live-backend-note]");
            if (note) note.textContent = "실시간 간편인증 서버 연결됨";
            return origin;
          }
        } catch {}
      }
      return null;
    })();
    return liveBackendPromise;
  }

  function stopApproveTicker() {
    if (approveTicker) {
      clearInterval(approveTicker);
      approveTicker = null;
    }
    if (approveAutoTimer) {
      clearTimeout(approveAutoTimer);
      approveAutoTimer = null;
    }
  }

  function stopJoinStory() {
    if (joinStoryTimer !== null) {
      clearTimeout(joinStoryTimer);
      joinStoryTimer = null;
    }
  }

  function showView(name) {
    if (name !== "approve") stopApproveTicker();
    if (name !== "join") stopJoinStory();
    const isEditorial = name === "preview" || name === "report";
    const isOnePage = name === "start" || name === "checkout" || name === "consent";
    document.body.dataset.page = isEditorial
      ? (name === "preview" ? "private" : "report")
      : name === "join"
        ? "join"
        : (isOnePage ? "start" : "flow");

    const flowHeader = one("[data-flow-header]");
    if (flowHeader) flowHeader.hidden = isEditorial;

    for (const v of all("[data-view]")) v.hidden = v.dataset.view !== name;
    const pill = one("[data-top-pill]");
    if (pill) {
      const map = {
        start: "2인 비공개",
        checkout: "1 / 4 · 결제",
        consent: "2 / 4 · 동의",
        identity: "3 / 4 · 본인확인",
        approve: "3 / 4 · 실측조회",
        join: "우리의 초대장",
        input: "무료 계산",
        invite: "카카오톡 초대",
      };
      pill.textContent = map[name] || "FairProve";
    }
    window.scrollTo(0, 0);
  }

  function parseMan(raw) {
    const cleaned = String(raw || "").replace(/[\s,]/g, "").replace(/^−/, "-");
    if (!/^-?\d+$/.test(cleaned)) return null;
    const n = Number(cleaned);
    return Number.isFinite(n) && n >= -100000000 && n <= 100000000 ? n : null;
  }

  function parseBirthDate(raw) {
    const digits = String(raw || "").replace(/[^0-9]/g, "");
    if (digits.length !== 8) return null;
    const year = Number(digits.slice(0, 4));
    const month = Number(digits.slice(4, 6));
    const day = Number(digits.slice(6, 8));
    if (year < 1900 || year > 2100 || month < 1 || month > 12 || day < 1 || day > 31) return null;
    const dt = new Date(Date.UTC(year, month - 1, day));
    if (dt.getUTCFullYear() !== year || dt.getUTCMonth() !== month - 1 || dt.getUTCDate() !== day) return null;
    return { year, month, day };
  }

  function setFieldError(form, name, msg) {
    const box = one('[data-field="' + name + '"]', form);
    const err = one('[data-error-for="' + name + '"]', form);
    const has = Boolean(msg);
    if (box) box.classList.toggle("has-error", has);
    if (err) {
      err.hidden = !has;
      if (has) err.textContent = msg;
    }
  }

  function updateIdentityReadiness(form) {
    if (!form) return;
    let count = 0;
    const nameVal = (form.elements.name.value || "").trim();
    const nameReady = one('[data-ready-for="name"]', form);
    if (nameVal.length >= 2) {
      count += 1;
      if (nameReady) { nameReady.textContent = "✓ 입력됨"; nameReady.hidden = false; }
    } else if (nameReady) nameReady.hidden = true;

    const bParsed = parseBirthDate(form.elements.birth_date.value);
    const bReady = one('[data-ready-for="birth_date"]', form);
    if (bParsed) {
      count += 1;
      if (bReady) {
        bReady.textContent = "✓ " + bParsed.year + "." + String(bParsed.month).padStart(2, "0") + "." + String(bParsed.day).padStart(2, "0");
        bReady.hidden = false;
      }
    } else if (bReady) bReady.hidden = true;

    const ph = (form.elements.phone.value || "").replace(/[^0-9]/g, "");
    const phOk = /^01[0-9]{8,9}$/.test(ph);
    const phReady = one('[data-ready-for="phone"]', form);
    if (phOk) {
      count += 1;
      if (phReady) {
        const mid = ph.length === 11 ? ph.slice(3, 7) : ph.slice(3, 6);
        phReady.textContent = "✓ " + ph.slice(0, 3) + "-" + mid + "-" + ph.slice(-4);
        phReady.hidden = false;
      }
    } else if (phReady) phReady.hidden = true;

    const counter = one("[data-id-readiness]", form);
    if (counter) counter.textContent = count === 3 ? "READY ✓" : count + " / 3";
  }

  function bucketNet(man) { return Math.round(man / 1000) * 1000; }
  function bucketFlow(man) { return Math.max(0, Math.round(man / 50) * 50); }

  function encodePayload(obj) {
    const json = JSON.stringify(obj);
    return btoa(unescape(encodeURIComponent(json))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function decodePayload(str) {
    try {
      const b64 = str.replace(/-/g, "+").replace(/_/g, "/");
      const json = decodeURIComponent(escape(atob(b64)));
      return JSON.parse(json);
    } catch {
      return null;
    }
  }

  function formatKoreanMan(man) {
    const neg = man < 0;
    const abs = Math.round(Math.abs(man));
    if (abs === 0) return "0원";
    const eok = Math.floor(abs / 10000);
    const rem = abs % 10000;
    const parts = [];
    if (eok > 0) parts.push(eok.toLocaleString("ko-KR") + "억");
    if (rem > 0) parts.push(rem.toLocaleString("ko-KR") + "만");
    return (neg ? "-" : "") + parts.join(" ") + " 원";
  }

  function formatShortEok(man) {
    const eok = man / 10000;
    if (Math.abs(eok) >= 1) return eok.toFixed(eok % 1 === 0 ? 0 : 1) + "억";
    return Math.round(man).toLocaleString("ko-KR") + "만";
  }

  function formatWonBand(man) {
    if (man < 0) return "0원 미만";
    if (man < 100) return "100만 원 미만";
    if (man < 200) return "100만~200만 원";
    if (man < 300) return "200만~300만 원";
    if (man < 500) return "300만~500만 원";
    if (man < 700) return "500만~700만 원";
    if (man < 1000) return "700만~1,000만 원";
    return "1,000만 원 이상";
  }

  const DENSE_NET_EDGES_MAN = [
    -10000, -5000, -2000, 0,
    3000, 6000, 9000, 12000, 15000, 18000, 21000, 24000, 27000, 30000,
    35000, 40000, 45000, 50000, 55000, 60000, 65000, 70000, 75000, 80000, 85000, 90000, 95000, 100000,
    110000, 120000, 130000, 140000, 150000, 160000, 170000, 180000, 190000, 200000,
    225000, 250000, 275000, 300000, 350000, 400000, 500000,
  ];

  function findDenseAssetBounds(man) {
    if (man < DENSE_NET_EDGES_MAN[0]) return [null, DENSE_NET_EDGES_MAN[0]];
    for (let i = 0; i < DENSE_NET_EDGES_MAN.length - 1; i++) {
      if (man < DENSE_NET_EDGES_MAN[i + 1]) {
        return [DENSE_NET_EDGES_MAN[i], DENSE_NET_EDGES_MAN[i + 1]];
      }
    }
    return [DENSE_NET_EDGES_MAN[DENSE_NET_EDGES_MAN.length - 1], null];
  }

  function formatBandEdge(man) {
    if (man === 0) return "0원";
    const neg = man < 0;
    const abs = Math.round(Math.abs(man));
    const sign = neg ? "-" : "";
    if (abs >= 10000) {
      if (abs % 10000 === 0) return sign + (abs / 10000).toLocaleString("ko-KR") + "억";
      if (abs % 1000 === 0) return sign + (abs / 10000).toFixed(1) + "억";
      return sign + (abs / 10000).toFixed(2) + "억";
    }
    return sign + abs.toLocaleString("ko-KR") + "만";
  }

  function formatAssetBand(man) {
    const [lo, hi] = findDenseAssetBounds(man);
    if (lo === null && hi !== null) return formatBandEdge(hi) + " 원 미만";
    if (lo !== null && hi === null) return formatBandEdge(lo) + " 원 이상";
    return formatBandEdge(lo) + "~" + formatBandEdge(hi) + " 원";
  }

  function assetBandMidpoint(man) {
    const [lo, hi] = findDenseAssetBounds(man);
    if (lo !== null && hi !== null) return Math.round((lo + hi) / 2);
    if (lo !== null) return lo + 25000;
    return Math.max(500, (hi || 0) - 2000);
  }

  function assetTierLabel(man) {
    if (man < 10000) return "BUILDING";
    if (man < 30000) return "GROWING";
    if (man < 60000) return "STABLE";
    return "ABUNDANT";
  }

  function formatRateBand(savings, income) {
    if (income <= 0 || savings <= 0) return "10% 미만";
    const pct = (savings / income) * 100;
    if (pct < 10) return "10% 미만";
    if (pct < 20) return "10~20%";
    if (pct < 30) return "20~30%";
    if (pct < 40) return "30~40%";
    if (pct < 50) return "40~50%";
    return "50% 이상";
  }

  function objParticle(str) {
    return String(str).endsWith("%") ? "를" : "을";
  }

  function estimateSingleTopPct(netMan) {
    if (netMan >= 40000) return 10;
    if (netMan >= 28000) return 20;
    if (netMan >= 20000) return 30;
    if (netMan >= 15000) return 40;
    if (netMan >= 10000) return 50;
    if (netMan >= 5000) return 65;
    if (netMan >= 1500) return 80;
    return 90;
  }

  function estimateCoupleTopPct(netMan) {
    if (netMan >= 90000) return 10;
    if (netMan >= 60000) return 20;
    if (netMan >= 42000) return 28;
    if (netMan >= 33500) return 45;
    if (netMan >= 20000) return 60;
    if (netMan >= 10000) return 75;
    return 85;
  }

  function setGaugeSvg(prefix, userPctFromLeft, peerPctFromLeft, peerLabel, userLabel) {
    const trackW = 344;
    const uClamped = Math.max(8, Math.min(94, userPctFromLeft));
    const pClamped = Math.max(12, Math.min(88, peerPctFromLeft));
    const fillW = Math.round((trackW * uClamped) / 100);
    const userX = 8 + fillW;
    const peerX = 8 + Math.round((trackW * pClamped) / 100);

    let peerLblX = Math.max(54, Math.min(306, peerX));
    let userLblX = Math.max(54, Math.min(306, userX));
    if (Math.abs(userLblX - peerLblX) < 88) {
      if (userX >= peerX) {
        peerLblX = Math.max(52, userLblX - 90);
        userLblX = Math.min(312, peerLblX + 90);
      } else {
        userLblX = Math.max(52, peerLblX - 90);
        peerLblX = Math.min(312, userLblX + 90);
      }
    }

    const fillEl = one("[" + prefix + "-gauge-fill]");
    const tickEl = one("[" + prefix + "-gauge-tick]");
    const dotEl = one("[" + prefix + "-gauge-dot]");
    const peerEl = one("[" + prefix + "-gauge-peer]");
    const userEl = one("[" + prefix + "-gauge-user]");
    if (fillEl) fillEl.setAttribute("width", String(fillW));
    if (tickEl) tickEl.setAttribute("x", String(peerX));
    if (dotEl) dotEl.setAttribute("cx", String(userX));
    if (peerEl) { peerEl.setAttribute("x", String(peerLblX)); peerEl.textContent = peerLabel; }
    if (userEl) { userEl.setAttribute("x", String(userLblX)); userEl.textContent = userLabel; }
  }

  function setSplitSvg(savAttr, spdAttr, savPct) {
    const clamped = Math.max(6, Math.min(94, Math.round(savPct)));
    const savW = Math.round((356 * clamped) / 100);
    const spdX = savW + 4;
    const spdW = Math.max(0, 360 - spdX);
    const savEl = one("[" + savAttr + "]");
    const spdEl = one("[" + spdAttr + "]");
    if (savEl) savEl.setAttribute("width", String(savW));
    if (spdEl) {
      spdEl.setAttribute("x", String(spdX));
      spdEl.setAttribute("width", String(spdW));
    }
  }

  function methodDisplayName(m) {
    if (m === "naver") return "네이버 간편인증";
    if (m === "pass") return "PASS 간편인증";
    return "카톡 간편인증";
  }

  function startApproveFlow() {
    state.approveStep = 1;
    state.approveTotal = state.hasWetax ? 3 : 2;
    state.approveStartedAt = Date.now();

    const box3 = one('[data-step-box="3"]');
    const reportMarker = one('[data-step-marker="report"]');
    if (box3) box3.hidden = !state.hasWetax;
    if (reportMarker) reportMarker.textContent = state.hasWetax ? "04" : "03";

    const methodEl = one("[data-approve-method-label]");
    if (methodEl) methodEl.textContent = methodDisplayName(state.authMethod);

    renderApproveStep();
    showView("approve");

    const timerEl = one("[data-agent-timer]");
    if (timerEl) timerEl.textContent = "00:00";
    approveTicker = setInterval(() => {
      const sec = Math.max(0, Math.floor((Date.now() - state.approveStartedAt) / 1000));
      const mm = String(Math.floor(sec / 60)).padStart(2, "0");
      const ss = String(sec % 60).padStart(2, "0");
      if (timerEl) timerEl.textContent = mm + ":" + ss;
    }, 1000);
  }

  function renderApproveStep() {
    const step = state.approveStep;
    const total = state.approveTotal;
    const title = one("[data-approve-title]");
    const lead = one("[data-approve-lead]");
    const agentState = one("[data-agent-state]");
    const counter = one("[data-approve-step-counter]");
    const confirmBtn = one("[data-approve-confirm]");
    const actionBox = one("[data-approve-action-box]");
    const finalBar = one("[data-approve-final-bar]");
    const meta = one("[data-approve-stepper-meta]");

    const setNode = (id, status, markerText, badgeText, badgeCls, logText) => {
      const box = one('[data-step-box="' + id + '"]');
      const marker = one('[data-step-marker="' + id + '"]');
      const badge = one('[data-step-badge="' + id + '"]');
      const shimmer = one('[data-step-shimmer="' + id + '"]');
      const logBox = one('[data-step-log="' + id + '"]');
      const logLine = one('[data-log-primary="' + id + '"]');
      if (box) box.className = "trace-node" + (status ? " " + status : "");
      if (marker && markerText) marker.textContent = markerText;
      if (badge) { badge.className = "chip " + badgeCls; badge.textContent = badgeText; }
      if (shimmer) shimmer.hidden = status !== "is-active";
      if (logBox) logBox.hidden = !status;
      if (logLine && logText) {
        logLine.className = "trace-log-line" + (status === "is-done" ? " is-ok" : "");
        logLine.textContent = logText;
      }
    };

    if (finalBar) finalBar.className = "stepper-bar";
    if (meta) meta.textContent = "3 / 4";
    if (actionBox) actionBox.hidden = false;

    if (approveAutoTimer) {
      clearTimeout(approveAutoTimer);
      approveAutoTimer = null;
    }

    if (step === 1) {
      if (agentState) agentState.textContent = "1단계 · 홈택스 소득·납세 확인";
      if (title) title.textContent = "1단계 공적자료 조회 중";
      if (lead) lead.textContent = "최근 3개년 홈택스 소득금액증명 및 납세 상태를 조회하고 있어요.";
      if (counter) counter.textContent = "1 / " + total + "단계 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = "2단계로 바로 진행"; }
      setNode("1", "is-active", "01", "조회 중", "chip-indigo", "→ 홈택스 3개년 소득금액증명 · 납세증명 조회 중");
      setNode("2", "", "02", "대기", "chip-gray", "");
      if (state.hasWetax) setNode("3", "", "03", "대기", "chip-gray", "");
      setNode("report", "", state.hasWetax ? "04" : "03", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 2; renderApproveStep(); }, 1200);
    } else if (step === 2) {
      if (agentState) agentState.textContent = "2단계 · 연말정산 지출 확인";
      if (title) title.textContent = "2단계 연말정산 실측 지출 확인 중";
      if (lead) lead.textContent = "연말정산 카드·현금영수증 지출과 건강보험료를 확인한 뒤 1인 자산 리포트가 열려요.";
      if (counter) counter.textContent = "2 / " + total + "단계 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = state.hasWetax ? "3단계로 바로 진행" : "1인 리포트 열기"; }
      setNode("1", "is-done", "✓", "완료", "chip-green", "✓ 최근 3년 소득금액증명 · 납세 상태 수신 완료");
      setNode("2", "is-active", "02", "조회 중", "chip-indigo", "→ 연말정산 3개년 카드·현금영수증·건보 조회 중");
      if (state.hasWetax) setNode("3", "", "03", "대기", "chip-gray", "");
      setNode("report", "", state.hasWetax ? "04" : "03", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 3; renderApproveStep(); }, 1200);
    } else if (step === 3 && state.hasWetax) {
      if (agentState) agentState.textContent = "3단계 · 위택스 주택 구간 확인";
      if (title) title.textContent = "3단계 보유 주택 구간 확인 중";
      if (lead) lead.textContent = "공시가격 구간만 환산하고 원본 주소는 즉시 메모리에서 소거해요.";
      if (counter) counter.textContent = "3 / 3단계 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = "1인 리포트 열기"; }
      setNode("1", "is-done", "✓", "완료", "chip-green", "✓ 최근 3년 소득금액증명 · 납세 상태 수신 완료");
      setNode("2", "is-done", "✓", "완료", "chip-green", "✓ 최근 3년 카드·현금영수증 · 건강보험 수신 완료");
      setNode("3", "is-active", "03", "조회 중", "chip-indigo", "→ 위택스 재산세 과세내역 조회 및 주소 소거 중");
      setNode("report", "", "04", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 4; renderApproveStep(); }, 1200);
    } else {
      if (agentState) agentState.textContent = "원본 메모리 소거 완료";
      if (title) title.textContent = "1인 자산 리포트를 정리하고 있어요";
      if (lead) lead.textContent = "원본 숫자와 주소를 Zeroize로 즉시 소거하고 있어요...";
      if (actionBox) actionBox.hidden = true;
      if (finalBar) finalBar.className = "stepper-bar is-active";
      if (meta) meta.textContent = "4 / 4";
      setNode("1", "is-done", "✓", "완료", "chip-green", "✓ 최근 3년 소득금액증명 · 납세 상태 수신 완료");
      setNode("2", "is-done", "✓", "완료", "chip-green", "✓ 최근 3년 카드·현금영수증 · 건강보험 수신 완료");
      if (state.hasWetax) setNode("3", "is-done", "✓", "완료", "chip-green", "✓ 위택스 재산세 조회 · 원본 주소 소거 완료");
      setNode("report", "is-active", state.hasWetax ? "04" : "03", "생성 중", "chip-indigo", "");
      approveAutoTimer = setTimeout(() => {
        const net = state.hasWetax ? 26000 : 18000;
        const inc = 450;
        const spd = 200;
        state.mine = { m: "VERIFIED", nb: bucketNet(net), ib: bucketFlow(inc), sb: bucketFlow(spd), wb: 150, hw: state.hasWetax ? 1 : 0 };
        state.rawMine = { net, inc, spd, verified: true };
        openPersonalPreview();
      }, 600);
    }
  }

  function openPersonalPreview() {
    stopApproveTicker();
    const raw = state.rawMine || { net: 18000, inc: 420, spd: 190, verified: false };
    const net = raw.net;
    const inc = Math.max(1, raw.inc);
    const spd = Math.max(0, raw.spd);
    const sav = Math.max(0, inc - spd);
    const ratePct = Math.min(95, Math.max(0, Math.round((sav / inc) * 100)));
    const topPct = estimateSingleTopPct(net);
    const diffVsMean = net - 16600;

    one("[data-p1-mode-pill]").textContent = raw.verified ? "3개년 공적실측 · 나만 열람" : "나만 보는 1인 분석";
    one("[data-p1-hero-val]").textContent = formatKoreanMan(net);
    one("[data-p1-hero-lead]").textContent = "상위 " + topPct + "% 수준이에요 · 1인 평균(1.66억)보다 ";
    one("[data-p1-hero-accent]").textContent = diffVsMean >= 0
      ? "+" + formatKoreanMan(diffVsMean) + " 많아요"
      : formatKoreanMan(Math.abs(diffVsMean)) + " 적어요";

    setGaugeSvg("data-p1", 100 - topPct, 54, "1인 평균 1.66억", "나 " + formatShortEok(net));

    one("[data-p1-cf-line1]").textContent = "월 소득의 " + ratePct + "%를";
    const rateDiff = ratePct - 27;
    one("[data-p1-cf-lead]").textContent = "1인 가구 평균 흑자율(27%)보다 ";
    one("[data-p1-cf-accent]").textContent = rateDiff >= 0
      ? rateDiff + "%p 더 높아요"
      : Math.abs(rateDiff) + "%p 낮아요";

    one("[data-p1-inc-val]").textContent = formatKoreanMan(inc);
    setSplitSvg("data-p1-split-sav", "data-p1-split-spd", ratePct);

    one("[data-p1-sav-amt]").textContent = formatKoreanMan(sav);
    one("[data-p1-sav-pct]").textContent = ratePct + "%";
    one("[data-p1-sav-sub]").textContent = sav > 0
      ? "현재 속도면 1년간 +" + formatKoreanMan(sav * 12) + " 추가"
      : "지출 구조를 먼저 점검하면 저축 여력이 생겨요";

    one("[data-p1-spd-amt]").textContent = formatKoreanMan(spd);
    one("[data-p1-spd-pct]").textContent = Math.max(0, 100 - ratePct) + "%";
    one("[data-p1-spd-sub]").textContent = spd <= 175
      ? "1인 평균 소비(169만 원) 수준으로 탄탄하게 관리 중"
      : "고정비·변동비를 함께 점검하면 저축률을 더 높일 수 있어요";

    one("[data-p1-cmp-badge]").textContent = ratePct >= 45 ? "상위 20%" : ratePct >= 30 ? "평균 이상" : "관리 시작";
    one("[data-p1-cmp-rate]").textContent = ratePct + "%";
    const cmpBar = one("[data-p1-cmp-bar]");
    if (cmpBar) cmpBar.setAttribute("width", String(Math.round((320 * Math.min(95, ratePct)) / 100)));

    const safeBase = Math.max(2000, net);
    one("[data-p1-alloc-eyebrow]").textContent = net > 0
      ? "내 순자산 " + formatKoreanMan(net) + " 기준"
      : "목표 기초 순자산 2,000만 원 기준";
    one("[data-p1-alloc-80]").textContent = formatKoreanMan(Math.round(safeBase * 0.8));
    one("[data-p1-alloc-10a]").textContent = formatKoreanMan(Math.round(safeBase * 0.1));
    one("[data-p1-alloc-10b]").textContent = formatKoreanMan(Math.round(safeBase * 0.1));

    const p1Own = Math.max(1000, Math.round(Math.max(0, net) * 0.85));
    const p1JPct = Math.min(100, Math.max(5, Math.round((p1Own / 65000) * 100)));
    const p1BPct = Math.min(100, Math.max(4, Math.round((p1Own / 135000) * 100)));
    if (one("[data-p1-jeonse-pct]")) one("[data-p1-jeonse-pct]").textContent = p1JPct + "% 준비됨";
    if (one("[data-p1-buy-pct]")) one("[data-p1-buy-pct]").textContent = p1BPct + "% 준비됨";
    if (one("[data-p1-jeonse-meta]")) {
      const jNeed = Math.max(0, 65000 - p1Own);
      one("[data-p1-jeonse-meta]").textContent = jNeed === 0
        ? "예상 필요 ~6.5억 원 · 자기자본 충당 가능"
        : "예상 필요 ~6.5억 원 · 대출 ~" + formatShortEok(jNeed) + " 필요";
    }

    const cleanApp = one("[data-p1-clean-appendix]");
    if (cleanApp) cleanApp.hidden = !raw.verified;
    const housingCard = one("[data-pf-housing-card]");
    if (housingCard) housingCard.hidden = !state.hasWetax;

    state.tasisGrossMan = estimateGrossAnnualMan(inc);
    state.tasisMode = "full";
    renderTasisPreview();

    const sealBtn = one("[data-seal-token]");
    if (sealBtn) {
      sealBtn.textContent = state.partnerA
        ? "내 결과 봉인하고 2인 합산 리포트 열기"
        : "내 결과 봉인하고 상대 초대하기";
    }
    // Zeroize raw personal numbers immediately after rendering personal preview DOM
    state.rawMine = null;
    showView("preview");
  }

  function showCombinedReport(opts) {
    const combNet = opts.combNet;
    const combInc = Math.max(100, opts.combInc);
    const combSpd = Math.max(0, opts.combSpd);
    const combSav = Math.max(0, combInc - combSpd);
    const rateBand = formatRateBand(combSav, combInc);
    const ratePctEst = Math.min(90, Math.max(8, Math.round((combSav / combInc) * 100)));
    const topPct = estimateCoupleTopPct(combNet);
    const midNet = assetBandMidpoint(combNet);
    const diffPeer = midNet - 33500;

    one("[data-r2-mode-chip]").textContent = opts.verified
      ? "간편인증 실측 · 직접 입력 0개"
      : "추정(공표통계 기반)";
    one("[data-r2-hero-val]").textContent = formatAssetBand(combNet);
    one("[data-r2-tier]").textContent = assetTierLabel(combNet);
    one("[data-r2-hero-lead]").textContent = "상위 " + topPct + "% 구간이에요 · 또래 가구 평균(3.35억)보다 ";
    one("[data-r2-hero-accent]").textContent = diffPeer >= 0
      ? "약 +" + formatKoreanMan(diffPeer) + " 많아요"
      : "약 " + formatKoreanMan(Math.abs(diffPeer)) + " 차이나요";

    setGaugeSvg("data-r2", 100 - topPct, 54, "또래 평균 3.35억", "우리 " + formatShortEok(midNet));

    one("[data-r2-rate-obj]").textContent = rateBand + objParticle(rateBand);
    one("[data-r2-cf-lead]").textContent = "30대 맞벌이 평균(38%) 대비 ";
    one("[data-r2-cf-accent]").textContent = ratePctEst >= 38
      ? "약 +" + (ratePctEst - 38) + "%p 높은 저축 체력이에요"
      : "지출 예산 합의로 더 높일 수 있어요";

    one("[data-r2-inc-band]").textContent = formatWonBand(combInc);
    setSplitSvg("data-r2-split-sav", "data-r2-split-spd", ratePctEst);

    one("[data-r2-sav-band]").textContent = "월 " + formatWonBand(combSav);
    one("[data-r2-rate-txt]").textContent = rateBand;
    one("[data-r2-accum-note]").textContent = "현재 구간 유지 시 1년간 약 +" + formatKoreanMan(Math.max(1200, combSav * 12)) + " 축적";
    one("[data-r2-spd-band]").textContent = "월 " + formatWonBand(combSpd);

    one("[data-r2-cmp-badge]").textContent = ratePctEst >= 45 ? "상위 20%권" : ratePctEst >= 35 ? "안정 구간" : "점검 권장";
    one("[data-r2-cmp-rate]").textContent = rateBand;
    const cmpBar = one("[data-r2-cmp-bar]");
    if (cmpBar) cmpBar.setAttribute("width", String(Math.round((320 * Math.min(92, ratePctEst)) / 100)));

    one("[data-r2-alloc-eyebrow]").textContent = "합산 순자산 구간(" + formatAssetBand(combNet) + ") 중심값 기준";
    one("[data-r2-alloc-80]").textContent = formatKoreanMan(Math.round(midNet * 0.8));
    one("[data-r2-alloc-10a]").textContent = formatKoreanMan(Math.round(midNet * 0.1));
    one("[data-r2-alloc-10b]").textContent = formatKoreanMan(Math.round(midNet * 0.1));

    const r2Own = Math.max(1500, Math.round(midNet * 0.85));
    const r2JPct = Math.min(100, Math.max(6, Math.round((r2Own / 65000) * 100)));
    const r2BPct = Math.min(100, Math.max(4, Math.round((r2Own / 135000) * 100)));
    if (one("[data-r2-jeonse-pct]")) one("[data-r2-jeonse-pct]").textContent = r2JPct + "% 준비됨";
    if (one("[data-r2-buy-pct]")) one("[data-r2-buy-pct]").textContent = r2BPct + "% 준비됨";
    if (one("[data-r2-jeonse-meta]")) {
      const jNeed = Math.max(0, 65000 - r2Own);
      one("[data-r2-jeonse-meta]").textContent = jNeed === 0
        ? "예상 필요 ~6.5억 원 · 대출 없이 자기자본 충당 가능"
        : "예상 필요 ~6.5억 원 · 전세대출 ~" + formatShortEok(jNeed) + " 필요";
    }

    const estGross = estimateGrossAnnualMan(combInc);
    const grossLo = Math.max(2000, Math.floor((estGross * 0.9) / 500) * 500);
    const grossHi = Math.ceil((estGross * 1.1) / 500) * 500;
    const grossBandEl = one("[data-r2-gross-band]");
    if (grossBandEl) grossBandEl.textContent = formatShortEok(grossLo) + " ~ " + formatShortEok(grossHi);

    const soloBadge = one("[data-r2-solo-badge]");
    if (soloBadge) soloBadge.hidden = !(estGross > 7500 && estGross <= 13000);

    const beoOk = midNet <= 34500 && estGross <= 10000;
    const didOk = midNet <= 51100 && estGross <= 10000;
    const bogOk = estGross <= 10000;
    const newOk = midNet <= 51100 && estGross <= 20000;

    const loanTitle = one("[data-r2-loan-title]");
    const loanDesc = one("[data-r2-loan-desc]");
    if (loanTitle && loanDesc) {
      if (didOk || beoOk) {
        loanTitle.textContent = beoOk ? "신혼전용 버팀목 · 디딤돌 적격 구간" : "신혼전용 디딤돌 우선 활용 구간";
        loanDesc.textContent = "2026.10.19 시행 1인 소득 특례(맞벌이 한쪽 소득 7,500만/8,500만 이하 시 부부합산 최대 1억 허용)까지 함께 대조해 보세요.";
      } else if (newOk) {
        loanTitle.textContent = "출산 계획 시 신생아 특례 · 아니면 주기형 주담대";
        loanDesc.textContent = "일반 신혼 정책모기지 상한을 넘더라도 2년 내 출산 계획 시 합산 2억까지 신생아 특례 대상이 열려요.";
      } else {
        loanTitle.textContent = "5년 주기형 시중은행 주담대 중심 설계";
        loanDesc.textContent = "정책자금 상한 초과 구간이므로 수도권 스트레스 DSR 3단계 가산금리가 낮은 5년 주기형이 유리해요.";
      }
    }

    const loanList = one("[data-r2-loan-list]");
    if (loanList) {
      const tracks = [
        {
          name: "신혼전용 버팀목 (전세)",
          ok: beoOk,
          limit: "수도권 최대 3억 · 연 1.9~3.3%",
          note: "합산 7,500만(1인 소득 특례 시 최대 1억) · 순자산 3.45억 이하",
        },
        {
          name: "신혼전용 디딤돌 (매매)",
          ok: didOk,
          limit: "최대 4억 · 연 2.35~3.65%",
          note: "합산 8,500만(1인 소득 특례 시 최대 1억) · 순자산 5.11억 이하",
        },
        {
          name: "특례·신혼 보금자리론",
          ok: bogOk,
          limit: "최대 3.6~4.2억 · 고정금리",
          note: "신혼 합산 8,500만~1억 이하 · 주택가격 6억 이하(DSR 미적용)",
        },
        {
          name: "신생아 특례 구입·전세",
          ok: newOk,
          limit: "매매 최대 5억 / 전세 3억 · 저금리",
          note: "2년 내 출산 가구 · 맞벌이 합산 2억 이하 · 순자산 5.11억 이하",
        },
      ];
      loanList.innerHTML = tracks.map((tr) => (
        '<div class="ed-loan-row">' +
          '<div class="ed-loan-top"><strong class="ed-loan-name">' + tr.name + '</strong>' +
          '<span class="' + (tr.ok ? "ed-tint-badge ed-badge-green" : "chip chip-gray") + '">' + (tr.ok ? "적격 가능" : "상한 점검") + '</span></div>' +
          '<div class="ed-loan-mid tnum">' + tr.limit + '</div>' +
          '<p class="ed-loan-note">' + tr.note + '</p>' +
        '</div>'
      )).join("");
    }

    const perLo = estimateCoupleMortgageLimitMan(grossLo, 4.1 + 1.2);
    const perHi = estimateCoupleMortgageLimitMan(grossHi, 4.1 + 1.2);
    const varLo = estimateCoupleMortgageLimitMan(grossLo, 4.1 + 3.0);
    const varHi = estimateCoupleMortgageLimitMan(grossHi, 4.1 + 3.0);
    const perEl = one("[data-r2-dsr-periodic]");
    const varEl = one("[data-r2-dsr-variable]");
    if (perEl) perEl.textContent = formatShortEok(perLo) + " ~ " + formatShortEok(perHi);
    if (varEl) varEl.textContent = formatShortEok(varLo) + " ~ " + formatShortEok(varHi);

    const simBox = one("[data-r2-sim-box]");
    if (simBox) {
      simBox.dataset.tierMid = String(midNet);
      const capB = one("[data-r2-cap-beotimmok]", simBox);
      const capD = one("[data-r2-cap-didimdol]", simBox);
      if (capB) capB.textContent = midNet <= 34500 ? "3.45억 이내 (여유 약 " + formatShortEok(34500 - midNet) + ")" : "3.45억 상한 초과 구간";
      if (capD) capD.textContent = midNet <= 51100 ? "5.11억 이내 (여유 약 " + formatShortEok(51100 - midNet) + ")" : "5.11억 상한 초과 구간";
      const gInp = one("[data-s-sim-gift-input]", simBox);
      const wInp = one("[data-s-sim-wed-input]", simBox);
      if (gInp) gInp.value = "0";
      if (wInp) wInp.value = "5900";
      updateStaticMarriageSim();
    }

    const cleanBox = one("[data-report-clean]");
    if (cleanBox) cleanBox.hidden = !opts.verified;

    showView("report");
  }

  function presetText(preset) {
    const isVerified = state.mode === "VERIFIED";
    if (preset === "calm") {
      return isVerified
        ? "[FairProve] 내 간편인증 1인 리포트를 먼저 확인하고 구간 토큰으로 봉인해 두었어요.\n서로의 연봉과 잔고는 비공개이고, 같은 단계를 마치면 합산 결혼 준비 리포트만 함께 열려요."
        : "[FairProve] 우리 둘 합산 리포트 방을 만들었어요.\n서로 입력한 숫자는 보이지 않고, 합친 결과만 함께 열려요.";
    }
    if (preset === "short") {
      return isVerified
        ? "나 먼저 간편인증 마치고 봉인해 뒀어! 숫자는 서로 안 보인대.\n아래 링크 눌러서 같이 확인해 보자"
        : "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n아래 링크 눌러서 참여해 줘";
    }
    return isVerified
      ? "나 먼저 간편인증 마치고 내 결과 봉인해 뒀어!\n연봉이랑 통장 잔고는 서로 비공개로 두고, 공적자료로 우리 둘 합산 결혼 준비 리포트랑 클린 패스만 같이 확인해 보자."
      : "우리 이거 같이 해 볼래? 각자 입력한 금액은 비공개로 두고, 둘이 합쳤을 때 결혼 준비 리포트만 같이 확인해 보자!";
  }

  function syncKakaoPreview() {
    const inp = one("[data-kakao-input]");
    const prev = one("[data-kakao-preview]");
    if (inp && prev) prev.textContent = inp.value.trim() || presetText("warm");
  }

  function openInvite(link, mode) {
    state.mode = mode;
    state.inviteUrl = link;
    const lvl = one("[data-invite-level-badge]");
    if (lvl) lvl.textContent = mode === "VERIFIED" ? "간편인증 리포트" : "무료 계산 · 2인 합산";
    const sub = one("[data-invite-sub]");
    if (sub) {
      sub.textContent = mode === "VERIFIED"
        ? "내 개인 상세 수치는 이미 소거되었고 봉인된 구간 토큰만 준비되었어요. 상대도 동일한 간편인증을 마치면 결혼 준비 리포트가 열려요."
        : "입력한 원본 숫자는 소거되었고 구간 토큰만 준비되었어요. 상대도 숫자를 입력하면 결혼 준비 리포트가 바로 열려요.";
    }
    const field = one("[data-invite-link]");
    if (field) field.value = link;
    const inp = one("[data-kakao-input]");
    if (inp) inp.value = presetText("warm");
    for (const b of all("[data-kakao-preset]")) b.classList.toggle("is-active", b.dataset.kakaoPreset === "warm");
    syncKakaoPreview();
    const shareBtn = one("[data-has-share]");
    if (shareBtn) shareBtn.hidden = !navigator.share;
    const fb = one("[data-copied]");
    if (fb) fb.textContent = "";
    showView("invite");
  }

  function syncConsent() {
    const boxes = all("[data-consent-item]");
    const allOk = boxes.length > 0 && boxes.every((b) => b.checked);
    const master = one("[data-consent-all]");
    if (master) master.checked = allOk;
    const btn = one("[data-consent-next]");
    if (btn) btn.disabled = !allOk;
  }

  function copyFallback(text) {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.className = "copy-scratch";
    ta.setAttribute("readonly", "");
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { ok = false; }
    document.body.removeChild(ta);
    return ok;
  }

  async function writeClipboard(text) {
    let ok = false;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(text); ok = true; } catch { ok = false; }
    }
    if (!ok) ok = copyFallback(text);
    return ok;
  }

  async function doCopy(kind) {
    if (!state.inviteUrl) return;
    const body = (one("[data-kakao-input]")?.value || "").trim() || presetText("warm");
    const text = kind === "message" ? body + "\n\n" + state.inviteUrl : state.inviteUrl;
    const ok = await writeClipboard(text);
    const fb = one("[data-copied]");
    if (fb) {
      fb.textContent = ok
        ? (kind === "message" ? "카카오톡 초대 메시지를 복사했어요. 대화창에 붙여 넣어 주세요." : "초대 링크를 복사했어요.")
        : "복사하지 못했어요. 링크를 길게 눌러 복사해 주세요.";
    }
  }

  async function doShare() {
    if (!state.inviteUrl || !navigator.share) return;
    const body = (one("[data-kakao-input]")?.value || "").trim() || presetText("warm");
    try {
      await navigator.share({
        title: "우리 둘이 함께하면 어떤 미래일까? · FairProve",
        text: body,
        url: state.inviteUrl,
      });
    } catch {}
  }

  async function doShareReport() {
    const url = location.href;
    if (navigator.share) {
      try {
        await navigator.share({
          title: "결혼 준비 리포트 · FairProve",
          text: "서로의 연봉·잔고 없이 합산 구간으로 확인한 결혼 준비 리포트예요.",
          url,
        });
        return;
      } catch {}
    }
    const ok = await writeClipboard(url);
    const fb = one("[data-report-copied]");
    if (fb) {
      fb.hidden = false;
      fb.textContent = ok ? "리포트 링크를 복사했어요." : "주소창의 링크를 복사해 공유해 주세요.";
    }
  }

  function configureJoinScreen() {
    const isVerified = state.mode === "VERIFIED";
    const hint = one("[data-join-hint]");
    if (hint) {
      hint.textContent = isVerified
        ? "간편인증 리포트 · 같은 간편인증을 마쳐야 리포트가 열려요"
        : "숫자 직접 입력 · 언제든 원클릭 즉시 파기";
    }
    const stage = one("[data-invite-story]");
    if (!stage) return;
    stopJoinStory();

    const scenes = [
      {
        img: "./invite-story-1.png",
        kicker: "초대한 분이 먼저 참여했어요",
        titleHtml: "우리의 결혼과 신혼집,<br>함께 그려볼까요?",
        desc: "막연한 추측 대신 두 사람의 현실적인 출발선을 따뜻하고 편안하게 맞춰보는 초대예요.",
        hint: "화면을 터치하면 다음 안내가 열려요 · 1 / 3",
        durationMs: 3200,
      },
      {
        img: "./invite-story-2.png",
        kicker: "서로를 배려하는 합산 리포트",
        titleHtml: "각자의 세부는 덮어두고,<br>우리 둘의 시너지만",
        desc: "개별 내역은 상대에게 드러나지 않고, 두 사람이 함께 만들 주거·예산 가이드만 열려요.",
        hint: "마지막으로 안전 삭제 방식을 확인해 보세요 · 2 / 3",
        durationMs: 3200,
      },
      {
        img: "./invite-story-3.png",
        kicker: "서버 저장 0건 · 즉시 완전 소거",
        titleHtml: "계산이 끝나는 즉시<br>흔적 없이 안전하게 삭제돼요",
        desc: "원본 자료는 서버 디스크에 저장되지 않고 분석 직후 메모리에서 즉시 완전 파기돼요.",
        hint: "안내가 끝났어요 · 아래 버튼으로 함께 시작해 보세요 · 3 / 3",
        durationMs: 4200,
      },
    ];

    for (const sc of scenes) {
      const pre = new Image();
      pre.src = sc.img;
    }

    const imgEl = one("[data-story-img]", stage);
    const kickerEl = one("[data-story-kicker]", stage);
    const titleEl = one("[data-story-title]", stage);
    const descEl = one("[data-story-desc]", stage);
    const hintEl = one("[data-story-step-hint]", stage);
    const bars = all(".invite-story-bar", stage);
    const pills = all(".invite-chap-pill", stage);
    const ctaBtn = one("[data-invite-cta]");

    stage._applyScene = (nextIdx, manual) => {
      const activeIdx = ((nextIdx % scenes.length) + scenes.length) % scenes.length;
      stage._activeIdx = activeIdx;
      const sc = scenes[activeIdx];
      stage.dataset.scene = String(activeIdx);

      bars.forEach((bar, i) => {
        bar.classList.remove("is-active", "is-done");
        void bar.offsetWidth;
        if (i < activeIdx) bar.classList.add("is-done");
        else if (i === activeIdx) bar.classList.add("is-active");
        bar.setAttribute("aria-selected", i === activeIdx ? "true" : "false");
      });
      pills.forEach((pill, i) => pill.classList.toggle("is-active", i === activeIdx));

      if (imgEl) {
        imgEl.setAttribute("src", sc.img);
        imgEl.classList.remove("is-entering");
        void imgEl.offsetWidth;
        imgEl.classList.add("is-entering");
      }
      if (kickerEl) kickerEl.textContent = sc.kicker;
      if (titleEl) {
        titleEl.innerHTML = sc.titleHtml;
        titleEl.classList.remove("is-copy-in");
        void titleEl.offsetWidth;
        titleEl.classList.add("is-copy-in");
      }
      if (descEl) {
        descEl.textContent = sc.desc;
        descEl.classList.remove("is-copy-in");
        void descEl.offsetWidth;
        descEl.classList.add("is-copy-in");
      }
      if (hintEl) hintEl.textContent = sc.hint;
      if (activeIdx === scenes.length - 1 && ctaBtn) ctaBtn.classList.add("is-story-ready");

      stopJoinStory();
      const waitMs = manual ? sc.durationMs + 1200 : sc.durationMs;
      joinStoryTimer = window.setTimeout(() => {
        stage._applyScene((activeIdx + 1) % scenes.length, false);
      }, waitMs);
    };

    if (!joinStoryBound) {
      joinStoryBound = true;
      let touchStartX = null;
      stage.addEventListener("click", (ev) => {
        const jumpBtn = ev.target.closest("[data-story-jump]");
        if (jumpBtn) {
          stage._applyScene(Number(jumpBtn.dataset.storyJump || 0), true);
          return;
        }
        if (ev.target.closest("[data-story-next]")) {
          stage._applyScene((stage._activeIdx || 0) + 1, true);
        }
      });
      stage.addEventListener("keydown", (ev) => {
        if ((ev.key === "Enter" || ev.key === " ") && ev.target.closest("[data-story-next]")) {
          ev.preventDefault();
          stage._applyScene((stage._activeIdx || 0) + 1, true);
        } else if (ev.key === "ArrowRight") {
          stage._applyScene((stage._activeIdx || 0) + 1, true);
        } else if (ev.key === "ArrowLeft") {
          stage._applyScene((stage._activeIdx || 0) - 1, true);
        }
      });
      stage.addEventListener("touchstart", (ev) => {
        if (ev.touches && ev.touches.length === 1) touchStartX = ev.touches[0].clientX;
      }, { passive: true });
      stage.addEventListener("touchend", (ev) => {
        if (touchStartX === null || !ev.changedTouches || ev.changedTouches.length === 0) return;
        const dx = ev.changedTouches[0].clientX - touchStartX;
        touchStartX = null;
        if (Math.abs(dx) >= 36) {
          stage._applyScene(dx < 0 ? (stage._activeIdx || 0) + 1 : (stage._activeIdx || 0) - 1, true);
        }
      }, { passive: true });
    }

    stage._applyScene(0, false);
  }

  function init() {
    if (enforceStaticWebOnlyGate()) {
      return;
    }
    detectLiveBackend();
    const m = /^#fp=([A-Za-z0-9_-]+)$/.exec(location.hash || "");
    if (m) {
      const payload = decodePayload(m[1]);
      if (payload && typeof payload.nb === "number" && typeof payload.ib === "number" && typeof payload.sb === "number") {
        state.partnerA = payload;
        state.mode = payload.m === "VERIFIED" ? "VERIFIED" : "SELF_TYPED";
        configureJoinScreen();
        showView("join");
        return;
      }
    }

    const qMode = new URLSearchParams(location.search).get("mode");
    for (const c of all("[data-level-card]")) c.classList.remove("is-highlighted");
    if (qMode === "verified") {
      one('[data-level-card="VERIFIED"]')?.classList.add("is-highlighted");
    } else if (qMode === "free") {
      one('[data-level-card="SELF_TYPED"]')?.classList.add("is-highlighted");
    }
    showView("start");
  }

  document.addEventListener("click", async (e) => {
    const t = e.target.closest("button");
    if (!t || t.disabled) return;

    if (t.hasAttribute("data-webonly-open")) {
      openStaticExternalBrowser(true);
      return;
    }
    if (t.hasAttribute("data-webonly-close")) {
      closeStaticInAppBrowser();
      return;
    }
    if (staticWebOnlyLocked) return;

    if (t.hasAttribute("data-start-kakao")) {
      if (!liveApiOrigin && liveBackendPromise) await liveBackendPromise;
      if (liveApiOrigin) {
        location.assign(liveApiOrigin + "/kakao");
        return;
      }
      state.mode = "VERIFIED";
      state.partnerA = null;
      state.mine = null;
      showView("checkout");
      return;
    }

    if (t.dataset.startMode === "VERIFIED") {
      if (!liveApiOrigin) {
        const origHtml = t.innerHTML;
        t.disabled = true;
        t.textContent = "실시간 인증 서버 연결 확인 중…";
        await detectLiveBackend(true);
        t.disabled = false;
        t.innerHTML = origHtml;
      }
      if (liveApiOrigin) {
        location.assign(liveApiOrigin + "/?start=verified");
        return;
      }
      state.mode = "VERIFIED";
      state.partnerA = null;
      state.mine = null;
      showView("checkout");
    } else if (t.dataset.startMode === "SELF_TYPED") {
      if (!liveApiOrigin) {
        await detectLiveBackend(true);
      }
      if (liveApiOrigin) {
        location.assign(liveApiOrigin + "/?start=free");
        return;
      }
      state.mode = "SELF_TYPED";
      state.partnerA = null;
      state.mine = null;
      showView("input");
    } else if (t.hasAttribute("data-checkout-confirm")) {
      for (const b of all("[data-consent-item], [data-consent-all]")) b.checked = false;
      syncConsent();
      showView("consent");
    } else if (t.hasAttribute("data-consent-back")) {
      showView(state.partnerA ? "join" : "checkout");
    } else if (t.hasAttribute("data-consent-next")) {
      const idForm = one('[data-form="enclave-identity"]');
      if (idForm) {
        idForm.reset();
        const cBox = one("[data-carrier-box]", idForm);
        if (cBox) cBox.hidden = true;
        for (const f of ["name", "birth_date", "phone", "rrn_back", "carrier"]) setFieldError(idForm, f, "");
        updateIdentityReadiness(idForm);
      }
      showView("identity");
    } else if (t.hasAttribute("data-approve-confirm")) {
      t.disabled = true;
      state.approveStep += 1;
      renderApproveStep();
    } else if (t.hasAttribute("data-seal-token")) {
      const mine = state.mine || { m: state.mode, nb: 15000, ib: 420, sb: 190, wb: 150, hw: 0 };
      if (state.partnerA) {
        showCombinedReport({
          combNet: state.partnerA.nb + mine.nb,
          combInc: state.partnerA.ib + mine.ib,
          combSpd: state.partnerA.sb + mine.sb,
          verified: state.mode === "VERIFIED",
        });
      } else {
        const url = location.origin + location.pathname + "#fp=" + encodePayload(mine);
        openInvite(url, state.mode);
      }
    } else if (t.hasAttribute("data-join-start")) {
      if (state.mode === "VERIFIED") {
        for (const b of all("[data-consent-item], [data-consent-all]")) b.checked = false;
        syncConsent();
        showView("consent");
      } else {
        showView("input");
      }
    } else if (t.hasAttribute("data-share-report")) {
      doShareReport();
    } else if (t.dataset.p1TasisMode) {
      state.tasisMode = t.dataset.p1TasisMode;
      renderTasisPreview();
    } else if (t.hasAttribute("data-purge-static-report")) {
      history.replaceState(null, "", location.pathname);
      state.partnerA = null;
      state.mine = null;
      state.rawMine = null;
      state.inviteUrl = "";
      showView("start");
    } else if (t.dataset.goView === "start") {
      history.replaceState(null, "", location.pathname);
      state.partnerA = null;
      state.mine = null;
      state.rawMine = null;
      showView("start");
    } else if (t.dataset.kakaoPreset) {
      for (const b of all("[data-kakao-preset]")) b.classList.toggle("is-active", b === t);
      const inp = one("[data-kakao-input]");
      if (inp) { inp.value = presetText(t.dataset.kakaoPreset); syncKakaoPreview(); }
    } else if (t.dataset.copy) {
      doCopy(t.dataset.copy);
    } else if (t.dataset.action === "share") {
      doShare();
    }
  });

  document.addEventListener("change", (e) => {
    if (e.target.matches("[data-consent-all]")) {
      for (const b of all("[data-consent-item]")) b.checked = e.target.checked;
      syncConsent();
    } else if (e.target.matches("[data-consent-item]")) {
      syncConsent();
    } else if (e.target.matches('input[name="method"]')) {
      const box = one("[data-carrier-box]");
      if (box) box.hidden = e.target.value !== "pass" && e.target.value !== "naver";
    }
  });

  document.addEventListener("input", (e) => {
    if (e.target.matches("[data-kakao-input]")) syncKakaoPreview();
    if (e.target.matches("[data-s-sim-gift-input], [data-s-sim-wed-input]")) updateStaticMarriageSim();
    if (e.target.matches("[data-static-quick-fin], [data-static-quick-debt]")) {
      const fin = parseMan(one("[data-static-quick-fin]")?.value) || 0;
      const debt = parseMan(one("[data-static-quick-debt]")?.value) || 0;
      const netInp = one("#s-net");
      if (netInp && (fin > 0 || debt > 0)) netInp.value = String(fin - debt);
    }
    const idForm = e.target.closest('[data-form="enclave-identity"]');
    if (idForm) {
      updateIdentityReadiness(idForm);
      const fld = e.target.closest("[data-field]");
      if (fld) setFieldError(idForm, fld.dataset.field, "");
    }
  });

  document.addEventListener("submit", (e) => {
    const idForm = e.target.closest('[data-form="enclave-identity"]');
    if (idForm) {
      e.preventDefault();
      let ok = true;
      const name = (idForm.elements.name.value || "").trim();
      setFieldError(idForm, "name", name.length >= 2 ? "" : "이름을 입력해 주세요");
      if (name.length < 2) ok = false;

      const birthRaw = (idForm.elements.birth_date.value || "").trim();
      const birthOk = parseBirthDate(birthRaw);
      setFieldError(idForm, "birth_date", !birthRaw ? "생년월일을 입력해 주세요" : !birthOk ? "생년월일 8자리를 정확히 입력해 주세요" : "");
      if (!birthOk) ok = false;

      const ph = (idForm.elements.phone.value || "").replace(/[^0-9]/g, "");
      const phOk = /^01[0-9]{8,9}$/.test(ph);
      setFieldError(idForm, "phone", !ph ? "휴대폰 번호를 입력해 주세요" : !phOk ? "휴대폰 번호를 확인해 주세요" : "");
      if (!phOk) ok = false;

      const rrn = (idForm.elements.rrn_back.value || "").replace(/[^0-9]/g, "");
      const rrnOk = rrn.length === 0 || rrn.length === 7;
      setFieldError(idForm, "rrn_back", rrnOk ? "" : "주민등록번호 뒷자리 7자리를 입력하거나 비워 두세요");
      if (!rrnOk) ok = false;

      const method = one('input[name="method"]:checked', idForm)?.value || "kakao";
      const carrier = one('input[name="carrier"]:checked', idForm)?.value || "";
      if ((method === "pass" || method === "naver") && !carrier) {
        setFieldError(idForm, "carrier", "통신사를 골라 주세요");
        ok = false;
      } else {
        setFieldError(idForm, "carrier", "");
      }

      if (!ok) return;
      state.authMethod = method;
      state.hasWetax = rrn.length === 7;
      idForm.reset();
      updateIdentityReadiness(idForm);
      startApproveFlow();
      return;
    }

    const form = e.target.closest('[data-form="static-input"]');
    if (!form) return;
    e.preventDefault();
    const errBox = one("[data-input-err]");
    const errText = one("[data-input-err-text]");
    errBox.hidden = true;
    const net = parseMan(form.elements.net.value);
    const inc = parseMan(form.elements.income.value);
    const spd = parseMan(form.elements.spend.value);
    if (net === null || inc === null || inc < 0 || spd === null || spd < 0) {
      errText.textContent = "순자산, 월 실수령액, 월 지출을 숫자로 입력해 주세요.";
      errBox.hidden = false;
      return;
    }
    state.mode = "SELF_TYPED";
    state.mine = { m: "SELF_TYPED", nb: bucketNet(net), ib: bucketFlow(inc), sb: bucketFlow(spd) };
    state.rawMine = { net, inc, spd, verified: false };
    form.reset();
    openPersonalPreview();
  });

  window.addEventListener("pageshow", (event) => {
    if (staticWebOnlyLocked || isStaticInAppWebView()) {
      if (event.persisted) {
        try {
          if (sessionStorage.getItem("verify:webonly_handed_off") === "1") {
            closeStaticInAppBrowser();
          }
        } catch {}
      }
    }
  });
  window.addEventListener("hashchange", () => {
    if (staticWebOnlyLocked) return;
    init();
  });
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
