"use strict";

function qrSubscriptionIcon(sub) {
  if (sub.local) return '<div class="subscription-icon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M5 3h9l5 5v13H5zM14 3v5h5M9 13h6M9 17h6"/></svg></div>';
  return '<button type="button" data-share-qr="'+escapeHtml(sub.id)+'" title="订阅二维码" aria-label="订阅二维码" class="subscription-icon"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3v3h4M14 20h1M20 14h1M19 21h2"/></svg></button>';
}
(() => {
  const dialog = $("importDraft"), share = $("shareQr");
  let draft, shareId, busy = false, shareTicket = 0;
  function preview(value) {
    if (!value) return;
    draft = value;
    $("draftLabel").textContent = value.label;
    const sub = value.kind === "subscription";
    $("draftOverwrite").hidden = !(sub ? $("subscriptionName").value || $("subscriptionUrl").value : $("importLinks").value);
    dialog.showModal();
  }
  // 协议唤起只取走一项。对话框或编辑器打开时保留队列，防止外部网站抢焦点。
  window.psOfferImport = async () => {
    if (busy || document.querySelector("dialog[open],[aria-modal=true]:not([hidden])") || document.hidden) return;
    busy = true;
    try { preview(await api("/import/preview",{method:"POST",body:null})); }
    catch (error) { notify(error.message); }
    finally { busy=false; }
  };
  $("draftCancel").onclick = () => dialog.close();
  dialog.onclose = () => { draft=null; $("draftLabel").textContent=""; };
  $("draftApply").onclick = () => {
    const value = draft;
    dialog.close();
    if (value.kind === "subscription") {
      navigate("subscriptions");
      $("subscriptionName").value = value.name;
      $("subscriptionUrl").value = value.value;
      $("subscriptionUrl").focus();
    } else {
      navigate("subscriptions");
      if (!$("nodeImport").open) $("openNodeImport").click();
      $("importLinks").value = value.value;
      $("importLinks").focus();
    }
  };
  async function decode(file) {
    if (busy || !file) return;
    busy=true;
    try {
      const text = await window.psQr.decode(file);
      preview(await api("/import/preview",{method:"POST",body:text}));
    } catch (error) { notify(error.message); }
    finally { busy=false; }
  }
  document.querySelectorAll("[data-read-qr]").forEach(button => button.onclick = () => $("qrFile").click());
  $("qrFile").onchange = event => {
    void decode(event.target.files?.[0]);
    event.target.value="";
  };
  for (const id of ["subscriptionUrl","importLinks"]) {
    $(id).addEventListener("paste",event=>{
      const file = event.clipboardData.files?.[0];
      if (file) {event.preventDefault(); void decode(file);}
    });
  }
  $("subscriptionCards").addEventListener("click",event=>{
    const button=event.target.closest("[data-share-qr]");
    if (!button) return;
    shareId=button.dataset.shareQr;
    $("shareShow").hidden=false;
    $("shareShow").disabled=false;
    $("shareStatus").textContent="";
    share.showModal();
  });
  $("shareClose").onclick = () => share.close();
  share.onclose = () => {
    ++shareTicket;
    shareId=null;
    $("qrCanvas").hidden=true;
    $("qrCanvas").width=0;
  };
  $("shareShow").onclick = async () => {
    const ticket=++shareTicket;
    $("shareShow").disabled=true;
    try {
      const link=await api("/subscriptions/share",{method:"POST",body:shareId});
      if (!share.open || ticket!==shareTicket) return;
      const canvas=$("qrCanvas");
      await window.psQr.draw(canvas,link);
      if (!share.open || ticket!==shareTicket) return;
      canvas.hidden=false;
      $("shareShow").hidden=true;
      $("shareClose").focus();
    } catch(error) {
      if (ticket===shareTicket) {
        $("shareStatus").textContent=error.message;
        $("shareShow").disabled=false;
      }
    }
  };
  // 缩到后台前主动清掉凭据，避免稍后重开窗口时二维码仍留在屏幕上。
  document.addEventListener("visibilitychange",()=>{if(document.hidden && share.open) share.close();});
})();
