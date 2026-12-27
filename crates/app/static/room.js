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
