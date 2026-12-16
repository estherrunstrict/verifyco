(() => {
  "use strict";

  const MAX_MAN = 100000000;
  const page = () => document.body.dataset.page;
  const sessionId = () => document.body.dataset.session;
  const one = (sel, root = document) => root.querySelector(sel);

  function setError(form, name, message) {
    const box = one('[data-field="' + name + '"]', form);
    const text = one('[data-error-for="' + name + '"]', form);
    const hasErr = Boolean(message);
    if (box) {
      box.classList.toggle("has-error", hasErr);
      for (const ctrl of box.querySelectorAll("input")) {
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

  function showBox(sel, textSel, message) {
    const box = one(sel);
    const text = one(textSel);
    if (text) text.textContent = message;
    if (box) box.hidden = false;
  }

  function returnWithError(returnUrl, reason) {
    if (returnUrl) {
      window.location.replace(returnUrl + "?e=" + encodeURIComponent(reason || "provider_error"));
      return true;
    }
    return false;
  }

  function parseBirthDate(raw) {
    const digits = raw.replace(/[^0-9]/g, "");
    if (digits.length !== 8) return null;
    const year = Number(digits.slice(0, 4));
    const month = Number(digits.slice(4, 6));
    const day = Number(digits.slice(6, 8));
    if (year < 1900 || year > 2100 || month < 1 || month > 12 || day < 1 || day > 31) return null;
    const dt = new Date(Date.UTC(year, month - 1, day));
    if (dt.getUTCFullYear() !== year || dt.getUTCMonth() !== month - 1 || dt.getUTCDate() !== day) return null;
    return { year, month, day };
  }

  function readNumber(raw) {
    const cleaned = raw.replace(/[\s,]/g, "").replace(/^−/, "-");
    return /^-?\d+$/.test(cleaned) ? Number(cleaned) : null;
  }

  async function submitIdentity(form) {
    const errorBox = one("[data-auth-error]", form);
    if (errorBox) errorBox.hidden = true;
    let ok = true;

    const name = form.elements.name.value.trim();
    setError(form, "name", name ? "" : "이름을 입력해 주세요");
    if (!name) ok = false;

    const birthRaw = form.elements.birth_date.value.trim();
    const birthDate = parseBirthDate(birthRaw);
    setError(
      form,
      "birth_date",
      !birthRaw ? "생년월일을 입력해 주세요" : !birthDate ? "생년월일 8자리를 정확히 입력해 주세요" : ""
    );
    if (!birthDate) ok = false;

    const phoneDigits = form.elements.phone.value.replace(/[^0-9]/g, "");
    const phoneOk = /^01[0-9]{8,9}$/.test(phoneDigits);
    setError(
      form,
      "phone",
      !phoneDigits ? "휴대폰 번호를 입력해 주세요" : !phoneOk ? "휴대폰 번호를 확인해 주세요" : ""
    );
    if (!phoneOk) ok = false;

    const carrier = one('input[name="carrier"]:checked', form);
    setError(form, "carrier", carrier ? "" : "통신사를 골라 주세요");
    if (!carrier) ok = false;

    const method = one('input[name="method"]:checked', form);
    setError(form, "method", method ? "" : "인증 수단을 골라 주세요");
    if (!method) ok = false;

    if (!ok) {
      const first = one(".has-error", form);
      if (first) {
        first.scrollIntoView({ block: "center", behavior: "smooth" });
        const ctrl = one("input", first);
        if (ctrl) ctrl.focus({ preventScroll: true });
      }
      return;
    }

    const button = one('button[type="submit"]', form);
    button.disabled = true;
    try {
      const res = await fetch("/v1/sessions/" + sessionId() + "/auth", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          identity: {
            name,
            birth_date: birthDate,
            phone: phoneDigits,
            carrier: carrier.value,
          },
          method: method.value,
        }),
      });
      if (res.ok) {
        window.location.assign("/s/" + sessionId() + "/approve");
        return;
      }
      const data = await res.json().catch(() => ({}));
      if (returnWithError(data.return_url, data.reason || "provider_error")) return;
      const msg = res.status === 404 && data.error === "not_found"
        ? "입력한 본인 정보를 다시 확인해 주세요."
        : "인증을 시작하지 못했어요. 잠시 후 다시 시도해 주세요.";
      showBox("[data-auth-error]", "[data-auth-error-text]", msg);
    } catch {
      showBox("[data-auth-error]", "[data-auth-error-text]", "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.");
    }
    button.disabled = false;
  }

  function startApprovePoll() {
    let stopped = false;
    let ticks = 0;
    let timer = null;
    const nextDelay = () => {
      if (document.hidden) return 3000;
      if (ticks < 20) return 150;
      if (ticks < 40) return 500;
      return 1500;
    };
    const schedule = (delay) => {
      if (stopped) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(pollOnce, delay);
    };
    const pollOnce = async () => {
      if (stopped) return;
      ticks += 1;
      try {
        const res = await fetch("/v1/sessions/" + sessionId() + "/status", { cache: "no-store" });
        const data = await res.json().catch(() => ({}));
        if (data.state === "approved") {
          stopped = true;
          window.location.replace("/s/" + sessionId() + "/questions");
          return;
        }
        if (data.state === "failed" || !res.ok) {
          stopped = true;
          if (returnWithError(data.return_url, data.reason || "provider_error")) return;
          showBox("[data-approve-error]", "[data-approve-error-text]", "인증이 완료되지 않았어요. 처음 화면에서 다시 시도해 주세요.");
          return;
        }
      } catch {
      }
      if (!stopped) schedule(nextDelay());
    };
    document.addEventListener("visibilitychange", () => {
      if (!stopped && !document.hidden) schedule(150);
    });
    pollOnce();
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

  function segmentLabel(segment, method) {
    if (method === "published_scaled") return "1인 가구";
    const sex = segment.sex === "female" ? "여성" : "남성";
    return segment.age_from + "~" + segment.age_to + "세 " + sex + " 1인 가구";
  }

  function renderPreview(preview) {
    const questionsView = one('[data-view="questions"]');
    const previewView = one('[data-view="preview"]');
    const stepper = one("[data-stepper]");
    if (questionsView) questionsView.hidden = true;
    if (stepper) stepper.hidden = true;
    if (previewView) previewView.hidden = false;
    const topTitle = one("[data-top-title]");
    if (topTitle) topTitle.textContent = "내 결과 미리보기";

    const pr = preview.private_result;
    const seg = one("[data-preview-segment]");
    if (seg) seg.textContent = segmentLabel(pr.segment, pr.method) + " 중 순자산";
    const top = one("[data-preview-top]");
    if (top) top.textContent = String(pr.top_percent);
    const meter = one("[data-preview-meter]");
    if (meter) {
      meter.value = pr.percentile;
      meter.textContent = String(pr.percentile);
    }
    const pub = one("[data-preview-published]");
    if (pub) pub.hidden = pr.method !== "published_scaled";
    renderSourceBox(one("[data-preview-source]"), pr.source, pr.citation);

    let checks = [];
    try {
      checks = JSON.parse(document.body.dataset.checks || "[]");
    } catch {
      checks = [];
    }
    const failed = new Set(pr.failed_checks || []);
    const checksCard = one("[data-preview-checks-card]");
    const checksBox = one("[data-preview-checks]");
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

    const clearBox = one("[data-preview-clear]");
    if (clearBox) clearBox.hidden = false;
    window.scrollTo(0, 0);
    const focusTarget = one('[data-view="preview"] [data-focus-target]');
    if (focusTarget) focusTarget.focus({ preventScroll: true });
  }

  async function submitQuestions(form) {
    const errorBox = one("[data-questions-error]", form);
    if (errorBox) errorBox.hidden = true;
    let ok = true;
    const payload = {};

    for (const name of ["allowance_to_parents", "rent_by_transfer", "other_transfers"]) {
      const picked = one('input[name="' + name + '"]:checked', form);
      setError(form, name, picked ? "" : "하나를 골라 주세요");
      if (picked) payload[name] = picked.value;
      else ok = false;
    }

    const rawAssets = form.elements.net_assets.value.trim();
    const man = rawAssets === "" ? null : readNumber(rawAssets);
    let assetMsg = "";
    if (rawAssets === "") assetMsg = "순자산을 입력해 주세요";
    else if (man === null) assetMsg = "숫자만 입력해 주세요 (빚이 더 많으면 - 를 앞에)";
    else if (man < -MAX_MAN || man > MAX_MAN) assetMsg = "입력할 수 있는 범위를 넘었어요";
    setError(form, "net_assets", assetMsg);
    if (assetMsg) ok = false;
    else payload.net_assets = man * 10000;

    if (!ok) {
      const first = one(".has-error", form);
      if (first) {
        first.scrollIntoView({ block: "center", behavior: "smooth" });
        const ctrl = one("input", first);
        if (ctrl) ctrl.focus({ preventScroll: true });
      }
      return;
    }

    const button = one('button[type="submit"]', form);
    button.disabled = true;
    try {
      const ansRes = await fetch("/v1/sessions/" + sessionId() + "/answers", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(payload),
      });
      if (!ansRes.ok) {
        const data = await ansRes.json().catch(() => ({}));
        if (returnWithError(data.return_url, data.reason || "provider_error")) return;
        showBox("[data-questions-error]", "[data-questions-error-text]", "입력한 값을 다시 확인해 주세요.");
        button.disabled = false;
        return;
      }

      const finRes = await fetch("/v1/sessions/" + sessionId() + "/finish", {
        method: "POST",
        cache: "no-store",
      });
      if (!finRes.ok) {
        const data = await finRes.json().catch(() => ({}));
        if (returnWithError(data.return_url, data.reason || "provider_error")) return;
        showBox("[data-questions-error]", "[data-questions-error-text]", "결과를 계산하지 못했어요. 다시 시도해 주세요.");
        button.disabled = false;
        return;
      }
      const preview = await finRes.json();
      if (preview.requires_disclosure) {
        window.location.replace("/s/" + sessionId() + "/notice");
        return;
      }
      renderPreview(preview);
    } catch {
      showBox("[data-questions-error]", "[data-questions-error-text]", "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.");
      button.disabled = false;
    }
  }

  async function mintToken(button, choice) {
    const actionButtons = Array.from(document.querySelectorAll("[data-action]"));
    for (const el of actionButtons) el.disabled = true;
    const errorBox = one("[data-preview-error]");
    if (errorBox) errorBox.hidden = true;
    try {
      if (choice) {
        const discRes = await fetch("/v1/sessions/" + sessionId() + "/disclosure", {
          method: "POST",
          cache: "no-store",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ choice }),
        });
        if (!discRes.ok) {
          const data = await discRes.json().catch(() => ({}));
          if (returnWithError(data.return_url, data.reason || "provider_error")) return;
          showBox("[data-preview-error]", "[data-preview-error-text]", "선택을 저장하지 못했어요. 다시 시도해 주세요.");
          for (const el of actionButtons) el.disabled = false;
          return;
        }
      }
      const res = await fetch("/v1/sessions/" + sessionId() + "/token", {
        method: "POST",
        cache: "no-store",
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (returnWithError(data.return_url, data.reason || "provider_error")) return;
        showBox("[data-preview-error]", "[data-preview-error-text]", "결과를 전달하지 못했어요. 다시 시도해 주세요.");
        for (const el of actionButtons) el.disabled = false;
        return;
      }
      if (data.return_url && data.partner_token) {
        window.location.replace(data.return_url + "#t=" + encodeURIComponent(data.partner_token));
        return;
      }
      showBox("[data-preview-error]", "[data-preview-error-text]", "돌아갈 주소를 찾지 못했어요.");
    } catch {
      showBox("[data-preview-error]", "[data-preview-error-text]", "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.");
    }
    for (const el of actionButtons) el.disabled = false;
  }

  document.addEventListener("submit", (event) => {
    const idForm = event.target.closest('[data-form="identity"]');
    if (idForm) {
      event.preventDefault();
      submitIdentity(idForm);
      return;
    }
    const qForm = event.target.closest('[data-form="questions"]');
    if (qForm) {
      event.preventDefault();
      submitQuestions(qForm);
    }
  });

  document.addEventListener("click", (event) => {
    const target = event.target.closest("[data-action]");
    if (!target || target.disabled) return;
    if (target.dataset.action === "mint-token") {
      mintToken(target, null);
    } else if (target.dataset.action === "choose-disclosure") {
      mintToken(target, target.dataset.choice);
    }
  });

  document.addEventListener("input", (event) => {
    if (event.target.matches("[data-won-input]")) updateWonPreview(event.target);
    const box = event.target.closest(".has-error");
    if (box) setError(box.closest("form"), box.dataset.field, "");
  });

  async function loadReadyPreview() {
    try {
      const res = await fetch("/v1/sessions/" + sessionId() + "/preview", { cache: "no-store" });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (returnWithError(data.return_url, data.reason || "provider_error")) return;
        const previewView = one('[data-view="preview"]');
        const clearBox = one("[data-preview-clear]");
        if (clearBox) clearBox.hidden = true;
        if (previewView) previewView.hidden = false;
        showBox("[data-preview-error]", "[data-preview-error-text]", "미리보기를 불러오지 못했어요. 방 화면에서 다시 시도해 주세요.");
        return;
      }
      if (data.requires_disclosure) {
        window.location.replace("/s/" + sessionId() + "/notice");
        return;
      }
      renderPreview(data);
    } catch {
      const previewView = one('[data-view="preview"]');
      const clearBox = one("[data-preview-clear]");
      if (clearBox) clearBox.hidden = true;
      if (previewView) previewView.hidden = false;
      showBox("[data-preview-error]", "[data-preview-error-text]", "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.");
    }
  }

  function init() {
    if (page() === "approve") startApprovePoll();
    else if (page() === "questions" && document.body.dataset.ready === "true") loadReadyPreview();
  }

  window.addEventListener("pageshow", (event) => {
    if (event.persisted) window.location.reload();
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
