(() => {
  "use strict";

  const contentEl = document.getElementById("content");
  const connectionStatusEl = document.getElementById("connection-status");
  const connectionTextEl = document.getElementById("connection-text");
  const setupNoticeEl = document.getElementById("setup-notice");
  const extensionIdValueEl = document.getElementById("extension-id-value");
  const copyIdBtn = document.getElementById("copy-id-btn");
  const feedbackEl = document.getElementById("feedback");

  let popupState = null;
  let sendingInFlight = false;
  let othersExpanded = false;
  const sentKeys = new Set();

  function setFeedback(text, isError) {
    if (!text) {
      feedbackEl.textContent = "";
      feedbackEl.className = "feedback hidden";
      return;
    }
    feedbackEl.textContent = text;
    feedbackEl.className = isError ? "feedback error" : "feedback success";
  }

  function updateConnectionHeader(connected, extensionId) {
    if (connected) {
      connectionStatusEl.className = "conn-status connected";
      connectionTextEl.textContent = "Bağlı";
      setupNoticeEl.classList.add("hidden");
    } else {
      connectionStatusEl.className = "conn-status";
      connectionTextEl.textContent = "Bağlı değil";
      extensionIdValueEl.textContent = extensionId || chrome.runtime.id || "";
      setupNoticeEl.classList.remove("hidden");
    }
  }

  function clearElement(node) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function sendDownload(requestPayload, buttonEl, key, idleLabel) {
    if (sendingInFlight || sentKeys.has(key)) {
      return;
    }
    sendingInFlight = true;
    buttonEl.disabled = true;
    buttonEl.textContent = "Gönderiliyor...";
    setFeedback("", false);

    chrome.runtime.sendMessage(
      {
        type: "DAMLA_SEND_TO_DAMLA",
        payload: requestPayload,
      },
      (response) => {
        sendingInFlight = false;
        const runtimeErr = chrome.runtime.lastError;
        if (runtimeErr || !response) {
          buttonEl.disabled = false;
          buttonEl.textContent = idleLabel;
          setFeedback("Damla ile iletişim kurulamadı.", true);
          return;
        }

        if (response.ok) {
          sentKeys.add(key);
          buttonEl.disabled = true;
          buttonEl.textContent = "Damla'ya gönderildi";
          setFeedback(response.message || "Damla'ya gönderildi.", false);
          updateConnectionHeader(true, popupState?.extensionId);
          window.setTimeout(() => {
            sentKeys.delete(key);
            buttonEl.disabled = false;
            buttonEl.textContent = idleLabel;
          }, 3000);
          return;
        }

        if (response.duplicate) {
          buttonEl.disabled = true;
          setFeedback(response.message || "İstek zaten gönderiliyor.", false);
          window.setTimeout(() => {
            buttonEl.disabled = false;
            buttonEl.textContent = idleLabel;
          }, 1500);
          return;
        }

        buttonEl.disabled = false;
        buttonEl.textContent = idleLabel;
        if (response.notConnected) {
          updateConnectionHeader(false, popupState?.extensionId);
        }
        setFeedback(response.message || "İndirme isteği iletilemedi.", true);
      },
    );
  }

  function createPrimaryCard({ title, subtitle, onDownload, buttonKey }) {
    const card = document.createElement("div");
    card.className = "primary-card";

    const meta = document.createElement("div");
    meta.className = "video-meta";

    const titleEl = document.createElement("p");
    titleEl.className = "video-title";
    titleEl.textContent = title || "Video";
    meta.appendChild(titleEl);

    if (subtitle) {
      const subEl = document.createElement("p");
      subEl.className = "video-sub";
      subEl.textContent = subtitle;
      meta.appendChild(subEl);
    }

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "btn-primary";
    btn.textContent = sentKeys.has(buttonKey) ? "Damla'ya gönderildi" : "Damla ile İndir";
    btn.disabled = sendingInFlight || sentKeys.has(buttonKey);
    btn.addEventListener("click", () => onDownload(btn));

    card.appendChild(meta);
    card.appendChild(btn);
    return card;
  }

  function renderPopup(state) {
    popupState = state;
    updateConnectionHeader(Boolean(state?.bridgeConnected), state?.extensionId);
    clearElement(contentEl);

    if (!state || state.mode === "unsupported") {
      const p = document.createElement("p");
      p.className = "muted-line";
      p.textContent = "Bu sayfada indirilebilir video bulunmuyor.";
      contentEl.appendChild(p);
      return;
    }

    if (state.mode === "direct_platform") {
      const key = `direct:${state.pageUrl}`;
      const card = createPrimaryCard({
        title: state.title,
        subtitle: state.platformLabel || state.platformDomain || "",
        buttonKey: key,
        onDownload: (btn) =>
          sendDownload(
            {
              mode: "direct_platform",
              tabId: state.tabId,
              pageUrl: state.pageUrl,
              title: state.title,
            },
            btn,
            key,
            "Damla ile İndir",
          ),
      });
      contentEl.appendChild(card);
      return;
    }

    if (state.primary) {
      const primary = state.primary;
      const key = `stream:${primary.id}`;
      const card = createPrimaryCard({
        title: primary.title || state.title,
        subtitle: primary.resolutionLabel || "Video",
        buttonKey: key,
        onDownload: (btn) =>
          sendDownload(
            {
              mode: "detected_stream",
              tabId: state.tabId,
              streamId: primary.id,
              canonicalKey: primary.canonicalKey,
            },
            btn,
            key,
            "Damla ile İndir",
          ),
      });
      contentEl.appendChild(card);

      if (Array.isArray(state.others) && state.others.length > 0) {
        const othersWrap = document.createElement("div");
        othersWrap.className = "others-section";

        const toggleBtn = document.createElement("button");
        toggleBtn.type = "button";
        toggleBtn.className = "others-toggle";
        toggleBtn.setAttribute("aria-expanded", String(othersExpanded));
        toggleBtn.textContent = `${othersExpanded ? "▾" : "▸"} Diğer akışlar (${state.others.length})`;

        const listEl = document.createElement("ul");
        listEl.className = othersExpanded ? "others-list" : "others-list hidden";

        state.others.forEach((item, index) => {
          const row = document.createElement("li");
          row.className = "other-row";

          const info = document.createElement("div");
          info.className = "other-info";

          const itemTitle = document.createElement("span");
          itemTitle.className = "other-title";
          itemTitle.textContent = item.title || `Akış ${index + 2}`;

          const itemSub = document.createElement("span");
          itemSub.className = "other-sub";
          itemSub.textContent = item.resolutionLabel || `Seçenek ${index + 2}`;

          info.appendChild(itemTitle);
          info.appendChild(itemSub);

          const rowKey = `stream:${item.id}`;
          const rowBtn = document.createElement("button");
          rowBtn.type = "button";
          rowBtn.className = "btn-secondary";
          rowBtn.textContent = sentKeys.has(rowKey) ? "Gönderildi" : "İndir";
          rowBtn.disabled = sendingInFlight || sentKeys.has(rowKey);
          rowBtn.addEventListener("click", () =>
            sendDownload(
              {
                mode: "detected_stream",
                tabId: state.tabId,
                streamId: item.id,
                canonicalKey: item.canonicalKey,
              },
              rowBtn,
              rowKey,
              "İndir",
            ),
          );

          row.appendChild(info);
          row.appendChild(rowBtn);
          listEl.appendChild(row);
        });

        toggleBtn.addEventListener("click", () => {
          othersExpanded = !othersExpanded;
          toggleBtn.setAttribute("aria-expanded", String(othersExpanded));
          toggleBtn.textContent = `${othersExpanded ? "▾" : "▸"} Diğer akışlar (${state.others.length})`;
          listEl.classList.toggle("hidden", !othersExpanded);
        });

        othersWrap.appendChild(toggleBtn);
        othersWrap.appendChild(listEl);
        contentEl.appendChild(othersWrap);
      }
      return;
    }

    const emptyEl = document.createElement("p");
    emptyEl.className = "muted-line";
    emptyEl.textContent = state.drmDetected
      ? "Bu sayfadaki video koruma nedeniyle indirilemiyor."
      : "Bu sayfada henüz video algılanmadı. Videoyu oynatıp tekrar açın.";
    contentEl.appendChild(emptyEl);
  }

  copyIdBtn.addEventListener("click", () => {
    const idText = extensionIdValueEl.textContent || chrome.runtime.id || "";
    if (!idText) {
      return;
    }
    navigator.clipboard
      .writeText(idText)
      .then(() => {
        copyIdBtn.textContent = "Kopyalandı";
        window.setTimeout(() => {
          copyIdBtn.textContent = "Kopyala";
        }, 1800);
      })
      .catch(() => {
        setFeedback("Kimlik panoya kopyalanamadı.", true);
      });
  });

  chrome.runtime.sendMessage({ type: "DAMLA_GET_POPUP_STATE" }, (state) => {
    if (chrome.runtime.lastError) {
      renderPopup(null);
      return;
    }
    renderPopup(state);
  });
})();
