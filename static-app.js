(() => {
  "use strict";
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));

  let state = {
    mode: "SELF_TYPED",
    partnerA: null, // { nb, ib, sb } banded buckets only (never exact numbers)
    inviteUrl: "",
  };

  function showView(name) {
    for (const v of all("[data-view]")) v.hidden = v.dataset.view !== name;
    const pill = one("[data-top-pill]");
    if (pill) {
      const map = {
        start: "2인 비공개 방",
        consent: "2 / 4 · 동의",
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

  // Band into coarse buckets BEFORE encoding in invite link so exact numbers never leave the device!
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

  function presetText(preset) {
    const isVerified = state.mode === "VERIFIED";
    if (preset === "calm") {
      return isVerified
        ? "[FairProve] 우리 둘 합산 리포트 방을 만들었어요.\n서로의 연봉과 잔고는 비공개이고, 공적자료로 합산 저축 여력과 클린 패스만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요."
        : "[FairProve] 우리 둘 합산 계산 방을 만들었어요.\n서로 입력한 숫자는 보이지 않고, 합친 결과만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요.";
    }
    if (preset === "short") {
      return "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n아래 링크 눌러서 참여해 줘 👇";
    }
    return isVerified
      ? "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n연봉이랑 잔고는 비공개로 두고, 공적자료로 우리 둘이 함께 모을 수 있는 금액만 같이 확인해 보자 😊"
      : "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n각자 입력한 금액은 비공개로 두고, 둘이 합쳤을 때 미래 그림만 같이 확인해 보자 😊";
  }

  function syncPreview() {
    const inp = one("[data-kakao-input]");
    const prev = one("[data-kakao-preview]");
    if (inp && prev) prev.textContent = inp.value.trim() || presetText("warm");
  }

  function openInvite(link, mode) {
    state.mode = mode;
    state.inviteUrl = link;
    const lvl = one("[data-invite-level-badge]");
    if (lvl) lvl.textContent = mode === "VERIFIED" ? "간편인증 실측 리포트 (미리보기)" : "무료 계산 · 2인 합산";
    const sampleBtn = one("[data-sample-report-btn]");
    if (sampleBtn) sampleBtn.hidden = mode !== "VERIFIED";
    const field = one("[data-invite-link]");
    if (field) field.value = link;
    const inp = one("[data-kakao-input]");
    if (inp) inp.value = presetText("warm");
    for (const b of all("[data-kakao-preset]")) b.classList.toggle("is-active", b.dataset.kakaoPreset === "warm");
    syncPreview();
    for (const s of all("[data-has-share]")) s.hidden = !navigator.share;
    for (const c of all("[data-copied]")) c.textContent = "";
    showView("invite");
  }

  function copyFallback(text) {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "0";
    area.style.left = "-9999px";
    area.style.opacity = "0";
    area.style.fontSize = "16px";
    document.body.appendChild(area);
    area.focus();
    area.select();
    area.setSelectionRange(0, text.length);
    let ok = false;
    try { ok = document.execCommand("copy"); } catch { ok = false; }
    document.body.removeChild(area);
    return ok;
  }

  async function doCopy(kind) {
    const link = state.inviteUrl;
    if (!link) return;
    const body = (one("[data-kakao-input]")?.value || "").trim() || presetText("warm");
    const text = kind === "message" ? body + "\n\n" + link : link;
    let done = false;
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      try { await navigator.clipboard.writeText(text); done = true; } catch { done = false; }
    }
    if (!done) done = copyFallback(text);
    const msg = kind === "message"
      ? "카카오톡 초대 메시지를 복사했어요. 대화창에 바로 붙여 넣어 주세요."
      : "초대 링크를 복사했어요. 카카오톡 대화창에 붙여 넣어 주세요.";
    for (const el of all("[data-copied]")) {
      el.textContent = done ? msg : "복사하지 못했어요. 위 메시지나 링크를 길게 눌러 복사해 주세요.";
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
    } catch { /* cancelled */ }
  }

  function showReport(opts) {
    one("[data-report-status-pill]").textContent = opts.statusPill;
    one("[data-report-mode-chip]").textContent = opts.modeChip;
    one("[data-report-eyebrow]").textContent = opts.eyebrow;
    one("[data-report-savings]").textContent = opts.savings;
    one("[data-report-rate]").textContent = opts.rate;
    one("[data-report-assets]").textContent = opts.assets;
    one("[data-report-clean]").hidden = !opts.showClean;
    showView("report");
  }

  function syncConsent() {
    const boxes = all("[data-consent-item]");
    const allOk = boxes.length > 0 && boxes.every(b => b.checked);
    const master = one("[data-consent-all]");
    if (master) master.checked = allOk;
    const next = one("[data-consent-next]");
    if (next) next.disabled = !allOk;
  }

  function init() {
    // Check if opened from a KakaoTalk invite hash (#fp=...)
    const m = /^#fp=([A-Za-z0-9_-]+)$/.exec(location.hash || "");
    if (m) {
      const payload = decodePayload(m[1]);
      if (payload && typeof payload.nb === "number" && typeof payload.ib === "number" && typeof payload.sb === "number") {
        state.partnerA = payload;
        state.mode = payload.m === "VERIFIED" ? "VERIFIED" : "SELF_TYPED";
        one("[data-join-badge]").textContent = state.mode === "VERIFIED" ? "간편인증 실측 리포트 (미리보기)" : "무료 계산 · 2인 합산";
        showView("join");
        return;
      }
    }
    showView("start");
  }

  document.addEventListener("click", (e) => {
    const t = e.target.closest("button");
    if (!t || t.disabled) return;
    if (t.dataset.startMode === "VERIFIED") {
      state.mode = "VERIFIED";
      state.partnerA = null;
      for (const b of all("[data-consent-item], [data-consent-all]")) b.checked = false;
      syncConsent();
      showView("consent");
    } else if (t.dataset.startMode === "SELF_TYPED") {
      state.mode = "SELF_TYPED";
      state.partnerA = null;
      one("[data-input-submit]").textContent = "구간 봉인하고 카카오톡 초대 만들기";
      showView("input");
    } else if (t.hasAttribute("data-consent-next")) {
      const samplePayload = encodePayload({ m: "VERIFIED", nb: 15000, ib: 450, sb: 200 });
      openInvite(location.origin + location.pathname + "#fp=" + samplePayload, "VERIFIED");
    } else if (t.hasAttribute("data-join-start")) {
      one("[data-input-submit]").textContent = "합산 리포트 바로 열기";
      showView("input");
    } else if (t.dataset.goView === "start") {
      history.replaceState(null, "", location.pathname);
      state.partnerA = null;
      showView("start");
    } else if (t.dataset.goView === "report-sample") {
      showReport({
        statusPill: "✓ 합산 리포트 예시 미리보기",
        modeChip: "간편인증 실측 리포트 (예시)",
        eyebrow: "최근 3년 합산 월 저축 여력 (예시)",
        savings: "월 300만~500만 원",
        rate: "합산 실수령액 중 저축 40~50%",
        assets: "직접 입력 0개 · 원본 데이터 즉시 소거",
        showClean: true,
      });
    } else if (t.dataset.kakaoPreset) {
      for (const b of all("[data-kakao-preset]")) b.classList.toggle("is-active", b === t);
      const inp = one("[data-kakao-input]");
      if (inp) { inp.value = presetText(t.dataset.kakaoPreset); syncPreview(); }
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
    }
  });

  document.addEventListener("input", (e) => {
    if (e.target.matches("[data-kakao-input]")) syncPreview();
  });

  document.addEventListener("submit", (e) => {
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
    const mine = { m: state.mode, nb: bucketNet(net), ib: bucketFlow(inc), sb: bucketFlow(spd) };
    form.reset();
    if (state.partnerA) {
      const combNet = state.partnerA.nb + mine.nb;
      const combInc = state.partnerA.ib + mine.ib;
      const combSpd = state.partnerA.sb + mine.sb;
      const combSav = combInc - combSpd;
      showReport({
        statusPill: "✓ 두 분 모두 참여 완료",
        modeChip: "무료 계산 · 추정(구간 합산)",
        eyebrow: "두 사람 합산 월 저축 여력 구간",
        savings: "월 " + formatWonBand(combSav),
        rate: "합산 실수령액 중 저축 " + formatRateBand(combSav, combInc),
        assets: "합산 순자산 구간 · " + formatAssetBand(combNet),
        showClean: false,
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
