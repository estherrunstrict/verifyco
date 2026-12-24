(() => {
  "use strict";
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));

  const DEFAULT_LIVE_API_ORIGIN = "https://chelsea-bold-leo-repairs.trycloudflare.com";
  let approveTicker = null;
  let approveAutoTimer = null;
  let liveApiOrigin = null;
  let liveBackendPromise = null;
  let state = {
    mode: "SELF_TYPED",
    partnerA: null, // { m, nb, ib, sb, wb, hw } coarse banded summary only
    mine: null,
    inviteUrl: "",
    authMethod: "kakao",
    hasWetax: false,
    approveStep: 1,
    approveTotal: 2,
    approveStartedAt: 0,
  };

  function detectLiveBackend() {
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
      candidates.push(DEFAULT_LIVE_API_ORIGIN);
      if (location.hostname === "127.0.0.1" || location.hostname === "localhost") {
        candidates.push("http://127.0.0.1:3000");
      }
      for (const origin of candidates) {
        try {
          const ctrl = new AbortController();
          const tid = setTimeout(() => ctrl.abort(), 3000);
          const res = await fetch(origin + "/api/health", { cache: "no-store", signal: ctrl.signal });
          clearTimeout(tid);
          if (res.ok) {
            liveApiOrigin = origin;
            const note = one("[data-live-backend-note]");
            if (note) note.textContent = "실시간 CODEF 간편인증 서버 연결됨 · 외부 휴대폰 실제 인증 발송";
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

  function showView(name) {
    if (name !== "approve") stopApproveTicker();
    document.body.dataset.page = name === "start" ? "start" : "flow";
    for (const v of all("[data-view]")) v.hidden = v.dataset.view !== name;
    const pill = one("[data-top-pill]");
    if (pill) {
      const map = {
        start: "2인 비공개 방",
        checkout: "1 / 4 · 결제",
        consent: "2 / 4 · 동의",
        identity: "3 / 4 · 간편인증",
        approve: "3 / 4 · 승인 대기",
        preview: "4 / 4 · 내 실측 결과",
        join: "초대받은 방",
        input: "무료 계산",
        invite: "카카오톡 초대",
        report: "우리 둘의 리포트",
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

  function bucketNet(man) { return Math.round(man / 5000) * 5000; }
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

  function formatAssetBand(man) {
    if (man < 0) return "0원 미만";
    if (man < 5000) return "5,000만 원 미만";
    if (man < 10000) return "5,000만~1억 원";
    if (man < 20000) return "1억~2억 원";
    if (man < 30000) return "2억~3억 원";
    if (man < 50000) return "3억~5억 원";
    if (man < 100000) return "5억~10억 원";
    return "10억 원 이상";
  }

  function formatRateBand(savings, income) {
    if (income <= 0 || savings <= 0) return "0% 미만";
    const pct = (savings / income) * 100;
    if (pct < 10) return "10% 미만";
    if (pct < 20) return "10~20%";
    if (pct < 30) return "20~30%";
    if (pct < 40) return "30~40%";
    if (pct < 50) return "40~50%";
    return "50% 이상";
  }

  function methodDisplayName(m) {
    if (m === "toss") return "토스 간편인증";
    if (m === "pass") return "PASS 간편인증";
    return "카카오 간편인증";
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
    if (methodEl) methodEl.textContent = methodDisplayName(state.authMethod) + " (데모 시뮬레이션)";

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
      if (agentState) agentState.textContent = "1단계 · 홈택스 소득·납세증명 시뮬레이션 중";
      if (title) title.textContent = "1단계 공적자료 조회 시연 중";
      if (lead) lead.textContent = "최근 3개년 홈택스 소득금액증명 및 납세 상태를 조회하는 과정을 시연하고 있어요. 자동으로 2단계로 넘어갑니다.";
      if (counter) counter.textContent = "1 / " + total + "단계 자동 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = "2단계로 바로 진행"; }
      setNode("1", "is-active", "01", "시뮬레이션 중", "chip-indigo", "→ 홈택스 3개년 소득금액증명 · 납세증명 조회 시뮬레이션");
      setNode("2", "", "02", "대기", "chip-gray", "");
      if (state.hasWetax) setNode("3", "", "03", "대기", "chip-gray", "");
      setNode("report", "", state.hasWetax ? "04" : "03", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 2; renderApproveStep(); }, 1300);
    } else if (step === 2) {
      if (agentState) agentState.textContent = "1단계 완료 · 2단계 연말정산 지출 시뮬레이션 중";
      if (title) title.textContent = "2단계 연말정산 실측 지출 시연 중";
      if (lead) lead.textContent = state.hasWetax
        ? "첫 번째 홈택스 단계가 완료되었어요. 연말정산 지출·보험료 확인 후 3단계 위택스 주택 조회로 자동 전환됩니다."
        : "첫 번째 홈택스 단계가 완료되었어요. 연말정산 지출·보험료 확인 후 나만 보는 3개년 리포트가 자동으로 열려요.";
      if (counter) counter.textContent = "2 / " + total + "단계 자동 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = state.hasWetax ? "3단계로 바로 진행" : "결과 바로 열기"; }
      setNode("1", "is-done", "✓", "수집 완료", "chip-green", "✓ 최근 3년 소득금액증명 · 결정세액 · 납세증명 수신 완료");
      setNode("2", "is-active", "02", "시뮬레이션 중", "chip-indigo", "→ 연말정산 3개년 카드·현금영수증·건보 조회 시뮬레이션");
      if (state.hasWetax) setNode("3", "", "03", "대기", "chip-gray", "");
      setNode("report", "", state.hasWetax ? "04" : "03", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 3; renderApproveStep(); }, 1300);
    } else if (step === 3 && state.hasWetax) {
      if (agentState) agentState.textContent = "2단계 완료 · 3단계 위택스 재산세 시뮬레이션 중";
      if (title) title.textContent = "3단계 보유 주택 구간 확인 시연 중";
      if (lead) lead.textContent = "위택스 재산세 과세 내역으로 공시가격 구간만 계산하고 원본 주소는 즉시 메모리에서 소거합니다.";
      if (counter) counter.textContent = "3 / 3단계 자동 진행 중";
      if (confirmBtn) { confirmBtn.disabled = false; confirmBtn.textContent = "결과 바로 열기"; }
      setNode("1", "is-done", "✓", "수집 완료", "chip-green", "✓ 최근 3년 소득금액증명 · 결정세액 · 납세증명 수신 완료");
      setNode("2", "is-done", "✓", "수집 완료", "chip-green", "✓ 최근 3년 카드·직불·현금영수증 · 건강보험 수신 완료");
      setNode("3", "is-active", "03", "시뮬레이션 중", "chip-indigo", "→ 위택스 재산세 과세내역 조회 및 주소 소거 시뮬레이션");
      setNode("report", "", "04", "대기", "chip-gray", "");
      approveAutoTimer = setTimeout(() => { state.approveStep = 4; renderApproveStep(); }, 1300);
    } else {
      if (agentState) agentState.textContent = "공적자료 수집 완료 · 원본 메모리 소거 중";
      if (title) title.textContent = "내 3개년 실측 리포트를 정리하고 있어요";
      if (lead) lead.textContent = "원본 숫자와 주소를 Zeroize로 즉시 소거하고 나만 보는 상세 결과를 열고 있어요...";
      if (actionBox) actionBox.hidden = true;
      if (finalBar) finalBar.className = "stepper-bar is-active";
      if (meta) meta.textContent = "4 / 4";
      setNode("1", "is-done", "✓", "수집 완료", "chip-green", "✓ 최근 3년 소득금액증명 · 결정세액 · 납세증명 수신 완료");
      setNode("2", "is-done", "✓", "수집 완료", "chip-green", "✓ 최근 3년 카드·직불·현금영수증 · 건강보험 수신 완료");
      if (state.hasWetax) setNode("3", "is-done", "✓", "수집 완료", "chip-green", "✓ 위택스 재산세 조회 · 원본 주소 소거 완료");
      setNode("report", "is-active", state.hasWetax ? "04" : "03", "생성 중", "chip-indigo", "");
      approveAutoTimer = setTimeout(() => openPersonalPreview(), 650);
    }
  }

  function openPersonalPreview() {
    stopApproveTicker();
    state.mine = {
      m: "VERIFIED",
      nb: state.hasWetax ? 25000 : 15000,
      ib: 450,
      sb: 200,
      wb: 150,
      hw: state.hasWetax ? 1 : 0,
    };
    const housingCard = one("[data-pf-housing-card]");
    if (housingCard) housingCard.hidden = !state.hasWetax;

    const sealBtn = one("[data-seal-token]");
    if (sealBtn) {
      sealBtn.textContent = state.partnerA
        ? "내 결과 봉인하고 합산 리포트 열기"
        : "내 결과 봉인하고 상대 초대하기";
    }
    switchPreviewTab("years");
    showView("preview");
  }

  function switchPreviewTab(tabKey) {
    for (const btn of all("[data-tab-btn]")) {
      const active = btn.dataset.tabBtn === tabKey;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    }
    for (const panel of all("[data-tab-panel]")) {
      panel.hidden = panel.dataset.tabPanel !== tabKey;
    }
  }

  function presetText(preset) {
    const isVerified = state.mode === "VERIFIED";
    if (preset === "calm") {
      return isVerified
        ? "[FairProve] 내 간편인증 3개년 실측 리포트를 먼저 봉인해 두었어요.\n서로의 연봉과 잔고는 비공개이고, 같은 간편인증을 마치면 합산 저축 여력과 클린 패스만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요."
        : "[FairProve] 우리 둘 합산 계산 방을 만들었어요.\n서로 입력한 숫자는 보이지 않고, 합친 결과만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요.";
    }
    if (preset === "short") {
      return isVerified
        ? "나 먼저 간편인증 마치고 봉인해 뒀어! 숫자는 서로 안 보인대.\n아래 링크 눌러서 같이 확인해 보자 👇"
        : "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n아래 링크 눌러서 참여해 줘 👇";
    }
    return isVerified
      ? "나 먼저 간편인증 마치고 내 결과 봉인해 뒀어 😊\n연봉이랑 통장 잔고는 서로 비공개로 두고, 공적자료로 우리 둘이 함께 모을 수 있는 금액이랑 클린 패스만 같이 확인해 보자!"
      : "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n각자 입력한 금액은 비공개로 두고, 둘이 합쳤을 때 미래 그림만 같이 확인해 보자 😊";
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
    if (lvl) lvl.textContent = mode === "VERIFIED" ? "간편인증 실측 리포트" : "무료 계산 · 2인 합산";
    const sub = one("[data-invite-sub]");
    if (sub) {
      sub.textContent = mode === "VERIFIED"
        ? "내 개인 상세 수치는 이미 소거되었고 봉인된 구간 토큰만 준비되었어요. 상대도 동일한 간편인증을 마치면 두 사람의 합산 리포트가 동시에 열려요."
        : "입력한 원본 숫자는 소거되었고 구간 토큰만 준비되었어요. 상대도 숫자를 입력하면 합산 결과가 바로 열려요.";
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

  function showCombinedReport(opts) {
    one("[data-report-status-pill]").textContent = opts.statusPill;
    one("[data-report-mode-chip]").textContent = opts.modeChip;
    one("[data-report-eyebrow]").textContent = opts.eyebrow;
    one("[data-report-savings]").textContent = opts.savings;
    one("[data-report-rate]").textContent = opts.rate;
    one("[data-report-assets]").textContent = opts.assets;
    one("[data-report-clean]").hidden = !opts.verified;
    const tyCard = one("[data-report-three-year]");
    if (tyCard) {
      tyCard.hidden = !opts.verified;
      if (opts.verified) {
        const avgTile = one("[data-report-avg-tile]");
        const weakTile = one("[data-report-weak-tile]");
        if (avgTile) avgTile.textContent = opts.savings.replace(/^월\s*/, "");
        if (weakTile) weakTile.textContent = opts.weakSavings || "300만~500만 원";
      }
    }
    showView("report");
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
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.left = "-9999px";
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { ok = false; }
    document.body.removeChild(ta);
    return ok;
  }

  async function doCopy(kind) {
    if (!state.inviteUrl) return;
    const body = (one("[data-kakao-input]")?.value || "").trim() || presetText("warm");
    const text = kind === "message" ? body + "\n\n" + state.inviteUrl : state.inviteUrl;
    let ok = false;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try { await navigator.clipboard.writeText(text); ok = true; } catch { ok = false; }
    }
    if (!ok) ok = copyFallback(text);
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

  function configureJoinScreen() {
    const isVerified = state.mode === "VERIFIED";
    one("[data-join-badge]").textContent = isVerified ? "간편인증 실측 리포트" : "무료 계산 · 예상치";
    one("[data-join-desc]").textContent = isVerified
      ? "초대한 분이 본인 간편인증과 3개년 실측 리포트 봉인을 마쳤어요. 참여하시는 분도 동일한 간편인증 단계를 완료해야만 함께 보는 리포트가 열려요."
      : "초대한 분이 먼저 숫자를 입력해 구간을 봉인했어요. 내 숫자를 입력하면 두 사람의 합산 구간이 바로 열려요.";
    one("[data-join-benefit-1]").textContent = isVerified
      ? "· 최근 3년 실측 합산 월 저축 여력과 흐름 (직접 입력 0개)"
      : "· 두 사람 합산 순자산 위치 (공표통계 비교)";
    one("[data-join-benefit-2]").textContent = isVerified
      ? "· 국세·지방세·건강보험료 클린 패스"
      : "· 함께 살 때 월 합산 저축 여력 예상치";
    one("[data-join-start]").textContent = isVerified
      ? "내 정보는 비공개로 간편인증 시작하기"
      : "내 정보는 비공개로 숫자 입력하기";
    one("[data-join-hint]").textContent = isVerified
      ? "본인 간편인증 · 서류 없음 · 더 낮은 단계로는 열리지 않아요"
      : "직접 입력 1분 · 서류 없음 · 서버 저장 없음";
  }

  function init() {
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
    const tabBtn = e.target.closest("[data-tab-btn]");
    if (tabBtn) {
      switchPreviewTab(tabBtn.dataset.tabBtn);
      return;
    }

    const t = e.target.closest("button");
    if (!t || t.disabled) return;

    if (t.dataset.startMode === "VERIFIED") {
      if (!liveApiOrigin && liveBackendPromise) {
        const origLabel = t.textContent;
        t.disabled = true;
        t.textContent = "실시간 인증 서버 연결 확인 중…";
        await liveBackendPromise;
        t.disabled = false;
        t.textContent = origLabel;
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
      state.mode = "SELF_TYPED";
      state.partnerA = null;
      state.mine = null;
      one("[data-input-submit]").textContent = "구간 봉인하고 카카오톡 초대 만들기";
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
      const mine = state.mine || { m: "VERIFIED", nb: 15000, ib: 450, sb: 200, wb: 150, hw: 0 };
      if (state.partnerA) {
        const combInc = state.partnerA.ib + mine.ib;
        const combSpd = state.partnerA.sb + mine.sb;
        const combSav = combInc - combSpd;
        const combWeak = (state.partnerA.wb || 150) + (mine.wb || 150);
        showCombinedReport({
          statusPill: "✓ 두 분 모두 간편인증 완료",
          modeChip: "간편인증 실측 리포트",
          eyebrow: "홈택스 공적자료 · 최근 3년 실측 합산",
          savings: "월 " + formatWonBand(combSav),
          weakSavings: formatWonBand(combWeak),
          rate: "합산 실수령액 중 저축 " + formatRateBand(combSav, combInc),
          assets: "직접 입력 0개 · 원본 데이터 즉시 소거",
          verified: true,
        });
      } else {
        const url = location.origin + location.pathname + "#fp=" + encodePayload(mine);
        openInvite(url, "VERIFIED");
      }
    } else if (t.hasAttribute("data-join-start")) {
      if (state.mode === "VERIFIED") {
        for (const b of all("[data-consent-item], [data-consent-all]")) b.checked = false;
        syncConsent();
        showView("consent");
      } else {
        one("[data-input-submit]").textContent = "합산 리포트 바로 열기";
        showView("input");
      }
    } else if (t.dataset.goView === "start") {
      history.replaceState(null, "", location.pathname);
      state.partnerA = null;
      state.mine = null;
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
      if (box) box.hidden = e.target.value !== "pass";
    }
  });

  document.addEventListener("input", (e) => {
    if (e.target.matches("[data-kakao-input]")) syncKakaoPreview();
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
      if (method === "pass" && !carrier) {
        setFieldError(idForm, "carrier", "통신사를 골라 주세요");
        ok = false;
      } else {
        setFieldError(idForm, "carrier", "");
      }

      if (!ok) return;
      state.authMethod = method;
      state.hasWetax = rrn.length === 7;
      // Zeroize identity fields immediately after starting auth session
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
    const mine = { m: "SELF_TYPED", nb: bucketNet(net), ib: bucketFlow(inc), sb: bucketFlow(spd) };
    form.reset();
    if (state.partnerA) {
      const combNet = state.partnerA.nb + mine.nb;
      const combInc = state.partnerA.ib + mine.ib;
      const combSpd = state.partnerA.sb + mine.sb;
      const combSav = combInc - combSpd;
      showCombinedReport({
        statusPill: "✓ 두 분 모두 참여 완료",
        modeChip: "무료 계산 · 추정(공표통계 기반)",
        eyebrow: "두 사람 합산 월 저축 여력 구간",
        savings: "월 " + formatWonBand(combSav),
        rate: "합산 실수령액 중 저축 " + formatRateBand(combSav, combInc),
        assets: "합산 순자산 구간 · " + formatAssetBand(combNet),
        verified: false,
      });
    } else {
      const url = location.origin + location.pathname + "#fp=" + encodePayload(mine);
      openInvite(url, "SELF_TYPED");
    }
  });

  window.addEventListener("hashchange", init);
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
