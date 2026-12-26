// Verify.co room pages. The room key lives only in the URL fragment (or same-tab sessionStorage
// across checkout and enclave hand-off) and is sent in a POST body, never in a path or query.
(() => {
  "use strict";

  const HEX64 = /^[0-9a-f]{64}$/;
  const MAX_MAN = 100000000;

  function parseHash(raw) {
    const [key = "", peer = ""] = (raw || "").replace(/^#/, "").split(".");
    return { key: HEX64.test(key) ? key : null, peer: HEX64.test(peer) ? peer : null };
  }

  function fragment() {
    return parseHash(location.hash);
  }

  const FRAG_TTL_MS = 30 * 60 * 1000;
  const ACTIVE_AUTH_TTL_MS = 10 * 60 * 1000;
  const HANDOFF_DONE_KEY = "verify:webonly_handed_off";

  function fragStorageKey() {
    const tok = token();
    return tok ? "verify:frag:" + tok : null;
  }

  function fragFallbackKey() {
    const tok = token();
    return tok ? "verify:frag_ttl:" + tok : null;
  }

  function activeAuthKey() {
    const tok = token();
    return tok ? "verify:active_auth:" + tok : null;
  }

  function suppressJoinResumeKey() {
    const tok = token();
    return tok ? "verify:suppress_join_resume:" + tok : null;
  }

  function markSuppressJoinResume() {
    const k = suppressJoinResumeKey();
    if (!k) return;
    try {
      sessionStorage.setItem(k, "1");
    } catch {
      // Restricted mode.
    }
  }

  function clearSuppressJoinResume() {
    const k = suppressJoinResumeKey();
    if (!k) return;
    try {
      sessionStorage.removeItem(k);
    } catch {
      // Restricted mode.
    }
  }

  function sweepExpiredFallbackFragments() {
    try {
      const now = Date.now();
      for (let i = localStorage.length - 1; i >= 0; i -= 1) {
        const k = localStorage.key(i);
        if (!k || (!k.startsWith("verify:frag_ttl:") && !k.startsWith("verify:active_auth:"))) continue;
        try {
          const parsed = JSON.parse(localStorage.getItem(k) || "{}");
          if (!parsed.exp || parsed.exp < now) localStorage.removeItem(k);
        } catch {
          localStorage.removeItem(k);
        }
      }
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  function saveActiveAuth(url) {
    const k = activeAuthKey();
    if (!k || !url) return;
    const payload = JSON.stringify({ url, exp: Date.now() + ACTIVE_AUTH_TTL_MS, lastResumeAt: 0 });
    try {
      sessionStorage.setItem(k, payload);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
    try {
      localStorage.setItem(k, payload);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  function consumeActiveAuthForJoin() {
    const supKey = suppressJoinResumeKey();
    if (supKey) {
      try {
        if (sessionStorage.getItem(supKey) === "1") {
          sessionStorage.removeItem(supKey);
          return { mode: "stay", url: null };
        }
      } catch {
        // Restricted mode.
      }
    }
    const k = activeAuthKey();
    if (!k) return { mode: "none", url: null };
    const now = Date.now();
    let found = null;
    for (const store of [sessionStorage, localStorage]) {
      try {
        const raw = store.getItem(k);
        if (!raw) continue;
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed.url === "string" && parsed.exp && parsed.exp > now) {
          found = parsed;
          break;
        }
        store.removeItem(k);
      } catch {
        // Restricted mode.
      }
    }
    if (!found) return { mode: "none", url: null };
    if (found.lastResumeAt && now - Number(found.lastResumeAt) < 15000) {
      clearActiveAuth();
      return { mode: "consent", url: null };
    }
    const updated = JSON.stringify({
      url: found.url,
      exp: found.exp,
      lastResumeAt: now,
    });
    for (const store of [sessionStorage, localStorage]) {
      try {
        store.setItem(k, updated);
      } catch {
        // Restricted mode.
      }
    }
    return { mode: "resume", url: found.url };
  }

  function readActiveAuth() {
    const k = activeAuthKey();
    if (!k) return null;
    const now = Date.now();
    for (const store of [sessionStorage, localStorage]) {
      try {
        const raw = store.getItem(k);
        if (!raw) continue;
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed.url === "string" && parsed.exp && parsed.exp > now) {
          return parsed.url;
        }
        store.removeItem(k);
      } catch {
        // Storage unavailable in restricted browser mode.
      }
    }
    return null;
  }

  function clearActiveAuth() {
    const k = activeAuthKey();
    if (!k) return;
    try {
      sessionStorage.removeItem(k);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
    try {
      localStorage.removeItem(k);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  function readSavedFragment() {
    const key = fragStorageKey();
    if (!key) return null;
    try {
      const saved = sessionStorage.getItem(key);
      if (saved) {
        const frag = parseHash(saved);
        if (frag.key) return frag;
      }
    } catch {
      // Fall through to TTL localStorage fallback (survives KakaoTalk WebView app switches).
    }
    const fbKey = fragFallbackKey();
    if (!fbKey) return null;
    try {
      const raw = localStorage.getItem(fbKey);
      if (!raw) return null;
      const parsed = JSON.parse(raw);
      if (!parsed || typeof parsed.h !== "string" || !parsed.exp || parsed.exp < Date.now()) {
        localStorage.removeItem(fbKey);
        return null;
      }
      const frag = parseHash(parsed.h);
      return frag.key ? frag : null;
    } catch {
      return null;
    }
  }

  function saveFragment() {
    const key = fragStorageKey();
    const frag = fragment();
    if (!key || !frag.key) return;
    const serialized = "#" + frag.key + (frag.peer ? "." + frag.peer : "");
    try {
      sessionStorage.setItem(key, serialized);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
    const fbKey = fragFallbackKey();
    if (!fbKey) return;
    try {
      localStorage.setItem(fbKey, JSON.stringify({ h: serialized, exp: Date.now() + FRAG_TTL_MS }));
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  function clearSavedFragment() {
    const key = fragStorageKey();
    if (key) {
      try {
        sessionStorage.removeItem(key);
      } catch {
        // Storage unavailable in restricted browser mode.
      }
    }
    const fbKey = fragFallbackKey();
    if (fbKey) {
      try {
        localStorage.removeItem(fbKey);
      } catch {
        // Storage unavailable in restricted browser mode.
      }
    }
  }

  function restoreFragment() {
    const curPage = page();
    if (curPage === "return" && document.body.dataset.returnErrorMode !== "true") {
      return;
    }
    if (fragment().key) {
      saveFragment();
      return;
    }
    const saved = readSavedFragment();
    if (saved && saved.key) {
      const normalized = "#" + saved.key + (saved.peer ? "." + saved.peer : "");
      history.replaceState(null, "", location.pathname + location.search + normalized);
      saveFragment();
    }
  }

  const page = () => document.body.dataset.page;
  const token = () => {
    if (document.body.dataset.token) return document.body.dataset.token;
    const m = /^\/r\/([0-9a-f]{64})(?:\/|$)/i.exec(location.pathname || "");
    return m ? m[1].toLowerCase() : undefined;
  };
  const all = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const one = (sel, root = document) => root.querySelector(sel);

  const INAPP_KEY = "verify:inapp";
  let webOnlyLocked = false;
  let handoffTargetUrl = null;
  let handoffCloseTimer = null;
  let handoffVisBound = false;

  function isActualKakaoWebView() {
    return /KAKAOTALK/i.test(navigator.userAgent || "");
  }

  function isInAppWebView() {
    const ua = navigator.userAgent || "";
    return /KAKAOTALK|NAVER\(inapp|Instagram|FBAN|FBAV|Line\/|DaumApps/i.test(ua);
  }

  function isWebOnlyPage() {
    const cur = page();
    return Boolean(cur && cur !== "home" && cur !== "legal");
  }

  function buildCleanExternalUrl() {
    try {
      const parsed = new URL(window.location.href);
      parsed.searchParams.delete("inapp");
      return parsed.toString();
    } catch {
      return window.location.href;
    }
  }

  function closeInAppBrowser() {
    const ua = navigator.userAgent || "";
    if (/KAKAOTALK/i.test(ua)) {
      if (/iPad|iPhone|iPod/i.test(ua)) {
        window.location.href = ["kakaoweb", "closeBrowser"].join("://");
      } else {
        window.location.href = ["kakaotalk", "inappbrowser/close"].join("://");
      }
      window.setTimeout(() => {
        try {
          window.close();
        } catch {
          // Ignore if blocked by WebView policy.
        }
      }, 150);
      return;
    }
    if (/NAVER\(inapp/i.test(ua)) {
      window.location.href = "naversearchapp://inappbrowser?action=close";
      return;
    }
    try {
      window.close();
    } catch {
      // Ignore if blocked by WebView policy.
    }
  }

  function scheduleInAppAutoClose() {
    if (handoffCloseTimer !== null) {
      clearTimeout(handoffCloseTimer);
    }
    handoffCloseTimer = window.setTimeout(() => {
      handoffCloseTimer = null;
      closeInAppBrowser();
    }, 750);

    if (!handoffVisBound) {
      handoffVisBound = true;
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") {
          if (handoffCloseTimer !== null) {
            clearTimeout(handoffCloseTimer);
            handoffCloseTimer = null;
          }
          window.setTimeout(closeInAppBrowser, 160);
        }
      });
    }
  }

  function openInExternalBrowser(manualTap) {
    const extUrl = handoffTargetUrl || buildCleanExternalUrl();
    const ua = navigator.userAgent || "";
    try {
      sessionStorage.setItem(HANDOFF_DONE_KEY, "1");
    } catch {
      // Restricted WebView mode.
    }
    if (/KAKAOTALK/i.test(ua)) {
      window.location.href = ["kakaotalk", "web/openExternal?url=" + encodeURIComponent(extUrl)].join("://");
      scheduleInAppAutoClose();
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
      scheduleInAppAutoClose();
      return true;
    }
    if (manualTap && /iPhone|iPad|iPod/i.test(ua) && /^https:\/\//i.test(extUrl)) {
      window.location.href = extUrl.replace(/^https:\/\//i, "x-safari-https://");
      window.setTimeout(async () => {
        let copied = false;
        if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
          try {
            await navigator.clipboard.writeText(extUrl);
            copied = true;
          } catch {
            copied = false;
          }
        }
        if (!copied) copied = copyWithTextareaFallback(extUrl);
        const note = one("[data-webonly-copied]");
        if (note && copied) note.hidden = false;
      }, 450);
      return true;
    }
    return false;
  }

  function enforceWebOnlyGate() {
    if (!isInAppWebView() || !isWebOnlyPage()) return false;
    if (!handoffTargetUrl) {
      const saved = readSavedFragment();
      if (!fragment().key && saved && saved.key) {
        const normalized = "#" + saved.key + (saved.peer ? "." + saved.peer : "");
        handoffTargetUrl = location.origin + location.pathname + location.search + normalized;
        try {
          const parsed = new URL(handoffTargetUrl);
          parsed.searchParams.delete("inapp");
          handoffTargetUrl = parsed.toString();
        } catch {
          // Keep constructed URL.
        }
      } else {
        handoffTargetUrl = buildCleanExternalUrl();
      }
    }
    webOnlyLocked = true;
    clearSavedFragment();
    clearActiveAuth();
    let alreadyHandedOff = false;
    try {
      alreadyHandedOff = sessionStorage.getItem(HANDOFF_DONE_KEY) === "1";
      sessionStorage.removeItem(INAPP_KEY);
      const scrubbed = new URL(window.location.href);
      scrubbed.searchParams.delete("inapp");
      history.replaceState(null, "", scrubbed.pathname + scrubbed.search);
    } catch {
      // Restricted WebView mode.
    }
    const mainEl = one("main");
    if (mainEl) {
      mainEl.replaceChildren();
      mainEl.hidden = true;
    }
    const gate = one("[data-webonly-gate]");
    if (gate) {
      gate.hidden = false;
    }
    document.body.dataset.webonlyLocked = "true";
    // Never auto-fire `openExternal` on page load/resume: a dormant KakaoTalk In-App WebView
    // waking up when the user opens KakaoTalk to sign a Simple-Auth certificate would hijack
    // the active external web browser back onto the invite URL. If this WebView was already
    // handed off earlier, silently dismiss it without touching the external browser.
    if (alreadyHandedOff) {
      window.setTimeout(closeInAppBrowser, 80);
    }
    return true;
  }

  function detectKakaoInApp() {
    delete document.documentElement.dataset.inapp;
    try {
      sessionStorage.removeItem(INAPP_KEY);
    } catch {
      // Storage unavailable in restricted browser mode.
    }
    return false;
  }

  function isKakaoInApp() {
    return false;
  }

  function inviteLink(frag) {
    if (!frag.key || !frag.peer) return null;
    return location.origin + "/r/" + frag.peer + "#" + frag.key;
  }

  let authInFlight = false;
  let pendingRetry = null;

  const COOKIE_ACK_KEY = "verify:cookie_notice_ack";

  function initCookieNotice() {
    const notice = one("[data-cookie-notice]");
    if (notice) notice.hidden = true;
  }

  function ackCookieNotice() {
    const notice = one("[data-cookie-notice]");
    if (notice) notice.hidden = true;
    try {
      localStorage.setItem(COOKIE_ACK_KEY, "1");
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  function init() {
    authInFlight = false;
    pendingRetry = null;
    detectKakaoInApp();
    sweepExpiredFallbackFragments();
    initCookieNotice();
    if (enforceWebOnlyGate()) {
      return;
    }
    restoreFragment();
    if (page() === "checkout") {
      saveFragment();
      initTossWidget();
    }
    const frag = fragment();
    for (const el of all("[data-needs-key]")) {
      if (el === document.body) continue;
      el.disabled = !frag.key;
    }
    const missing = one("[data-missing-key]");
    if (missing) missing.hidden = Boolean(frag.key);

    const link = inviteLink(frag);
    for (const el of all("[data-show-with-key]")) el.hidden = !frag.key;
    for (const el of all("[data-has-peer]")) el.hidden = !link;
    const noPeer = one("[data-no-peer]");
    if (noPeer) noPeer.hidden = Boolean(link);
    const field = one("[data-invite-link]");
    if (field && link) field.value = link;
    for (const el of all("[data-has-share]")) el.hidden = !(link && navigator.share);
    if (page() === "invite" && link) initKakaoForm();

    if (page() === "start") {
      const params = new URLSearchParams(location.search);
      const startNow = params.get("start");
      if (startNow === "verified") {
        const vBtn = one('[data-action="create"][data-level="VERIFIED"]');
        if (vBtn && !vBtn.disabled) {
          history.replaceState(null, "", location.pathname + "?mode=verified");
          create(vBtn);
          return;
        }
      } else if (startNow === "free") {
        const fBtn = one('[data-action="create"][data-level="SELF_TYPED"]');
        if (fBtn && !fBtn.disabled) {
          history.replaceState(null, "", location.pathname + "?mode=free");
          create(fBtn);
          return;
        }
      }
      const mode = params.get("mode");
      const targetLevel = mode === "verified" ? "VERIFIED" : mode === "free" ? "SELF_TYPED" : null;
      if (targetLevel) {
        const card = one('[data-level-card="' + targetLevel + '"]');
        if (card) {
          card.classList.add("is-highlighted");
          const btn = one('[data-action="create"]', card);
          if (btn && !btn.disabled) btn.focus({ preventScroll: true });
        }
      }
    }
    if (page() === "home") {
      initHome();
      return;
    }
    const curPage = page();
    if (
      curPage === "return" ||
      curPage === "waiting" ||
      curPage === "invite" ||
      curPage === "private" ||
      curPage === "report" ||
      curPage === "hold" ||
      curPage === "notice"
    ) {
      clearActiveAuth();
    }
    if (curPage === "expired") {
      clearActiveAuth();
      clearSavedFragment();
      clearSuppressJoinResume();
      if (location.hash) {
        try {
          history.replaceState(null, "", location.pathname + location.search);
        } catch {
          // Ignore if blocked.
        }
      }
    }
    if (curPage === "join") {
      if (!new URLSearchParams(location.search).has("fresh") && frag.key) {
        const decision = consumeActiveAuthForJoin();
        if (decision.mode === "resume" && decision.url) {
          saveFragment();
          location.replace(decision.url);
          return;
        }
        if (decision.mode === "consent") {
          saveFragment();
          location.replace("/r/" + token() + "/consent" + location.hash);
          return;
        }
      }
      initJoinStory();
    }
    if (curPage === "consent") {
      markSuppressJoinResume();
      const resumeBar = one("[data-resume-auth-bar]");
      if (resumeBar) {
        resumeBar.hidden = !Boolean(readActiveAuth() && frag.key);
      }
      syncConsent();
    }
    if (curPage === "return") {
      startAppStageMorph("return");
      handleReturn();
    }
    if (page() === "private" && document.body.dataset.verified === "true") loadVerifiedPrivate();
    if (page() === "report") initReportSimulator();
    if (page() === "notice") loadNotice();
    if (page() === "waiting" || page() === "hold" || page() === "invite") {
      if (page() === "waiting" || page() === "hold") startAppStageMorph(page());
      poll();
    }
  }

  let tossWidgets = null;

  function showTossError(message) {
    const box = one("[data-toss-error]");
    const text = one("[data-toss-error-text]");
    if (text) text.textContent = message;
    if (box) box.hidden = false;
  }

  function initTossWidget() {
    const root = one("[data-toss-widget]");
    const button = one('[data-action="toss-pay"]');
    if (!root || !button) return;
    if (typeof window.TossPayments !== "function") {
      showTossError("결제 화면을 불러오지 못했어요. 새로고침해 주세요.");
      return;
    }
    const { clientKey, amount } = root.dataset;
    try {
      const widgets = window.TossPayments(clientKey).widgets({
        customerKey: window.TossPayments.ANONYMOUS,
      });
      tossWidgets = widgets;
      widgets
        .setAmount({ currency: "KRW", value: Number(amount) })
        .then(() =>
          Promise.all([
            widgets.renderPaymentMethods({ selector: "#payment-method", variantKey: "DEFAULT" }),
            widgets.renderAgreement({ selector: "#agreement", variantKey: "AGREEMENT" }),
          ]),
        )
        .then(() => {
          button.disabled = false;
        })
        .catch(() => {
          showTossError("결제 화면을 불러오지 못했어요. 잠시 후 다시 시도해 주세요.");
        });
    } catch {
      showTossError("결제 화면을 불러오지 못했어요. 잠시 후 다시 시도해 주세요.");
    }
  }

  async function requestTossPayment(button) {
    const root = one("[data-toss-widget]");
    if (!root || !tossWidgets) return;
    const errBox = one("[data-toss-error]");
    if (errBox) errBox.hidden = true;
    button.disabled = true;
    saveFragment();
    const { orderId, orderName, successPath, failPath } = root.dataset;
    try {
      await tossWidgets.requestPayment({
        orderId,
        orderName,
        successUrl: location.origin + successPath,
        failUrl: location.origin + failPath,
      });
    } catch (error) {
      if (error && error.code === "USER_CANCEL") {
        button.disabled = false;
        return;
      }
      showTossError("결제를 시작하지 못했어요. 잠시 후 다시 시도해 주세요.");
      button.disabled = false;
    }
  }

  function go(path) {
    location.assign(path + location.hash);
  }

  async function create(button) {
    const level = button.dataset.level || "SELF_TYPED";
    if (button.dataset.inapp === "kakao") {
      document.documentElement.dataset.inapp = "kakao";
      try {
        sessionStorage.setItem(INAPP_KEY, "kakao");
      } catch {
        // Storage unavailable in restricted browser mode.
      }
    }
    const buttons = all('[data-action="create"]');
    for (const btn of buttons) btn.disabled = true;
    const error = one("[data-create-error]");
    const errorBody = one("[data-create-error-body]");
    if (error) error.hidden = true;
    try {
      const res = await fetch("/api/rooms", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ level }),
      });
      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        if (res.status === 429 && body.limit_url) {
          location.assign(body.limit_url);
          return;
        }
        if (errorBody) {
          errorBody.textContent = body.error === "enclave_unavailable"
            ? "간편인증 서버에 연결하지 못했어요. 잠시 후 다시 시도해 주세요."
            : "잠시 후 다시 눌러 주세요.";
        }
        throw new Error(String(res.status));
      }
      const room = await res.json();
      const baseTarget = room.checkout_path || ("/r/" + room.token_a);
      const query = isKakaoInApp() ? "?inapp=kakao" : "";
      location.assign(baseTarget + query + "#" + room.key + "." + room.token_b);
    } catch {
      if (error) error.hidden = false;
      for (const btn of buttons) btn.disabled = false;
    }
  }

  function syncConsent() {
    const button = one('[data-action="start-auth"]');
    const master = one("[data-consent-all]");
    const boxes = all("[data-consent-item]");
    const allChecked = boxes.length > 0 && boxes.every((b) => b.checked);
    if (master) master.checked = allChecked;
    if (!button) return;
    if (authInFlight) {
      button.disabled = true;
      return;
    }
    button.disabled = !(allChecked && Boolean(fragment().key));
  }

  async function startAuth(button) {
    if (authInFlight) return;
    const errorBox = one("[data-auth-start-error]");
    const errorText = one("[data-auth-start-error-text]");
    if (errorBox) errorBox.hidden = true;
    const boxes = all("[data-consent-item]");
    if (!boxes.every((b) => b.checked) || !fragment().key) {
      syncConsent();
      return;
    }
    authInFlight = true;
    saveFragment();
    button.disabled = true;
    try {
      const res = await fetch("/api/r/" + token() + "/auth/start", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ consented: true }),
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok && data.redirect_url) {
        clearSuppressJoinResume();
        saveActiveAuth(data.redirect_url);
        location.assign(data.redirect_url);
        return;
      }
      clearActiveAuth();
      if (res.status === 429 && data.limit_url) {
        location.assign(data.limit_url);
        return;
      }
      if (errorText) {
        errorText.textContent = data.error === "auth_limit_reached"
          ? "간편인증 시도 횟수를 모두 사용했어요."
          : data.error === "enclave_unavailable"
            ? "간편인증 서버에 연결하지 못했어요. 잠시 후 다시 시도해 주세요."
            : "간편인증을 시작하지 못했어요. 잠시 후 다시 시도해 주세요.";
      }
      if (errorBox) errorBox.hidden = false;
    } catch {
      if (errorText) errorText.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      if (errorBox) errorBox.hidden = false;
    }
    authInFlight = false;
    syncConsent();
  }

  function parseReturnToken(rawHash) {
    const match = /^#t=(.+)$/.exec(rawHash || "");
    if (!match) return null;
    try {
      return decodeURIComponent(match[1]);
    } catch {
      return null;
    }
  }

  async function handleReturn() {
    if (document.body.dataset.returnErrorMode === "true") return;
    const loading = one("[data-return-loading]");
    const noKey = one("[data-return-no-key]");
    const mismatch = one("[data-return-mismatch]");
    const errBox = one("[data-return-error]");
    const errTitle = one("[data-return-error-title]");
    const errBody = one("[data-return-error-body]");
    const retry = one("[data-return-retry]");

    const partnerToken = parseReturnToken(location.hash);
    const saved = readSavedFragment();

    if (!saved || !saved.key) {
      clearSavedFragment();
      history.replaceState(null, "", location.pathname);
      if (loading) loading.hidden = true;
      if (noKey) noKey.hidden = false;
      return;
    }

    function showReturnError(title, body, onRetry) {
      if (loading) loading.hidden = true;
      if (errTitle) errTitle.textContent = title;
      if (errBody) errBody.textContent = body;
      if (errBox) errBox.hidden = false;
      if (retry) {
        pendingRetry = onRetry;
        if (onRetry) retry.dataset.action = "retry-return";
        else delete retry.dataset.action;
        retry.hidden = false;
        retry.disabled = false;
      }
    }

    const restoredHash = "#" + saved.key + (saved.peer ? "." + saved.peer : "");
    if (!partnerToken) {
      history.replaceState(null, "", location.pathname + restoredHash);
      showReturnError("인증 결과를 찾지 못했어요", "간편인증을 다시 진행해 주세요.", null);
      return;
    }

    const isReverify = document.body.dataset.returnReverify === "true";
    const endpoint = "/api/r/" + token() + (isReverify ? "/reverify" : "/submit");

    async function attemptSubmit() {
      if (loading) loading.hidden = false;
      if (errBox) errBox.hidden = true;
      if (retry) {
        retry.hidden = true;
        retry.disabled = true;
      }
      try {
        const res = await fetch(endpoint, {
          method: "POST",
          cache: "no-store",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ key: saved.key, partner_token: partnerToken }),
        });
        if (res.ok) {
          pendingRetry = null;
          clearActiveAuth();
          const out = await res.json();
          history.replaceState(null, "", location.pathname);
          if (out.to === "WAITING_FOR_PARTNER") {
            location.replace("/r/" + token() + "/invite" + restoredHash);
          } else if (out.to === "OPENED") {
            location.replace("/r/" + token() + "/report" + restoredHash);
          } else {
            location.replace("/r/" + token() + restoredHash);
          }
          return;
        }
        const { error } = await res.json().catch(() => ({}));
        if (error === "token_mismatch") {
          pendingRetry = null;
          clearActiveAuth();
          clearSavedFragment();
          history.replaceState(null, "", location.pathname);
          if (loading) loading.hidden = true;
          if (mismatch) mismatch.hidden = false;
          return;
        }
        if (error === "expired") {
          pendingRetry = null;
          clearActiveAuth();
          clearSavedFragment();
          location.replace("/r/" + token());
          return;
        }
        if (error === "already_submitted" || error === "closed") {
          pendingRetry = null;
          clearActiveAuth();
          location.replace("/r/" + token() + restoredHash);
          return;
        }
        if (res.status < 500) {
          history.replaceState(null, "", location.pathname + restoredHash);
          showReturnError(
            "결과를 반영하지 못했어요",
            SUBMIT_ERRORS[error] || "잠시 후 다시 시도해 주세요.",
            null,
          );
          return;
        }
        showReturnError(
          "결과를 반영하지 못했어요",
          SUBMIT_ERRORS[error] || "일시적인 오류가 발생했어요. 다시 시도해 주세요.",
          attemptSubmit,
        );
      } catch {
        showReturnError("연결이 끊겼어요", "다시 시도해 주세요.", attemptSubmit);
      }
    }

    await attemptSubmit();
  }

  function safeHttpsUrl(raw) {
    try {
      const parsed = new URL(raw);
      return parsed.protocol === "https:" ? parsed.href : null;
    } catch {
      return null;
    }
  }

  function renderSourceBox(el, sourceLine, citation) {
    if (!el) return;
    el.textContent = "";
    const a = citation && citation.attribution;
    const safeUrl = a ? safeHttpsUrl(a.url) : null;
    if (!a || !safeUrl) {
      const span = document.createElement("span");
      span.className = "source";
      const dot = document.createElement("span");
      dot.className = "dot";
      dot.setAttribute("aria-hidden", "true");
      span.append(dot, document.createTextNode("출처 · " + sourceLine));
      el.append(span);
      return;
    }
    const leadProducer = (a.producer || "").split("·")[0].trim() || a.producer;
    const wrap = document.createElement("div");
    wrap.className = "source source-kosis";
    const dot = document.createElement("span");
    dot.className = "dot";
    dot.setAttribute("aria-hidden", "true");
    const body = document.createElement("div");
    body.className = "source-body";

    const head = document.createElement("span");
    head.textContent = "출처 · " + leadProducer + " 「" + a.survey + "」 " + citation.survey_year + " ·";

    const tableLink = document.createElement("a");
    tableLink.href = safeUrl;
    tableLink.target = "_blank";
    tableLink.rel = "noopener noreferrer";
    tableLink.textContent = "KOSIS " + a.table_id;
    const sr1 = document.createElement("span");
    sr1.className = "sr-only";
    sr1.textContent = " 통계표, 새 창에서 열기";
    tableLink.append(sr1);

    const details = document.createElement("details");
    details.className = "source-more";
    const summary = document.createElement("summary");
    summary.textContent = "출처 자세히";
    const dl = document.createElement("dl");
    dl.className = "source-list";

    const addRow = (term, descNode) => {
      const dt = document.createElement("dt");
      dt.textContent = term;
      const dd = document.createElement("dd");
      dd.append(descNode);
      dl.append(dt, dd);
    };
    addRow("작성기관", document.createTextNode(a.producer));
    addRow("조사명", document.createTextNode("「" + a.survey + "」 " + citation.survey_year + "년, " + citation.reference_date + " 기준 자산"));
    addRow("통계표", document.createTextNode("「" + a.table_title + "」"));
    addRow("자료갱신일", document.createTextNode(a.compiled_on));
    addRow("조회일", document.createTextNode(a.read_on));

    const urlLink = document.createElement("a");
    urlLink.href = safeUrl;
    urlLink.target = "_blank";
    urlLink.rel = "noopener noreferrer";
    urlLink.textContent = a.url;
    const sr2 = document.createElement("span");
    sr2.className = "sr-only";
    sr2.textContent = " 새 창에서 열기";
    urlLink.append(sr2);
    addRow("URL", urlLink);

    details.append(summary, dl);
    body.append(head, tableLink, details);
    wrap.append(dot, body);
    el.append(wrap);
  }

  function privateSegmentLabel(segment, method) {
    if (method === "published_scaled") return "1인 가구";
    const sex = segment.sex === "female" ? "여성" : "남성";
    return segment.age_from + "~" + segment.age_to + "세 " + sex + " 1인 가구";
  }

  function percentileBadgeText(topPercent) {
    if (topPercent <= 10) return "상위 10%권";
    if (topPercent <= 25) return "상위 25%권";
    if (topPercent <= 50) return "▲ 중앙값 상회";
    return "자산 형성 구간";
  }

  function renderPrivateLandmarks(container, rows) {
    if (!container || !Array.isArray(rows)) return;
    container.textContent = "";
    const existingSvg = document.querySelector("svg");
    const ns = existingSvg ? existingSvg.namespaceURI : "http://www.w3.org/2000/svg";
    for (const r of rows) {
      const row = document.createElement("div");
      row.className = "hbar-row" + (r.is_highlight ? " is-highlight" : "");

      const meta = document.createElement("div");
      meta.className = "hbar-meta";
      const lbl = document.createElement("span");
      lbl.className = "hbar-lbl";
      lbl.append(document.createTextNode(r.label));
      if (r.badge) {
        lbl.append(document.createTextNode(" "));
        const pin = document.createElement("em");
        pin.className = "hbar-pin";
        pin.textContent = r.badge;
        lbl.append(pin);
      }
      const val = document.createElement("strong");
      val.className = "hbar-val tnum";
      val.textContent = r.value;
      meta.append(lbl, val);

      const svg = document.createElementNS(ns, "svg");
      svg.setAttribute("class", "hbar-svg");
      svg.setAttribute("viewBox", "0 0 320 10");
      svg.setAttribute("aria-hidden", "true");
      const bg = document.createElementNS(ns, "rect");
      bg.setAttribute("x", "0");
      bg.setAttribute("y", "1");
      bg.setAttribute("width", "320");
      bg.setAttribute("height", "8");
      bg.setAttribute("rx", "4");
      bg.setAttribute("class", "svg-bar-track");
      const fg = document.createElementNS(ns, "rect");
      fg.setAttribute("x", "0");
      fg.setAttribute("y", "1");
      fg.setAttribute("width", String(r.bar_w || 4));
      fg.setAttribute("height", "8");
      fg.setAttribute("rx", "4");
      fg.setAttribute("class", r.bar_class || "svg-hbar-bench");
      svg.append(bg, fg);

      row.append(meta, svg);
      container.append(row);
    }
  }

  function renderDecileTrack(el, percentile) {
    if (!el) return;
    el.textContent = "";
    const labels = ["1분위", "2분위", "3분위", "4분위", "5분위", "6분위", "7분위", "8분위", "9분위", "10분위"];
    const clamped = Math.max(0, Math.min(99, Number(percentile) || 0));
    const currentIdx = Math.floor(clamped / 10);
    labels.forEach((lbl, idx) => {
      const col = document.createElement("div");
      let cls = "decile-col decile-h-" + idx;
      if (idx <= currentIdx) cls += " is-reached";
      if (idx === currentIdx) cls += " is-current";
      if (idx === 4) cls += " is-median-edge";
      col.className = cls;
      if (idx === currentIdx) {
        const pin = document.createElement("span");
        pin.className = "decile-pin";
        pin.textContent = "내 위치";
        col.append(pin);
      }
      const bar = document.createElement("div");
      bar.className = "decile-bar";
      const text = document.createElement("span");
      text.className = "decile-lbl";
      text.textContent = lbl;
      col.append(bar, text);
      el.append(col);
    });
  }

  async function loadVerifiedPrivate() {
    const frag = fragment();
    if (!frag.key) return;
    const errBox = one("[data-private-error]");
    const errText = one("[data-private-error-text]");
    try {
      const res = await fetch("/api/r/" + token() + "/private", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ key: frag.key }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok || !data.private) {
        if (errText) errText.textContent = "나만 보는 결과를 불러오지 못했어요.";
        if (errBox) errBox.hidden = false;
        return;
      }
      const pr = data.private;
      const bm = data.benchmarks;
      const seg = one("[data-private-segment]");
      if (seg) seg.textContent = privateSegmentLabel(pr.segment, pr.method) + " 중 순자산";
      const badge = one("[data-private-badge]");
      if (badge) badge.textContent = percentileBadgeText(pr.top_percent);
      const top = one("[data-private-top]");
      if (top) top.textContent = String(pr.top_percent);
      if (bm) {
        const brk = one("[data-private-bracket]");
        if (brk && bm.user_bracket_label) brk.textContent = bm.user_bracket_label;
        const med = one("[data-private-med]");
        if (med && bm.single_median_eok) med.textContent = bm.single_median_eok;
        const mean = one("[data-private-mean]");
        if (mean && bm.single_mean_eok) mean.textContent = bm.single_mean_eok;
        const p90 = one("[data-private-p90]");
        if (p90 && bm.single_p90_eok) p90.textContent = bm.single_p90_eok;
        renderPrivateLandmarks(one("[data-private-landmarks]"), bm.landmarks);
        const fin = one("[data-private-fin]");
        if (fin && bm.fin_share_label) fin.textContent = bm.fin_share_label;
        const real = one("[data-private-real]");
        if (real && bm.real_share_label) real.textContent = bm.real_share_label;
        const finRect = one("[data-private-fin-rect]");
        const realRect = one("[data-private-real-rect]");
        if (finRect && typeof bm.fin_svg_w === "number") {
          finRect.setAttribute("width", String(bm.fin_svg_w));
        }
        if (realRect && typeof bm.fin_svg_w === "number" && typeof bm.real_svg_w === "number") {
          realRect.setAttribute("x", String(bm.fin_svg_w));
          realRect.setAttribute("width", String(bm.real_svg_w));
        }
        const kLink = one("[data-private-kosis-link]");
        const safeKosis = bm.kosis_single_url ? safeHttpsUrl(bm.kosis_single_url) : null;
        if (kLink && safeKosis) {
          kLink.href = safeKosis;
          if (bm.kosis_single_table_id) kLink.textContent = "KOSIS " + bm.kosis_single_table_id;
        }
        if (bm.ed) {
          const ed = bm.ed;
          const acc = one("[data-ed-priv-accent]");
          if (acc && ed.hero_accent) acc.textContent = ed.hero_accent;
          if (ed.gauge) {
            const gFill = one("[data-ed-priv-gauge-fill]");
            const gTick = one("[data-ed-priv-gauge-tick]");
            const gDot = one("[data-ed-priv-gauge-dot]");
            const gPeer = one("[data-ed-priv-gauge-peer]");
            const gUser = one("[data-ed-priv-gauge-user]");
            if (gFill) gFill.setAttribute("width", String(ed.gauge.fill_w));
            if (gTick) gTick.setAttribute("x", String(ed.gauge.peer_tick_x));
            if (gDot) gDot.setAttribute("cx", String(ed.gauge.user_x));
            if (gPeer) {
              gPeer.setAttribute("x", String(ed.gauge.peer_lbl_x));
              gPeer.textContent = ed.gauge.peer_label;
            }
            if (gUser) {
              gUser.setAttribute("x", String(ed.gauge.user_lbl_x));
              gUser.textContent = ed.gauge.user_label;
            }
          }
          const allocEye = one("[data-ed-priv-alloc-eyebrow]");
          if (allocEye && ed.alloc_eyebrow) allocEye.textContent = ed.alloc_eyebrow;
          const a80 = one("[data-ed-priv-alloc-80]");
          if (a80 && ed.alloc_housing) a80.textContent = ed.alloc_housing;
          const a10a = one("[data-ed-priv-alloc-10a]");
          if (a10a && ed.alloc_wedding) a10a.textContent = ed.alloc_wedding;
          const a10b = one("[data-ed-priv-alloc-10b]");
          if (a10b && ed.alloc_reserve) a10b.textContent = ed.alloc_reserve;
        }
      }
      renderDecileTrack(one("[data-private-deciles]"), pr.percentile);
      const meter = one("[data-private-meter]");
      if (meter) {
        meter.value = pr.percentile;
        meter.textContent = String(pr.percentile);
      }
      const pub = one("[data-private-published]");
      if (pub) pub.hidden = pr.method !== "published_scaled";
      renderSourceBox(one("[data-private-source]"), pr.source, pr.citation);
      const card = one("[data-private-card]");
      if (card) card.hidden = false;

      let checks = [];
      try {
        checks = JSON.parse(document.body.dataset.checks || "[]");
      } catch {
        checks = [];
      }
      const failed = new Set(data.failed_checks || []);
      const checksCard = one("[data-private-checks-card]");
      const checksBox = one("[data-private-checks]");
      if (checksCard && checksBox && checks.length > 0) {
        checksBox.textContent = "";
        for (const item of checks) {
          const row = document.createElement("div");
          row.className = "check-row";
          const label = document.createElement("span");
          label.className = "item";
          const isFailed = failed.has(item.code);
          label.textContent = isFailed ? item.label : item.label + " 없음";
          const badge = document.createElement("span");
          badge.className = isFailed ? "chip chip-danger" : "chip chip-green";
          badge.textContent = isFailed ? "확인 필요" : "이상 없음";
          row.append(label, badge);
          checksBox.append(row);
        }
        checksCard.hidden = false;
      }
    } catch {
      if (errText) errText.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      if (errBox) errBox.hidden = false;
    }
  }

  async function loadNotice() {
    const frag = fragment();
    if (!frag.key) return;
    const errBox = one("[data-notice-error]");
    const errText = one("[data-notice-error-text]");
    try {
      const res = await fetch("/api/r/" + token() + "/private", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ key: frag.key }),
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (data.error === "expired" || data.error === "closed") {
          replaceOrReload("/r/" + token());
          return;
        }
        if (errText) errText.textContent = "안내 내용을 불러오지 못했어요. 다시 열어 주세요.";
        if (errBox) errBox.hidden = false;
        return;
      }
      if (data.status === "OPENED") {
        replaceOrReload("/r/" + token() + "/report");
        return;
      }
      if (data.disclosed || !data.flagged) {
        replaceOrReload("/r/" + token());
        return;
      }
      const list = one("[data-notice-items]");
      const card = one("[data-notice-card]");
      const labels = Array.isArray(data.failed_check_labels) ? data.failed_check_labels : [];
      if (list && card && labels.length > 0) {
        list.textContent = "";
        for (const label of labels) {
          const li = document.createElement("li");
          li.className = "notice-item";
          li.textContent = label;
          list.append(li);
        }
        card.hidden = false;
        for (const btn of all("[data-notice-actions] button")) btn.disabled = false;
      } else {
        if (errText) errText.textContent = "안내 내용을 불러오지 못했어요. 다시 열어 주세요.";
        if (errBox) errBox.hidden = false;
      }
    } catch {
      if (errText) errText.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      if (errBox) errBox.hidden = false;
    }
  }

  function keepHold() {
    const panel = one("[data-notice-hold-panel]");
    if (panel) {
      panel.hidden = false;
      panel.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  }

  async function discloseNotice() {
    const frag = fragment();
    if (!frag.key) return;
    const errBox = one("[data-notice-error]");
    const errText = one("[data-notice-error-text]");
    if (errBox) errBox.hidden = true;
    const buttons = all("[data-notice-actions] button, [data-notice-hold-panel] button");
    for (const btn of buttons) btn.disabled = true;
    try {
      const res = await fetch("/api/r/" + token() + "/disclose", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ key: frag.key }),
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok) {
        if (data.to === "OPENED") {
          replaceOrReload("/r/" + token() + "/report");
        } else {
          replaceOrReload("/r/" + token());
        }
        return;
      }
      if (data.error === "expired" || data.error === "closed") {
        replaceOrReload("/r/" + token());
        return;
      }
      if (errText) errText.textContent = "공개 처리에 실패했어요. 잠시 후 다시 시도해 주세요.";
      if (errBox) errBox.hidden = false;
    } catch {
      if (errText) errText.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      if (errBox) errBox.hidden = false;
    }
    for (const btn of buttons) btn.disabled = false;
  }

  async function refreshReport(button) {
    button.disabled = true;
    const errBox = one("[data-refresh-error]");
    const errText = one("[data-refresh-error-text]");
    if (errBox) errBox.hidden = true;
    try {
      const res = await fetch("/api/r/" + token() + "/report/refresh", {
        method: "POST",
        cache: "no-store",
      });
      if (res.ok) {
        location.reload();
        return;
      }
      const data = await res.json().catch(() => ({}));
      if (data.error === "retention_expired" || data.error === "expired") {
        location.reload();
        return;
      }
      if (errText) {
        errText.textContent = data.error === "refresh_limit_reached"
          ? "오늘 다시 열기 횟수를 모두 사용했어요. 내일 다시 시도해 주세요."
          : "리포트를 다시 열지 못했어요. 잠시 후 다시 눌러 주세요.";
      }
      if (errBox) errBox.hidden = false;
    } catch {
      if (errText) errText.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      if (errBox) errBox.hidden = false;
    }
    button.disabled = false;
  }

  const AMOUNTS = {
    net_assets: { min: -MAX_MAN, max: MAX_MAN, empty: "순자산을 입력해 주세요" },
    take_home_monthly: { min: 0, max: MAX_MAN, empty: "월 실수령액을 입력해 주세요" },
    spending_monthly: { min: 0, max: MAX_MAN, empty: "월 지출을 입력해 주세요" },
  };
  const CHOICES = ["sex", "allowance_to_parents", "rent_by_transfer", "other_transfers"];

  function setError(form, name, message) {
    const box = one('[data-field="' + name + '"]', form);
    const text = one('[data-error-for="' + name + '"]', form);
    const hasErr = Boolean(message);
    if (box) {
      box.classList.toggle("has-error", hasErr);
      for (const ctrl of all("input", box)) {
        if (hasErr) {
          ctrl.setAttribute("aria-invalid", "true");
          if (text && text.id) ctrl.setAttribute("aria-describedby", text.id);
        } else {
          ctrl.removeAttribute("aria-invalid");
          ctrl.removeAttribute("aria-describedby");
        }
      }
    }
    if (text) {
      text.hidden = !hasErr;
      if (hasErr) text.textContent = message;
    }
  }

  function formatManWon(man) {
    if (man === 0) return "0원";
    const sign = man < 0 ? "-" : "";
    const abs = Math.abs(man);
    const jo = Math.floor(abs / 100000000);
    const eok = Math.floor((abs % 100000000) / 10000);
    const rem = abs % 10000;
    const parts = [];
    if (jo > 0) parts.push(jo.toLocaleString("ko-KR") + "조");
    if (eok > 0) parts.push(eok.toLocaleString("ko-KR") + "억");
    if (rem > 0) parts.push(rem.toLocaleString("ko-KR") + "만");
    return sign + parts.join(" ") + " 원";
  }

  function updateWonPreview(input) {
    const preview = one('[data-won-preview="' + input.name + '"]');
    if (!preview) return;
    const raw = input.value.trim();
    const man = raw === "" ? null : readNumber(raw);
    if (man === null || man < -MAX_MAN || man > MAX_MAN) {
      preview.hidden = true;
      preview.textContent = "";
      return;
    }
    preview.textContent = formatManWon(man);
    preview.hidden = false;
  }

  function switchInputStep(stepNum) {
    const s1 = one('[data-input-step="1"]');
    const s2 = one('[data-input-step="2"]');
    const ind = one("[data-input-step-indicator]");
    if (!s1 || !s2) return;
    if (stepNum === 2) {
      s1.hidden = true;
      s2.hidden = false;
      if (ind) ind.textContent = "2 / 2";
    } else {
      s2.hidden = true;
      s1.hidden = false;
      if (ind) ind.textContent = "1 / 2";
    }
  }

  function nextInputStep() {
    const form = one('[data-form="submit"]');
    if (!form) return;
    let ok = true;
    for (const [name, rule] of Object.entries(AMOUNTS)) {
      const raw = form.elements[name].value.trim();
      const man = raw === "" ? null : readNumber(raw);
      let message = "";
      if (raw === "") message = rule.empty;
      else if (man === null) message = rule.min < 0 ? "숫자만 입력해 주세요 (- 가능)" : "숫자만 입력해 주세요";
      else if (man < rule.min || man > rule.max) message = "입력 범위를 넘었어요";
      setError(form, name, message);
      if (message) ok = false;
    }
    const year = readNumber(form.elements.birth_year.value.trim());
    const yearMessage = form.elements.birth_year.value.trim() === ""
      ? "출생 연도를 입력해 주세요"
      : year === null || year < 1900 || year > 2100
        ? "4자리 연도로 입력해 주세요"
        : "";
    setError(form, "birth_year", yearMessage);
    if (yearMessage) ok = false;
    const pickedSex = one('input[name="sex"]:checked', form);
    setError(form, "sex", pickedSex ? "" : "성별을 골라 주세요");
    if (!pickedSex) ok = false;
    if (!ok) {
      const first = one('[data-input-step="1"] .has-error', form);
      if (first) {
        const ctrl = one("input", first);
        if (ctrl) ctrl.focus({ preventScroll: true });
      }
      return;
    }
    switchInputStep(2);
  }

  function readNumber(raw) {
    const cleaned = raw.replace(/[\s,]/g, "").replace(/^−/, "-");
    return /^-?\d+$/.test(cleaned) ? Number(cleaned) : null;
  }

  function readForm(form) {
    const input = {};
    let ok = true;
    for (const [name, rule] of Object.entries(AMOUNTS)) {
      const raw = form.elements[name].value.trim();
      const man = raw === "" ? null : readNumber(raw);
      let message = "";
      if (raw === "") message = rule.empty;
      else if (man === null) message = rule.min < 0 ? "숫자만 입력해 주세요 (빚이 더 많으면 - 를 앞에)" : "숫자만 입력해 주세요";
      else if (man < rule.min || man > rule.max) message = "입력할 수 있는 범위를 넘었어요";
      setError(form, name, message);
      if (message) ok = false;
      else input[name] = man * 10000;
    }
    const year = readNumber(form.elements.birth_year.value.trim());
    const yearMessage = form.elements.birth_year.value.trim() === "" ? "출생 연도를 입력해 주세요"
      : year === null || year < 1900 || year > 2100 ? "네 자리 연도로 입력해 주세요" : "";
    setError(form, "birth_year", yearMessage);
    if (yearMessage) ok = false;
    else input.birth_year = year;
    for (const name of CHOICES) {
      const picked = one('input[name="' + name + '"]:checked', form);
      setError(form, name, picked ? "" : "하나를 골라 주세요");
      if (picked) input[name] = picked.value;
      else ok = false;
    }
    if (!ok) {
      const first = one(".has-error", form);
      if (first) {
        if (first.closest('[data-input-step="1"]')) switchInputStep(1);
        else if (first.closest('[data-input-step="2"]')) switchInputStep(2);
        const ctrl = one("input", first);
        if (ctrl) ctrl.focus({ preventScroll: true });
      }
      return null;
    }
    return input;
  }

  const SUBMIT_ERRORS = {
    wrong_key: "링크의 열쇠가 맞지 않아요. 받은 링크 전체를 다시 열어 주세요.",
    level_mismatch: "이 방의 단계와 맞지 않아요. 받은 링크를 다시 열어 주세요.",
    invalid_input: "입력한 값을 다시 확인해 주세요.",
    no_segment: "아직 이 나이대의 기준표가 없어요. 출생 연도를 확인해 주세요.",
    not_found: "링크를 찾을 수 없어요.",
  };

  async function submit(form) {
    const frag = fragment();
    const errorBox = one("[data-submit-error]", form);
    errorBox.hidden = true;
    if (!frag.key) return;
    const input = readForm(form);
    if (!input) return;
    const button = one('button[type="submit"]', form);
    button.disabled = true;
    const started = performance.now();
    try {
      const res = await fetch("/api/r/" + token() + "/submit", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ key: frag.key, level: document.body.dataset.level, input }),
      });
      if (res.ok) {
        showPage(await res.text());
        window.verifySubmitMs = performance.now() - started;
        return;
      }
      const { error } = await res.json().catch(() => ({}));
      if (error === "expired" || error === "closed" || error === "already_submitted") {
        location.replace("/r/" + token() + location.hash);
        return;
      }
      one("[data-submit-error-text]", errorBox).textContent = SUBMIT_ERRORS[error] || "잠시 후 다시 시도해 주세요.";
      errorBox.hidden = false;
    } catch {
      one("[data-submit-error-text]", errorBox).textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
      errorBox.hidden = false;
    }
    button.disabled = false;
  }

  function showPage(html) {
    const doc = new DOMParser().parseFromString(html, "text/html");
    const main = one("main", doc);
    one("main").replaceWith(document.adoptNode(main));
    document.title = doc.title;
    Object.assign(document.body.dataset, doc.body.dataset);
    delete document.body.dataset.needsKey;
    history.replaceState(null, "", "/r/" + token() + location.hash);
    window.scrollTo(0, 0);
    init();
    const target = one("main [data-focus-target]") || one("main h1");
    if (target) {
      if (!target.hasAttribute("tabindex")) target.setAttribute("tabindex", "-1");
      target.focus({ preventScroll: true });
    }
  }

  function kakaoPresetText(preset) {
    const isVerified = document.body.dataset.verified === "true";
    if (preset === "calm") {
      return isVerified
        ? "[FairProve] 우리 둘 합산 리포트 방을 만들었어요.\n서로의 연봉과 잔고는 비공개이고, 공적자료로 합산 저축 여력과 클린 패스만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요."
        : "[FairProve] 우리 둘 합산 계산 방을 만들었어요.\n서로 입력한 숫자는 보이지 않고, 합친 결과만 함께 열려요.\n아래 링크를 끝까지 눌러 참여해 주세요.";
    }
    if (preset === "short") {
      return "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n아래 링크 끝까지 눌러서 참여해 줘.";
    }
    return isVerified
      ? "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n연봉이랑 잔고는 비공개로 두고, 공적자료로 우리 둘이 함께 모을 수 있는 금액만 같이 확인해 보자."
      : "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대!\n각자 입력한 금액은 비공개로 두고, 둘이 합쳤을 때 미래 그림만 같이 확인해 보자.";
  }

  function syncKakaoPreview() {
    const input = one("[data-kakao-input]");
    const preview = one("[data-kakao-preview]");
    if (!input || !preview) return;
    preview.textContent = input.value.trim() || kakaoPresetText("warm");
  }

  function initKakaoForm() {
    const input = one("[data-kakao-input]");
    if (!input) return;
    if (!input.value.trim()) input.value = kakaoPresetText("warm");
    syncKakaoPreview();
  }

  function selectKakaoPreset(button) {
    const preset = button.dataset.kakaoPreset || "warm";
    for (const btn of all("[data-kakao-preset]")) {
      btn.classList.toggle("is-active", btn === button);
    }
    const input = one("[data-kakao-input]");
    if (input) {
      input.value = kakaoPresetText(preset);
      syncKakaoPreview();
    }
  }

  function shareBody() {
    const input = one("[data-kakao-input]");
    if (input && input.value.trim()) return input.value.trim();
    return kakaoPresetText("warm");
  }

  function shareText(link) {
    return shareBody() + "\n\n" + link;
  }

  function copyWithTextareaFallback(text) {
    const area = document.createElement("textarea");
    area.value = text;
    area.className = "copy-scratch";
    area.setAttribute("readonly", "");
    document.body.appendChild(area);
    area.focus();
    area.select();
    area.setSelectionRange(0, text.length);
    let ok = false;
    try {
      ok = document.execCommand("copy");
    } catch {
      ok = false;
    }
    document.body.removeChild(area);
    return ok;
  }

  async function copy(kind) {
    const link = inviteLink(fragment());
    if (!link) return;
    const text = kind === "message" ? shareText(link) : link;
    let done = false;
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      try {
        await navigator.clipboard.writeText(text);
        done = true;
      } catch {
        done = false;
      }
    }
    if (!done) {
      done = copyWithTextareaFallback(text);
    }
    const okMsg = kind === "message"
      ? "카카오톡 초대 메시지를 복사했어요. 대화창에 바로 붙여 넣어 주세요."
      : "초대 링크를 복사했어요. 카카오톡 대화창에 붙여 넣어 주세요.";
    for (const el of all("[data-copied]")) {
      el.textContent = done ? okMsg : "복사하지 못했어요. 위 메시지나 링크를 길게 눌러 복사해 주세요.";
    }
  }

  async function share() {
    const link = inviteLink(fragment());
    if (!link || !navigator.share) return;
    try {
      await navigator.share({
        title: "우리 둘이 함께하면 어떤 미래일까? · FairProve",
        text: shareBody(),
        url: link,
      });
    } catch {
      // The person closed the share sheet.
    }
  }

  function kakaoInviteLink(frag) {
    if (!frag.key || !frag.peer) return null;
    return location.origin + "/r/" + frag.peer + "#" + frag.key;
  }

  async function sendViaKakao() {
    const frag = fragment();
    const link = kakaoInviteLink(frag);
    if (!link) return;
    const jsKey = (document.body.dataset.kakaoJsKey || "").trim();
    if (jsKey && window.Kakao && window.Kakao.Share) {
      try {
        if (!window.Kakao.isInitialized()) {
          window.Kakao.init(jsKey);
        }
        window.Kakao.Share.sendDefault({
          objectType: "feed",
          content: {
            title: "우리 둘이 함께하면 어떤 미래일까? · FairProve",
            description: shareBody(),
            imageUrl: location.origin + "/static/fairprove-hero.jpg",
            link: {
              mobileWebUrl: link,
              webUrl: link,
            },
          },
          buttons: [
            {
              title: "웹에서 초대장 열기",
              link: {
                mobileWebUrl: link,
                webUrl: link,
              },
            },
          ],
        });
        return;
      } catch {
        // Fall through to native mobile share or clipboard fallback.
      }
    }
    if (navigator.share) {
      try {
        await navigator.share({
          title: "우리 둘이 함께하면 어떤 미래일까? · FairProve",
          text: shareBody(),
          url: link,
        });
        return;
      } catch {
        return;
      }
    }
    await copy("message");
  }

  async function subscribeAlimtalk(button) {
    const phoneInput = one("[data-notify-phone]");
    const errEl = one("[data-notify-error]");
    const formEl = one("[data-notify-form]");
    const doneEl = one("[data-notify-done]");
    if (!phoneInput) return;
    if (errEl) errEl.hidden = true;
    const raw = phoneInput.value.trim();
    if (!raw) {
      if (errEl) {
        errEl.textContent = "휴대폰 번호를 입력해 주세요.";
        errEl.hidden = false;
      }
      return;
    }
    button.disabled = true;
    try {
      const res = await fetch("/api/r/" + token() + "/kakao/notify", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ phone: raw }),
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok && data.subscribed) {
        phoneInput.value = "";
        if (formEl) formEl.hidden = true;
        if (doneEl) doneEl.hidden = false;
        return;
      }
      if (errEl) {
        errEl.textContent = data.error === "invalid_phone"
          ? "올바른 휴대폰 번호(010으로 시작하는 10~11자리)를 입력해 주세요."
          : "알림톡 신청에 실패했어요. 잠시 후 다시 시도해 주세요.";
        errEl.hidden = false;
      }
    } catch {
      if (errEl) {
        errEl.textContent = "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.";
        errEl.hidden = false;
      }
    }
    button.disabled = false;
  }

  function renderKakaoBotButtons(container, buttons) {
    if (!Array.isArray(buttons) || buttons.length === 0) return;
    const wrap = document.createElement("div");
    wrap.className = "kakao-bot-btns";
    for (const btn of buttons) {
      if (btn.action === "webLink" && typeof btn.webLinkUrl === "string") {
        const a = document.createElement("a");
        a.className = "btn btn-kakao kakao-bot-btn";
        a.href = btn.webLinkUrl;
        a.textContent = btn.label || "열기";
        wrap.append(a);
      } else {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "btn btn-outline kakao-bot-btn";
        b.dataset.action = "kakao-bot-send";
        b.dataset.utterance = btn.messageText || btn.label || "";
        if (btn.extra && btn.extra.intent) b.dataset.intent = btn.extra.intent;
        if (btn.extra && btn.extra.level) b.dataset.level = btn.extra.level;
        if (btn.extra && btn.extra.room_token) b.dataset.roomToken = btn.extra.room_token;
        b.textContent = btn.label || "선택";
        wrap.append(b);
      }
    }
    container.append(wrap);
  }

  function appendKakaoBotReply(logEl, data) {
    const outputs = (data && data.template && data.template.outputs) || [];
    const msg = document.createElement("div");
    msg.className = "kakao-bot-msg";
    const sender = document.createElement("span");
    sender.className = "kakao-bot-name";
    sender.textContent = "FairProve 공식 채널 봇";
    msg.append(sender);

    for (const out of outputs) {
      if (out.simpleText && out.simpleText.text) {
        const card = document.createElement("div");
        card.className = "kakao-bot-card";
        const p = document.createElement("p");
        p.textContent = out.simpleText.text;
        card.append(p);
        msg.append(card);
      } else if (out.textCard || out.basicCard) {
        const src = out.textCard || out.basicCard;
        const card = document.createElement("div");
        card.className = "kakao-bot-card";
        if (src.title) {
          const title = document.createElement("strong");
          title.textContent = src.title;
          card.append(title);
        }
        if (src.description) {
          const desc = document.createElement("p");
          desc.textContent = src.description;
          card.append(desc);
        }
        renderKakaoBotButtons(card, src.buttons);
        msg.append(card);
      } else if (out.carousel && Array.isArray(out.carousel.items)) {
        const grid = document.createElement("div");
        grid.className = "kakao-bot-carousel";
        for (const item of out.carousel.items) {
          const card = document.createElement("div");
          card.className = "kakao-bot-card";
          if (item.title) {
            const title = document.createElement("strong");
            title.textContent = item.title;
            card.append(title);
          }
          if (item.description) {
            const desc = document.createElement("p");
            desc.textContent = item.description;
            card.append(desc);
          }
          renderKakaoBotButtons(card, item.buttons);
          grid.append(card);
        }
        msg.append(grid);
      } else if (out.itemCard) {
        const ic = out.itemCard;
        const card = document.createElement("div");
        card.className = "kakao-bot-card";
        if (ic.head && ic.head.title) {
          const title = document.createElement("strong");
          title.textContent = ic.head.title;
          card.append(title);
        }
        if (Array.isArray(ic.itemList)) {
          const dl = document.createElement("dl");
          dl.className = "source-list";
          for (const row of ic.itemList) {
            const dt = document.createElement("dt");
            dt.textContent = row.title || "";
            const dd = document.createElement("dd");
            dd.textContent = row.description || "";
            dl.append(dt, dd);
          }
          card.append(dl);
        }
        renderKakaoBotButtons(card, ic.buttons);
        msg.append(card);
      }
    }
    logEl.append(msg);
    msg.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }

  async function sendKakaoBotUtterance(button) {
    const logEl = one("[data-kakao-bot-log]");
    if (!logEl) return;
    const utterance = button.dataset.utterance || "메뉴";
    const clientExtra = {};
    if (button.dataset.intent) clientExtra.intent = button.dataset.intent;
    if (button.dataset.level) clientExtra.level = button.dataset.level;
    if (button.dataset.roomToken) clientExtra.room_token = button.dataset.roomToken;

    const userBubble = document.createElement("div");
    userBubble.className = "kakao-bot-user";
    userBubble.textContent = utterance;
    logEl.append(userBubble);

    button.disabled = true;
    try {
      const res = await fetch("/api/kakao/skill", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          userRequest: { utterance, timezone: "Asia/Seoul" },
          action: { clientExtra },
        }),
      });
      const data = await res.json().catch(() => null);
      if (res.ok && data) {
        appendKakaoBotReply(logEl, data);
      }
    } catch {
      // Keep UI responsive on transient error.
    }
    button.disabled = false;
  }

  async function interest(button) {
    button.disabled = true;
    const done = one("[data-interest-done]");
    const error = one("[data-interest-error]");
    error.hidden = true;
    try {
      const res = await fetch("/api/r/" + token() + "/interest", { method: "POST", cache: "no-store" });
      if (!res.ok) throw new Error(String(res.status));
      button.hidden = true;
      done.hidden = false;
    } catch {
      error.hidden = false;
      button.disabled = false;
    }
  }

  async function purgeReport(button) {
    const confirmed = window.confirm(
      "이 리포트를 즉시 영구 삭제할까요?\n삭제하면 두 사람 모두 합산 리포트와 1인 결과를 다시 열람할 수 없습니다."
    );
    if (!confirmed) return;
    button.disabled = true;
    const orig = button.textContent;
    button.textContent = "영구 삭제 중…";
    try {
      const res = await fetch("/api/r/" + token() + "/purge", {
        method: "POST",
        cache: "no-store",
      });
      if (!res.ok) throw new Error(String(res.status));
      clearActiveAuth();
      clearSavedFragment();
      location.reload();
    } catch {
      button.disabled = false;
      button.textContent = orig;
      const fb = one("[data-share-feedback]");
      if (fb) {
        fb.textContent = "삭제 요청을 처리하지 못했어요. 잠시 후 다시 눌러 주세요.";
        fb.hidden = false;
      }
    }
  }

  function formatSimMan(man) {
    if (man <= 0) return "0원";
    const eok = Math.floor(man / 10000);
    const rem = man % 10000;
    const parts = [];
    if (eok > 0) parts.push(eok.toLocaleString("ko-KR") + "억");
    if (rem > 0) parts.push(rem.toLocaleString("ko-KR") + "만");
    return parts.join(" ") + " 원";
  }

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

  function initReportSimulator() {
    const wrap = one("[data-marriage-sim]");
    const housingBox = one("[data-couple-housing]");
    if (!wrap && !housingBox) return;
    const tierMid = Number((wrap && wrap.dataset.tierMid) || (housingBox && housingBox.dataset.tierMid) || 20000);
    const dsrMid = Number((housingBox && housingBox.dataset.dsrMid) || 40000);
    let activeRegion = "mapo";

    const giftInp = wrap ? one("[data-sim-gift-input]", wrap) : null;
    const wedInp = wrap ? one("[data-sim-wed-input]", wrap) : null;
    const giftVal = wrap ? one("[data-sim-gift-val]", wrap) : null;
    const giftNote = wrap ? one("[data-sim-gift-note]", wrap) : null;
    const wedVal = wrap ? one("[data-sim-wed-val]", wrap) : null;
    const wedNote = wrap ? one("[data-sim-wed-note]", wrap) : null;

    const syncHousing = (giftMan, wedMan) => {
      if (!housingBox) return;
      const reg = COUPLE_REGIONS_2026[activeRegion] || COUPLE_REGIONS_2026.mapo;
      const wedDelta = 5900 - wedMan;
      const ownCap = Math.max(1500, Math.round((tierMid + giftMan) * 0.85 + wedDelta));
      const jeonseLoanCap = Math.min(35000, Math.max(15000, dsrMid));
      const buyLoanCap = Math.max(20000, dsrMid);

      const jPct = Math.min(100, Math.max(6, Math.round((ownCap / reg.jeonse) * 100)));
      const bPct = Math.min(100, Math.max(4, Math.round((ownCap / reg.buy) * 100)));
      const jNeed = Math.max(0, reg.jeonse - ownCap);
      const bNeed = Math.max(0, reg.buy - ownCap);

      const hEl = one("[data-r2-housing-headline]", housingBox);
      if (hEl) {
        if (ownCap + buyLoanCap >= reg.buy && ownCap >= Math.round(reg.buy * 0.28)) {
          hEl.innerHTML = reg.name + "에서<br>24평 매매·전세 모두 사정권이에요";
        } else if (ownCap + jeonseLoanCap >= reg.jeonse) {
          hEl.innerHTML = reg.name + "에서<br>전세 24평까지 바로 가능해요";
        } else {
          hEl.innerHTML = reg.name + " 진입을 위해<br>전세대출·종잣돈 보강을 병행해요";
        }
      }
      const jmEl = one("[data-r2-jeonse-meta]", housingBox);
      const jpEl = one("[data-r2-jeonse-pct]", housingBox);
      const jbEl = one("[data-r2-jeonse-bar]", housingBox);
      if (jmEl) {
        jmEl.textContent = jNeed === 0
          ? "예상 필요 ~" + formatShortEokSim(reg.jeonse) + " 원 · 대출 없이 자기자본 충당 가능"
          : "예상 필요 ~" + formatShortEokSim(reg.jeonse) + " 원 · 전세대출 ~" + formatShortEokSim(jNeed) + " 필요";
      }
      if (jpEl) jpEl.textContent = jPct + "% 준비됨";
      if (jbEl) jbEl.setAttribute("width", String(Math.round((320 * jPct) / 100)));

      const bmEl = one("[data-r2-buy-meta]", housingBox);
      const bpEl = one("[data-r2-buy-pct]", housingBox);
      const bbEl = one("[data-r2-buy-bar]", housingBox);
      if (bmEl) {
        bmEl.textContent = bNeed <= buyLoanCap
          ? "예상 필요 ~" + formatShortEokSim(reg.buy) + " 원 · 주기형 주담대 ~" + formatShortEokSim(bNeed) + " 활용 가능"
          : "예상 필요 ~" + formatShortEokSim(reg.buy) + " 원 · 대출 외 추가 자금 ~" + formatShortEokSim(bNeed - buyLoanCap) + " 필요";
      }
      if (bpEl) bpEl.textContent = bPct + "% 준비됨";
      if (bbEl) bbEl.setAttribute("width", String(Math.round((320 * bPct) / 100)));
    };

    const sync = () => {
      const giftMan = Number((giftInp && giftInp.value) || 0);
      const wedMan = Number((wedInp && wedInp.value) || 5900);
      if (giftVal) giftVal.textContent = formatSimMan(giftMan);
      if (giftNote) {
        const taxable = Math.max(0, giftMan - 30000);
        const taxMan = taxable <= 0
          ? 0
          : Math.round((taxable <= 20000 ? taxable * 0.1 : taxable * 0.2 - 2000) * 0.97);
        const projectedNet = tierMid + giftMan;
        let capWarn = "정책자금 순자산 기준 여유";
        if (projectedNet > 51100) {
          capWarn = "디딤돌 상한(5.11억) 초과 가능 → 대출 실행 후 수령 권장";
        } else if (projectedNet > 34500) {
          capWarn = "버팀목 전세 상한(3.45억) 초과 가능 · 디딤돌(5.11억) 이내";
        }
        giftNote.textContent =
          (taxMan === 0 ? "양가 3억 한도 내 비과세 (증여세 0원)" : "3억 초과분 예상 증여세 약 " + taxMan.toLocaleString("ko-KR") + "만 원") +
          " · " + capWarn;
      }
      if (wedVal) wedVal.textContent = formatSimMan(wedMan) + (wedMan === 5900 ? " (평균)" : "");
      if (wedNote) {
        const diff = 5900 - wedMan;
        if (diff > 0) {
          wedNote.textContent = "평균 대비 +" + formatSimMan(diff) + " 절감 → 위 주거 현실 진단의 자기자본에 즉시 반영됨";
        } else if (diff < 0) {
          wedNote.textContent = "평균 대비 " + formatSimMan(Math.abs(diff)) + " 추가 지출 → 주거 자기자본 감소분 반영됨";
        } else {
          wedNote.textContent = "2026 평균(5,912만 원) 대비 절감분은 신혼집 자기자본으로 바로 전환돼요";
        }
      }
      syncHousing(giftMan, wedMan);
    };

    if (housingBox) {
      for (const btn of all("[data-r2-region]", housingBox)) {
        btn.addEventListener("click", () => {
          activeRegion = btn.dataset.r2Region || "mapo";
          for (const b of all("[data-r2-region]", housingBox)) {
            b.classList.toggle("is-on", b === btn);
          }
          sync();
        });
      }
    }

    if (giftInp) giftInp.addEventListener("input", sync);
    if (wedInp) wedInp.addEventListener("input", sync);
    sync();
  }

  async function shareReport() {
    const shareUrl = location.origin + "/r/" + token() + "/report";
    const feedback = one("[data-share-feedback]");
    if (navigator.share) {
      try {
        await navigator.share({
          title: "결혼 준비 리포트 · FairProve",
          text: "우리 둘의 합산 결혼 준비 리포트를 확인해 보세요.",
          url: shareUrl,
        });
        return;
      } catch (err) {
        if (err && err.name === "AbortError") return;
      }
    }
    let copied = false;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      try {
        await navigator.clipboard.writeText(shareUrl);
        copied = true;
      } catch {
        copied = false;
      }
    }
    if (!copied) copied = copyWithTextareaFallback(shareUrl);
    if (feedback) {
      feedback.textContent = copied ? "리포트 링크를 복사했어요" : shareUrl;
      feedback.hidden = false;
    }
  }

  function replaceOrReload(targetPath) {
    if (location.pathname === targetPath) {
      location.reload();
    } else {
      location.replace(targetPath + location.hash);
    }
  }

  let inviteStoryTimer = null;
  function initJoinStory() {
    const stage = one("[data-invite-story]");
    if (!stage) return;
    if (inviteStoryTimer !== null) {
      clearTimeout(inviteStoryTimer);
      inviteStoryTimer = null;
    }

    const otherDone = document.body.dataset.otherDone === "true";
    const scenes = [
      {
        img: "/static/invite-story-1.png",
        kicker: otherDone
          ? "초대한 분이 먼저 참여했어요"
          : "소중한 분이 함께하자고 방을 만들었어요",
        titleHtml: "우리의 결혼과 신혼집,<br>함께 그려볼까요?",
        desc: "막연한 추측 대신 두 사람의 현실적인 출발선을 따뜻하고 편안하게 맞춰보는 초대예요.",
        hint: "화면을 터치하면 다음 안내가 열려요 · 1 / 3",
        durationMs: 3200,
      },
      {
        img: "/static/invite-story-2.png",
        kicker: "서로를 배려하는 합산 리포트",
        titleHtml: "각자의 세부는 덮어두고,<br>우리 둘의 시너지만",
        desc: "개별 내역은 상대에게 드러나지 않고, 두 사람이 함께 만들 주거·예산 가이드만 열려요.",
        hint: "마지막으로 안전 삭제 방식을 확인해 보세요 · 2 / 3",
        durationMs: 3200,
      },
      {
        img: "/static/invite-story-3.png",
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

    let activeIdx = 0;
    let completedCycle = false;
    let touchStartX = null;

    function applyScene(nextIdx, manual) {
      activeIdx = ((nextIdx % scenes.length) + scenes.length) % scenes.length;
      const sc = scenes[activeIdx];
      stage.dataset.scene = String(activeIdx);

      bars.forEach((bar, i) => {
        bar.classList.remove("is-active", "is-done");
        void bar.offsetWidth;
        if (i < activeIdx) bar.classList.add("is-done");
        else if (i === activeIdx) bar.classList.add("is-active");
        bar.setAttribute("aria-selected", i === activeIdx ? "true" : "false");
      });

      pills.forEach((pill, i) => {
        pill.classList.toggle("is-active", i === activeIdx);
      });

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

      if (activeIdx === scenes.length - 1 && !completedCycle) {
        completedCycle = true;
        if (ctaBtn) ctaBtn.classList.add("is-story-ready");
      }

      if (inviteStoryTimer !== null) clearTimeout(inviteStoryTimer);
      const waitMs = manual ? sc.durationMs + 1200 : sc.durationMs;
      inviteStoryTimer = window.setTimeout(() => {
        applyScene((activeIdx + 1) % scenes.length, false);
      }, waitMs);
    }

    stage.addEventListener("click", (ev) => {
      const jumpBtn = ev.target.closest("[data-story-jump]");
      if (jumpBtn) {
        applyScene(Number(jumpBtn.dataset.storyJump || 0), true);
        return;
      }
      if (ev.target.closest("[data-story-next]")) {
        applyScene(activeIdx + 1, true);
      }
    });

    stage.addEventListener("keydown", (ev) => {
      if ((ev.key === "Enter" || ev.key === " ") && ev.target.closest("[data-story-next]")) {
        ev.preventDefault();
        applyScene(activeIdx + 1, true);
      } else if (ev.key === "ArrowRight") {
        applyScene(activeIdx + 1, true);
      } else if (ev.key === "ArrowLeft") {
        applyScene(activeIdx - 1, true);
      }
    });

    stage.addEventListener(
      "touchstart",
      (ev) => {
        if (ev.touches && ev.touches.length === 1) {
          touchStartX = ev.touches[0].clientX;
        }
      },
      { passive: true },
    );

    stage.addEventListener(
      "touchend",
      (ev) => {
        if (touchStartX === null || !ev.changedTouches || ev.changedTouches.length === 0) return;
        const dx = ev.changedTouches[0].clientX - touchStartX;
        touchStartX = null;
        if (Math.abs(dx) >= 36) {
          applyScene(dx < 0 ? activeIdx + 1 : activeIdx - 1, true);
        }
      },
      { passive: true },
    );

    applyScene(0, false);
  }

  let stageMorphTimer = null;
  function startAppStageMorph(kind) {
    if (stageMorphTimer !== null) {
      clearInterval(stageMorphTimer);
      stageMorphTimer = null;
    }
    const iconEl = one("[data-stage-icon]");
    const chipEl = one("[data-stage-chip]");
    const subEl = one("[data-stage-sub]");
    if (!iconEl || !chipEl) return;

    const decks = {
      return: [
        { icon: "/static/icon-lock.png", chip: "암호화 구간 토큰 확인 중", sub: "원본 금액 없이 봉인 토큰만 전달 중이에요" },
        { icon: "/static/icon-wipe.png", chip: "원본 서류 · 숫자 소거 완료", sub: "서버에는 합산 통계 구간만 반영돼요" },
        { icon: "/static/icon-spark.png", chip: "다음 단계로 자동 이동 중", sub: "잠시만 기다리면 자동으로 이동해요" },
      ],
      waiting: [
        { icon: "/static/icon-pair.png", chip: "준비되면 자동으로 열려요", sub: "상대가 마치면 새로고침 없이 바로 열려요" },
        { icon: "/static/icon-lock.png", chip: "내 1인 숫자는 100% 비공개", sub: "둘 다 마칠 때까지 암호화로 보호돼요" },
        { icon: "/static/icon-scan.png", chip: "실시간 참여 감지 중", sub: "7일 동안 유효해요 · 재촉 알림 없음" },
      ],
      hold: [
        { icon: "/static/icon-lock.png", chip: "비공개 보호 대기 중", sub: "어느 쪽의 어떤 항목인지는 이 화면에 나오지 않아요." },
        { icon: "/static/icon-scan.png", chip: "상태 변경 자동 감지 중", sub: "어느 쪽의 어떤 항목인지는 이 화면에 나오지 않아요." },
      ],
    };
    const frames = decks[kind];
    if (!frames || frames.length === 0) return;
    for (const f of frames) {
      const pre = new Image();
      pre.src = f.icon;
    }
    let idx = 0;
    stageMorphTimer = setInterval(() => {
      idx = (idx + 1) % frames.length;
      const f = frames[idx];
      iconEl.setAttribute("src", f.icon);
      iconEl.classList.remove("is-emo-morph");
      void iconEl.offsetWidth;
      iconEl.classList.add("is-emo-morph");
      chipEl.textContent = f.chip;
      if (subEl && f.sub) {
        subEl.textContent = f.sub;
        subEl.classList.remove("is-copy-morph");
        void subEl.offsetWidth;
        subEl.classList.add("is-copy-morph");
      }
    }, 2900);
  }

  let pollTimer = null;
  let pollTicks = 0;
  function poll() {
    if (pollTimer !== null) return;
    const currentPage = page();
    const nextDelay = () => {
      if (document.hidden) return pollTicks < 60 ? 400 : 3000;
      return pollTicks < 60 ? 300 : pollTicks < 120 ? 1000 : 3000;
    };
    const tick = async () => {
      pollTimer = null;
      pollTicks += 1;
      try {
        const res = await fetch("/api/r/" + token() + "/status", { cache: "no-store" });
        const { status } = await res.json();
        if (status === "OPENED") {
          replaceOrReload("/r/" + token() + "/report");
          return;
        }
        if (status === "EXPIRED") {
          location.reload();
          return;
        }
        if (status === "HELD" && currentPage !== "hold") {
          replaceOrReload("/r/" + token());
          return;
        }
      } catch {
        // Try again on the next tick.
      }
      pollTimer = setTimeout(tick, nextDelay());
    };
    pollTimer = setTimeout(tick, 300);
  }

  document.addEventListener("click", (event) => {
    const privTasis = event.target.closest("[data-priv-tasis-btn]");
    if (privTasis) {
      for (const b of all("[data-priv-tasis-btn]")) b.classList.toggle("is-on", b === privTasis);
      const topOut = one("[data-priv-tasis-top]");
      const basisOut = one("[data-priv-tasis-basis]");
      if (topOut) topOut.textContent = privTasis.dataset.top || "";
      if (basisOut) {
        basisOut.textContent =
          privTasis.dataset.privTasisBtn === "all"
            ? "전체 근로소득자(중위 " + (privTasis.dataset.med || "") + ") 기준"
            : "1년 만근 직장인(중위 " + (privTasis.dataset.med || "") + ") 기준";
      }
      return;
    }
    const target = event.target.closest("[data-action], [data-go], [data-copy], [data-keep-hash], [data-kakao-preset]");
    if (!target || target.disabled) return;
    if (target.dataset.action === "webonly-open" || target.dataset.action === "open-external-browser") {
      openInExternalBrowser(true);
      return;
    }
    if (target.dataset.action === "webonly-close") {
      closeInAppBrowser();
      return;
    }
    if (webOnlyLocked) return;
    if (target.dataset.kakaoPreset) selectKakaoPreset(target);
    else if (target.dataset.action === "create") create(target);
    else if (target.dataset.action === "toss-pay") requestTossPayment(target);
    else if (target.dataset.action === "resume-auth") {
      const resumeUrl = readActiveAuth();
      if (resumeUrl) {
        clearSuppressJoinResume();
        saveFragment();
        location.assign(resumeUrl);
      } else {
        const bar = one("[data-resume-auth-bar]");
        if (bar) bar.hidden = true;
      }
    }
    else if (target.dataset.action === "start-auth") startAuth(target);
    else if (target.dataset.action === "next-input-step") nextInputStep();
    else if (target.dataset.action === "prev-input-step") switchInputStep(1);
    else if (target.dataset.action === "keep-hold") keepHold();
    else if (target.dataset.action === "disclose") discloseNotice();
    else if (target.dataset.action === "retry-return" && pendingRetry) pendingRetry();
    else if (target.dataset.action === "refresh-report") refreshReport(target);
    else if (target.dataset.action === "purge-report") purgeReport(target);
    else if (target.dataset.action === "kakao-send") sendViaKakao();
    else if (target.dataset.action === "subscribe-alimtalk") subscribeAlimtalk(target);
    else if (target.dataset.action === "kakao-bot-send") sendKakaoBotUtterance(target);
    else if (target.dataset.action === "share-report") shareReport();
    else if (target.dataset.action === "share") share();
    else if (target.dataset.action === "interest") interest(target);
    else if (target.dataset.action === "ack-cookie") ackCookieNotice();
    else if (target.dataset.copy) copy(target.dataset.copy);
    else if (target.dataset.go) go(target.dataset.go);
    else if (target.hasAttribute("data-keep-hash")) {
      event.preventDefault();
      go(target.getAttribute("href"));
    }
  });

  document.addEventListener("change", (event) => {
    if (event.target.matches("[data-consent-all]")) {
      const checked = event.target.checked;
      for (const box of all("[data-consent-item]")) box.checked = checked;
      syncConsent();
      return;
    }
    if (event.target.matches("[data-consent-item]")) syncConsent();
  });

  document.addEventListener("submit", (event) => {
    const checkout = event.target.closest('[data-form="checkout"]');
    if (checkout) {
      const button = one('button[type="submit"]', checkout);
      if (button) {
        if (button.disabled) {
          event.preventDefault();
          return;
        }
        button.disabled = true;
      }
      saveFragment();
      return;
    }
    const form = event.target.closest('[data-form="submit"]');
    if (!form) return;
    event.preventDefault();
    submit(form);
  });

  document.addEventListener("input", (event) => {
    if (event.target.matches("[data-app-quick-fin], [data-app-quick-debt]")) {
      const fin = readNumber((one("[data-app-quick-fin]")?.value || "").trim()) || 0;
      const debt = readNumber((one("[data-app-quick-debt]")?.value || "").trim()) || 0;
      const netEl = one("#f-net_assets");
      if (netEl) {
        netEl.value = String(Math.max(0, fin) - Math.max(0, debt));
        updateWonPreview(netEl);
      }
      return;
    }
    if (event.target.matches("[data-kakao-input]")) {
      syncKakaoPreview();
      return;
    }
    if (event.target.matches("[data-won-input]")) updateWonPreview(event.target);
    const box = event.target.closest(".has-error");
    if (box) setError(box.closest("form"), box.dataset.field, "");
  });

  function savingBandLabel(monthlyMan) {
    if (monthlyMan < 100) return "월 100만 원 미만";
    if (monthlyMan < 200) return "월 100만~200만 원";
    if (monthlyMan < 300) return "월 200만~300만 원";
    if (monthlyMan < 500) return "월 300만~500만 원";
    if (monthlyMan < 700) return "월 500만~700만 원";
    if (monthlyMan < 1000) return "월 700만~1,000만 원";
    return "월 1,000만 원 이상";
  }

  function rateBandLabel(rate) {
    if (rate < 10) return "저축률 10% 미만";
    if (rate < 20) return "저축률 10~20% 구간";
    if (rate < 30) return "저축률 20~30% 구간";
    if (rate < 40) return "저축률 30~40% 구간";
    if (rate < 50) return "저축률 40~50% 구간";
    return "저축률 50% 이상";
  }

  function initHome() {
    const meInput = one('[data-sim-input="me"]');
    const partnerInput = one('[data-sim-input="partner"]');
    const rateInput = one('[data-sim-input="rate"]');
    const meOut = one('[data-sim-out="me"]');
    const partnerOut = one('[data-sim-out="partner"]');
    const rateOut = one('[data-sim-out="rate"]');
    const sumOut = one("[data-sim-sum]");
    const bandOut = one("[data-sim-band]");
    const metaOut = one("[data-sim-meta]");
    const mineVal = one("[data-sim-mine-val]");
    const badgeOut = one("[data-sim-badge]");
    const cleanOut = one("[data-sim-clean]");
    const noteOut = one("[data-sim-note]");
    const ctaLink = one("[data-sim-cta]");

    let activeMode = "verified";

    const updateSim = () => {
      if (!meInput || !partnerInput || !rateInput) return;
      const me = Number(meInput.value) || 420;
      const partner = Number(partnerInput.value) || 380;
      const rate = Number(rateInput.value) || 40;
      const combinedIncome = me + partner;
      const combinedSaving = Math.round((combinedIncome * rate) / 100);

      if (meOut) meOut.textContent = me.toLocaleString("ko-KR") + "만 원";
      if (partnerOut) partnerOut.textContent = partner.toLocaleString("ko-KR") + "만 원";
      if (rateOut) rateOut.textContent = rate + "%";
      if (sumOut) {
        sumOut.textContent =
          "합산 월 실수령 " +
          combinedIncome.toLocaleString("ko-KR") +
          "만 원 · 예상 월 저축 " +
          combinedSaving.toLocaleString("ko-KR") +
          "만 원";
      }
      if (mineVal) mineVal.textContent = me.toLocaleString("ko-KR") + "만 원";
      if (bandOut) bandOut.textContent = savingBandLabel(combinedSaving);
      if (metaOut) {
        metaOut.textContent =
          rateBandLabel(rate) +
          (activeMode === "verified" ? " · 안정 상승" : " · 공표통계 예상치");
      }
    };

    for (const input of [meInput, partnerInput, rateInput]) {
      if (input) input.addEventListener("input", updateSim);
    }

    const viewBtns = all("[data-home-view]");
    const viewPanels = all("[data-view-panel]");
    for (const btn of viewBtns) {
      btn.addEventListener("click", () => {
        const view = btn.dataset.homeView;
        for (const b of viewBtns) {
          const active = b === btn;
          b.classList.toggle("is-active", active);
          b.setAttribute("aria-selected", active ? "true" : "false");
        }
        for (const p of viewPanels) {
          p.hidden = p.dataset.viewPanel !== view;
        }
      });
    }

    const modeBtns = all("[data-home-mode]");
    for (const btn of modeBtns) {
      btn.addEventListener("click", () => {
        activeMode = btn.dataset.homeMode || "verified";
        for (const b of modeBtns) b.classList.toggle("is-active", b === btn);
        if (badgeOut) {
          badgeOut.textContent = activeMode === "verified" ? "3개년 실측 예시" : "공표통계 예상치";
        }
        if (cleanOut) {
          cleanOut.textContent = activeMode === "verified" ? "두 분 모두 이상 없음" : "미포함 (무료 계산)";
          cleanOut.classList.toggle("is-ok", activeMode === "verified");
          cleanOut.classList.toggle("is-locked", activeMode !== "verified");
        }
        if (noteOut) {
          noteOut.textContent = activeMode === "verified"
            ? "2인 방 1회 결제 · 7일 미완료 100% 자동 환불"
            : "가계금융복지조사 공표통계 기준 · 가입 없음";
        }
        if (ctaLink) {
          ctaLink.href = activeMode === "verified" ? "/?mode=verified" : "/?mode=free";
          ctaLink.textContent = activeMode === "verified"
            ? "간편인증 시작 · " + btn.textContent.split("·")[1].trim()
            : "무료 계산 시작 · 0원";
          ctaLink.classList.toggle("wp-btn-orange", activeMode === "verified");
          ctaLink.classList.toggle("wp-btn-dark", activeMode !== "verified");
        }
        updateSim();
      });
    }

    const records = [
      {
        icon: "/static/icon-doc.png",
        see: "최근 3개년 세후 소득 평균",
        wipe: "연도별 · 개인별 원본 금액",
      },
      {
        icon: "/static/icon-chart.png",
        see: "연말정산 지출 · 건보료 기반 저축 여력",
        wipe: "개별 카드 · 현금영수증 내역",
      },
      {
        icon: "/static/icon-shield.png",
        see: "국세 · 지방세 · 건보료 체납 여부",
        wipe: "민간 신용점수 · 대출 조회 없음",
      },
      {
        icon: "/static/icon-home.png",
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
      { title: "02 · 휴대폰 승인", desc: "카카오·토스·PASS 앱에서 본인 서명을 승인해요." },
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

  window.addEventListener("pageshow", (event) => {
    if (webOnlyLocked || (isInAppWebView() && isWebOnlyPage())) {
      if (event.persisted) {
        try {
          if (sessionStorage.getItem(HANDOFF_DONE_KEY) === "1") {
            closeInAppBrowser();
          }
        } catch {
          // Restricted WebView mode.
        }
      }
      return;
    }
    if (event.persisted) location.reload();
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
