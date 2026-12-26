(() => {
  "use strict";
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));
  const COOKIE_ACK_KEY = "vc_cookie_ack_v1";

  function savingBandLabel(monthlyMan) {
    if (monthlyMan < 100) return "월 100만 원 미만";
    if (monthlyMan < 180) return "월 100만~180만 원";
    if (monthlyMan < 260) return "월 180만~260만 원";
    if (monthlyMan < 400) return "월 250만~400만 원";
    if (monthlyMan < 600) return "월 400만~600만 원";
    if (monthlyMan < 850) return "월 600만~850만 원";
    return "월 850만 원 이상";
  }

  function rateBandLabel(rate) {
    const lo = Math.max(5, Math.floor((rate - 5) / 5) * 5);
    const hi = Math.min(80, lo + 10);
    return "저축률 " + lo + "~" + hi + "% 구간";
  }

  function initHome() {
    const notice = one("[data-cookie-notice]");
    if (notice) {
      let acked = false;
      try { acked = localStorage.getItem(COOKIE_ACK_KEY) === "1"; } catch {}
      notice.hidden = acked;
    }
    const ackBtn = one('[data-action="ack-cookie"]');
    if (ackBtn) {
      ackBtn.addEventListener("click", () => {
        try { localStorage.setItem(COOKIE_ACK_KEY, "1"); } catch {}
        if (notice) notice.hidden = true;
      });
    }

    const meInput = one('[data-sim-input="me"]');
    const partnerInput = one('[data-sim-input="partner"]');
    const rateInput = one('[data-sim-input="rate"]');
    const meOut = one('[data-sim-out="me"]');
    const partnerOut = one('[data-sim-out="partner"]');
    const rateOut = one('[data-sim-out="rate"]');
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
      const combinedSaving = Math.round(((me + partner) * rate) / 100);

      if (meOut) meOut.textContent = me.toLocaleString("ko-KR") + "만 원";
      if (partnerOut) partnerOut.textContent = partner.toLocaleString("ko-KR") + "만 원";
      if (rateOut) rateOut.textContent = rate + "%";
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
          ctaLink.href = activeMode === "verified" ? "./start.html?mode=verified" : "./start.html?mode=free";
          ctaLink.textContent = activeMode === "verified"
            ? "간편인증 시작 · " + btn.textContent.split("·")[1].trim()
            : "무료 계산 시작 · 0원";
          ctaLink.classList.toggle("wp-btn-orange", activeMode === "verified");
          ctaLink.classList.toggle("wp-btn-dark", activeMode !== "verified");
        }
    
    const archCanvas = one("[data-arch-canvas]");
    const archPhaseEls = all("[data-arch-phase]");
    const archStepBtns = all(".fp-arch-step[data-arch-phase]");
    const archReplayBtn = one("[data-arch-replay]");
    const archPlayLabel = one("[data-arch-play-label]");
    const archPeekBtn = one("[data-arch-peek]");
    const archPeekToast = one("[data-arch-peek-toast]");
    let archPhase = 0;
    let archTimer = null;

    const setArchPhase = (next) => {
      archPhase = ((Number(next) || 0) + 4) % 4;
      if (archCanvas) archCanvas.dataset.phase = String(archPhase);
      for (const btn of archStepBtns) {
        const active = Number(btn.dataset.archPhase) === archPhase;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-selected", active ? "true" : "false");
      }
    };

    const stopArchAuto = () => {
      if (archTimer !== null) {
        clearInterval(archTimer);
        archTimer = null;
      }
      if (archPlayLabel) archPlayLabel.textContent = "흐름 보기";
    };

    const startArchAuto = () => {
      stopArchAuto();
      if (archPlayLabel) archPlayLabel.textContent = "정지";
      archTimer = setInterval(() => setArchPhase(archPhase + 1), 1500);
    };

    if (archReplayBtn) {
      archReplayBtn.addEventListener("click", () => {
        if (archTimer !== null) {
          stopArchAuto();
        } else {
          setArchPhase(archPhase + 1);
          startArchAuto();
        }
      });
    }

    for (const el of archPhaseEls) {
      el.addEventListener("click", () => {
        stopArchAuto();
        setArchPhase(el.dataset.archPhase);
      });
    }

    if (archPeekBtn && archPeekToast) {
      let peekHide = null;
      archPeekBtn.addEventListener("click", () => {
        stopArchAuto();
        setArchPhase(3);
        archPeekToast.hidden = false;
        if (peekHide) clearTimeout(peekHide);
        peekHide = setTimeout(() => {
          archPeekToast.hidden = true;
        }, 3200);
      });
    }

    if (archCanvas) {
      setArchPhase(0);
      if (!window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
        startArchAuto();
      }
    }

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

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", initHome);
  else initHome();
})();
