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
        nameBadge.textContent = "✓";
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
        birthBadge.textContent = "✓";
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
        phoneBadge.textContent = "✓";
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
        rrnBadge.textContent = "✓";
        rrnBadge.hidden = false;
      }
    } else if (rrnBadge) {
      rrnBadge.hidden = true;
    }

    const counter = one("[data-id-readiness]");
    if (counter) {
      counter.textContent = readyCount === 4 ? "READY" : readyCount + " / 4";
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

    // Default ON so users paying the same 9,900원 never accidentally omit WeTax housing lookup.
    // Renters may explicitly toggle it OFF to shorten approvals from 3 -> 2.
    const wetaxInput = form.elements.include_wetax;
    const includeWetax = wetaxInput ? Boolean(wetaxInput.checked) : true;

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

    const submitButtons = Array.from(document.querySelectorAll('button[type="submit"]'));
    for (const btn of submitButtons) btn.disabled = true;
    primePushAlarmFromGesture();
    const chosenMethod = method.value;
    const chosenCarrier = needsCarrier && carrier ? carrier.value : "kt";
    rememberAuthSelection(chosenMethod, chosenCarrier, includeWetax);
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
            carrier: chosenCarrier,
          },
          method: chosenMethod,
        }),
      });
      if (rrnInput) rrnInput.value = "";
      if (res.ok) {
        const transitioned = await transitionToApproveInPlace();
        if (!transitioned) {
          window.location.assign("/s/" + sessionId() + "/approve");
        }
        return;
      }
      const data = await res.json().catch(() => ({}));
      if (returnWithError(data.return_url, data.reason || "provider_error")) return;
      const msg = res.status === 404 && data.error === "not_found"
        ? "입력한 본인 정보를 다시 확인해 주세요."
        : data.error === "service_hours"
          ? "홈택스 발급 운영시간(08:00 오픈) 전이에요. 08:00 이후 다시 시작해 주세요."
          : "인증을 시작하지 못했어요. 잠시 후 다시 시도해 주세요.";
      showBox("[data-auth-error]", "[data-auth-error-text]", msg);
    } catch {
      showBox("[data-auth-error]", "[data-auth-error-text]", "연결이 끊겼어요. 잠시 후 다시 시도해 주세요.");
    }
    for (const btn of submitButtons) btn.disabled = false;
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

  const FLOW_ICONS = {
    phone: "/static/icon-phone.png",
    scan: "/static/icon-scan.png",
    doc: "/static/icon-doc.png",
    card: "/static/icon-card.png",
    home: "/static/icon-home.png",
    shield: "/static/icon-shield.png",
    wipe: "/static/icon-wipe.png",
    chart: "/static/icon-chart.png",
    chat: "/static/icon-chat.png",
    spark: "/static/icon-spark.png",
    lock: "/static/icon-lock.png",
    pair: "/static/icon-pair.png",
  };

  let sharedAudioCtx = null;
  let sharedBellAudio = null;
  let bellPrimed = false;
  let activeAuthMethod = null;
  let activeAuthCarrier = null;

  function ensureBellAudio() {
    if (!sharedBellAudio && typeof Audio === "function") {
      try {
        sharedBellAudio = new Audio("/static/push-chime.wav");
        sharedBellAudio.preload = "auto";
        sharedBellAudio.load();
      } catch {
        sharedBellAudio = null;
      }
    }
    return sharedBellAudio;
  }

  function primePushAlarmFromGesture() {
    const bell = ensureBellAudio();
    if (bell && !bellPrimed) {
      try {
        bell.muted = true;
        const p = bell.play();
        if (p && typeof p.then === "function") {
          p.then(() => {
            bell.pause();
            bell.currentTime = 0;
            bell.muted = false;
            bell.volume = 1.0;
            bellPrimed = true;
          }).catch(() => {
            bell.muted = false;
          });
        }
      } catch {
        // Ignore media prime error.
      }
    }
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) return;
    try {
      if (!sharedAudioCtx) sharedAudioCtx = new Ctx();
      if (sharedAudioCtx.state === "suspended") {
        sharedAudioCtx.resume().catch(() => {});
      }
      const silent = sharedAudioCtx.createBuffer(1, 1, 22050);
      const src = sharedAudioCtx.createBufferSource();
      src.buffer = silent;
      src.connect(sharedAudioCtx.destination);
      src.start(0);
    } catch {
      // AudioContext unavailable.
    }
  }

  function rememberAuthSelection(methodVal, carrierVal, wetaxVal) {
    activeAuthMethod = methodVal || "kakao";
    activeAuthCarrier = carrierVal || "kt";
    try {
      sessionStorage.setItem("verify:auth_method", activeAuthMethod);
      sessionStorage.setItem("verify:auth_carrier", activeAuthCarrier);
      if (typeof wetaxVal === "boolean") {
        sessionStorage.setItem("verify:include_wetax", wetaxVal ? "1" : "0");
      }
    } catch {
      // Restricted WebView storage.
    }
  }

  async function transitionToApproveInPlace() {
    try {
      const targetPath = "/s/" + sessionId() + "/approve";
      const res = await fetch(targetPath, { cache: "no-store" });
      if (!res.ok) return false;
      const html = await res.text();
      const parsed = new DOMParser().parseFromString(html, "text/html");
      const nextApp = parsed.querySelector(".app");
      const curApp = one(".app");
      if (!nextApp || !curApp || !parsed.body) return false;

      document.body.dataset.page = parsed.body.dataset.page || "approve";
      if (parsed.body.dataset.approvals) {
        document.body.dataset.approvals = parsed.body.dataset.approvals;
      }
      if (parsed.body.dataset.factOnly) {
        document.body.dataset.factOnly = parsed.body.dataset.factOnly;
      } else {
        delete document.body.dataset.factOnly;
      }
      if (parsed.title) document.title = parsed.title;
      curApp.replaceChildren(...Array.from(nextApp.childNodes));
      window.history.replaceState(null, "", targetPath);
      window.scrollTo(0, 0);
      syncKakaoInAppSheet();
      startApprovePoll();
      return true;
    } catch {
      return false;
    }
  }

  function playSynthBellFallback() {
    if (!sharedAudioCtx) return;
    try {
      if (sharedAudioCtx.state === "suspended") {
        sharedAudioCtx.resume().catch(() => {});
      }
      if (sharedAudioCtx.state !== "running") return;
      const now = sharedAudioCtx.currentTime;
      const notes = [
        [698.46, 0.0, 0.2],
        [880.0, 0.13, 0.24],
        [1046.5, 0.26, 0.36],
      ];
      for (const [freq, offset, dur] of notes) {
        const osc = sharedAudioCtx.createOscillator();
        const gain = sharedAudioCtx.createGain();
        osc.type = "triangle";
        osc.frequency.setValueAtTime(freq, now + offset);
        gain.gain.setValueAtTime(0.0001, now + offset);
        gain.gain.exponentialRampToValueAtTime(0.24, now + offset + 0.012);
        gain.gain.exponentialRampToValueAtTime(0.0001, now + offset + dur);
        osc.connect(gain);
        gain.connect(sharedAudioCtx.destination);
        osc.start(now + offset);
        osc.stop(now + offset + dur + 0.02);
      }
    } catch {
      // Ignore synth errors.
    }
  }

  function playPushChimeSound() {
    const bell = ensureBellAudio();
    let playedMedia = false;
    if (bell) {
      try {
        bell.muted = false;
        bell.volume = 1.0;
        bell.currentTime = 0;
        const p = bell.play();
        playedMedia = true;
        if (p && typeof p.catch === "function") {
          p.catch(() => {
            playSynthBellFallback();
          });
        }
      } catch {
        playedMedia = false;
      }
    }
    if (!playedMedia) {
      playSynthBellFallback();
    }
  }

  function firePushArrivalSignal() {
    playPushChimeSound();
    try {
      if (typeof navigator.vibrate === "function") {
        navigator.vibrate([240, 90, 240, 90, 320]);
      }
    } catch {
      // Vibration unsupported.
    }
    const orbEl = one(".glass-orb");
    if (orbEl) {
      orbEl.classList.remove("is-push-alert");
      void orbEl.offsetWidth;
      orbEl.classList.add("is-push-alert");
    }
  }

  function readSelectedAuthMethod() {
    if (activeAuthMethod && activeAuthMethod !== "toss") return activeAuthMethod;
    try {
      const saved = sessionStorage.getItem("verify:auth_method");
      return saved && saved !== "toss" ? saved : "kakao";
    } catch {
      return "kakao";
    }
  }

  function syncPushChannelGuide(checking, finalizing) {
    const tip = one("[data-push-quiet-tip]");
    if (!tip) return;

    if (checking || finalizing) {
      tip.textContent = "서명 응답을 확인하고 다음 단계를 준비해요";
      return;
    }

    const method = readSelectedAuthMethod();
    const inKakaoWebView = document.documentElement.dataset.inapp === "kakao";

    if (method === "kakao") {
      tip.textContent = inKakaoWebView
        ? "카톡 내부에선 배너가 안 떠요 · 아래 [인증 앱 변경] → 네이버·PASS 권장"
        : "배너가 안 뜨면 카톡 '카카오톡 지갑' 채팅방에서 서명해 주세요";
      return;
    }
    if (method === "naver") {
      tip.textContent = "배너가 안 뜨면 네이버 앱 알림·인증서에서 서명해 주세요";
      return;
    }
    tip.textContent = "배너가 안 뜨면 통신사 PASS 앱에서 서명해 주세요";
  }

  function preloadApproveIcons() {
    for (const src of Object.values(FLOW_ICONS)) {
      const img = new Image();
      img.src = src;
    }
  }

  function getApproveDeck(step, totalSteps, checking, finalizing) {
    const hasWetax = Number(totalSteps || 2) >= 3;
    if (finalizing || step >= 4 || (step >= 3 && !hasWetax)) {
      return {
        tone: "done",
        badge: "DONE",
        frames: [
          {
            icon: FLOW_ICONS.wipe,
            state: "원본 즉시 소거",
            title: "원본 서류를 메모리에서 비웠어요",
            lead: "서버 디스크 · DB 저장 0건 (Zeroize)",
            feed: "원본 서류 · 주민번호 즉시 파기 완료",
          },
          {
            icon: FLOW_ICONS.chart,
            state: "국가통계 대조 중",
            title: "KOSIS 국가통계 위치를 계산해요",
            lead: "나만 보는 1인 실측 리포트를 구성 중이에요",
            feed: "3개년 현금흐름 · 순자산 기준선 매핑 중…",
          },
          {
            icon: FLOW_ICONS.spark,
            state: "리포트 오픈",
            title: "실측 리포트를 바로 열고 있어요",
            lead: "잠시 후 내 분석 화면으로 자동 전환돼요",
            feed: "실측 통계 리포트 생성 완료",
          },
        ],
      };
    }

    if (step === 3 && hasWetax) {
      if (checking) {
        return {
          tone: "scanning",
          badge: "3 / 3",
          frames: [
            {
              icon: FLOW_ICONS.scan,
              state: "3차 서명 확인 중",
              title: "3차 주택 서명을 대조하고 있어요",
              lead: "확인이 끝나면 곧바로 리포트가 열려요",
              feed: "위택스 전자서명 응답 수신 중…",
            },
            {
              icon: FLOW_ICONS.home,
              state: "주택 구간 환산 중",
              title: "과세표준으로 공시가 구간을 계산해요",
              lead: "주택 주소 원본은 환산 직후 파기돼요",
              feed: "재산세 공시가격 구간 매핑 중…",
            },
            {
              icon: FLOW_ICONS.wipe,
              state: "주소 원본 소거 중",
              title: "주택 주소를 메모리에서 비우고 있어요",
              lead: "리포트 오픈 준비가 거의 끝났어요",
              feed: "Zeroize 메모리 소거 실행 중…",
            },
          ],
        };
      }
      return {
        tone: "waiting",
        badge: "3 / 3",
        frames: [
          {
            icon: FLOW_ICONS.home,
            state: "3차 요청 도착",
            title: "마지막 3차 주택 서명을 승인해 주세요",
            lead: "1·2차 완료 · 공시가격 구간만 확인해요",
            feed: "1·2차 완료 · 3차 위택스 서명 대기 중",
          },
          {
            icon: FLOW_ICONS.lock,
            state: "주소 원본 비공개",
            title: "주택 주소는 구간 변환 즉시 삭제돼요",
            lead: "서명을 마치면 버튼 없이 리포트가 열려요",
            feed: "주택 과세표준 격리 세션 대기 중",
          },
          {
            icon: FLOW_ICONS.scan,
            state: "3차 자동 감지 중",
            title: "서명 후 돌아오면 리포트로 이동해요",
            lead: "아이콘을 터치하면 서명 상태를 바로 조회해요",
            feed: "3차 전자서명 실시간 스캔 중…",
          },
        ],
      };
    }

    if (step === 2) {
      if (checking) {
        return {
          tone: "scanning",
          badge: "2 / " + (hasWetax ? "3" : "2"),
          frames: [
            {
              icon: FLOW_ICONS.scan,
              state: "2차 서명 확인 중",
              title: "완료한 2차 서명을 확인하고 있어요",
              lead: "잠시만 기다리면 자동으로 전환돼요",
              feed: "2차 전자서명 승인 응답 대조 중…",
            },
            {
              icon: FLOW_ICONS.card,
              state: "3개년 소비 집계",
              title: "3개년 카드 · 현금 합계를 불러와요",
              lead: "연도별 실측 소비와 순저축을 계산해요",
              feed: "최근 3개년 공제 총액 집계 중…",
            },
            {
              icon: FLOW_ICONS.wipe,
              state: "구간 변환 · 소거",
              title: "원본 금액은 비우고 구간만 남겨요",
              lead: hasWetax ? "곧 3차 주택 단계로 이어져요" : "곧 내 실측 리포트가 바로 열려요",
              feed: "상세 금액 버퍼 Zeroize 준비 중…",
            },
          ],
        };
      }
      return {
        tone: "waiting",
        badge: "2 / " + (hasWetax ? "3" : "2"),
        frames: [
          {
            icon: FLOW_ICONS.phone,
            state: "2차 요청 도착",
            title: "2차 연말정산 요청에 서명해 주세요",
            lead: "1차 완료 · 인증 앱에 새 요청을 보냈어요",
            feed: "1차 완료 · 2차 연말정산 푸시 발송됨",
          },
          {
            icon: FLOW_ICONS.card,
            state: "3개년 지출 합계",
            title: "3개년 카드 · 현금 총액만 조회해요",
            lead: "개별 결제처 · 가맹점 내역은 보지 않아요",
            feed: "연말정산 합계 보안 채널 대기 중",
          },
          {
            icon: FLOW_ICONS.scan,
            state: "2차 자동 감지 중",
            title: "서명 후 돌아오면 자동으로 넘어가요",
            lead: "아이콘을 터치하면 서명 여부를 즉시 조회해요",
            feed: "2차 전자서명 실시간 자동 감지 중…",
          },
          {
            icon: FLOW_ICONS.chat,
            state: "알람 미표시 안내",
            title: "배너가 없다면 인증 앱을 열어 보세요",
            lead: "연속 요청 시 채팅방으로 조용히 도착해요",
            feed: "Zero-Storage 구간화 엔진 대기 중",
          },
        ],
      };
    }

    if (checking) {
      return {
        tone: "scanning",
        badge: "1 / " + (hasWetax ? "3" : "2"),
        frames: [
          {
            icon: FLOW_ICONS.scan,
            state: "1차 서명 확인 중",
            title: "1차 서명 응답을 대조하고 있어요",
            lead: "확인 직후 2차 연말정산 요청을 보내요",
            feed: "인증 기관 전자서명 응답 수신 중…",
          },
          {
            icon: FLOW_ICONS.doc,
            state: "3개년 소득 수신",
            title: "홈택스 3개년 소득을 수신 중이에요",
            lead: "세전 소득 · 결정세액 · 공제를 계산해요",
            feed: "최근 3개년 공적 증명서 수신 중…",
          },
          {
            icon: FLOW_ICONS.shield,
            state: "클린 패스 점검",
            title: "공공 납세 클린 패스를 확인해요",
            lead: "곧 2차 연말정산 서명 단계가 열려요",
            feed: "1차 공적자료 무결성 확인 중…",
          },
        ],
      };
    }

    return {
      tone: "waiting",
      badge: "1 / " + (hasWetax ? "3" : "2"),
      frames: [
        {
          icon: FLOW_ICONS.phone,
          state: "1차 요청 도착",
          title: "인증 앱에서 1차 서명해 주세요",
          lead: "카톡 · 네이버 · PASS로 보냈어요",
          feed: "1차 푸시 발송됨 · 앱 서명 대기 중",
        },
        {
          icon: FLOW_ICONS.doc,
          state: "1차 소득 조회",
          title: "홈택스 3개년 소득을 불러와요",
          lead: "생체인증이나 비밀번호로 승인해 주세요",
          feed: "홈택스 공적자료 보안 채널 대기 중",
        },
        {
          icon: FLOW_ICONS.scan,
          state: "서명 자동 감지",
          title: "서명 후 돌아오면 자동으로 넘어가요",
          lead: "버튼 없이 2차 서명 단계가 바로 열려요",
          feed: "1차 서명 스캔 중 · 아이콘 터치 시 즉시 조회",
        },
        {
          icon: FLOW_ICONS.chat,
          state: "알람 미표시 안내",
          title: "배너가 안 떠도 인증 앱을 열어 보세요",
          lead: "카톡 열림 중엔 인증서 채팅으로 도착해요",
          feed: "Zero-Storage 격리 세션 · 승인 대기",
        },
      ],
    };
  }

  function renderApproveFrame(deck, frameIdx) {
    if (!deck || !deck.frames || deck.frames.length === 0) return;
    const frame = deck.frames[frameIdx % deck.frames.length];
    const orbStage = one("[data-orb-stage]");
    const orbBadge = one("[data-orb-badge]");
    const iconEl = one("[data-approve-icon]");
    const agentState = one("[data-agent-state]");
    const titleEl = one("[data-approve-title]");
    const leadEl = one("[data-approve-lead]");
    const feedEl = one("[data-live-feed]");
    const dotsWrap = one("[data-cycle-dots]");

    if (orbStage) orbStage.dataset.phaseTone = deck.tone;
    if (orbBadge && deck.badge) orbBadge.textContent = deck.badge;

    if (iconEl && iconEl.getAttribute("src") !== frame.icon) {
      iconEl.setAttribute("src", frame.icon);
      iconEl.classList.remove("is-emo-morph");
      void iconEl.offsetWidth;
      iconEl.classList.add("is-emo-morph");
    }

    if (agentState) agentState.textContent = frame.state;
    if (titleEl && titleEl.textContent !== frame.title) {
      titleEl.textContent = frame.title;
      titleEl.classList.remove("is-copy-morph");
      void titleEl.offsetWidth;
      titleEl.classList.add("is-copy-morph");
    }
    if (leadEl && leadEl.textContent !== frame.lead) {
      leadEl.textContent = frame.lead;
      leadEl.classList.remove("is-copy-morph");
      void leadEl.offsetWidth;
      leadEl.classList.add("is-copy-morph");
    }
    if (feedEl) feedEl.textContent = frame.feed;

    if (dotsWrap) {
      const total = deck.frames.length;
      while (dotsWrap.children.length < total) {
        const d = document.createElement("span");
        d.className = "cycle-dot";
        dotsWrap.append(d);
      }
      while (dotsWrap.children.length > total) {
        dotsWrap.lastElementChild.remove();
      }
      Array.from(dotsWrap.children).forEach((dot, idx) => {
        dot.classList.toggle("is-on", idx === frameIdx % total);
      });
    }
  }

  function applyApproveStep(step, totalSteps) {
    const hasWetax = Number(totalSteps || 2) >= 3;
    const stage = one("[data-approve-stage]");
    const dotEl = one("[data-approve-dot]");
    const box1 = one('[data-step-box="1"]');
    const box2 = one('[data-step-box="2"]');
    const box3 = one('[data-step-box="3"]');
    const boxReport = one('[data-step-box="report"]');
    const icon1 = one('[data-step-icon="1"]');
    const icon2 = one('[data-step-icon="2"]');
    const icon3 = one('[data-step-icon="3"]');
    const iconReport = one('[data-step-icon="report"]');
    const finalBar = one("[data-stepper-final]");
    const stepperText = one("[data-stepper-text]");

    if (box3) box3.hidden = !hasWetax;

    if (stage) {
      stage.classList.remove("is-swapping");
      void stage.offsetWidth;
      stage.classList.add("is-swapping");
    }

    if (step === 1) {
      if (box1) box1.className = "rail-pill is-active";
      if (icon1) icon1.setAttribute("src", FLOW_ICONS.doc);
      if (box2) box2.className = "rail-pill";
      if (icon2) icon2.setAttribute("src", FLOW_ICONS.card);
      if (hasWetax && box3) {
        box3.className = "rail-pill";
        if (icon3) icon3.setAttribute("src", FLOW_ICONS.home);
      }
    } else if (step === 2) {
      if (box1) box1.className = "rail-pill is-done";
      if (icon1) icon1.setAttribute("src", FLOW_ICONS.shield);
      if (box2) box2.className = "rail-pill is-active";
      if (icon2) icon2.setAttribute("src", FLOW_ICONS.card);
    } else if (step === 3 && hasWetax) {
      if (box1) box1.className = "rail-pill is-done";
      if (icon1) icon1.setAttribute("src", FLOW_ICONS.shield);
      if (box2) box2.className = "rail-pill is-done";
      if (icon2) icon2.setAttribute("src", FLOW_ICONS.shield);
      if (box3) box3.className = "rail-pill is-active";
      if (icon3) icon3.setAttribute("src", FLOW_ICONS.home);
    } else if (step >= 4 || (step >= 3 && !hasWetax)) {
      if (box1) box1.className = "rail-pill is-done";
      if (icon1) icon1.setAttribute("src", FLOW_ICONS.shield);
      if (box2) box2.className = "rail-pill is-done";
      if (icon2) icon2.setAttribute("src", FLOW_ICONS.shield);
      if (hasWetax && box3) {
        box3.className = "rail-pill is-done";
        if (icon3) icon3.setAttribute("src", FLOW_ICONS.shield);
      }
      if (boxReport) boxReport.className = "rail-pill is-active";
      if (iconReport) iconReport.setAttribute("src", FLOW_ICONS.spark);
      if (dotEl) dotEl.className = "status-dot status-dot-sm status-dot-green";
      if (finalBar) finalBar.className = "stepper-bar is-active";
      if (stepperText) stepperText.textContent = "4 / 4";
    }
  }

  let triggerImmediateStatusPoll = null;
  let triggerInteractivePing = null;
  let confirmFlight = false;

  function fireConfirmCheck() {
    if (confirmFlight) return;
    confirmFlight = true;
    const agentState = one("[data-agent-state]");
    const feedEl = one("[data-live-feed]");
    if (agentState) agentState.textContent = "서명 실시간 확인 중…";
    if (feedEl) feedEl.textContent = "공공기관 전자서명 완료 여부를 즉시 조회 중…";
    fetch("/v1/sessions/" + sessionId() + "/confirm", {
      method: "POST",
      cache: "no-store",
      headers: { "content-type": "application/json" },
      body: "{}",
    })
      .catch(() => {})
      .finally(() => {
        window.setTimeout(() => {
          confirmFlight = false;
        }, 1200);
        if (typeof triggerImmediateStatusPoll === "function") {
          triggerImmediateStatusPoll();
        }
      });
  }

  function syncConfirmControl(progress) {
    const card = one("[data-manual-confirm-card]");
    const btn = one('[data-action="confirm-phone-approval"]');
    const btnText = one("[data-confirm-btn-text]");
    const retryBox = one("[data-confirm-retry-box]");
    const retryText = one("[data-confirm-retry-text]");
    if (!progress) return;

    const checking = Boolean(progress.checking);
    const retries = Number(progress.retry_count || 0);

    if (checking) {
      if (card) card.hidden = true;
      if (retryBox) retryBox.hidden = true;
      return;
    }

    if (card) card.hidden = false;
    if (btn) btn.disabled = false;
    if (btnText) btnText.textContent = "서명 마쳤다면 터치";
    if (retries >= 1) {
      if (retryBox && retryText) {
        retryText.textContent = "아직 서명 완료 신호가 확인되지 않았어요. 앱에서 서명을 마친 뒤 위 버튼을 한 번만 눌러 주세요.";
        retryBox.hidden = false;
      }
    } else if (retryBox) {
      retryBox.hidden = true;
    }
  }

  function startApprovePoll() {
    preloadApproveIcons();
    const isFactOnly = document.body.dataset.factOnly === "true";
    const approvalsGoal = Number(document.body.dataset.approvals || 2);
    let stopped = false;
    let finalizing = false;
    let ticks = 0;
    let timer = null;
    let ticker = null;
    let morphTimer = null;
    let reminderChimeTimer = null;
    const pageStartedAt = Date.now();
    let stepEnteredAt = Date.now();
    let hiddenSince = null;
    let lastConfirmAt = 0;
    let currentStep = 1;
    let totalSteps = isFactOnly ? 3 : Math.max(1, approvalsGoal);
    let latestChecking = false;
    let latestRetries = 0;
    let frameCursor = 0;
    let lastAlertedPushStep = 0;

    function armReminderChime(forStep) {
      if (reminderChimeTimer) window.clearTimeout(reminderChimeTimer);
      reminderChimeTimer = window.setTimeout(() => {
        if (!stopped && !finalizing && !document.hidden && !latestChecking && currentStep === forStep) {
          firePushArrivalSignal(forStep, true);
        }
      }, 12000);
    }

    if (isFactOnly) {
      syncPushChannelGuide(false, false);
      syncConfirmControl({ checking: false, retry_count: 0 });
      lastAlertedPushStep = 1;
      firePushArrivalSignal(1, false);
      armReminderChime(1);
    }

    function clearAutoTimers() {
      if (reminderChimeTimer) window.clearTimeout(reminderChimeTimer);
      reminderChimeTimer = null;
    }

    function stopAllApproveTimers() {
      clearAutoTimers();
      if (ticker) window.clearInterval(ticker);
      if (morphTimer) window.clearTimeout(morphTimer);
      ticker = null;
      morphTimer = null;
    }

    function stepApproveMorph(resetIdx) {
      if (stopped && !finalizing) return;
      if (resetIdx) frameCursor = 0;
      const deck = isFactOnly
        ? getApproveDeck(currentStep, totalSteps, latestChecking, finalizing)
        : {
            tone: latestChecking ? "scanning" : "waiting",
            badge: null,
            frames: [
              {
                icon: FLOW_ICONS.phone,
                state: "승인 알림 발송됨",
                title: "휴대폰에서 인증을 승인해 주세요",
                lead:
                  approvalsGoal > 1
                    ? "휴대폰에서 총 " + approvalsGoal + "번 승인해 주세요"
                    : "휴대폰에서 " + approvalsGoal + "번 승인해 주세요",
                feed: "선택한 인증 앱 푸시 발송 완료 · 승인 대기 중",
              },
              {
                icon: FLOW_ICONS.scan,
                state: "승인 실시간 감지 중",
                title: "승인을 마치면 자동으로 다음 화면이 열려요",
                lead: "완료 버튼을 누르지 않아도 실시간으로 감지해요",
                feed: "전자서명 완료 여부를 자동 스캔 중…",
              },
              {
                icon: FLOW_ICONS.lock,
                state: "격리 메모리 보호 중",
                title: "알림이 안 보이면 인증 앱을 직접 열어 주세요",
                lead: "조회된 원본 서류는 저장 없이 즉시 소거돼요",
                feed: "Zero-Storage 보안 세션 활성 중",
              },
            ],
          };
      renderApproveFrame(deck, frameCursor);
      frameCursor += 1;
      if (morphTimer) window.clearTimeout(morphTimer);
      if (!stopped || finalizing) {
        const interval = finalizing ? 1100 : latestChecking ? 1650 : 2700;
        morphTimer = window.setTimeout(() => stepApproveMorph(false), interval);
      }
    }

    function safeAutoConfirm() {
      const now = Date.now();
      if (stopped || latestChecking || latestRetries >= 2 || now - lastConfirmAt < 4000) {
        return;
      }
      lastConfirmAt = now;
      fireConfirmCheck();
    }

    triggerInteractivePing = () => {
      const iconEl = one("[data-approve-icon]");
      if (iconEl) {
        iconEl.setAttribute("src", FLOW_ICONS.scan);
        iconEl.classList.remove("is-emo-morph");
        void iconEl.offsetWidth;
        iconEl.classList.add("is-emo-morph");
      }
      const feedEl = one("[data-live-feed]");
      if (feedEl) feedEl.textContent = "방금 서명 상태를 실시간 재확인했어요";
      if (isFactOnly && !latestChecking && latestRetries < 2) {
        safeAutoConfirm();
      } else if (typeof triggerImmediateStatusPoll === "function") {
        triggerImmediateStatusPoll();
      }
    };

    function armStepAutoSense() {
      // Intentionally do not fire blind wall-clock `simpleAuth="1"` timers while the user is still
      // signing in KakaoTalk/Toss/PASS: premature confirmation triggers Hometax `CF-12100`.
    }

    function onLeaveScreen() {
      if (!hiddenSince) hiddenSince = Date.now();
    }

    function onReturnToScreen() {
      if (stopped || !isFactOnly) return;
      const now = Date.now();
      const awayMs = hiddenSince ? now - hiddenSince : 0;
      hiddenSince = null;
      if (awayMs >= 2000 && now - stepEnteredAt >= 2500 && !latestChecking && latestRetries < 2) {
        const orbStage = one("[data-orb-stage]");
        if (orbStage) orbStage.dataset.phaseTone = "scanning";
        const iconEl = one("[data-approve-icon]");
        if (iconEl) iconEl.setAttribute("src", FLOW_ICONS.scan);
        const stateEl = one("[data-agent-state]");
        if (stateEl) stateEl.textContent = "앱 복귀 감지 · 서명 확인 중";
        const feedEl = one("[data-live-feed]");
        if (feedEl) feedEl.textContent = "인증 앱 복귀 감지 · 서명 완료 여부를 대조하고 있어요…";
        window.setTimeout(() => {
          if (!document.hidden) safeAutoConfirm();
        }, 1200);
      }
    }

    document.addEventListener("visibilitychange", () => {
      if (document.hidden) onLeaveScreen();
      else onReturnToScreen();
    });
    window.addEventListener("blur", onLeaveScreen);
    window.addEventListener("focus", onReturnToScreen);

    armStepAutoSense();
    stepApproveMorph(true);

    const timerEl = one("[data-agent-timer]");
    if (timerEl) {
      ticker = window.setInterval(() => {
        if (stopped && !finalizing) {
          window.clearInterval(ticker);
          return;
        }
        const elapsed = Math.max(0, Math.floor((Date.now() - pageStartedAt) / 1000));
        const mm = String(Math.floor(elapsed / 60)).padStart(2, "0");
        const ss = String(elapsed % 60).padStart(2, "0");
        timerEl.textContent = mm + ":" + ss;
      }, 1000);
    }

    const nextDelay = () => {
      if (document.hidden) return 2200;
      if (isFactOnly) return 700;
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
          const prevChecking = latestChecking;
          latestChecking = Boolean(data.progress.checking);
          latestRetries = Number(data.progress.retry_count || 0);
          const nextTotal = Number(data.progress.total || 3);
          const nextStep = Number(data.progress.step || 1);
          const stepChanged = nextStep > currentStep;
          const totalChanged = nextTotal !== totalSteps;
          if (totalChanged || stepChanged) {
            totalSteps = nextTotal;
            currentStep = Math.max(currentStep, nextStep);
            applyApproveStep(currentStep, totalSteps);
            if (stepChanged) {
              stepEnteredAt = Date.now();
              hiddenSince = null;
              lastConfirmAt = 0;
              latestRetries = 0;
              armStepAutoSense();
            }
            stepApproveMorph(true);
          } else if (prevChecking !== latestChecking) {
            stepApproveMorph(true);
          }
          if (!latestChecking && currentStep > lastAlertedPushStep) {
            lastAlertedPushStep = currentStep;
            firePushArrivalSignal(currentStep, false);
            armReminderChime(currentStep);
          }
          syncPushChannelGuide(latestChecking, finalizing);
          syncConfirmControl(data.progress);
        }
        if (data.state === "approved") {
          stopped = true;
          finalizing = true;
          clearAutoTimers();
          const confirmCard = one("[data-manual-confirm-card]");
          if (confirmCard) confirmCard.hidden = true;
          if (isFactOnly) {
            syncPushChannelGuide(true, true);
            applyApproveStep(totalSteps + 1, totalSteps);
            stepApproveMorph(true);
          }
          stopAllApproveTimers();
          window.location.replace("/s/" + sessionId() + "/questions");
          return;
        }
        if (data.state === "failed" || !res.ok) {
          stopped = true;
          finalizing = false;
          stopAllApproveTimers();
          if (returnWithError(data.return_url, data.reason || "provider_error")) return;
          const failMsg =
            data.reason === "service_hours"
              ? "홈택스 발급 운영시간(08:00 오픈) 전이에요. 08:00 이후 다시 시도해 주세요."
              : data.reason === "identity_mismatch"
                ? "입력한 본인 정보와 인증서 정보가 일치하는지 확인 후 다시 시도해 주세요."
                : "인증이 완료되지 않았어요. 처음 화면에서 다시 시도해 주세요.";
          showBox("[data-approve-error]", "[data-approve-error-text]", failMsg);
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

  function isPublishedMethod(method) {
    return method === "published_scaled" || method === "published-scaled";
  }

  function segmentLabel(segment, method, ageCohort) {
    if (ageCohort) return ageCohort;
    if (isPublishedMethod(method)) return "1인 가구";
    const sex = segment && segment.sex === "female" ? "여성" : "남성";
    if (!segment || (segment.age_from <= 20 && segment.age_to >= 100)) {
      return "성인 " + sex + " 1인";
    }
    return segment.age_from + "~" + segment.age_to + "세 " + sex + " 1인";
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

  // Official 2026 Korean national benchmarks (KOSIS DT_1HDAAA21, DT_1HDAAA04, DT_1HDAAA06, DT_1NW1001).
  const BENCH_2026 = {
    allAnnualIncomeMan: 7587,
    newlywedAnnualIncomeMan: 8225,
    singleMonthlyDispMan: 278,
    allMonthlyDispMan: 513,
    singleMonthlySpendMan: 169,
    nationalMonthlySurplusMan: 140,
    newlywedMonthlySurplusMan: 195,
    nationalSurplusRatePct: 27.3,
    highSavingsRatePct: 40.0,
    singleNetAssets: [
      { label: "1인 하위25% (P25)", man: 1087, short: "0.11억" },
      { label: "1인 중앙값 (P50)", man: 8100, short: "0.81억" },
      { label: "30대 중앙값 (참고)", man: 15460, short: "1.55억" },
      { label: "1인 평균", man: 19601, short: "1.96억" },
      { label: "1인 상위25% (P75)", man: 23421, short: "2.34억" },
      { label: "1인 상위10% (P90)", man: 50890, short: "5.09억" },
    ],
    housingMilestones: [
      { label: "30대 순자산 중앙값", man: 15460, short: "1.55억" },
      { label: "전국 순자산 중앙값", man: 24256, short: "2.43억" },
      { label: "30대 순자산 평균", man: 26785, short: "2.68억" },
      { label: "전국 순자산 평균", man: 49799, short: "4.98억" },
      { label: "전국 상위10% (P90)", man: 119500, short: "11.95억" },
    ],
  };

  const RATE_BAND_LABELS = [
    { short: "<0%", from: null, to: 0, mid: 0 },
    { short: "0~10%", from: 0, to: 10, mid: 6 },
    { short: "10~20%", from: 10, to: 20, mid: 15 },
    { short: "20~30%", from: 20, to: 30, mid: 25, avg: true },
    { short: "30~40%", from: 30, to: 40, mid: 35 },
    { short: "40~50%", from: 40, to: 50, mid: 45 },
    { short: "50%+", from: 50, to: null, mid: 58 },
  ];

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

  function bandRangeMan(band, openSpanMan) {
    if (!band) return { lo: 0, hi: 0, mid: 0 };
    const f = typeof band.from_won === "number" ? Math.round(band.from_won / 10000) : null;
    const t = typeof band.to_won === "number" ? Math.round(band.to_won / 10000) : null;
    const span = openSpanMan || 150;
    if (f === null && t !== null) {
      const hi = Math.max(0, t);
      const lo = Math.max(0, hi - span);
      return { lo, hi, mid: Math.round((lo + hi) / 2) };
    }
    if (f !== null && t === null) {
      const lo = Math.max(0, f);
      const hi = lo + span;
      return { lo, hi, mid: Math.round((lo + hi) / 2) };
    }
    if (f !== null && t !== null) {
      const lo = Math.max(0, f);
      const hi = Math.max(lo, t);
      return { lo, hi, mid: Math.round((lo + hi) / 2) };
    }
    return { lo: 0, hi: 0, mid: 0 };
  }

  function rateRangePct(rate) {
    if (!rate) return { lo: 0, hi: 0, mid: 0 };
    const f = typeof rate.from_percent === "number" ? rate.from_percent : null;
    const t = typeof rate.to_percent === "number" ? rate.to_percent : null;
    if (f === null && t !== null) return { lo: 0, hi: Math.max(0, t), mid: Math.max(0, t / 2) };
    if (f !== null && t === null) return { lo: f, hi: f + 12, mid: f + 6 };
    if (f !== null && t !== null) return { lo: f, hi: t, mid: (f + t) / 2 };
    return { lo: 0, hi: 0, mid: 0 };
  }

  function formatCompactBand(band, prefix) {
    if (!band) return "-";
    const lead = prefix || "";
    const hasFrom = typeof band.from_won === "number";
    const hasTo = typeof band.to_won === "number";
    if (!hasFrom && hasTo) {
      if (band.to_won === 0) return lead + "0원 미만";
      return lead + "~" + formatManCompact(Math.round(band.to_won / 10000));
    }
    if (hasFrom && !hasTo) {
      return lead + formatManCompact(Math.round(band.from_won / 10000)) + "+";
    }
    if (hasFrom && hasTo) {
      if (band.from_won === 0) return lead + "~" + formatManCompact(Math.round(band.to_won / 10000));
      return (
        lead +
        formatManCompact(Math.round(band.from_won / 10000)) +
        "~" +
        formatManCompact(Math.round(band.to_won / 10000))
      );
    }
    return "-";
  }

  function renderHeroSavingsBullet(container, avgBand, floorBand, hasMultiYear, pr) {
    if (!container) return;
    container.textContent = "";
    const avg = bandRangeMan(avgBand, 200);
    const factOnly = document.body.dataset.factOnly === "true";
    let peerPct = 50;
    let userPct = 58;
    let peerLabel = "초혼 평균 월 195만";
    let userLabel = "나 " + formatCompactBand(avgBand, "월 ");
    if (!factOnly && pr && typeof pr.percentile === "number") {
      userPct = Math.max(6, Math.min(94, pr.percentile));
      peerLabel = "1인 중앙 1.32억";
      userLabel = "내 위치 상위 " + pr.top_percent + "%";
    } else {
      const scaleMax = Math.max(400, avg.hi + 80);
      peerPct = Math.max(18, Math.min(82, Math.round((BENCH_2026.newlywedMonthlySurplusMan / scaleMax) * 100)));
      userPct = Math.max(10, Math.min(92, Math.round((avg.mid / scaleMax) * 100)));
    }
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

    const svg = svgEl("svg", {
      viewBox: "0 0 360 46",
      class: "ed-gauge-svg",
      role: "img",
      "aria-label": "국가통계 기준 내 위치 게이지",
    });
    svg.append(
      svgEl("rect", { x: 8, y: 10, width: 344, height: 6, rx: 3, class: "ed-gauge-track" }),
      svgEl("rect", { x: 8, y: 10, width: fillW, height: 6, rx: 3, class: "ed-gauge-fill" }),
      svgEl("rect", { x: peerX, y: 5, width: 2, height: 16, rx: 1, class: "ed-gauge-tick" }),
      svgEl("circle", { cx: userX, cy: 13, r: 7, class: "ed-gauge-dot" })
    );
    const tPeer = svgEl("text", {
      x: peerLblX,
      y: 38,
      "text-anchor": "middle",
      class: "ed-gauge-peer-lbl",
    });
    tPeer.textContent = peerLabel;
    const tUser = svgEl("text", {
      x: userLblX,
      y: 38,
      "text-anchor": "middle",
      class: "ed-gauge-user-lbl",
    });
    tUser.textContent = userLabel;
    svg.append(tPeer, tUser);
    container.append(svg);
  }

  function renderNationalBullets(container, pf) {
    if (!container) return;
    container.textContent = "";

    const rows = [];
    if (pf.gross && pf.gross.annual_gross) {
      const g = bandRangeMan(pf.gross.annual_gross, 2000);
      const diff = g.mid - BENCH_2026.allAnnualIncomeMan;
      rows.push({
        label: "세전 연소득",
        val: formatCompactBand(pf.gross.annual_gross, "연 "),
        delta: diff >= 0 ? "▲ 가구평균 상회" : "가구평균 대비 형성",
        deltaCls: diff >= 0 ? "is-pos" : "is-neutral",
        userMid: g.mid,
        userLo: g.lo,
        userHi: g.hi,
        max: Math.max(13000, g.hi + 1500),
        ticks: [
          { x: BENCH_2026.allAnnualIncomeMan, text: "가구평균 7,587만" },
          { x: BENCH_2026.newlywedAnnualIncomeMan, text: "초혼 8,225만" },
        ],
        fillCls: "svg-bullet-ink",
      });
    }

    const th = bandRangeMan(pf.average_take_home, 200);
    rows.push({
      label: "월 세후 실수령",
      val: formatCompactBand(pf.average_take_home, "월 "),
      delta: th.mid >= BENCH_2026.singleMonthlyDispMan ? "▲ 1인평균 상회" : "1인평균 이하",
      deltaCls: th.mid >= BENCH_2026.singleMonthlyDispMan ? "is-pos" : "is-neutral",
      userMid: th.mid,
      userLo: th.lo,
      userHi: th.hi,
      max: Math.max(800, th.hi + 120),
      ticks: [
        { x: BENCH_2026.singleMonthlyDispMan, text: "1인평균 278만" },
        { x: BENCH_2026.allMonthlyDispMan, text: "전체가구 513만" },
      ],
      fillCls: "svg-bullet-emerald",
    });

    const sp = bandRangeMan(pf.average_spending, 150);
    rows.push({
      label: "월 카드·현금 소비",
      val: formatCompactBand(pf.average_spending, "월 "),
      delta: sp.mid <= BENCH_2026.singleMonthlySpendMan ? "▼ 1인평균 이하 절약" : "1인평균 상회",
      deltaCls: sp.mid <= BENCH_2026.singleMonthlySpendMan ? "is-pos" : "is-amber",
      userMid: sp.mid,
      userLo: sp.lo,
      userHi: sp.hi,
      max: Math.max(500, sp.hi + 100),
      ticks: [{ x: BENCH_2026.singleMonthlySpendMan, text: "1인 소비평균 169만" }],
      fillCls: "svg-bullet-terra",
    });

    const rt = rateRangePct(pf.savings_rate);
    rows.push({
      label: "세후 순저축률",
      val: formatPersonalRate(pf.savings_rate),
      delta:
        rt.mid >= BENCH_2026.highSavingsRatePct
          ? "▲ 고저축(40%+)"
          : rt.mid >= BENCH_2026.nationalSurplusRatePct
            ? "▲ 전국평균(27.3%) 상회"
            : "전국평균(27.3%) 미만",
      deltaCls: rt.mid >= BENCH_2026.nationalSurplusRatePct ? "is-pos" : "is-amber",
      userMid: rt.mid,
      userLo: rt.lo,
      userHi: rt.hi,
      max: 70,
      ticks: [
        { x: BENCH_2026.nationalSurplusRatePct, text: "전국평균 27.3%" },
        { x: BENCH_2026.highSavingsRatePct, text: "고저축 40%" },
      ],
      fillCls: "svg-bullet-emerald",
    });

    const W = 320;
    for (const r of rows) {
      const box = document.createElement("div");
      box.className = "bullet-row";

      const head = document.createElement("div");
      head.className = "bullet-head";
      const title = document.createElement("span");
      title.className = "bullet-title";
      title.textContent = r.label;
      const right = document.createElement("span");
      right.className = "bullet-right";
      const val = document.createElement("strong");
      val.textContent = r.val;
      const tag = document.createElement("em");
      tag.className = "delta-pill " + r.deltaCls;
      tag.textContent = r.delta;
      right.append(val, tag);
      head.append(title, right);

      const toX = (v) => Math.max(0, Math.min(W, Math.round((v / r.max) * W)));
      const barW = Math.max(4, toX(r.userMid));
      const bandX1 = toX(r.userLo);
      const bandX2 = Math.max(bandX1 + 3, toX(r.userHi));

      const svg = svgEl("svg", {
        viewBox: "0 0 320 34",
        class: "bullet-svg",
        role: "img",
        "aria-label": r.label + " 국가통계 대비 위치",
      });
      svg.append(
        svgEl("rect", { x: 0, y: 6, width: W, height: 10, rx: 5, class: "svg-track-bg" }),
        svgEl("rect", { x: 0, y: 6, width: barW, height: 10, rx: 5, class: r.fillCls }),
        svgEl("rect", {
          x: bandX1,
          y: 4,
          width: bandX2 - bandX1,
          height: 14,
          rx: 3,
          class: "svg-light-band",
        })
      );

      let prevTextX = -100;
      r.ticks.forEach((tk, idx) => {
        const tx = toX(tk.x);
        svg.append(
          svgEl("line", {
            x1: tx,
            y1: 2,
            x2: tx,
            y2: 20,
            class: idx === 0 ? "svg-bench-line" : "svg-bench-line-alt",
          })
        );
        let labelX = Math.max(38, Math.min(W - 42, tx));
        if (labelX - prevTextX < 84) labelX = Math.min(W - 36, prevTextX + 86);
        prevTextX = labelX;
        const lbl = svgEl("text", {
          x: labelX,
          y: 31,
          "text-anchor": "middle",
          class: "svg-lbl-bench",
        });
        lbl.textContent = "┆" + tk.text;
        svg.append(lbl);
      });

      box.append(head, svg);
      container.append(box);
    }
  }

  function renderFlowSplit(flowContainer, badgeEl, rateIdx) {
    const info = RATE_BAND_LABELS[rateIdx] || RATE_BAND_LABELS[3];
    const savPct = Math.max(0, Math.min(78, info.mid));
    const spendPct = 100 - savPct;

    if (badgeEl) {
      badgeEl.className = "ed-tint-badge";
      if (rateIdx >= 5) {
        badgeEl.textContent = "상위 고저축";
      } else if (rateIdx >= 4) {
        badgeEl.textContent = "평균 상회";
      } else if (rateIdx === 3) {
        badgeEl.textContent = "전국 평균권";
      } else {
        badgeEl.textContent = "형성 구간";
      }
    }

    if (!flowContainer) return;
    flowContainer.textContent = "";
    const svg = svgEl("svg", {
      viewBox: "0 0 360 12",
      class: "ed-split-svg",
      role: "img",
      "aria-label": "세후 실수령 중 저축과 소비 비중",
    });
    if (savPct >= 98) {
      svg.append(svgEl("rect", { x: 0, y: 0, width: 360, height: 12, rx: 5, class: "ed-split-blue" }));
    } else if (savPct <= 2) {
      svg.append(svgEl("rect", { x: 0, y: 0, width: 360, height: 12, rx: 5, class: "ed-split-gray" }));
    } else {
      const savW = Math.max(16, Math.min(341, Math.round((357 * savPct) / 100)));
      const spendX = savW + 3;
      const spendW = 360 - spendX;
      svg.append(
        svgEl("rect", { x: 0, y: 0, width: savW, height: 12, rx: 5, class: "ed-split-blue" }),
        svgEl("rect", { x: spendX, y: 0, width: spendW, height: 12, rx: 5, class: "ed-split-gray" })
      );
    }
    flowContainer.append(svg);

    const userBarWrap = one("[data-ed-enc-user-bar]");
    if (userBarWrap) {
      userBarWrap.textContent = "";
      const barW = Math.max(8, Math.min(320, Math.round((320 * savPct) / 100)));
      const bSvg = svgEl("svg", { viewBox: "0 0 320 8", class: "ed-bar8-svg", "aria-hidden": "true" });
      bSvg.append(
        svgEl("rect", { x: 0, y: 0, width: 320, height: 8, rx: 4, class: "ed-gauge-track" }),
        svgEl("rect", { x: 0, y: 0, width: barW, height: 8, rx: 4, class: "ed-gauge-fill" })
      );
      userBarWrap.append(bSvg);
    }
    return { savPct, spendPct };
  }

  function renderHorizontalComparisonBars(container, items, maxMan) {
    if (!container) return;
    container.textContent = "";
    const scaleMax = Math.max(1000, maxMan);
    for (const item of items) {
      const row = document.createElement("div");
      row.className = "hbar-row" + (item.isUser ? " is-user" : "");

      const meta = document.createElement("div");
      meta.className = "hbar-meta";
      const lbl = document.createElement("span");
      lbl.className = "hbar-lbl";
      lbl.textContent = item.label;
      const val = document.createElement("strong");
      val.className = "hbar-val";
      val.textContent = item.valueText;
      meta.append(lbl, val);

      const W = 320;
      const barW = Math.max(3, Math.min(W, Math.round((item.man / scaleMax) * W)));
      const svg = svgEl("svg", {
        viewBox: "0 0 320 10",
        class: "hbar-svg",
        "aria-hidden": "true",
      });
      svg.append(
        svgEl("rect", { x: 0, y: 1, width: W, height: 8, rx: 4, class: "svg-track-bg" }),
        svgEl("rect", {
          x: 0,
          y: 1,
          width: barW,
          height: 8,
          rx: 4,
          class: item.barClass || (item.isUser ? "svg-bullet-accent" : "svg-bullet-bench"),
        })
      );
      row.append(meta, svg);
      container.append(row);
    }
  }

  function renderAssetAccumLadder(container, pf) {
    if (!container) return;
    const a3 = bandRangeMan(pf.accum_3y, 3000);
    const a5 = bandRangeMan(pf.accum_5y, 5000);
    const rows = [
      {
        label: "내 3년 누적 저축",
        man: a3.mid,
        valueText: formatCompactBand(pf.accum_3y, "+"),
        isUser: true,
        barClass: "svg-bullet-emerald",
      },
      {
        label: "내 5년 누적 저축",
        man: a5.mid,
        valueText: formatCompactBand(pf.accum_5y, "+"),
        isUser: true,
        barClass: "svg-bullet-accent",
      },
    ];
    for (const b of BENCH_2026.singleNetAssets) {
      rows.push({
        label: b.label,
        man: b.man,
        valueText: b.short,
        isUser: false,
      });
    }
    rows.sort((x, y) => x.man - y.man);
    const maxMan = Math.max(52000, a5.hi);
    renderHorizontalComparisonBars(container, rows, maxMan);
  }

  function renderYearsComparisonSvg(container, yearsList) {
    if (!container) return;
    container.textContent = "";
    if (!Array.isArray(yearsList) || yearsList.length === 0) return;

    const chrono = yearsList.slice().sort((a, b) => a.year - b.year);
    const n = chrono.length;
    const W = 324;
    const H = 128;
    const baseY = 102;
    const maxBarH = 74;
    const slotW = Math.floor(W / n);

    const svg = svgEl("svg", {
      viewBox: "0 0 " + W + " " + H,
      class: "years-comp-svg",
      role: "img",
      "aria-label": "귀속 연도별 세후 실수령·소비·순저축 제로베이스 막대 차트",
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
        y: Math.max(12, savTopY),
        "text-anchor": "middle",
        class: "svg-year-sav",
      });
      topLbl.textContent = formatCompactBand(yr.savings_monthly, "");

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
    const off = bandRangeMan(officialBand, 15000);
    const mkt = bandRangeMan(marketBand, 20000);
    const rows = [
      {
        label: "내 주택 공시가격",
        man: off.mid,
        valueText: formatCompactBand(officialBand, ""),
        isUser: true,
        barClass: "svg-bullet-ink",
      },
      {
        label: "내 주택 시세 참고",
        man: mkt.mid,
        valueText: formatCompactBand(marketBand, ""),
        isUser: true,
        barClass: "svg-bullet-accent",
      },
    ];
    for (const m of BENCH_2026.housingMilestones) {
      rows.push({
        label: m.label,
        man: m.man,
        valueText: m.short,
        isUser: false,
      });
    }
    rows.sort((x, y) => x.man - y.man);
    renderHorizontalComparisonBars(container, rows, Math.max(125000, mkt.hi));
    container.hidden = false;
  }

  function renderPersonalFacts(preview) {
    const pf = preview.personal_facts;
    if (!pf) return;

    const yearsUsed = Number(preview.years_used || (pf.years && pf.years.length) || 1);
    const yearsInline = one("[data-preview-years-inline]");
    if (yearsInline) yearsInline.textContent = String(yearsUsed);

    const avgSavLabel = formatPersonalBand(pf.average_savings, "월 ");
    const weakSavLabel = formatCompactBand(pf.weak_year_savings, "월 ");
    const rateLabel = formatPersonalRate(pf.savings_rate);
    const avgSavMan = bandRangeMan(pf.average_savings, 200).mid;

    const avgSav = one("[data-pf-avg-savings]");
    if (avgSav) avgSav.textContent = avgSavLabel;

    const heroDelta = one("[data-pf-hero-delta]");
    if (heroDelta) {
      heroDelta.textContent =
        avgSavMan >= BENCH_2026.newlywedMonthlySurplusMan
          ? "▲ 초혼평균(195만) 상회"
          : avgSavMan >= BENCH_2026.nationalMonthlySurplusMan
            ? "▲ 전국평균(140만) 상회"
            : "직접 입력 0개 · 실측";
    }

    const rateEl = one("[data-pf-rate]");
    if (rateEl) rateEl.textContent = rateLabel;
    const rateJosaEl = one("[data-ed-enc-rate-josa]");
    if (rateJosaEl) rateJosaEl.textContent = rateLabel.endsWith("%") ? "를" : "을";

    const weakEl = one("[data-pf-weak]");
    if (weakEl) weakEl.textContent = weakSavLabel;

    const retEl = one("[data-pf-retention]");
    if (retEl) {
      retEl.textContent =
        yearsUsed >= 2 && typeof pf.floor_retention_pct === "number"
          ? "평균 대비 " + pf.floor_retention_pct + "% 유지"
          : "단년 실측 기준";
    }

    const grossEl = one("[data-pf-gross]");
    const dedEl = one("[data-pf-deduction]");
    if (pf.gross && pf.gross.annual_gross) {
      if (grossEl) grossEl.textContent = formatCompactBand(pf.gross.annual_gross, "연 ");
      if (dedEl) dedEl.textContent = "세금·4대보험 " + formatPersonalRate(pf.gross.deduction_rate);
      renderTasisWageCard(pf.gross);
    } else {
      if (grossEl) grossEl.textContent = formatCompactBand(pf.average_take_home, "세후 월 ");
      if (dedEl) dedEl.textContent = "결정세액·보험 차감 후";
    }

    const trendEl = one("[data-pf-trend]");
    if (trendEl) trendEl.textContent = formatTrendLabel(pf.trend);

    const varEl = one("[data-pf-variation]");
    if (varEl) varEl.textContent = formatVariationLabel(pf.variation);

    const rIdx = rateBandIndex(pf.savings_rate);
    renderHeroSavingsBullet(
      one("[data-pf-hero-bullet]"),
      pf.average_savings,
      pf.weak_year_savings,
      yearsUsed >= 2,
      preview.private_result
    );
    renderNationalBullets(one("[data-pf-national-bullets]"), pf);
    const splitPct = renderFlowSplit(one("[data-pf-flow-split]"), one("[data-pf-rate-badge]"), rIdx) || { savPct: 35, spendPct: 65 };

    const accumHero = one("[data-pf-accum-hero]");
    if (accumHero) accumHero.textContent = formatPersonalBand(pf.accum_3y, "+");
    const takeHomeTop = one("[data-ed-enc-takehome]");
    if (takeHomeTop) takeHomeTop.textContent = formatPersonalBand(pf.average_take_home, "월 ");
    const savAmtEl = one("[data-ed-enc-sav-amt]");
    if (savAmtEl) savAmtEl.textContent = avgSavLabel;
    const savPctEl = one("[data-ed-enc-sav-pct]");
    if (savPctEl) savPctEl.textContent = rateLabel;
    const savNoteEl = one("[data-ed-enc-sav-note]");
    if (savNoteEl) savNoteEl.textContent = "현재 속도면 1년간 " + formatCompactBand(pf.accum_1y, "+") + " 추가";
    const spendAmtEl = one("[data-ed-enc-spend-amt]");
    if (spendAmtEl) spendAmtEl.textContent = formatPersonalBand(pf.average_spending, "월 ");
    const spendPctEl = one("[data-ed-enc-spend-pct]");
    if (spendPctEl) spendPctEl.textContent = "약 " + splitPct.spendPct + "%";
    const cmpRateEl = one("[data-ed-enc-cmp-rate]");
    if (cmpRateEl) cmpRateEl.textContent = rateLabel;

    const rateLeadEl = one("[data-ed-enc-rate-lead]");
    const rateAccEl = one("[data-ed-enc-rate-accent]");
    const diffPct = Math.round(splitPct.savPct - BENCH_2026.nationalSurplusRatePct);
    if (rateLeadEl && rateAccEl) {
      if (diffPct >= 3) {
        rateLeadEl.textContent = "전국 가구 평균(27.3%)보다 ";
        rateAccEl.textContent = "약 " + diffPct + "%p 더 높아요";
      } else if (diffPct >= -3) {
        rateLeadEl.textContent = "전국 가구 평균(27.3%)과 ";
        rateAccEl.textContent = "비슷한 균형 구간이에요";
      } else {
        rateLeadEl.textContent = "전국 가구 평균(27.3%) 대비 ";
        rateAccEl.textContent = "지출 비중을 함께 점검해 보세요";
      }
    }

    const insightEl = one("[data-ed-enc-insight]");
    if (insightEl) {
      insightEl.textContent =
        "지금의 실측 저축 속도를 유지하면 3년간 " +
        formatPersonalBand(pf.accum_3y, "+") +
        " 규모의 결혼·주거 자금을 추가로 쌓을 수 있어요.";
    }

    const a3Range = bandRangeMan(pf.accum_3y, 3000);
    const scaleBandPct = (pct) => {
      const lo = Math.round((a3Range.lo * pct) / 1000) * 10;
      const hi = Math.round((a3Range.hi * pct) / 1000) * 10;
      if (lo <= 0 && hi > 0) return "~" + formatManCompact(hi) + " 원";
      if (lo === hi) return formatManCompact(hi) + " 원";
      return formatManCompact(lo) + "~" + formatManCompact(hi) + " 원";
    };
    const allocBasisEl = one("[data-ed-enc-alloc-basis]");
    if (allocBasisEl) allocBasisEl.textContent = "3년 예상 축적 자금(" + formatCompactBand(pf.accum_3y, "+") + ") 기준";
    const al80 = one("[data-ed-enc-alloc-80]");
    const al10a = one("[data-ed-enc-alloc-10a]");
    const al10b = one("[data-ed-enc-alloc-10b]");
    if (al80) al80.textContent = scaleBandPct(80);
    if (al10a) al10a.textContent = scaleBandPct(10);
    if (al10b) al10b.textContent = scaleBandPct(10);
    const act2 = one("[data-ed-enc-action2]");
    if (act2) {
      act2.textContent =
        avgSavLabel + " 실측 저축 흐름에서 주거용과 예식·비상금 계좌를 나누면 예산 초과를 막을 수 있어요.";
    }

    const a1El = one("[data-pf-accum-1y]");
    const a3El = one("[data-pf-accum-3y]");
    const a5El = one("[data-pf-accum-5y]");
    if (a1El) a1El.textContent = formatCompactBand(pf.accum_1y, "+");
    if (a3El) a3El.textContent = formatCompactBand(pf.accum_3y, "+");
    if (a5El) a5El.textContent = formatCompactBand(pf.accum_5y, "+");
    renderAssetAccumLadder(one("[data-pf-asset-ladder]"), pf);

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
          hBadge.textContent = "자가 " + pf.housing.property_count + "채 실측";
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
        const row = document.createElement("div");
        row.className = "year-compact-row";

        const yTag = document.createElement("span");
        yTag.className = "year-tag";
        yTag.textContent = yr.year + "년";

        const nums = document.createElement("span");
        nums.className = "year-compact-nums";
        nums.textContent =
          "실수령 " +
          formatCompactBand(yr.take_home_monthly, "") +
          " · 소비 " +
          formatCompactBand(yr.spending_monthly, "");

        const sav = document.createElement("span");
        sav.className = "chip chip-green chip-xs";
        sav.textContent = "저축 " + formatCompactBand(yr.savings_monthly, "");

        row.append(yTag, nums, sav);
        listEl.append(row);
      }
    }

    const mintBtn = one("[data-mint-btn]");
    if (mintBtn) {
      mintBtn.textContent =
        preview.partner === "b"
          ? "내 결과 봉인하고 2인 리포트 열기"
          : "내 결과 봉인하고 상대 초대하기";
    }
  }

    let latestPreviewPayload = null;

    function formatEditorialMan(man) {
      const rounded = Math.round(Number(man || 0));
      if (rounded === 0) return "0원";
      const sign = rounded < 0 ? "-" : "";
      const abs = Math.abs(rounded);
      const eok = Math.floor(abs / 10000);
      const rem = Math.round((abs % 10000) / 10) * 10;
      if (eok > 0 && rem > 0) {
        return sign + eok.toLocaleString("ko-KR") + "억 " + rem.toLocaleString("ko-KR") + "만 원";
      }
      if (eok > 0) {
        return sign + eok.toLocaleString("ko-KR") + "억 원";
      }
      return sign + abs.toLocaleString("ko-KR") + "만 원";
    }

    function formatShortEokMan(man) {
      const abs = Math.abs(Math.round(Number(man || 0)));
      const sign = man < 0 ? "-" : "";
      if (abs >= 10000) {
        const eok = abs / 10000;
        const txt = Number.isInteger(eok) ? String(eok) : eok.toFixed(1).replace(/\.0$/, "");
        return sign + txt + "억";
      }
      return sign + abs.toLocaleString("ko-KR") + "만";
    }

    function allowanceManFromCode(code) {
      switch (code) {
        case "under_300k": return 15;
        case "300k_to_700k": return 50;
        case "700k_to_1500k": return 110;
        case "1500k_or_more":
        case "1500k_to_2500k": return 200;
        case "2500k_to_4000k": return 325;
        case "4000k_or_more": return 450;
        default: return 0;
      }
    }

    function allowanceLabelFromCode(code) {
      switch (code) {
        case "under_300k": return "월 ~30만 원";
        case "300k_to_700k": return "월 30만~70만 원";
        case "700k_to_1500k": return "월 70만~150만 원";
        case "1500k_or_more":
        case "1500k_to_2500k": return "월 150만~250만 원";
        case "2500k_to_4000k": return "월 250만~400만 원";
        case "4000k_or_more": return "월 400만 원 이상";
        default: return "없음";
      }
    }

    function estimateMortgageLimitMan(annualGrossMan, ratePct, existingDebtMan) {
      if (annualGrossMan <= 0) return 0;
      const existingService = Math.max(0, existingDebtMan) * 0.085;
      const availAnnualService = Math.max(0, annualGrossMan * 0.4 - existingService);
      const r = ratePct / 100 / 12;
      const n = 360;
      const factor = (r * Math.pow(1 + r, n)) / (Math.pow(1 + r, n) - 1);
      return Math.max(0, Math.round((availAnnualService / 12) / factor / 100) * 100);
    }

    const REGION_BENCH_2026 = {
      gangnam: { name: "서울 강남·서초·송파·용산", jeonseMan: 88000, buyMan: 198000 },
      mapo: { name: "서울 마포·성동·광진", jeonseMan: 72000, buyMan: 148000 },
      seoul_mid: { name: "서울 영등포·동작·강동", jeonseMan: 58000, buyMan: 114000 },
      gyeonggi_prime: { name: "경기 분당·과천·광명", jeonseMan: 60000, buyMan: 122000 },
      seoul_entry: { name: "서울 강서·노원·관악", jeonseMan: 42000, buyMan: 76000 },
      metro_station: { name: "수도권 GTX·역세권", jeonseMan: 35000, buyMan: 58000 },
    };

    function allocateSingleProgressive(capMan) {
      const x = Math.max(0, Math.round(capMan / 10) * 10);
      if (x === 0) return { housing: 0, wedding: 0, reserve: 0, hPct: 70, wPct: 18, rPct: 12 };
      const pw = (pcts, cap) => {
        const t1 = Math.min(x, 10000);
        const t2 = Math.max(0, Math.min(x - 10000, 20000));
        const t3 = Math.max(0, Math.min(x - 30000, 30000));
        const t4 = Math.max(0, x - 60000);
        const raw = Math.round(((t1 * pcts[0] + t2 * pcts[1] + t3 * pcts[2] + t4 * pcts[3]) / 100) / 10) * 10;
        return Math.min(raw, cap, Math.floor(x / 2));
      };
      const wedding = pw([22, 12, 6, 3], 4800);
      const reserve = pw([13, 8, 5, 3], 4200);
      const housing = Math.max(0, x - wedding - reserve);
      const wPct = Math.max(2, Math.min(35, Math.round((wedding * 100) / x)));
      const rPct = Math.max(2, Math.min(25, Math.round((reserve * 100) / x)));
      const hPct = Math.max(0, 100 - wPct - rPct);
      return { housing, wedding, reserve, hPct, wPct, rPct };
    }

    function renderEditorialDeepSections(preview) {
      latestPreviewPayload = preview;
      const pf = preview && preview.personal_facts;
      if (!pf) return;
      const pr = preview.private_result || {};

      // Resolve net assets: exact in-session RAM value if submitted on this tab, else banded midpoint
      const netBandMid = pf.net_assets_band ? bandRangeMan(pf.net_assets_band, 16600).mid : 0;
      const baseNetMan = sessionDraft.hasExact ? sessionDraft.netMan : netBandMid;
      const giftMan = sessionDraft.giftMan || 0;
      const effectiveCapitalMan = Math.max(0, baseNetMan + giftMan);
      const prefixApprox = sessionDraft.hasExact ? "" : "약 ";

      // 1. Hero Net Worth & Gauge vs KOSIS single mean (1.66억 = 16,600만)
      const reg = REGION_BENCH_2026[activeEncRegion] || REGION_BENCH_2026.seoul_mid;
      const segEl = one("[data-preview-segment]");
      const cohort = pf.age_cohort_label || segmentLabel(pr.segment, pr.method, null);
      if (segEl) segEl.textContent = cohort + " · " + reg.name + " 기준";

      const headlineEl = one("[data-ed-enc-headline]");
      const heroValEl = one("[data-pf-accum-hero]");
      const heroLeadEl = one("[data-ed-enc-hero-lead]");
      const heroDeltaEl = one("[data-pf-hero-delta]");
      const a3Mid = bandRangeMan(pf.accum_3y, 3600).mid;

      if (headlineEl) headlineEl.textContent = "나의 현재 순자산은";
      if (heroValEl) heroValEl.textContent = prefixApprox + formatEditorialMan(baseNetMan);

      const topPct = typeof pr.top_percent === "number" ? pr.top_percent : 50;
      const diffPeerMan = baseNetMan - 16600;
      if (heroLeadEl) {
        heroLeadEl.innerHTML =
          "상위 <strong>" + topPct + "%</strong> 수준이에요 · 1인 평균(1.66억)보다 ";
      }
      if (heroDeltaEl) {
        heroDeltaEl.textContent =
          diffPeerMan >= 0
            ? "+" + formatEditorialMan(diffPeerMan) + " 많아요"
            : formatEditorialMan(Math.abs(diffPeerMan)) + " 차이나요";
      }

      // Render crisp Toss position gauge (peer 1.66억 at 52%, user at 100 - topPct)
      const gaugeBox = one("[data-pf-hero-bullet]");
      if (gaugeBox) {
        gaugeBox.textContent = "";
        const trackW = 344;
        const uPct = Math.max(8, Math.min(94, 100 - topPct));
        const pPct = 52;
        const fillW = Math.round((trackW * uPct) / 100);
        const userX = 8 + fillW;
        const peerX = 8 + Math.round((trackW * pPct) / 100);
        let peerLblX = peerX;
        let userLblX = userX;
        if (Math.abs(userLblX - peerLblX) < 92) {
          if (userX >= peerX) {
            peerLblX = Math.max(54, userX - 94);
            userLblX = Math.min(308, peerLblX + 94);
          } else {
            userLblX = Math.max(54, peerX - 94);
            peerLblX = Math.min(308, userLblX + 94);
          }
        }
        const gSvg = svgEl("svg", {
          viewBox: "0 0 360 46",
          class: "ed-gauge-svg",
          role: "img",
          "aria-label": "1인 가구 순자산 위치 게이지",
        });
        gSvg.append(
          svgEl("rect", { x: 8, y: 10, width: 344, height: 6, rx: 3, class: "ed-gauge-track" }),
          svgEl("rect", { x: 8, y: 10, width: fillW, height: 6, rx: 3, class: "ed-gauge-fill" }),
          svgEl("rect", { x: peerX, y: 5, width: 2, height: 16, rx: 1, class: "ed-gauge-tick" }),
          svgEl("circle", { cx: userX, cy: 13, r: 7, class: "ed-gauge-dot" })
        );
        const pTxt = svgEl("text", { x: peerLblX, y: 38, "text-anchor": "middle", class: "ed-gauge-peer-lbl" });
        pTxt.textContent = "1인 평균 1.66억";
        const uTxt = svgEl("text", { x: userLblX, y: 38, "text-anchor": "middle", class: "ed-gauge-user-lbl" });
        uTxt.textContent = "나 " + formatShortEokMan(baseNetMan);
        gSvg.append(pTxt, uTxt);
        gaugeBox.append(gSvg);
      }

      // 2. Housing Reality Diagnosis (전세 24평 & 매매 24평, 2026.12 LTV 70% + 6억/4억 상한 + 부대비용 반영)
      const grossMidMan = pf.gross && pf.gross.annual_gross
        ? bandRangeMan(pf.gross.annual_gross, 4800).mid
        : Math.round(bandRangeMan(pf.average_take_home, 350).mid * 12 * 1.18);
      const fallbackHousingDebtMan = pf.gross && pf.gross.estimated_housing_debt
        ? bandRangeMan(pf.gross.estimated_housing_debt, 0).mid
        : 0;
      const debtMan = sessionDraft.hasExact ? sessionDraft.debtMan : fallbackHousingDebtMan;
      const dsrPeriodicMan = estimateMortgageLimitMan(grossMidMan, 4.2 + 1.2, debtMan);
      const dsrVariableMan = estimateMortgageLimitMan(grossMidMan, 4.2 + 3.0, debtMan);
      const ltvBuyCap = Math.floor((reg.buyMan * 70) / 100);
      const priceTierCap = reg.buyMan <= 150000 ? 60000 : reg.buyMan <= 250000 ? 40000 : 20000;
      const policyBuyMan = reg.buyMan <= 60000 && grossMidMan <= 7000
        ? Math.min(42000, ltvBuyCap)
        : 0;
      const maxBuyLoanMan = Math.max(Math.min(dsrPeriodicMan, ltvBuyCap, priceTierCap), policyBuyMan);
      const jLtvCap = Math.floor((reg.jeonseMan * 80) / 100);
      const beotSoloCap = grossMidMan <= 5000 && baseNetMan <= 34500 && reg.jeonseMan <= 40000
        ? Math.min(25000, jLtvCap)
        : 0;
      const commJeonseCap = Math.min(45000, jLtvCap, Math.round(grossMidMan * 3.8));
      const maxJeonseLoanMan = Math.max(beotSoloCap, commJeonseCap);

      const singleSplit = allocateSingleProgressive(effectiveCapitalMan);
      const housingOwnCapital = singleSplit.housing;
      const jClosingMan = Math.round(((reg.jeonseMan * 6) / 1000) / 10) * 10;
      const bClosingPermille = reg.buyMan <= 60000 ? 18 : reg.buyMan <= 90000 ? 28 : 42;
      const bClosingMan = Math.round(((reg.buyMan * bClosingPermille) / 1000) / 10) * 10;
      const jTotalNeed = reg.jeonseMan + jClosingMan;
      const bTotalNeed = reg.buyMan + bClosingMan;
      const jeonseNeedLoan = Math.max(0, jTotalNeed - housingOwnCapital);
      const jeonseShortfall = Math.max(0, jeonseNeedLoan - maxJeonseLoanMan);
      const jeonseReadyPct = Math.min(100, Math.max(4, Math.round((Math.max(housingOwnCapital, a3Mid) / jTotalNeed) * 100)));
      const buyReadyPct = Math.min(100, Math.max(3, Math.round((Math.max(housingOwnCapital, a3Mid) / bTotalNeed) * 100)));
      const buyNeedLoan = Math.max(0, bTotalNeed - housingOwnCapital);
      const buyShortfall = Math.max(0, buyNeedLoan - maxBuyLoanMan);

      const hHead = one("[data-enc-housing-headline]");
      const hSub = one("[data-enc-housing-sub]");
      if (hHead) {
        if (buyShortfall === 0 && housingOwnCapital >= bClosingMan) {
          hHead.innerHTML = reg.name + "에서<br>단독으로도 24평 매매·전세 사정권이에요";
        } else if (jeonseShortfall === 0 && housingOwnCapital >= jClosingMan) {
          hHead.innerHTML = reg.name + "에서<br>전세 24평까지 바로 가능해요";
        } else {
          hHead.innerHTML = reg.name + " 진입은<br>2인 합산 시 전세·매매 폭이 크게 넓어져요";
        }
      }
      if (hSub) {
        hSub.textContent =
          "단독 주거 자기자본(" + formatShortEokMan(housingOwnCapital) + " · 예식·비상금 제외)과 규제 반영 한도(전세 ~" +
          formatShortEokMan(maxJeonseLoanMan) + " · 매매 ~" + formatShortEokMan(maxBuyLoanMan) + ")를 대조했어요.";
      }

      const jMeta = one("[data-enc-jeonse-meta]");
      const jPct = one("[data-enc-jeonse-pct]");
      const jBar = one("[data-enc-jeonse-bar]");
      if (jMeta) {
        jMeta.textContent =
          jeonseNeedLoan === 0
            ? "시세 ~" + formatShortEokMan(reg.jeonseMan) + " (+입주비 ~" + formatShortEokMan(jClosingMan) + ") · 무대출 자기자본 충당"
            : jeonseShortfall === 0
              ? "시세 ~" + formatShortEokMan(reg.jeonseMan) + " · 전세대출 ~" + formatShortEokMan(jeonseNeedLoan) + " 활용 가능"
              : "시세 ~" + formatShortEokMan(reg.jeonseMan) + " · 대출 상한(~" + formatShortEokMan(maxJeonseLoanMan) + ") 외 2인 합산 약 " + formatShortEokMan(jeonseShortfall) + " 필요";
      }
      if (jPct) jPct.textContent = jeonseReadyPct + "% 준비됨";
      if (jBar) jBar.setAttribute("width", String(Math.round((320 * jeonseReadyPct) / 100)));

      const bMeta = one("[data-enc-buy-meta]");
      const bPct = one("[data-enc-buy-pct]");
      const bBar = one("[data-enc-buy-bar]");
      if (bMeta) {
        bMeta.textContent =
          buyShortfall === 0 && housingOwnCapital >= bClosingMan
            ? "시세 ~" + formatShortEokMan(reg.buyMan) + " (+취득부대비 ~" + formatShortEokMan(bClosingMan) + ") · 주담대 ~" + formatShortEokMan(buyNeedLoan) + " 범위 내 가능"
            : "시세 ~" + formatShortEokMan(reg.buyMan) + " (+부대비 ~" + formatShortEokMan(bClosingMan) + ") · 한도(~" + formatShortEokMan(maxBuyLoanMan) + ") 외 2인 합산 약 " + formatShortEokMan(buyShortfall) + " 필요";
      }
      if (bPct) bPct.textContent = buyReadyPct + "% 준비됨";
      if (bBar) bBar.setAttribute("width", String(Math.round((320 * buyReadyPct) / 100)));

      const wetaxInline = one("[data-enc-wetax-inline]");
      if (wetaxInline && pf.housing) {
        wetaxInline.hidden = false;
        wetaxInline.textContent = pf.housing.owned
          ? "✓ 위택스 재산세 실측 자가 " + pf.housing.property_count + "채(시세 참고 " + formatCompactBand(pf.housing.market_ref, "") + ")가 순자산에 반영되었어요 · 전세 레버리지 또는 처분 후 갈아타기 가능"
          : "✓ 위택스 재산세 기준 무주택 확인 · 생애최초 LTV 우대 및 신혼 특별공급·정책모기지 무주택 요건 충족";
      }

      // 3. Asset Composition & Liquidity Breakdown
      const reMan = pf.housing && pf.housing.owned
        ? (prefillHousingRefMan > 0 ? prefillHousingRefMan : bandRangeMan(pf.housing.market_ref, 30000).mid)
        : 0;
      const instMan = pf.gross && pf.gross.institutional_savings_3y
        ? bandRangeMan(pf.gross.institutional_savings_3y, 1500).mid
        : prefillInst3yMan;
      const grossAssetTotal = sessionDraft.hasExact
        ? Math.max(0, reMan + sessionDraft.finMan)
        : Math.max(0, baseNetMan + debtMan);
      const finLiquidMan = Math.max(0, grossAssetTotal - reMan - Math.min(instMan, Math.max(0, grossAssetTotal - reMan)));
      const instPartMan = Math.max(0, grossAssetTotal - reMan - finLiquidMan);
      const denomAsset = Math.max(1, finLiquidMan + instPartMan + reMan);
      const finShare = grossAssetTotal > 0 ? Math.round((finLiquidMan / denomAsset) * 100) : 0;
      const instShare = grossAssetTotal > 0 ? Math.round((instPartMan / denomAsset) * 100) : 0;
      const reShare = grossAssetTotal > 0 ? Math.max(0, 100 - finShare - instShare) : 0;
      const liquidTotalPct = Math.min(100, finShare + instShare);

      const compHead = one("[data-enc-comp-headline]");
      const compSub = one("[data-enc-comp-sub]");
      if (compHead && compSub) {
        if (grossAssetTotal <= 0) {
          compHead.innerHTML = "실측 현금흐름으로<br>유동 종잣돈을 쌓아가는 단계예요";
          compSub.textContent = "향후 3년간 예상 축적액(" + formatCompactBand(pf.accum_3y, "+") + ")을 계약금·비상금 순으로 채워가세요.";
        } else if (reShare >= 50) {
          compHead.innerHTML = "실물 부동산 " + reShare + "% ·<br>가용 금융자산 " + liquidTotalPct + "% 구조예요";
          compSub.textContent = "예식비와 이사·취득세 현금 유동성이 부족하지 않도록 금융 비상금을 별도 확보해 두세요.";
        } else {
          compHead.innerHTML = "바로 쓸 수 있는<br>금융·현금성 비중이 " + liquidTotalPct + "%예요";
          compSub.textContent = "결혼식과 신혼집 계약금·잔금으로 즉시 투입하기 좋은 높은 유동성 구조예요.";
        }
      }

      const compBar = one("[data-enc-comp-bar]");
      if (compBar) {
        compBar.textContent = "";
        const cSvg = svgEl("svg", { viewBox: "0 0 360 12", class: "ed-split-svg", "aria-hidden": "true" });
        let curX = 0;
        const segs = [
          { pct: finShare, cls: "ed-split-blue" },
          { pct: instShare, cls: "ed-split-teal" },
          { pct: reShare, cls: "ed-split-slate" },
        ].filter((s) => s.pct > 0);
        if (segs.length === 0) {
          cSvg.append(svgEl("rect", { x: 0, y: 0, width: 360, height: 12, rx: 5, class: "ed-split-gray" }));
        } else {
          segs.forEach((s, i) => {
            const w = i === segs.length - 1 ? Math.max(8, 360 - curX) : Math.max(8, Math.round((354 * s.pct) / 100));
            cSvg.append(svgEl("rect", { x: curX, y: 0, width: w, height: 12, rx: 4, class: s.cls }));
            curX += w + 3;
          });
        }
        compBar.append(cSvg);
      }

      const setTxt = (sel, txt) => { const el = one(sel); if (el) el.textContent = txt; };
      setTxt("[data-enc-comp-fin-amt]", formatEditorialMan(finLiquidMan));
      setTxt("[data-enc-comp-fin-pct]", finShare + "%");
      setTxt("[data-enc-comp-inst-amt]", formatEditorialMan(instPartMan));
      setTxt("[data-enc-comp-inst-pct]", instShare + "%");
      setTxt("[data-enc-comp-re-amt]", reMan > 0 ? formatEditorialMan(reMan) : "0원 (무주택)");
      setTxt("[data-enc-comp-re-pct]", reShare + "%");

      const debtRow = one("[data-enc-comp-debt-row]");
      if (debtRow) {
        const hasLoanSignal = debtMan > 0 || Boolean(pf.gross && pf.gross.has_housing_loan_deduction);
        debtRow.hidden = !hasLoanSignal;
        if (hasLoanSignal) {
          setTxt("[data-enc-comp-debt-amt]", debtMan > 0 ? "-" + formatEditorialMan(debtMan) : "상환 공제 감지");
          const debtRatio = grossAssetTotal > 0 && debtMan > 0 ? Math.round((debtMan / grossAssetTotal) * 100) : 0;
          setTxt("[data-enc-comp-debt-ratio]", debtMan > 0 ? "자산 대비 " + debtRatio + "%" : "원금 확인 권장");
        }
      }

      // 4. Clean Single-Figure Cash Flow Display (eliminating narrow multi-line range wrap)
      const thMid = bandRangeMan(pf.average_take_home, 420).mid;
      const savMid = bandRangeMan(pf.average_savings, 180).mid;
      const spMid = Math.max(0, thMid - savMid);
      const rateMid = Math.max(0, Math.min(92, Math.round((savMid / Math.max(1, thMid)) * 100)));
      setTxt("[data-ed-enc-takehome]", "약 " + formatEditorialMan(thMid));
      setTxt("[data-ed-enc-sav-amt]", "약 " + formatEditorialMan(savMid));
      setTxt("[data-ed-enc-sav-pct]", rateMid + "%");
      setTxt("[data-ed-enc-sav-note]", "현재 속도면 1년간 약 +" + formatEditorialMan(Math.max(0, savMid * 12)) + " 추가 축적");
      setTxt("[data-ed-enc-spend-amt]", "약 " + formatEditorialMan(spMid));
      setTxt("[data-ed-enc-spend-pct]", Math.max(0, 100 - rateMid) + "%");
      setTxt("[data-pf-rate]", rateMid + "%");
      setTxt("[data-ed-enc-rate-josa]", "를");
      setTxt("[data-ed-enc-cmp-rate]", rateMid + "%");
      setTxt("[data-ed-enc-insight]", "지금의 실측 저축 속도를 유지하면 3년간 약 +" + formatEditorialMan(Math.max(0, savMid * 36)) + " 규모의 결혼·주거 자금을 추가로 쌓을 수 있어요.");

      // 5. Parental Support & Family Finance Deep Diagnosis (부모 부양 정보)
      const depCount = Number((pf.gross && pf.gross.detected_dependents) || 0);
      const allowCode = pf.allowance_to_parents || sessionDraft.allowanceCode || "none";
      const allowMan = allowanceManFromCode(allowCode);
      const allowPct = thMid > 0 ? ((allowMan / thMid) * 100).toFixed(1).replace(/\.0$/, "") : "0";
      const parentPlan = sessionDraft.parentPlan || "self_sufficient";

      // Stress test: if household income drops 35% (parental leave / single-earner shock), does th*0.65 cover spending?
      const shockedBufferMan = Math.round(thMid * 0.65) - spMid;
      const famBadge = one("[data-enc-fam-badge]");
      const famHead = one("[data-enc-fam-headline]");
      if (allowMan === 0 && depCount === 0 && parentPlan === "self_sufficient") {
        if (famBadge) famBadge.textContent = "노후 자립 · 독립 가구";
        if (famHead) famHead.innerHTML = "정기 부모 부양 지출 없이<br>신혼 자산 형성에 집중할 수 있어요";
      } else if (shockedBufferMan >= 0) {
        if (famBadge) famBadge.textContent = "부양 반영 후 안정";
        if (famHead) famHead.innerHTML = "부모 부양 흐름을 반영해도<br>신혼 실질 저축 체력이 탄탄해요";
      } else {
        if (famBadge) famBadge.textContent = "부양·고정비 점검 권장";
        if (famHead) famHead.innerHTML = "부모 부양과 고정 지출 비중을<br>결혼 전 미리 조율해 두면 안전해요";
      }

      setTxt(
        "[data-enc-fam-deps]",
        depCount > 0
          ? "연말정산 부양가족 인적공제 " + depCount + "명 실측 감지 (건보 피부양·부양 분담 확인)"
          : "본인 외 부양가족 인적공제 0명 (세무상 독립 생계)"
      );
      setTxt(
        "[data-enc-fam-allowance]",
        allowMan > 0
          ? allowanceLabelFromCode(allowCode) + " (연 약 " + formatEditorialMan(allowMan * 12) + " · 실수령의 " + allowPct + "%)"
          : "정기 송금 없음 (명절·경조사 비정기 예산만 별도 편성 권장)"
      );

      const planLabelMap = {
        self_sufficient: "부모님 연금·노후 자립",
        partial_support: "향후 일부 생활·의료비 보조 예상",
        full_care: "향후 집중 부양·주거 지원 대비 필요",
      };
      const stressText = shockedBufferMan >= 30
        ? "육아휴직·소득 35% 감소 시에도 월 +" + formatEditorialMan(shockedBufferMan) + " 흑자 유지 (안전)"
        : shockedBufferMan >= 0
          ? "육아휴직·소득 35% 감소 시 수지 균형권 (예비 비상금 6개월치 권장)"
          : "육아기 외벌이 전환 시 월 " + formatEditorialMan(Math.abs(shockedBufferMan)) + " 부족 예상 (부양·고정비 사전 조율 권장)";
      setTxt("[data-enc-fam-stress]", (planLabelMap[parentPlan] || planLabelMap.self_sufficient) + " · " + stressText);

      const afterGiftNet = baseNetMan + giftMan;
      const capStatus = afterGiftNet > 51100
        ? "디딤돌 자산상한(5.11억) 초과 구간(대출 실행 시점 조율)"
        : afterGiftNet > 34500
          ? "버팀목 상한(3.45억) 초과 · 디딤돌(5.11억) 적격"
          : "버팀목(3.45억)·디딤돌(5.11억) 자산상한 모두 충족";
      if (giftMan <= 0) {
        setTxt("[data-enc-fam-gift]", "1인 최대 1.5억(혼인 1억+기본 5천만) 비과세 가능 · 현재 " + capStatus);
      } else if (giftMan <= 15000) {
        setTxt("[data-enc-fam-gift]", "지원 " + formatEditorialMan(giftMan) + " 전액 비과세(증여세 0원) · " + capStatus);
      } else {
        const tx = giftMan - 15000;
        const estTax = Math.round((tx <= 10000 ? tx * 0.1 : tx * 0.2 - 1000) * 0.97);
        setTxt("[data-enc-fam-gift]", "지원 " + formatEditorialMan(giftMan) + " 중 예상 증여세 약 " + formatEditorialMan(estTax) + " · " + capStatus);
      }

      // 6. Progressive Allocation on Actual Capital & 2026 DSR
      const allocBase = effectiveCapitalMan > 0 ? effectiveCapitalMan : Math.max(2000, a3Mid);
      const allocSplit = allocateSingleProgressive(allocBase);
      setTxt(
        "[data-ed-enc-alloc-basis]",
        effectiveCapitalMan > 0
          ? "내 가용 순자산 " + prefixApprox + formatEditorialMan(effectiveCapitalMan) + (giftMan > 0 ? " (지원 예정 포함)" : "") + " · 실전 누진 배분"
          : "3년 예상 축적 종잣돈 " + formatEditorialMan(allocBase) + " · 실전 누진 배분"
      );
      setTxt("[data-ed-enc-alloc-80]", formatEditorialMan(allocSplit.housing));
      setTxt("[data-ed-enc-alloc-10a]", formatEditorialMan(allocSplit.wedding));
      setTxt("[data-ed-enc-alloc-10b]", formatEditorialMan(allocSplit.reserve));
      setTxt("[data-ed-enc-alloc-h-pct]", "(" + allocSplit.hPct + "%)");
      setTxt("[data-ed-enc-alloc-w-pct]", "(" + allocSplit.wPct + "%)");
      setTxt("[data-ed-enc-alloc-r-pct]", "(" + allocSplit.rPct + "%)");

      setTxt("[data-enc-dsr-periodic]", "최대 약 " + formatShortEokMan(Math.min(dsrPeriodicMan, 60000)));
      setTxt("[data-enc-dsr-variable]", "최대 약 " + formatShortEokMan(Math.min(dsrVariableMan, 60000)));
      const polNote = one("[data-enc-policy-note]");
      if (polNote) {
        if (grossMidMan <= 5000) {
          polNote.textContent = "✓ 내 세전 소득이 5,000만 원 이하 구간이므로 2026.10 시행 [1인 소득 특례] 요건을 충족해요! 배우자 소득이 높아도 신혼 버팀목(보증금 4억↓)·디딤돌(매매 6억↓)·보금자리론 대상이 열려요.";
        } else if (grossMidMan <= 7000) {
          polNote.textContent = "✓ 내 세전 소득이 디딤돌(6,000만↓)·보금자리론(7,000만↓) [1인 소득 특례] 기준선에 들어와요. 상대와 합산해 최종 적격 트랙을 확인해 보세요.";
        } else {
          polNote.textContent = "내 단독 소득이 정책모기지 기준보다 높더라도, 배우자 소득이 5,000만~7,000만 원 이하라면 2026 [1인 소득 특례]가 작동해요. 2인 리포트에서 자동 판정해 드려요.";
        }
      }
      setTxt(
        "[data-ed-enc-action2]",
        "월 약 " + formatEditorialMan(savMid) + " 저축 흐름에서 예식·비상금 상한을 먼저 고정해 주거 종잣돈 비중(" + allocSplit.hPct + "%)을 지켜 보세요."
      );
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
    document.body.dataset.ready = "true";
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
    const meterLbl = one("[data-preview-meter-label]");
    if (meterLbl) meterLbl.textContent = "상위 " + pr.top_percent + "%";
    const pub = one("[data-preview-published]");
    if (pub) pub.hidden = !isPublishedMethod(pr.method);
    renderSourceBox(one("[data-preview-source]"), pr.source, pr.citation);

    renderEditorialDeepSections(preview);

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

    sessionDraft.hasExact = man !== null;
    sessionDraft.netMan = man || 0;
    sessionDraft.finMan = readNumber((one("[data-fin-input]") && one("[data-fin-input]").value.trim()) || "0") || 0;
    sessionDraft.debtMan = readNumber((one("[data-debt-input]") && one("[data-debt-input]").value.trim()) || "0") || 0;
    sessionDraft.allowanceCode = payload.allowance_to_parents || "none";

    if (!ok) {
      const first = one(".has-error", form);
      if (first) {
        first.scrollIntoView({ block: "center", behavior: "smooth" });
        const ctrl = one("input", first);
        if (ctrl) ctrl.focus({ preventScroll: true });
      }
      return;
    }

    const submitButtons = Array.from(document.querySelectorAll('button[type="submit"]'));
    for (const btn of submitButtons) btn.disabled = true;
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
        for (const btn of submitButtons) btn.disabled = false;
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
        for (const btn of submitButtons) btn.disabled = false;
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
      for (const btn of submitButtons) btn.disabled = false;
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
    if (event.target.matches("[data-statement-file]")) {
      handleStatementFiles(event.target.files);
      event.target.value = "";
      return;
    }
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

  document.addEventListener("keydown", (event) => {
    if ((event.key === "Enter" || event.key === " ") && event.target.closest("[data-approve-orb]")) {
      event.preventDefault();
      if (typeof triggerInteractivePing === "function") triggerInteractivePing();
    }
  });

  document.addEventListener("pointerdown", () => {
    primePushAlarmFromGesture();
  }, { passive: true });

  document.addEventListener("click", (event) => {
    primePushAlarmFromGesture();
    const orb = event.target.closest("[data-approve-orb]");
    if (orb) {
      if (typeof triggerInteractivePing === "function") triggerInteractivePing();
      return;
    }
    const tabBtn = event.target.closest("[data-tab-btn]");
    if (tabBtn) {
      switchPreviewTab(tabBtn.dataset.tabBtn);
      return;
    }
    const tasisBtn = event.target.closest("[data-tasis-mode]");
    if (tasisBtn) {
      activeTasisMode = tasisBtn.dataset.tasisMode || "full";
      for (const b of document.querySelectorAll("[data-tasis-mode]")) {
        b.classList.toggle("is-on", b === tasisBtn);
      }
      if (latestGrossSummary) renderTasisWageCard(latestGrossSummary);
      return;
    }
    const encRegBtn = event.target.closest("[data-enc-region]");
    if (encRegBtn) {
      activeEncRegion = encRegBtn.dataset.encRegion || "seoul_mid";
      for (const b of document.querySelectorAll("[data-enc-region]")) {
        b.classList.toggle("is-on", b === encRegBtn);
      }
      if (latestPreviewPayload) renderEditorialDeepSections(latestPreviewPayload);
      return;
    }
    const parentPlanBtn = event.target.closest("[data-parent-plan]");
    if (parentPlanBtn) {
      sessionDraft.parentPlan = parentPlanBtn.dataset.parentPlan || "self_sufficient";
      for (const b of document.querySelectorAll("[data-parent-plan]")) {
        b.classList.toggle("is-on", b === parentPlanBtn);
      }
      const out = one("[data-parent-plan-out]");
      const labels = {
        self_sufficient: "연금·노후 자립",
        partial_support: "일부 생활·의료 보조",
        full_care: "집중 부양·주거 대비",
      };
      if (out) out.textContent = labels[sessionDraft.parentPlan] || "연금·노후 자립";
      return;
    }
    const giftBtn = event.target.closest("[data-gift-man]");
    if (giftBtn) {
      for (const b of document.querySelectorAll("[data-gift-man]")) {
        b.classList.toggle("is-on", b === giftBtn);
      }
      sessionDraft.giftMan = Number(giftBtn.dataset.giftMan || 0);
      updateSingleGiftTaxPreview(sessionDraft.giftMan);
      return;
    }
    const quickBtn = event.target.closest("[data-quick-target]");
    if (quickBtn) {
      const isFin = quickBtn.dataset.quickTarget === "fin";
      const inp = one(isFin ? "[data-fin-input]" : "[data-debt-input]");
      if (inp) {
        if (quickBtn.hasAttribute("data-quick-reset")) {
          inp.value = "0";
        } else {
          const cur = readNumber(inp.value.trim() || "0") || 0;
          const add = Number(quickBtn.dataset.quickAdd || 0);
          inp.value = String(Math.max(0, cur + add));
        }
        syncNetAssetsFromQuickInputs("직접 입력");
      }
      return;
    }
    const target = event.target.closest("[data-action]");
    if (!target || target.disabled) return;
    if (target.dataset.action === "pick-statement") {
      const fileInp = one("[data-statement-file]");
      if (fileInp) fileInp.click();
      return;
    } else if (target.dataset.action === "paste-statement") {
      if (navigator.clipboard && navigator.clipboard.readText) {
        navigator.clipboard
          .readText()
          .then((txt) => {
            if (txt && txt.trim()) {
              const enc = new TextEncoder().encode(txt);
              applyStatementBytes(enc, "화면 텍스트 대조");
            }
          })
          .catch(() => {
            const manual = window.prompt("토스·뱅크샐러드·업비트 화면에서 복사한 자산/대출 텍스트를 붙여넣어 주세요:");
            if (manual && manual.trim()) {
              applyStatementBytes(new TextEncoder().encode(manual), "화면 텍스트 대조");
            }
          });
      } else {
        const manual = window.prompt("토스·뱅크샐러드·업비트 화면에서 복사한 자산/대출 텍스트를 붙여넣어 주세요:");
        if (manual && manual.trim()) {
          applyStatementBytes(new TextEncoder().encode(manual), "화면 텍스트 대조");
        }
      }
      return;
    } else if (target.dataset.action === "mint-token") {
      mintToken(target, null);
    } else if (target.dataset.action === "choose-disclosure") {
      mintToken(target, target.dataset.choice);
    } else if (target.dataset.action === "confirm-phone-approval") {
      target.disabled = true;
      const confirmTxt = one("[data-confirm-btn-text]", target);
      if (confirmTxt) confirmTxt.textContent = "확인 중…";
      else target.textContent = "확인 중…";
      const retryBox = one("[data-confirm-retry-box]");
      if (retryBox) retryBox.hidden = true;
      fireConfirmCheck();
    } else if (target.dataset.action === "reset-auth") {
      target.disabled = true;
      const resetTxt = one("[data-reset-btn-text]", target);
      if (resetTxt) resetTxt.textContent = "이동 중…";
      else target.textContent = "이동 중…";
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
          if (resetTxt) resetTxt.textContent = "알림이 안 오나요? 인증 앱 변경";
          else target.textContent = "알림이 안 오나요? 인증 앱 변경";
        })
        .catch(() => {
          target.disabled = false;
          if (resetTxt) resetTxt.textContent = "알림이 안 오나요? 인증 앱 변경";
          else target.textContent = "알림이 안 오나요? 인증 앱 변경";
        });
    }
  });

  document.addEventListener("input", (event) => {
    if (event.target.matches("[data-fin-input], [data-debt-input]")) {
      syncNetAssetsFromQuickInputs("직접 입력");
      return;
    }
    if (event.target.matches("[data-won-input]")) updateWonPreview(event.target);
    const idForm = event.target.closest('[data-form="identity"]');
    if (idForm) {
      updateIdentityReadiness(idForm);
      if (event.target.name === "birth_date") {
        const digits = event.target.value.replace(/\D/g, "");
        if (digits.length === 8 && idForm.elements.phone) {
          idForm.elements.phone.focus();
        }
      } else if (event.target.name === "phone") {
        const digits = event.target.value.replace(/\D/g, "");
        if (digits.length === 11 && idForm.elements.rrn_back) {
          idForm.elements.rrn_back.focus();
        }
      }
    }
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

  let enclaveWebOnlyLocked = false;
  let enclaveHandoffUrl = null;
  let enclaveCloseTimer = null;
  let enclaveVisBound = false;

  function isEnclaveInAppWebView() {
    const ua = navigator.userAgent || "";
    return /KAKAOTALK|NAVER\(inapp|Instagram|FBAN|FBAV|Line\/|DaumApps/i.test(ua);
  }

  function closeEnclaveInAppBrowser() {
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
          // Restricted WebView policy.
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
      // Restricted WebView policy.
    }
  }

  function scheduleEnclaveInAppClose() {
    if (enclaveCloseTimer !== null) clearTimeout(enclaveCloseTimer);
    enclaveCloseTimer = window.setTimeout(() => {
      enclaveCloseTimer = null;
      closeEnclaveInAppBrowser();
    }, 750);
    if (!enclaveVisBound) {
      enclaveVisBound = true;
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "hidden") {
          if (enclaveCloseTimer !== null) {
            clearTimeout(enclaveCloseTimer);
            enclaveCloseTimer = null;
          }
          window.setTimeout(closeEnclaveInAppBrowser, 160);
        }
      });
    }
  }

  function openEnclaveInExternalBrowser() {
    const extUrl = enclaveHandoffUrl || window.location.href;
    const ua = navigator.userAgent || "";
    const isTls = window.location.protocol === "https:";
    const hostAndRest = extUrl.replace(/^[a-z]+:\/\//i, "");
    try {
      sessionStorage.setItem("verify:webonly_handed_off", "1");
    } catch {
      // Restricted WebView storage.
    }
    if (/KAKAOTALK/i.test(ua)) {
      window.location.href = ["kakaotalk", "web/openExternal?url=" + encodeURIComponent(extUrl)].join("://");
      scheduleEnclaveInAppClose();
      return true;
    }
    if (/Android/i.test(ua)) {
      const scheme = isTls ? "https" : "http";
      window.location.href =
        ["intent", hostAndRest].join("://") +
        "#Intent;scheme=" +
        scheme +
        ";S.browser_fallback_url=" +
        encodeURIComponent(extUrl) +
        ";end";
      scheduleEnclaveInAppClose();
      return true;
    }
    if (/iPhone|iPad|iPod/i.test(ua) && isTls) {
      window.location.href = ["x-safari-https", hostAndRest].join("://");
      return true;
    }
    return false;
  }

  function enforceEnclaveWebOnlyGate() {
    if (!isEnclaveInAppWebView()) return false;
    try {
      const parsed = new URL(window.location.href);
      parsed.searchParams.delete("inapp");
      enclaveHandoffUrl = parsed.toString();
    } catch {
      enclaveHandoffUrl = window.location.href;
    }
    enclaveWebOnlyLocked = true;
    delete document.documentElement.dataset.inapp;
    let alreadyHandedOff = false;
    try {
      alreadyHandedOff = sessionStorage.getItem("verify:webonly_handed_off") === "1";
      sessionStorage.removeItem("verify:inapp");
    } catch {
      // Restricted WebView storage.
    }
    const mainEl = one("main");
    if (mainEl) {
      mainEl.replaceChildren();
      const header = document.createElement("header");
      header.className = "top";
      const brand = document.createElement("span");
      brand.className = "brand";
      brand.textContent = "fairprove";
      const pill = document.createElement("span");
      pill.className = "top-pill";
      pill.textContent = "웹 브라우저 전용";
      header.append(brand, pill);

      const wrap = document.createElement("div");
      wrap.className = "content flow-screen enclave-webonly-screen";
      const card = document.createElement("div");
      card.className = "card glass-card enclave-webonly-card";
      const chip = document.createElement("span");
      chip.className = "glass-chip enclave-webonly-chip";
      chip.textContent = "인앱 충돌 · 초기화 방지";
      const h1 = document.createElement("h1");
      h1.className = "enclave-webonly-title";
      h1.textContent = "기본 웹 브라우저에서 열어 주세요";
      const desc = document.createElement("p");
      desc.className = "enclave-webonly-desc";
      desc.textContent = "카카오톡 인증 시 화면이 덮어씌워지거나 처음부터 다시 시작되는 오류를 막기 위해 기본 웹 브라우저에서만 진행돼요.";
      card.append(chip, h1, desc);

      const dock = document.createElement("div");
      dock.className = "flow-dock enclave-webonly-actions";
      const openBtn = document.createElement("button");
      openBtn.type = "button";
      openBtn.className = "btn";
      openBtn.textContent = "웹 브라우저에서 열기";
      openBtn.addEventListener("click", () => openEnclaveInExternalBrowser());
      const closeBtn = document.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "btn btn-secondary";
      closeBtn.textContent = "이 인앱 화면 닫기";
      closeBtn.addEventListener("click", () => closeEnclaveInAppBrowser());
      dock.append(openBtn, closeBtn);

      wrap.append(card, dock);
      mainEl.append(header, wrap);
    }
    if (alreadyHandedOff) {
      window.setTimeout(closeEnclaveInAppBrowser, 80);
    }
    return true;
  }

  function syncKakaoInAppSheet() {
    delete document.documentElement.dataset.inapp;
    try {
      sessionStorage.removeItem("verify:inapp");
    } catch {
      // Restricted WebView storage.
    }
  }

  // ---- TASIS Wage Percentile & Zero-Storage Statement / Prefill Helpers ----
  const TASIS_FULL_YEAR = [
    [10319, 10], [7850, 20], [6395, 30], [5380, 40], [4608, 50],
    [3920, 60], [3360, 70], [2880, 80], [2473, 90],
  ];
  const TASIS_ALL_WORKERS = [
    [8920, 10], [6350, 20], [5005, 30], [4120, 40], [3420, 50],
    [2700, 60], [2050, 70], [1420, 80], [780, 90],
  ];
  let latestGrossSummary = null;
  let activeTasisMode = "full";
  let activeEncRegion = "seoul_mid";
  let prefillHousingRefMan = 0;
  let prefillSavings3yMan = 0;
  let prefillInst3yMan = 0;
  const sessionDraft = {
    hasExact: false,
    netMan: 0,
    finMan: 0,
    debtMan: 0,
    giftMan: 0,
    allowanceCode: "none",
    parentPlan: "self_sufficient",
  };

  function estimateTasisTopPct(grossMan, mode) {
    const curve = mode === "all" ? TASIS_ALL_WORKERS : TASIS_FULL_YEAR;
    for (const [cut, top] of curve) {
      if (grossMan >= cut) return top;
    }
    return 95;
  }

  function renderTasisWageCard(gross) {
    latestGrossSummary = gross;
    const box = one("[data-tasis-box]");
    const sumEl = one("[data-tasis-summary]");
    const nhisEl = one("[data-nhis-sync-note]");
    if (!box || !sumEl || !gross || !gross.annual_gross) return;
    const midGrossMan = bandRangeMan(gross.annual_gross, 3000).mid;
    const topPct = estimateTasisTopPct(midGrossMan, activeTasisMode);
    const basisTxt = activeTasisMode === "all"
      ? "전체 근로소득 신고자(단기 포함 2,107만 명) 중위 3,420만 원 기준"
      : "1년 만근 상시 직장인(1,423만 명) 중위 4,608만 원 기준";
    sumEl.innerHTML =
      "세전 연소득 구간(" + formatCompactBand(gross.annual_gross, "") + ")은 " +
      basisTxt + " <strong class=\"ed-blue-strong\">상위 약 " + topPct + "%권</strong>이에요.";
    box.hidden = false;

    if (nhisEl) {
      const notes = [];
      if (gross.nhis_current_annual) {
        const gapMsg =
          gross.nhis_gap === "current_higher"
            ? "전년 홈택스 대비 올해 건보료 역산 소득 상승 반영 (" + formatCompactBand(gross.nhis_current_annual, "연 ") + ")"
            : gross.nhis_gap === "current_lower"
              ? "올해 건보료 기준 소득 변동 감지 (" + formatCompactBand(gross.nhis_current_annual, "연 ") + ")"
              : "2026 건보료(3.595%) 역산 당해 연봉 구간 일치 확인 (" + formatCompactBand(gross.nhis_current_annual, "연 ") + ")";
        notes.push(gapMsg);
      }
      if (gross.institutional_savings_3y) {
        notes.push("연말정산 청약·연금·IRP 3년 납입 " + formatCompactBand(gross.institutional_savings_3y, "+"));
      }
      if (gross.national_tax_advisory === "clear") {
        notes.push("국세 대규모 체납 이상 없음 (홈택스 납세증명 보조 확인)");
      } else if (gross.national_tax_advisory === "major_arrears") {
        notes.push("국세 체납 내역 감지 · 홈택스 납세증명서에서 미납 내역을 확인해 주세요");
      }
      if (notes.length > 0) {
        nhisEl.textContent = notes.join(" · ");
        nhisEl.hidden = false;
      } else {
        nhisEl.hidden = true;
      }
    }
  }

  function syncNetAssetsFromQuickInputs(sourceLabel) {
    const finEl = one("[data-fin-input]");
    const debtEl = one("[data-debt-input]");
    const netEl = one("#q-net-assets");
    if (!finEl || !debtEl || !netEl) return;
    const fin = Math.max(0, readNumber(finEl.value.trim() || "0") || 0);
    const debt = Math.max(0, readNumber(debtEl.value.trim() || "0") || 0);
    const finPrev = one("[data-fin-preview]");
    const debtPrev = one("[data-debt-preview]");
    if (finPrev) finPrev.textContent = fin > 0 ? formatManWon(fin) : "0원";
    if (debtPrev) debtPrev.textContent = debt > 0 ? "-" + formatManWon(debt) : "0원";
    const net = prefillHousingRefMan + fin - debt;
    netEl.value = String(net);
    updateWonPreview(netEl);
    const chip = one("[data-net-mode-chip]");
    if (chip && sourceLabel) chip.textContent = sourceLabel;
  }

  function updateSingleGiftTaxPreview(giftMan) {
    const out = one("[data-gift-tax-out]");
    if (!out) return;
    if (giftMan <= 0) {
      out.textContent = "혼인 공제 1.5억까지 비과세";
      return;
    }
    if (giftMan <= 15000) {
      out.textContent = formatManCompact(giftMan) + " 원 → 전액 비과세 (세금 0원)";
      return;
    }
    const taxable = giftMan - 15000;
    const grossTax = taxable <= 10000 ? taxable * 0.1 : taxable * 0.2 - 1000;
    const finalTax = Math.round(grossTax * 0.97);
    out.textContent = "비과세 1.5억 초과 · 예상 증여세 약 " + formatManCompact(finalTax) + " 원";
  }

  async function applyStatementBytes(bytes, labelHint) {
    const fb = one("[data-statement-feedback]");
    const srcBadge = one("[data-asset-source-badge]");
    if (fb) {
      fb.hidden = false;
      fb.textContent = "격리 메모리에서 금액만 읽고 원본을 즉시 소거하는 중…";
    }
    try {
      const res = await fetch("/v1/sessions/" + sessionId() + "/statement", {
        method: "POST",
        cache: "no-store",
        body: bytes,
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (fb) {
          fb.textContent =
            data.error === "pdf_modified"
              ? "수정 이력이 있는 PDF예요. 금융사·거래소에서 발급한 원본 파일을 선택하거나 금액 버튼으로 입력해 주세요."
              : "금액을 자동 인식하지 못했어요. 캡처 속 숫자를 복사해 붙여넣거나 +1천만/+1억 버튼으로 맞춰 주세요.";
        }
        return;
      }
      const finEl = one("[data-fin-input]");
      const debtEl = one("[data-debt-input]");
      const isCredit4u = data.doc_profile === "credit4u";
      const isBankDebtCert = data.doc_profile === "bank_debt_cert";
      const totalFin = Number(data.financial_manwon || 0) + Number(data.crypto_manwon || 0);
      const curFin = readNumber((finEl && finEl.value.trim()) || "0") || 0;
      const nextFin = totalFin > 0 ? totalFin : curFin;
      if (finEl && nextFin > 0) finEl.value = String(nextFin);
      if (debtEl && (isCredit4u || isBankDebtCert || Number(data.debt_manwon || 0) > 0)) {
        debtEl.value = String(Math.max(0, Number(data.debt_manwon || 0)));
      }
      const dateSuffix = data.as_of_date ? " (" + data.as_of_date + ")" : "";
      const badgeLabel = isCredit4u
        ? "크레딧포유 전 금융권 대조" + dateSuffix
        : isBankDebtCert
          ? "금융기관 부채증명 대조" + dateSuffix
          : data.kind === "pdf_certificate" && data.pdf_integrity_ok
            ? "전자증명서 대조" + dateSuffix
            : (labelHint || "화면·내역 대조");
      if (srcBadge) srcBadge.textContent = badgeLabel;
      syncNetAssetsFromQuickInputs(badgeLabel);

      let crossNote = "원본 0바이트 즉시 소거됨";
      if (prefillSavings3yMan > 0 && nextFin > 0 && nextFin >= Math.round(prefillSavings3yMan * 0.4)) {
        crossNote = "홈택스 3년 저축 흐름 대조 일치 · 원본 즉시 소거됨";
      }
      if (fb) {
        if (isCredit4u && Number(data.debt_manwon || 0) === 0) {
          fb.textContent = "✓ 크레딧포유 전 금융권 대출 0원(무차입) 확인 완료 (" + crossNote + ")";
        } else if (isCredit4u) {
          fb.textContent =
            "✓ 크레딧포유 전 금융권 대출 " + formatEditorialMan(data.debt_manwon) + " 반영 완료 (" + crossNote + ")";
        } else if (isBankDebtCert) {
          fb.textContent =
            "✓ 금융기관 부채증명 대출 " + formatEditorialMan(data.debt_manwon) + " 반영 완료 (" + crossNote + ")";
        } else {
          const parts = [];
          if (data.financial_manwon > 0) parts.push("금융 " + formatManCompact(data.financial_manwon));
          if (data.crypto_manwon > 0) parts.push("코인 " + formatManCompact(data.crypto_manwon));
          if (data.debt_manwon > 0) parts.push("대출 " + formatManCompact(data.debt_manwon));
          fb.textContent = "✓ " + parts.join(" · ") + " 반영 완료 (" + crossNote + ")";
        }
      }
    } catch {
      if (fb) fb.textContent = "일시적 통신 오류가 있었어요. 금액 버튼으로 바로 입력하셔도 됩니다.";
    }
  }

  async function handleStatementFiles(fileList) {
    if (!fileList || fileList.length === 0) return;
    let accFin = 0;
    let accCrypto = 0;
    let accDebt = 0;
    let anyPdfOk = false;
    let latestDate = null;
    const fb = one("[data-statement-feedback]");

    for (const file of Array.from(fileList).slice(0, 3)) {
      if (file.type === "application/pdf" || /\.pdf$/i.test(file.name)) {
        const buf = new Uint8Array(await file.arrayBuffer());
        await applyStatementBytes(buf, "전자증명서 대조");
        buf.fill(0);
        continue;
      }
      if (file.type.startsWith("image/")) {
        if (typeof window.TextDetector === "function") {
          try {
            const bmp = await createImageBitmap(file);
            const detector = new window.TextDetector();
            const blocks = await detector.detect(bmp);
            if (typeof bmp.close === "function") bmp.close();
            const joined = blocks.map((b) => b.rawValue).join("\n");
            if (joined.trim().length > 0) {
              const enc = new TextEncoder().encode(joined);
              await applyStatementBytes(enc, "자산화면 대조");
              enc.fill(0);
              continue;
            }
          } catch {
            // Fall back to clipboard / quick chip hint below.
          }
        }
        if (fb) {
          fb.hidden = false;
          fb.textContent =
            "현재 브라우저에서는 이미지 직접 글자 인식이 제한돼요. 사진에서 금액 텍스트를 복사한 뒤 [복사 텍스트 붙여넣기]를 누르거나 위 +1천만/+1억 버튼을 눌러 주세요.";
        }
      }
    }
    void accFin; void accCrypto; void accDebt; void anyPdfOk; void latestDate;
  }

  async function loadQuestionsPrefill() {
    try {
      const res = await fetch("/v1/sessions/" + sessionId() + "/prefill", { cache: "no-store" });
      if (!res.ok) return;
      const pf = await res.json().catch(() => ({}));
      if (!pf || typeof pf !== "object") return;

      prefillHousingRefMan = Number(pf.housing_market_ref_manwon || 0);
      prefillSavings3yMan = Number(pf.savings_3y_floor_manwon || 0);
      prefillInst3yMan = Number(pf.institutional_savings_3y_manwon || 0);

      const estJeonseMan = Number(pf.estimated_jeonse_debt_manwon || 0);
      const estMortgageMan = Number(pf.estimated_mortgage_debt_manwon || 0);
      const recDebtMan = Number(pf.recommended_debt_manwon || 0);

      const bar = one("[data-prefill-bar]");
      const chips = [];
      if (pf.savings_3y_floor_manwon > 0) {
        chips.push("3년 실측 순저축 +" + formatManCompact(pf.savings_3y_floor_manwon));
      }
      if (pf.institutional_savings_3y_manwon > 0) {
        chips.push("청약·연금 3년 +" + formatManCompact(pf.institutional_savings_3y_manwon));
      }
      if (pf.housing_market_ref_manwon > 0) {
        chips.push("위택스 주택 약 " + formatManCompact(pf.housing_market_ref_manwon) + " 반영");
      }
      if (estMortgageMan > 0) {
        chips.push("홈택스 주담대 역산 약 " + formatManCompact(estMortgageMan));
      }
      if (estJeonseMan > 0) {
        chips.push("홈택스 전세대출 역산 약 " + formatManCompact(estJeonseMan));
      }
      if (pf.nhis_gap === "current_higher") {
        chips.push("2026 건보료 기준 올해 소득 상승 반영");
      } else if (pf.nhis_current_annual) {
        chips.push("2026 건보료 당해 연봉 대조 완료");
      }
      if (bar && chips.length > 0) {
        bar.textContent = "";
        for (const c of chips) {
          const span = document.createElement("span");
          span.className = "glass-chip";
          span.textContent = c;
          bar.append(span);
        }
        bar.hidden = false;
      }

      if (pf.detected_dependents > 0) {
        const depHint = one("[data-dep-hint]");
        if (depHint) {
          depHint.textContent = "세무 부양가족 " + pf.detected_dependents + "명 감지";
          depHint.hidden = false;
        }
      }

      const finEl = one("[data-fin-input]");
      const debtEl = one("[data-debt-input]");
      const netEl = one("#q-net-assets");
      let prefilledAny = false;
      if (finEl && finEl.value.trim() === "" && pf.recommended_financial_manwon > 0) {
        finEl.value = String(pf.recommended_financial_manwon);
        prefilledAny = true;
      }
      if (debtEl && debtEl.value.trim() === "" && recDebtMan > 0) {
        debtEl.value = String(recDebtMan);
        prefilledAny = true;
      }
      if (netEl && netEl.value.trim() === "" && (prefilledAny || prefillHousingRefMan > 0)) {
        syncNetAssetsFromQuickInputs(
          recDebtMan > 0 ? "홈택스 금융·대출 역산 프리필" : prefilledAny ? "홈택스 실측 프리필" : "위택스 시세 반영"
        );
      }

      const fb = one("[data-statement-feedback]");
      if (fb) {
        if (recDebtMan > 0 && estJeonseMan > 0) {
          fb.hidden = false;
          fb.textContent =
            "✓ 홈택스 상환공제 기준 전세대출 약 " +
            formatEditorialMan(estJeonseMan) +
            "(보증금 자산·대출 동시)을 자동 채웠어요. 일반 신용대출까지 한 번에 넣으려면 크레딧포유 전 은행 대출 PDF를 올려 주세요.";
        } else if (recDebtMan > 0 && estMortgageMan > 0) {
          fb.hidden = false;
          fb.textContent =
            "✓ 홈택스 이자공제 기준 주담대 원금 약 " +
            formatEditorialMan(estMortgageMan) +
            "을 자동 채웠어요. 신용대출 등 전체 은행 대출은 크레딧포유 PDF 1장으로 한 번에 반영돼요.";
        } else if (estMortgageMan > 0) {
          fb.hidden = false;
          fb.textContent =
            "홈택스 이자공제 기준 주담대 약 " +
            formatEditorialMan(estMortgageMan) +
            "이 감지되었어요. 보유 주택 시세와 대출 원금을 함께 반영하거나 크레딧포유 PDF를 올려 주세요.";
        } else if (pf.has_housing_loan_deduction) {
          fb.hidden = false;
          fb.textContent =
            "홈택스 주거 대출 상환 공제가 확인되었어요. 남은 대출 원금을 입력하거나 크레딧포유 전 은행 대출 PDF 1장을 올리면 자동 반영돼요.";
        }
      }
    } catch {
      // Non-blocking enhancement.
    }
  }

  function init() {
    if (enforceEnclaveWebOnlyGate()) {
      return;
    }
    syncKakaoInAppSheet();
    if (page() === "identity") {
      ensureBellAudio();
      preloadApproveIcons();
      const idForm = one('[data-form="identity"]');
      if (idForm && idForm.elements.include_wetax) {
        const wetaxInput = idForm.elements.include_wetax;
        const wetaxSub = one("[data-wetax-sub]", idForm);
        const syncWetaxHint = () => {
          if (!wetaxSub) return;
          wetaxSub.textContent = wetaxInput.checked
            ? "같은 9,900원 요금에 포함 · 무주택자라면 꺼서 인증 1회(최대 3회→2회)를 줄일 수 있어요"
            : "무주택으로 선택됨 (위택스 생략 · 2회 인증) · 본인 명의 주택이 있다면 꼭 켜 주세요";
        };
        try {
          const savedWetax = sessionStorage.getItem("verify:include_wetax");
          if (savedWetax === "0") wetaxInput.checked = false;
          else wetaxInput.checked = true;
        } catch {
          wetaxInput.checked = true;
        }
        syncWetaxHint();
        wetaxInput.addEventListener("change", () => {
          syncWetaxHint();
          try {
            sessionStorage.setItem("verify:include_wetax", wetaxInput.checked ? "1" : "0");
          } catch {
            // Restricted WebView storage.
          }
        });
      }
      updateIdentityReadiness(idForm);
    } else if (page() === "approve") {
      ensureBellAudio();
      startApprovePoll();
    } else if (page() === "questions") {
      if (document.body.dataset.ready === "true") {
        loadReadyPreview();
      } else {
        loadQuestionsPrefill();
      }
    }
  }

  window.addEventListener("pageshow", (event) => {
    if (enclaveWebOnlyLocked || isEnclaveInAppWebView()) {
      if (event.persisted) {
        try {
          if (sessionStorage.getItem("verify:webonly_handed_off") === "1") {
            closeEnclaveInAppBrowser();
          }
        } catch {
          // Restricted WebView storage.
        }
      }
      return;
    }
    if (event.persisted) window.location.reload();
  });

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
