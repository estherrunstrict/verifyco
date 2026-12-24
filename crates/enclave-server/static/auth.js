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

  function formatManCompact(man) {
    if (man === 0) return "0";
    const sign = man < 0 ? "-" : "";
    const abs = Math.abs(man);
    const eok = Math.floor(abs / 10000);
    const rem = abs % 10000;
    const parts = [];
    if (eok > 0) parts.push(eok.toLocaleString("ko-KR") + "억");
    if (rem > 0) parts.push(rem.toLocaleString("ko-KR") + "만");
    return sign + parts.join(" ");
  }

  function formatPersonalBand(band, prefix) {
    if (!band) return "-";
    const lead = prefix || "";
    const hasFrom = typeof band.from_won === "number";
    const hasTo = typeof band.to_won === "number";
    if (!hasFrom && hasTo) {
      if (band.to_won === 0) return lead + "0원 미만";
      return lead + formatManCompact(Math.round(band.to_won / 10000)) + " 원 미만";
    }
    if (hasFrom && !hasTo) {
      return lead + formatManCompact(Math.round(band.from_won / 10000)) + " 원 이상";
    }
    if (hasFrom && hasTo) {
      if (band.from_won === 0) {
        return lead + formatManCompact(Math.round(band.to_won / 10000)) + " 원 미만";
      }
      return (
        lead +
        formatManCompact(Math.round(band.from_won / 10000)) +
        " ~ " +
        formatManCompact(Math.round(band.to_won / 10000)) +
        " 원"
      );
    }
    return "-";
  }

  function formatPersonalRate(rate) {
    if (!rate) return "-";
    const hasFrom = typeof rate.from_percent === "number";
    const hasTo = typeof rate.to_percent === "number";
    if (!hasFrom && hasTo) return rate.to_percent + "% 미만";
    if (hasFrom && !hasTo) return rate.from_percent + "% 이상";
    if (hasFrom && hasTo) return rate.from_percent + "% ~ " + rate.to_percent + "%";
    return "-";
  }

  function formatTrendLabel(trend) {
    if (trend === "rising") return "상승 흐름 ↗";
    if (trend === "falling") return "조정 구간 ↘";
    if (trend === "flat") return "안정 유지 →";
    return "단년 기준";
  }

  function formatVariationLabel(variation) {
    if (variation === "small") return "변동 작음";
    if (variation === "medium") return "변동 보통";
    if (variation === "large") return "변동 큼";
    return "단년 기준";
  }

  function updateIdentityReadiness(form) {
    if (!form) return;
    let readyCount = 0;

    const nameVal = ((form.elements.name && form.elements.name.value) || "").trim();
    const nameBadge = one('[data-ready-for="name"]', form);
    if (nameVal.length >= 2) {
      readyCount += 1;
      if (nameBadge) {
        nameBadge.textContent = "✓ 입력됨";
        nameBadge.hidden = false;
      }
    } else if (nameBadge) {
      nameBadge.hidden = true;
    }

    const birthRaw = ((form.elements.birth_date && form.elements.birth_date.value) || "").trim();
    const birthParsed = parseBirthDate(birthRaw);
    const birthBadge = one('[data-ready-for="birth_date"]', form);
    if (birthParsed) {
      readyCount += 1;
      if (birthBadge) {
        const mm = String(birthParsed.month).padStart(2, "0");
        const dd = String(birthParsed.day).padStart(2, "0");
        birthBadge.textContent = "✓ " + birthParsed.year + "." + mm + "." + dd;
        birthBadge.hidden = false;
      }
    } else if (birthBadge) {
      birthBadge.hidden = true;
    }

    const phoneDigits = ((form.elements.phone && form.elements.phone.value) || "").replace(/[^0-9]/g, "");
    const phoneOk = /^01[0-9]{8,9}$/.test(phoneDigits);
    const phoneBadge = one('[data-ready-for="phone"]', form);
    if (phoneOk) {
      readyCount += 1;
      if (phoneBadge) {
        const mid = phoneDigits.length === 11 ? phoneDigits.slice(3, 7) : phoneDigits.slice(3, 6);
        const tail = phoneDigits.slice(-4);
        phoneBadge.textContent = "✓ " + phoneDigits.slice(0, 3) + "-" + mid + "-" + tail;
        phoneBadge.hidden = false;
      }
    } else if (phoneBadge) {
      phoneBadge.hidden = true;
    }

    const rrnDigits = ((form.elements.rrn_back && form.elements.rrn_back.value) || "").replace(/[^0-9]/g, "");
    const rrnBadge = one('[data-ready-for="rrn_back"]', form);
    if (rrnDigits.length === 7) {
      readyCount += 1;
      if (rrnBadge) {
        rrnBadge.textContent = "✓ 7자리 확인";
        rrnBadge.hidden = false;
      }
    } else if (rrnBadge) {
      rrnBadge.hidden = true;
    }

    const counter = one("[data-id-readiness]", form);
    if (counter) {
      counter.textContent = readyCount === 4 ? "READY ✓" : readyCount + " / 4";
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

    const rrnInput = form.elements.rrn_back;
    const rrnBack = rrnInput ? rrnInput.value.replace(/[^0-9]/g, "") : "";
    const rrnOk = rrnBack.length === 7;
    setError(
      form,
      "rrn_back",
      !rrnBack
        ? "주민등록번호 뒷자리 7자리를 입력해 주세요"
        : rrnOk
          ? ""
          : "주민등록번호 뒷자리 7자리를 정확히 입력해 주세요"
    );
    if (!rrnOk) ok = false;

    const wetaxInput = form.elements.include_wetax;
    const includeWetax = Boolean(wetaxInput && wetaxInput.checked);

    const method = one('input[name="method"]:checked', form);
    setError(form, "method", method ? "" : "인증 수단을 골라 주세요");
    if (!method) ok = false;

    const needsCarrier = Boolean(
      method && (method.value === "pass" || method.value === "naver")
    );
    const carrier = one('input[name="carrier"]:checked', form);
    setError(form, "carrier", needsCarrier && !carrier ? "통신사를 골라 주세요" : "");
    if (needsCarrier && !carrier) ok = false;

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
            rrn_back: rrnBack,
            include_wetax: includeWetax,
            carrier: needsCarrier && carrier ? carrier.value : "kt",
          },
          method: method.value,
        }),
      });
      if (rrnInput) rrnInput.value = "";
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

  function setBadgeWithDot(el, className, text, withDot) {
    if (!el) return;
    el.className = className;
    el.textContent = "";
    if (withDot) {
      const dot = document.createElement("span");
      dot.className = "status-dot status-dot-sm";
      dot.setAttribute("aria-hidden", "true");
      el.append(dot);
    }
    el.append(document.createTextNode(text));
  }

  function applyApproveStep(step, totalSteps) {
    const hasWetax = Number(totalSteps || 2) >= 3;
    const stage = one("[data-approve-stage]");
    const agentState = one("[data-agent-state]");
    const title = one("[data-approve-title]");
    const lead = one("[data-approve-lead]");
    const dotEl = one("[data-approve-dot]");
    const box1 = one('[data-step-box="1"]');
    const box2 = one('[data-step-box="2"]');
    const box3 = one('[data-step-box="3"]');
    const boxReport = one('[data-step-box="report"]');
    const marker1 = one('[data-step-marker="1"]');
    const marker2 = one('[data-step-marker="2"]');
    const marker3 = one('[data-step-marker="3"]');
    const markerReport = one('[data-step-marker="report"]');
    const badge1 = one('[data-step-badge="1"]');
    const badge2 = one('[data-step-badge="2"]');
    const badge3 = one('[data-step-badge="3"]');
    const badgeReport = one('[data-step-badge="report"]');
    const shimmer1 = one('[data-step-shimmer="1"]');
    const shimmer2 = one('[data-step-shimmer="2"]');
    const shimmer3 = one('[data-step-shimmer="3"]');
    const log2 = one('[data-step-log="2"]');
    const log3 = one('[data-step-log="3"]');
    const logPrimary1 = one('[data-log-primary="1"]');
    const logSecondary1 = one('[data-log-secondary="1"]');
    const logPrimary2 = one('[data-log-primary="2"]');
    const logSecondary2 = one('[data-log-secondary="2"]');
    const logPrimary3 = one('[data-log-primary="3"]');
    const logSecondary3 = one('[data-log-secondary="3"]');
    const finalBar = one("[data-stepper-final]");
    const stepperMeta = one("[data-stepper-meta]");

    if (box3) box3.hidden = !hasWetax;
    if (markerReport) markerReport.textContent = hasWetax ? "04" : "03";

    if (stage) {
      stage.classList.remove("is-swapping");
      void stage.offsetWidth;
      stage.classList.add("is-swapping");
    }

    if (step === 2) {
      if (agentState) agentState.textContent = "1차 수집 완료 · 2차 요청 실행 중";
      if (title) title.textContent = "두 번째 인증을 승인해 주세요";
      if (lead) {
        lead.textContent = hasWetax
          ? "첫 번째 증명이 완료되었어요. 방금 도착한 두 번째 연말정산 알림을 앱에서 승인한 뒤 아래 버튼을 눌러 주세요."
          : "첫 번째 증명이 완료되었어요. 방금 도착한 두 번째 연말정산 알림을 앱에서 승인한 뒤 아래 버튼을 누르면 내 3개년 실측 결과가 바로 열려요.";
      }
      if (box1) box1.className = "trace-node is-done";
      if (marker1) marker1.textContent = "✓";
      setBadgeWithDot(badge1, "chip chip-green", "수집 완료", false);
      if (shimmer1) shimmer1.hidden = true;
      if (logPrimary1) {
        logPrimary1.className = "trace-log-line is-ok";
        logPrimary1.textContent = "✓ 최근 3년 소득금액증명 · 결정세액 수신 완료";
      }
      if (logSecondary1) logSecondary1.hidden = true;

      if (box2) box2.className = "trace-node is-active";
      setBadgeWithDot(badge2, "chip chip-indigo", "승인 대기", true);
      if (shimmer2) shimmer2.hidden = false;
      if (log2) log2.hidden = false;
    } else if (step === 3 && hasWetax) {
      if (agentState) agentState.textContent = "2차 수집 완료 · 3차 위택스 요청 중";
      if (title) title.textContent = "마지막 주택 보유 확인 요청을 보냈어요";
      if (lead) {
        lead.textContent = "위택스 재산세 알림을 앱에서 승인한 뒤 아래 버튼을 누르면 자가 보유 여부와 공시가격 구간까지 완료돼요.";
      }
      if (box1) box1.className = "trace-node is-done";
      if (marker1) marker1.textContent = "✓";
      setBadgeWithDot(badge1, "chip chip-green", "수집 완료", false);
      if (shimmer1) shimmer1.hidden = true;
      if (box2) box2.className = "trace-node is-done";
      if (marker2) marker2.textContent = "✓";
      setBadgeWithDot(badge2, "chip chip-green", "수집 완료", false);
      if (shimmer2) shimmer2.hidden = true;
      if (log2) log2.hidden = false;
      if (logPrimary2) {
        logPrimary2.className = "trace-log-line is-ok";
        logPrimary2.textContent = "✓ 최근 3년 카드·직불·현금영수증 · 보험료 수신 완료";
      }
      if (logSecondary2) logSecondary2.hidden = true;

      if (box3) box3.className = "trace-node is-active";
      setBadgeWithDot(badge3, "chip chip-indigo", "승인 대기", true);
      if (shimmer3) shimmer3.hidden = false;
      if (log3) log3.hidden = false;
    } else if (step >= 4 || (step >= 3 && !hasWetax)) {
      if (agentState) agentState.textContent = "공적자료 수집 완료 · 개인 리포트 생성 중";
      if (title) title.textContent = "내 실측 리포트를 정리하고 있어요";
      if (lead) lead.textContent = "원본 숫자와 주소를 즉시 소거하고 초대 전 나만 보는 상세 결과를 열고 있어요...";
      if (box1) box1.className = "trace-node is-done";
      if (marker1) marker1.textContent = "✓";
      setBadgeWithDot(badge1, "chip chip-green", "수집 완료", false);
      if (shimmer1) shimmer1.hidden = true;

      if (box2) box2.className = "trace-node is-done";
      if (marker2) marker2.textContent = "✓";
      setBadgeWithDot(badge2, "chip chip-green", "수집 완료", false);
      if (shimmer2) shimmer2.hidden = true;
      if (log2) log2.hidden = false;
      if (logPrimary2) {
        logPrimary2.className = "trace-log-line is-ok";
        logPrimary2.textContent = "✓ 최근 3년 카드·직불·현금영수증 · 보험료 수신 완료";
      }
      if (logSecondary2) logSecondary2.hidden = true;

      if (hasWetax && box3) {
        box3.className = "trace-node is-done";
        if (marker3) marker3.textContent = "✓";
        setBadgeWithDot(badge3, "chip chip-green", "수집 완료", false);
        if (shimmer3) shimmer3.hidden = true;
        if (log3) log3.hidden = false;
        if (logPrimary3) {
          logPrimary3.className = "trace-log-line is-ok";
          logPrimary3.textContent = "✓ 위택스 재산세 조회 · 원본 주소 소거 완료";
        }
        if (logSecondary3) logSecondary3.hidden = true;
      }

      if (boxReport) boxReport.className = "trace-node is-active";
      setBadgeWithDot(badgeReport, "chip chip-indigo", "생성 중", true);
      if (dotEl) dotEl.className = "status-dot status-dot-sm status-dot-green";
      if (finalBar) finalBar.className = "stepper-bar is-active";
      if (stepperMeta) stepperMeta.textContent = "4 / 4";
    }
  }

  let triggerImmediateStatusPoll = null;

  function confirmButtonLabel(step, totalSteps) {
    const total = Number(totalSteps || 2);
    if (step === 1) return "1차 인증 승인 완료했어요 →";
    if (step === 2) {
      return total >= 3
        ? "2차 인증 승인 완료했어요 →"
        : "2차 인증 승인 완료 · 내 리포트 열기 →";
    }
    return "3차 인증 승인 완료 · 내 리포트 열기 →";
  }

  function syncConfirmControl(progress) {
    const card = one("[data-manual-confirm-card]");
    const btn = one('[data-action="confirm-phone-approval"]');
    const guide = one("[data-confirm-guide]");
    const retryBox = one("[data-confirm-retry-box]");
    const retryText = one("[data-confirm-retry-text]");
    if (!btn || !progress) return;

    const step = Number(progress.step || 1);
    const total = Number(progress.total || 2);
    const checking = Boolean(progress.checking);
    const retries = Number(progress.retry_count || 0);

    if (card) card.hidden = false;

    if (guide) {
      if (checking) {
        guide.textContent = step >= 2
          ? step + "차 인증 알림 발송 또는 기관 서명 완료 여부를 확인하고 있어요. 잠시만 기다려 주세요."
          : "기관에서 서명 완료 여부를 확인하고 있어요. 잠시만 기다려 주세요.";
      } else if (step === 1) {
        guide.textContent = "1차 홈택스 인증 알림을 휴대폰으로 보냈어요. 인증 앱(카카오·토스·PASS)에서 서명을 완료한 뒤에만 아래 버튼을 눌러 주세요.";
      } else if (step === 2) {
        guide.textContent = "2차 연말정산 인증 알림을 휴대폰으로 보냈어요. 인증 앱에서 두 번째 서명을 완료한 뒤 아래 버튼을 눌러 주세요.";
      } else {
        guide.textContent = "3차 위택스 재산세 인증 알림을 휴대폰으로 보냈어요. 인증 앱에서 서명을 완료한 뒤 아래 버튼을 눌러 주세요.";
      }
    }

    if (checking) {
      btn.disabled = true;
      btn.textContent = "기관 서명 확인 및 요청 처리 중…";
      if (retryBox) retryBox.hidden = true;
      return;
    }

    btn.disabled = false;
    btn.textContent = confirmButtonLabel(step, total);

    if (retryBox && retryText) {
      if (retries === 1) {
        retryText.textContent = "아직 인증 앱에서 서명이 완료되지 않았어요. 카카오톡·토스·PASS 앱에서 비밀번호·생체인증 완료 화면을 확인한 뒤 눌러 주세요. (남은 확인 1회)";
        retryBox.hidden = false;
      } else if (retries >= 2) {
        retryText.textContent = "주의: 아직 서명 완료가 반영되지 않았어요. 미완료 상태로 한 번 더 누르면 홈택스 보안 정책상 처음부터 다시 요청해야 하니, 반드시 앱에서 인증 완료를 확인한 뒤 눌러 주세요.";
        retryBox.hidden = false;
      } else {
        retryBox.hidden = true;
      }
    }
  }

  function startApprovePoll() {
    const isFactOnly = document.body.dataset.factOnly === "true";
    let stopped = false;
    let ticks = 0;
    let timer = null;
    let ticker = null;
    const pageStartedAt = Date.now();
    let currentStep = 1;
    let totalSteps = 2;

    if (isFactOnly) {
      const timerEl = one("[data-agent-timer]");
      ticker = window.setInterval(() => {
        if (stopped) {
          window.clearInterval(ticker);
          return;
        }
        const elapsed = Math.max(0, Math.floor((Date.now() - pageStartedAt) / 1000));
        const mm = String(Math.floor(elapsed / 60)).padStart(2, "0");
        const ss = String(elapsed % 60).padStart(2, "0");
        if (timerEl) timerEl.textContent = mm + ":" + ss;
      }, 1000);
    }

    const nextDelay = () => {
      if (document.hidden) return 2500;
      if (isFactOnly) return 750;
      if (ticks < 20) return 150;
      if (ticks < 40) return 500;
      return 1500;
    };
    const schedule = (delay) => {
      if (stopped) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(pollOnce, delay);
    };
    triggerImmediateStatusPoll = () => schedule(200);
    const pollOnce = async () => {
      if (stopped) return;
      ticks += 1;
      try {
        const res = await fetch("/v1/sessions/" + sessionId() + "/status", { cache: "no-store" });
        const data = await res.json().catch(() => ({}));
        if (data.progress && isFactOnly) {
          const nextTotal = Number(data.progress.total || 2);
          if (nextTotal > totalSteps || data.progress.step > currentStep) {
            totalSteps = Math.max(totalSteps, nextTotal);
            currentStep = Math.max(currentStep, Number(data.progress.step || 1));
            applyApproveStep(currentStep, totalSteps);
          }
          syncConfirmControl(data.progress);
        }
        if (data.state === "approved") {
          stopped = true;
          if (ticker) window.clearInterval(ticker);
          const confirmCard = one("[data-manual-confirm-card]");
          if (confirmCard) confirmCard.hidden = true;
          if (isFactOnly) {
            applyApproveStep(totalSteps + 1, totalSteps);
            const ansRes = await fetch("/v1/sessions/" + sessionId() + "/answers", {
              method: "POST",
              cache: "no-store",
              headers: { "content-type": "application/json" },
              body: JSON.stringify({
                allowance_to_parents: "none",
                rent_by_transfer: "none",
                other_transfers: "none",
                net_assets: 0,
              }),
            });
            if (ansRes.ok) {
              const finRes = await fetch("/v1/sessions/" + sessionId() + "/finish", {
                method: "POST",
                cache: "no-store",
              });
              if (finRes.ok) {
                const preview = await finRes.json().catch(() => ({}));
                if (preview.requires_disclosure) {
                  window.location.replace("/s/" + sessionId() + "/notice");
                  return;
                }
              }
            }
          }
          window.location.replace("/s/" + sessionId() + "/questions");
          return;
        }
        if (data.state === "failed" || !res.ok) {
          stopped = true;
          if (ticker) window.clearInterval(ticker);
          if (returnWithError(data.return_url, data.reason || "provider_error")) return;
          showBox("[data-approve-error]", "[data-approve-error-text]", "인증이 완료되지 않았어요. 처음 화면에서 다시 시도해 주세요.");
          return;
        }
      } catch {
      }
      if (!stopped) schedule(nextDelay());
    };
    document.addEventListener("visibilitychange", () => {
      if (stopped || document.hidden) return;
      schedule(150);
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

  function svgEl(tag, attrs) {
    const existingSvg = document.querySelector("svg");
    const ns = existingSvg ? existingSvg.namespaceURI : null;
    const el = ns ? document.createElementNS(ns, tag) : document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      el.setAttribute(k, String(v));
    }
    return el;
  }

  const SAVINGS_BAND_LABELS = [
    { short: "<0", full: "0원 미만", from: null, to: 0 },
    { short: "~100", full: "0~100만", from: 0, to: 1000000 },
    { short: "100~200", full: "100~200만", from: 1000000, to: 2000000 },
    { short: "200~300", full: "200~300만", from: 2000000, to: 3000000 },
    { short: "300~500", full: "300~500만", from: 3000000, to: 5000000 },
    { short: "500~700", full: "500~700만", from: 5000000, to: 7000000 },
    { short: "700~1천", full: "700~1,000만", from: 7000000, to: 10000000 },
    { short: "1천만+", full: "1,000만+", from: 10000000, to: null },
  ];

  const RATE_BAND_LABELS = [
    { short: "<0%", from: null, to: 0, mid: 0 },
    { short: "0~10%", from: 0, to: 10, mid: 6 },
    { short: "10~20%", from: 10, to: 20, mid: 15 },
    { short: "20~30%", from: 20, to: 30, mid: 25, avg: true },
    { short: "30~40%", from: 30, to: 40, mid: 35 },
    { short: "40~50%", from: 40, to: 50, mid: 45 },
    { short: "50%+", from: 50, to: null, mid: 58 },
  ];

  const HOUSING_SCALE_LABELS = [
    { short: "~2억", maxWon: 200000000 },
    { short: "2~5억", maxWon: 500000000 },
    { short: "5~9억", maxWon: 900000000 },
    { short: "9~12억", maxWon: 1200000000 },
    { short: "12~15억", maxWon: 1500000000 },
    { short: "15억+", maxWon: Infinity },
  ];

  function savingsBandIndex(band) {
    if (!band) return 1;
    const f = typeof band.from_won === "number" ? band.from_won : null;
    const t = typeof band.to_won === "number" ? band.to_won : null;
    if (f === null && t === 0) return 0;
    for (let i = 1; i < SAVINGS_BAND_LABELS.length; i += 1) {
      if (SAVINGS_BAND_LABELS[i].from === f) return i;
    }
    return f !== null && f >= 10000000 ? 7 : 3;
  }

  function rateBandIndex(rate) {
    if (!rate) return 3;
    const f = typeof rate.from_percent === "number" ? rate.from_percent : null;
    const t = typeof rate.to_percent === "number" ? rate.to_percent : null;
    if (f === null && t === 0) return 0;
    for (let i = 1; i < RATE_BAND_LABELS.length; i += 1) {
      if (RATE_BAND_LABELS[i].from === f) return i;
    }
    return f !== null && f >= 50 ? 6 : 3;
  }

  function housingScaleIndex(band) {
    if (!band) return 0;
    const anchor =
      typeof band.from_won === "number"
        ? band.from_won + 1
        : typeof band.to_won === "number"
          ? Math.max(0, band.to_won - 1)
          : 0;
    for (let i = 0; i < HOUSING_SCALE_LABELS.length; i += 1) {
      if (anchor < HOUSING_SCALE_LABELS[i].maxWon) return i;
    }
    return HOUSING_SCALE_LABELS.length - 1;
  }

  function renderSavingsScale(container, meanIdx, floorIdx) {
    if (!container) return;
    container.textContent = "";
    const lo = Math.min(meanIdx, floorIdx);
    const hi = Math.max(meanIdx, floorIdx);
    SAVINGS_BAND_LABELS.forEach((b, idx) => {
      const col = document.createElement("div");
      let cls = "band-col band-h-" + idx;
      if (idx === meanIdx) cls += " is-mean";
      else if (idx === floorIdx) cls += " is-floor";
      else if (idx > lo && idx < hi) cls += " is-span";
      col.className = cls;

      const tag = document.createElement("span");
      tag.className = "band-tag";
      if (idx === meanIdx && idx === floorIdx) tag.textContent = "평균·최소";
      else if (idx === meanIdx) tag.textContent = "평균";
      else if (idx === floorIdx) tag.textContent = "최소해";
      else tag.textContent = "";

      const barWrap = document.createElement("div");
      barWrap.className = "band-bar-wrap";
      const bar = document.createElement("span");
      bar.className = "band-bar";
      barWrap.append(bar);

      const lbl = document.createElement("span");
      lbl.className = "band-lbl";
      lbl.textContent = b.short;

      col.append(tag, barWrap, lbl);
      container.append(col);
    });
  }

  function renderFlowSplitAndRateScale(flowContainer, rateScaleContainer, badgeEl, rateIdx) {
    const info = RATE_BAND_LABELS[rateIdx] || RATE_BAND_LABELS[3];
    const savPct = Math.max(0, Math.min(72, info.mid));
    const spendPct = 100 - savPct;

    if (badgeEl) {
      if (rateIdx >= 4) {
        badgeEl.className = "chip chip-green";
        badgeEl.textContent = "평균(27%) 상회 · 우수";
      } else if (rateIdx === 3) {
        badgeEl.className = "chip chip-indigo";
        badgeEl.textContent = "국내 가구 평균권";
      } else {
        badgeEl.className = "chip chip-gray";
        badgeEl.textContent = "지출 비중 높음";
      }
    }

    if (flowContainer) {
      flowContainer.textContent = "";
      const W = 320;
      const spendW = Math.round((W * spendPct) / 100);
      const savW = Math.max(0, W - spendW);
      const avgBenchmarkX = Math.round(W * 0.73); // 73% spend / 27% savings benchmark

      const svg = svgEl("svg", {
        viewBox: "0 0 320 52",
        class: "flow-split-svg",
        role: "img",
        "aria-label": "세후 실수령 대비 지출 및 순저축 구성비",
      });
      svg.append(
        svgEl("rect", { x: 0, y: 14, width: W, height: 18, rx: 9, class: "svg-track-bg" })
      );
      if (spendW > 0) {
        svg.append(
          svgEl("rect", { x: 0, y: 14, width: spendW, height: 18, rx: 9, class: "svg-spend-fill" })
        );
      }
      if (savW > 0) {
        svg.append(
          svgEl("rect", { x: spendW, y: 14, width: savW, height: 18, rx: 9, class: "svg-sav-fill" })
        );
      }
      svg.append(
        svgEl("line", {
          x1: avgBenchmarkX,
          y1: 8,
          x2: avgBenchmarkX,
          y2: 37,
          class: "svg-bench-line",
        })
      );
      const tSpend = svgEl("text", { x: 4, y: 10, class: "svg-lbl-muted" });
      tSpend.textContent = "실측 소비·공제 비중";
      const tSav = svgEl("text", { x: 316, y: 10, "text-anchor": "end", class: "svg-lbl-sav" });
      tSav.textContent = "순저축 여력 (" + info.short + ")";
      const tBench = svgEl("text", {
        x: avgBenchmarkX,
        y: 49,
        "text-anchor": "middle",
        class: "svg-lbl-bench",
      });
      tBench.textContent = "▲ 가구 평균 저축률 참고선 (~27%)";
      svg.append(tSpend, tSav, tBench);
      flowContainer.append(svg);
    }

    if (rateScaleContainer) {
      rateScaleContainer.textContent = "";
      RATE_BAND_LABELS.forEach((b, idx) => {
        const cell = document.createElement("div");
        let cls = "rate-cell";
        if (idx === rateIdx) cls += " is-active";
        if (b.avg) cls += " is-avg";
        cell.className = cls;
        const bar = document.createElement("span");
        bar.className = "rate-cell-bar";
        const lbl = document.createElement("span");
        lbl.className = "rate-cell-lbl";
        lbl.textContent = b.short;
        cell.append(bar, lbl);
        rateScaleContainer.append(cell);
      });
    }
  }

  function renderYearsComparisonSvg(container, yearsList) {
    if (!container) return;
    container.textContent = "";
    if (!Array.isArray(yearsList) || yearsList.length === 0) return;

    // Chronological left-to-right order (oldest -> most recent)
    const chrono = yearsList.slice().sort((a, b) => a.year - b.year);
    const n = chrono.length;
    const W = 324;
    const H = 136;
    const baseY = 108;
    const maxBarH = 78;
    const slotW = Math.floor(W / n);

    const svg = svgEl("svg", {
      viewBox: "0 0 " + W + " " + H,
      class: "years-comp-svg",
      role: "img",
      "aria-label": "귀속 연도별 세후 실수령·지출·저축 비교 막대 차트",
    });

    svg.append(
      svgEl("line", { x1: 8, y1: baseY, x2: W - 8, y2: baseY, class: "svg-axis-line" })
    );

    chrono.forEach((yr, idx) => {
      const cx = idx * slotW + Math.floor(slotW / 2);
      const thPct = Math.max(0, Math.min(100, Number(yr.take_home_meter || 0)));
      const spPct = Math.max(0, Math.min(100, Number(yr.spending_meter || 0)));
      const savPct = Math.max(0, thPct - spPct);

      const thH = Math.round((thPct * maxBarH) / 100);
      const spH = Math.round((spPct * maxBarH) / 100);
      const savH = Math.round((savPct * maxBarH) / 100);

      const barW = 16;
      const gap = 4;
      const startX = cx - Math.floor((barW * 3 + gap * 2) / 2);

      if (thH > 0) {
        svg.append(
          svgEl("rect", {
            x: startX,
            y: baseY - thH,
            width: barW,
            height: thH,
            rx: 4,
            class: "svg-bar-th",
          })
        );
      }
      if (spH > 0) {
        svg.append(
          svgEl("rect", {
            x: startX + barW + gap,
            y: baseY - spH,
            width: barW,
            height: spH,
            rx: 4,
            class: "svg-bar-sp",
          })
        );
      }
      if (savH > 0) {
        svg.append(
          svgEl("rect", {
            x: startX + (barW + gap) * 2,
            y: baseY - savH,
            width: barW,
            height: savH,
            rx: 4,
            class: "svg-bar-sav",
          })
        );
      }

      const savTopY = Math.min(baseY - thH, baseY - spH) - 6;
      const topLbl = svgEl("text", {
        x: cx,
        y: Math.max(13, savTopY),
        "text-anchor": "middle",
        class: "svg-year-sav",
      });
      topLbl.textContent = formatPersonalBand(yr.savings_monthly, "");

      const yrLbl = svgEl("text", {
        x: cx,
        y: baseY + 18,
        "text-anchor": "middle",
        class: "svg-year-lbl",
      });
      yrLbl.textContent = yr.year + "년";

      svg.append(topLbl, yrLbl);
    });

    container.append(svg);
  }

  function renderHousingScale(container, officialBand, marketBand) {
    if (!container) return;
    container.textContent = "";
    const offIdx = housingScaleIndex(officialBand);
    const mktIdx = housingScaleIndex(marketBand);
    HOUSING_SCALE_LABELS.forEach((b, idx) => {
      const col = document.createElement("div");
      let cls = "hscale-col";
      if (idx === mktIdx) cls += " is-market";
      if (idx === offIdx) cls += " is-official";
      col.className = cls;

      const tag = document.createElement("span");
      tag.className = "hscale-tag";
      if (idx === offIdx && idx === mktIdx) tag.textContent = "공시·시세";
      else if (idx === offIdx) tag.textContent = "공시가";
      else if (idx === mktIdx) tag.textContent = "추정시세";
      else tag.textContent = "";

      const bar = document.createElement("span");
      bar.className = "hscale-bar";
      const lbl = document.createElement("span");
      lbl.className = "hscale-lbl";
      lbl.textContent = b.short;
      col.append(tag, bar, lbl);
      container.append(col);
    });
    container.hidden = false;
  }

  function renderPersonalFacts(preview) {
    const pf = preview.personal_facts;
    if (!pf) return;

    const yearsInline = one("[data-preview-years-inline]");
    if (yearsInline && preview.years_used) yearsInline.textContent = String(preview.years_used);

    const avgSavLabel = formatPersonalBand(pf.average_savings, "월 ");
    const weakSavLabel = formatPersonalBand(pf.weak_year_savings, "월 ");
    const rateLabel = formatPersonalRate(pf.savings_rate);

    const avgSav = one("[data-pf-avg-savings]");
    if (avgSav) avgSav.textContent = avgSavLabel;

    const rateEl = one("[data-pf-rate]");
    if (rateEl) rateEl.textContent = rateLabel;

    const weakEl = one("[data-pf-weak]");
    if (weakEl) weakEl.textContent = weakSavLabel;

    const meanIdx = savingsBandIndex(pf.average_savings);
    const floorIdx = savingsBandIndex(pf.weak_year_savings);
    const rIdx = rateBandIndex(pf.savings_rate);

    renderSavingsScale(one("[data-pf-savings-scale]"), meanIdx, floorIdx);
    renderFlowSplitAndRateScale(
      one("[data-pf-flow-split]"),
      one("[data-pf-rate-scale]"),
      one("[data-pf-rate-badge]"),
      rIdx
    );

    const verdictEl = one("[data-pf-stat-verdict]");
    if (verdictEl) {
      const benchPhrase =
        rIdx >= 4
          ? "국내 가구 평균 흑자율(약 25~30%)을 웃도는 저축 여력이에요."
          : rIdx === 3
            ? "국내 가구 평균 흑자율(약 25~30%)과 비슷한 균형 잡힌 흐름이에요."
            : "고정 지출 비중이 높은 구간이므로 합산 시 지출 구조 점검이 도움돼요.";
      const floorPhrase =
        meanIdx === floorIdx
          ? " 최근 연도 모두 동일한 저축 구간을 일관되게 유지했어요."
          : " 가장 적었던 해에도 " + weakSavLabel + " 하방선을 지켰어요.";
      verdictEl.textContent = benchPhrase + floorPhrase;
    }

    const thEl = one("[data-pf-take-home]");
    if (thEl) thEl.textContent = formatPersonalBand(pf.average_take_home, "월 ");

    const spEl = one("[data-pf-spending]");
    if (spEl) spEl.textContent = formatPersonalBand(pf.average_spending, "월 ");

    const trendEl = one("[data-pf-trend]");
    if (trendEl) trendEl.textContent = formatTrendLabel(pf.trend);

    const varEl = one("[data-pf-variation]");
    if (varEl) varEl.textContent = formatVariationLabel(pf.variation);

    const hCard = one("[data-pf-housing-card]");
    const hBadge = one("[data-pf-housing-badge]");
    const hGrid = one("[data-pf-housing-grid]");
    const hScale = one("[data-pf-housing-scale]");
    const hOfficial = one("[data-pf-housing-official]");
    const hMarket = one("[data-pf-housing-market]");
    if (hCard && pf.housing) {
      hCard.hidden = false;
      if (pf.housing.owned) {
        if (hBadge) {
          hBadge.className = "chip chip-green";
          hBadge.textContent = "자가 보유 확인 · " + pf.housing.property_count + "채";
        }
        if (hGrid) hGrid.hidden = false;
        if (hOfficial) hOfficial.textContent = formatPersonalBand(pf.housing.official_price, "");
        if (hMarket) hMarket.textContent = formatPersonalBand(pf.housing.market_ref, "");
        renderHousingScale(hScale, pf.housing.official_price, pf.housing.market_ref);
      } else {
        if (hBadge) {
          hBadge.className = "chip chip-gray";
          hBadge.textContent = "재산세 기준 무주택";
        }
        if (hGrid) hGrid.hidden = true;
        if (hScale) hScale.hidden = true;
      }
    }

    renderYearsComparisonSvg(one("[data-pf-years-chart]"), pf.years);

    const listEl = one("[data-pf-years-list]");
    if (listEl && Array.isArray(pf.years)) {
      listEl.textContent = "";
      const ordered = pf.years.slice().sort((a, b) => b.year - a.year);
      for (const yr of ordered) {
        const card = document.createElement("div");
        card.className = "year-card";

        const head = document.createElement("div");
        head.className = "row-between";
        const tag = document.createElement("span");
        tag.className = "year-tag";
        tag.textContent = yr.year + "년 귀속";
        const savChip = document.createElement("span");
        savChip.className = "chip chip-green";
        savChip.textContent = "여력 " + formatPersonalBand(yr.savings_monthly, "월 ");
        head.append(tag, savChip);

        const group = document.createElement("div");
        group.className = "meter-group";

        const mkLine = (label, meterClass, meterVal, band) => {
          const line = document.createElement("div");
          line.className = "meter-line";
          const name = document.createElement("span");
          name.className = "meter-name";
          name.textContent = label;
          const prog = document.createElement("progress");
          prog.className = "meter meter-slim " + meterClass;
          prog.max = 100;
          prog.value = Number(meterVal || 0);
          const amt = document.createElement("span");
          amt.className = "meter-amt";
          amt.textContent = formatPersonalBand(band, "월 ");
          line.append(name, prog, amt);
          return line;
        };

        group.append(
          mkLine("실수령", "meter-th", yr.take_home_meter, yr.take_home_monthly),
          mkLine("실측지출", "meter-sp", yr.spending_meter, yr.spending_monthly)
        );
        card.append(head, group);
        listEl.append(card);
      }
    }

    const mintBtn = one("[data-mint-btn]");
    if (mintBtn) {
      mintBtn.textContent =
        preview.partner === "b"
          ? "내 결과 봉인하고 합산 리포트 열기"
          : "내 결과 봉인하고 상대 초대하기";
    }
  }

  function switchPreviewTab(tabKey) {
    for (const btn of document.querySelectorAll("[data-tab-btn]")) {
      const active = btn.dataset.tabBtn === tabKey;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", active ? "true" : "false");
    }
    for (const panel of document.querySelectorAll("[data-tab-panel]")) {
      panel.hidden = panel.dataset.tabPanel !== tabKey;
    }
  }

  function renderPreview(preview) {
    const questionsView = one('[data-view="questions"]');
    const previewView = one('[data-view="preview"]');
    const stepper = one("[data-stepper]");
    if (questionsView) questionsView.hidden = true;
    if (stepper) stepper.hidden = true;
    if (previewView) previewView.hidden = false;
    const topTitle = one("[data-top-title]");
    if (topTitle) topTitle.textContent = "내 실측 결과";

    const yearsEl = one("[data-preview-years]");
    if (yearsEl && preview.years_used) yearsEl.textContent = String(preview.years_used);

    renderPersonalFacts(preview);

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

    const spendInput = form.elements.spending_monthly;
    if (spendInput) {
      const rawSpend = spendInput.value.trim();
      const spendMan = rawSpend === "" ? null : readNumber(rawSpend);
      let spendMsg = "";
      if (rawSpend === "") spendMsg = "월 평균 카드·생활비 지출을 입력해 주세요";
      else if (spendMan === null || spendMan < 0) spendMsg = "0 이상의 숫자만 입력해 주세요";
      else if (spendMan > MAX_MAN) spendMsg = "입력할 수 있는 범위를 넘었어요";
      setError(form, "spending_monthly", spendMsg);
      if (spendMsg) ok = false;
      else payload.spending_monthly = spendMan * 10000;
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

  document.addEventListener("change", (event) => {
    const methodRadio = event.target.closest('input[name="method"]');
    if (methodRadio) {
      const needsCarrier = methodRadio.value === "pass" || methodRadio.value === "naver";
      const box = one("[data-carrier-box]");
      if (box) box.hidden = !needsCarrier;
      if (!needsCarrier) {
        const form = methodRadio.closest("form");
        if (form) setError(form, "carrier", "");
      }
      return;
    }
  });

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
    const tabBtn = event.target.closest("[data-tab-btn]");
    if (tabBtn) {
      switchPreviewTab(tabBtn.dataset.tabBtn);
      return;
    }
    const target = event.target.closest("[data-action]");
    if (!target || target.disabled) return;
    if (target.dataset.action === "mint-token") {
      mintToken(target, null);
    } else if (target.dataset.action === "choose-disclosure") {
      mintToken(target, target.dataset.choice);
    } else if (target.dataset.action === "confirm-phone-approval") {
      target.disabled = true;
      target.textContent = "기관에서 서명 완료 확인 중…";
      const retryBox = one("[data-confirm-retry-box]");
      if (retryBox) retryBox.hidden = true;
      fetch("/v1/sessions/" + sessionId() + "/confirm", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: "{}",
      })
        .catch(() => {
          target.disabled = false;
        })
        .finally(() => {
          if (typeof triggerImmediateStatusPoll === "function") {
            triggerImmediateStatusPoll();
          }
        });
    } else if (target.dataset.action === "reset-auth") {
      target.disabled = true;
      target.textContent = "인증 화면으로 돌아가는 중…";
      fetch("/v1/sessions/" + sessionId() + "/reset", {
        method: "POST",
        cache: "no-store",
        headers: { "content-type": "application/json" },
        body: "{}",
      })
        .then((res) => {
          if (res.ok) {
            window.location.replace("/s/" + sessionId());
            return;
          }
          target.disabled = false;
          target.textContent = "알림이 안 오나요? 다른 인증 앱 선택 · 번호 다시 입력";
        })
        .catch(() => {
          target.disabled = false;
          target.textContent = "알림이 안 오나요? 다른 인증 앱 선택 · 번호 다시 입력";
        });
    }
  });

  document.addEventListener("input", (event) => {
    if (event.target.matches("[data-won-input]")) updateWonPreview(event.target);
    const idForm = event.target.closest('[data-form="identity"]');
    if (idForm) updateIdentityReadiness(idForm);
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

  function syncKakaoInAppSheet() {
    const ua = navigator.userAgent || "";
    const params = new URLSearchParams(window.location.search);
    let active = ua.includes("KAKAOTALK") || params.get("inapp") === "kakao";
    if (!active) {
      try {
        active = sessionStorage.getItem("verify:inapp") === "kakao";
      } catch {
        active = false;
      }
    }
    if (!active) return;
    document.documentElement.dataset.inapp = "kakao";
    try {
      sessionStorage.setItem("verify:inapp", "kakao");
    } catch {
      // Restricted WebView storage.
    }
    const banner = one("[data-kakao-inapp-banner]");
    if (banner) banner.hidden = false;
    const kakaoRadio = one('input[name="method"][value="kakao"]');
    if (kakaoRadio) kakaoRadio.checked = true;
  }

  function init() {
    syncKakaoInAppSheet();
    if (page() === "identity") updateIdentityReadiness(one('[data-form="identity"]'));
    else if (page() === "approve") startApprovePoll();
    else if (page() === "questions" && document.body.dataset.ready === "true") loadReadyPreview();
  }

  window.addEventListener("pageshow", (event) => {
    if (event.persisted) window.location.reload();
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
