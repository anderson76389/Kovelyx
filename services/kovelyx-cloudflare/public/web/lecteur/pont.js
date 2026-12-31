// Relie la page du lecteur de l'application PC à Kovelyx Web : ses commandes partent vers le cadre qui l'affiche.
(() => {
  const frame = window.frameElement;
  if (!frame) return;
  let touch = false;
  window.webkit = { messageHandlers: { player: { postMessage: detail => {
    if (touch && detail.type === "cursorActivity") return; // au doigt, c'est le toucher qui montre les commandes
    frame.dispatchEvent(new window.parent.CustomEvent("commande", { detail }));
  } } } };
  window.ouvrirMenu = name => openPlayerModal(name);
  document.addEventListener("pointerdown", event => { touch = event.pointerType === "touch"; }, true);
  document.addEventListener("pointermove", event => { touch = event.pointerType === "touch"; }, true);
  document.addEventListener("dblclick", event => { if (touch) event.stopPropagation(); }, true); // deux touchers rapides ne mettent pas en plein écran
  // Au doigt, un toucher sur l'image montre ou cache les commandes. À la souris, il met en pause, comme sur PC.
  document.addEventListener("click", event => {
    if (!touch || suppressNextRootClick || activeModal || playbackErrorText() || isOpeningOverlayActive()) return;
    const hidden = root.classList.contains("chrome-hidden");
    if (!hidden && isControlsSurfaceEvent(event)) return;
    event.stopPropagation(); event.preventDefault();
    toggleChrome();
  }, true);
})();
