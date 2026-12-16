// Verify.co room pages. The room key lives only in the URL fragment. This script reads it there
// and sends it in a request body, never in a path or query.
(() => {
  "use strict";

  const HEX64 = /^[0-9a-f]{64}$/;
  const MAX_MAN = 100000000; // 1조 won, the engine's largest amount, in 만 원.

  // "#<key>" for partner B, "#<key>.<token_b>" for partner A, who copies B's link from it.
  function parseHash(raw) {
    const [key = "", peer = ""] = (raw || "").replace(/^#/, "").split(".");
    return { key: HEX64.test(key) ? key : null, peer: HEX64.test(peer) ? peer : null };
  }

  function fragment() {
    return parseHash(location.hash);
  }

  function fragStorageKey() {
    const tok = token();
    return tok ? "verify:frag:" + tok : null;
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
  }

  function restoreFragment() {
    const key = fragStorageKey();
    if (!key) return;
    try {
      if (!fragment().key) {
        const saved = sessionStorage.getItem(key);
        if (saved) {
          const frag = parseHash(saved);
          if (frag.key) {
            const normalized = "#" + frag.key + (frag.peer ? "." + frag.peer : "");
            history.replaceState(null, "", location.pathname + location.search + normalized);
          }
        }
      }
      if (page() !== "checkout") {
        sessionStorage.removeItem(key);
      }
    } catch {
      // Storage unavailable in restricted browser mode.
    }
  }

  const page = () => document.body.dataset.page;
  const token = () => document.body.dataset.token;
  const all = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const one = (sel, root = document) => root.querySelector(sel);

  function inviteLink(frag) {
    return frag.key && frag.peer ? location.origin + "/r/" + frag.peer + "#" + frag.key : null;
  }

  function init() {
    restoreFragment();
    if (page() === "checkout") saveFragment();
    const frag = fragment();
    for (const el of all("[data-needs-key]")) {
      if (el === document.body) continue;
      el.disabled = !frag.key;
    }
    const missing = one("[data-missing-key]");
    if (missing) missing.hidden = Boolean(frag.key);

    const link = inviteLink(frag);
    for (const el of all("[data-has-peer]")) el.hidden = !link;
    const noPeer = one("[data-no-peer]");
    if (noPeer) noPeer.hidden = Boolean(link);
    const field = one("[data-invite-link]");
    if (field && link) field.value = link;
    for (const el of all("[data-has-share]")) el.hidden = !(link && navigator.share);

    if (page() === "waiting") poll();
  }

  // ---- navigation that keeps the fragment ----

  function go(path) {
    location.assign(path + location.hash);
  }

  // ---- start ----

  async function create(button) {
    button.disabled = true;
    const error = one("[data-create-error]");
    try {
      const res = await fetch("/api/rooms", { method: "POST", cache: "no-store" });
      if (!res.ok) throw new Error(String(res.status));
      const room = await res.json();
      location.assign("/r/" + room.token_a + "#" + room.key + "." + room.token_b);
    } catch {
      if (error) error.hidden = false;
      button.disabled = false;
    }
  }

  // ---- input ----

  const AMOUNTS = {
    net_assets: { min: -MAX_MAN, max: MAX_MAN, empty: "순자산을 입력해 주세요" },
    take_home_monthly: { min: 0, max: MAX_MAN, empty: "월 실수령액을 입력해 주세요" },
    spending_monthly: { min: 0, max: MAX_MAN, empty: "월 지출을 입력해 주세요" },
  };
  const CHOICES = ["sex", "allowance_to_parents", "rent_by_transfer", "other_transfers"];

  function setError(form, name, message) {
    const box = one('[data-field="' + name + '"]', form);
    const text = one('[data-error-for="' + name + '"]', form);
    if (box) box.classList.toggle("has-error", Boolean(message));
    if (text) {
      text.hidden = !message;
      if (message) text.textContent = message;
    }
  }

  function readNumber(raw) {
    const cleaned = raw.replace(/[\s,]/g, "").replace(/^−/, "-");
    return /^-?\d+$/.test(cleaned) ? Number(cleaned) : null;
  }

  // Returns the engine's PartnerInput, or null after marking every field that needs fixing.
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
      if (first) first.scrollIntoView({ block: "center", behavior: "smooth" });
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

  // Shows the private result page the submit returned. The URL moves to the room page, so a
  // reload asks the server again and never shows the percentile a second time.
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
  }

  // ---- invite ----

  function shareText(link) {
    return "우리 이거 같이 해 볼래? 숫자는 서로 안 보인대\n우리 둘이 함께하면 어떤 미래일까?\n" + link;
  }

  async function copy(kind) {
    const link = inviteLink(fragment());
    if (!link) return;
    const text = kind === "message" ? shareText(link) : link;
    let done = false;
    try {
      await navigator.clipboard.writeText(text);
      done = true;
    } catch {
      const field = one("[data-invite-link]");
      if (field) {
        field.value = text;
        field.select();
        done = document.execCommand("copy");
        field.value = link;
      }
    }
    for (const el of all("[data-copied]")) el.textContent = done ? "복사했어요. 상대에게 보내 주세요." : "복사하지 못했어요. 링크를 길게 눌러 복사해 주세요.";
  }

  async function share() {
    const link = inviteLink(fragment());
    if (!link || !navigator.share) return;
    try {
      await navigator.share({ title: "우리 둘이 함께하면 어떤 미래일까?", text: shareText(link) });
    } catch {
      // The person closed the share sheet.
    }
  }

  // ---- report ----

  // One click asks for the verified Clean Pass. The server keeps one row per room and nothing
  // about who clicked, so the page shows the thanks only here.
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

  // ---- waiting ----

  let polling = null;
  function poll() {
    if (polling) return;
    polling = setInterval(async () => {
      if (document.hidden) return;
      try {
        const res = await fetch("/api/r/" + token() + "/status", { cache: "no-store" });
        const { status } = await res.json();
        if (status === "OPENED" || status === "EXPIRED") {
          clearInterval(polling);
          location.reload();
        }
      } catch {
        // Try again on the next tick.
      }
    }, 3000);
  }

  // ---- events ----

  document.addEventListener("click", (event) => {
    const target = event.target.closest("[data-action], [data-go], [data-copy], [data-keep-hash]");
    if (!target || target.disabled) return;
    if (target.dataset.action === "create") create(target);
    else if (target.dataset.action === "share") share();
    else if (target.dataset.action === "interest") interest(target);
    else if (target.dataset.copy) copy(target.dataset.copy);
    else if (target.dataset.go) go(target.dataset.go);
    else if (target.hasAttribute("data-keep-hash")) {
      event.preventDefault();
      go(target.getAttribute("href"));
    }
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
    const box = event.target.closest(".has-error");
    if (box) setError(box.closest("form"), box.dataset.field, "");
  });

  // A page restored from the back-forward cache could still hold a private result. Ask again.
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) location.reload();
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
