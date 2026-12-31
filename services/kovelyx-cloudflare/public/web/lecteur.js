// Lecteur de Kovelyx Web : la page du lecteur PC (dossier lecteur/) posée sur la vidéo du navigateur.
import { allEpisodes } from "./core.js";
import { StreamSearch, sizeLabel } from "./liens.js";
import { creditsStart, findPassages, passageAt } from "./passages.js";
import { subtitleMenu } from "./menu-soustitres.js";
import { REASONS, openFile, playFile, trackLabel } from "./pistes.js";
import { ENGINES, adaptive, embeddedTracks, externalLink, firstTrack, start } from "./player.js";
import { FITS, SPEEDS, palette, prefs, setPref } from "./prefs.js";
import { findProgress, follow, isDone, isWatched } from "./progress.js";
import { languageName, rank, wanted } from "./subtitles.js";

// Textes de l'application (values-fr/strings.xml).
const LABELS = {
  subtitlesLabel: "Sous-titres", audioLabel: "Audio", sourcesLabel: "Sources", episodesLabel: "Épisodes", externalPlayerLabel: "Moteur de lecture et options du navigateur",
  playLabel: "Lire", pauseLabel: "Pause", closeLabel: "Fermer le lecteur", mutedLabel: "Muet", volumeLevelLabelFormat: "Volume %s", lockLabel: "Verrouiller les commandes du lecteur", unlockLabel: "Déverrouiller les commandes du lecteur",
  playbackErrorTitle: "Erreur de lecture", playbackErrorActionLabel: "Retour", sourcesPanelTitle: "Sources", episodesPanelTitle: "Épisodes", streamsPanelTitle: "Flux", allFilterLabel: "Tous",
  reloadLabel: "Recharger", backLabel: "Retour", panelCloseLabel: "Fermer", cancelLabel: "Annuler", playingLabel: "Lecture en cours", noStreamsLabel: "Aucun flux trouvé", noEpisodesLabel: "Aucun épisode disponible",
  speedPanelTitle: "Vitesse de lecture", audioTracksPanelTitle: "Pistes audio", noAudioTracksLabel: "Ce navigateur ne montre pas les pistes audio de ce fichier",
  subtitlesPanelTitle: "Sous-titres", subtitleLanguagesLabel: "Langues", subtitleBuiltInTabLabel: "Intégré", subtitleAddonsTabLabel: "Addons", subtitleStyleTabLabel: "Style",
  customSubtitleStyleLabel: "Utiliser une apparence personnalisée", forcedLabel: "Forcé", noneLabel: "Aucun", fetchSubtitlesLabel: "Appuyez pour chercher des sous-titres",
  subtitleDelayLabel: "Délai des sous-titres", resetLabel: "Réinitialiser", autoSyncLabel: "Synchro auto", reloadSmallLabel: "Recharger", captureLineLabel: "Capturer",
  selectAddonSubtitleFirstLabel: "Sélectionnez d’abord un sous-titre d’addon", loadingSubtitleLinesLabel: "Chargement des lignes de sous-titres…", fontSizeLabel: "Taille de police", outlineLabel: "Contour",
  boldLabel: "Gras", bottomOffsetLabel: "Décalage inférieur", colorLabel: "Couleur", textOpacityLabel: "Opacité du texte", outlineColorLabel: "Couleur du contour",
  noSubtitleLinesFoundLabel: "Aucune ligne de sous-titres trouvée", resetDefaultsLabel: "Rétablir les valeurs par défaut", onLabel: "Activé", offLabel: "Désactivé",
  pauseOverlayWatchingLabel: "Vous regardez", nextEpisodeHeaderLabel: "Épisode suivant", nextEpisodeActionLabel: "Lire",
};
const alpha = (hex, value) => `rgba(${[1, 3, 5].map(at => parseInt(hex.slice(at, at + 2), 16)).join(",")},${value})`;
export function themeState(theme) {
  const { accent, strong, onAccent, focus, elevated, card, gradient } = palette(theme);
  return { themeAccentColor: accent, themeAccentGradientColors: gradient, themeAccentStrongColor: strong, themeOnAccentColor: onAccent, themeFocusColor: focus,
    themeSelectedSurfaceColor: alpha(accent, .24), themeSelectedSurfaceHoverColor: alpha(accent, .34), themeSelectedRingColor: alpha(accent, .35),
    themeTimelineFillColor: accent, themeTimelineTrackColor: "rgba(255,255,255,.3)", themeBufferingColor: accent, themeBufferingTrackColor: alpha(accent, .28), themeControlForegroundColor: "#fff",
    themeSurfaceElevatedColor: elevated, themeSurfaceCardColor: card, themeSurfacePopoverColor: card, themeTextPrimaryColor: "#F5F7F8", themeTextSecondaryColor: "#B8BEC5", themeTextMutedColor: "#969CA3",
    themeBorderDefaultColor: "#252A2A", themeBorderSubtleColor: "rgba(37,42,42,.55)", themeDangerColor: "#E36A8A" };
}
const code = episode => `S${Number(episode.season)} E${Number(episode.number)}`;
const same = (a, b) => Number(a?.season) === Number(b?.season) && Number(a?.number) === Number(b?.number);
const clock = value => [Math.floor(value / 3600), Math.floor(value / 60) % 60, Math.floor(value) % 60].filter((part, i) => i || part).map((part, i) => i ? String(part).padStart(2, "0") : part).join(":");
const day = date => date ? new Date(date).toLocaleDateString("fr-FR", { day: "numeric", month: "long", year: "numeric" }) : "";
const firstLine = text => String(text || "").split("\n")[0];

/** Liste des sources telle que la page du lecteur l'attend. */
export function sourceItems(search, playing) {
  return search.visible.map(entry => ({ index: entry.index, filterId: entry.addonId || entry.addon, label: entry.stream.name || entry.addon,
    subtitle: [entry.fit.level > 1 && entry.fit.label, entry.stream.title || entry.stream.description].filter(Boolean).join("\n"), addonName: entry.addon, addonLogo: entry.logo || "", showAddonLogo: prefs.addonLogos,
    isCurrent: entry.stream === playing, isEnabled: true, badges: [], formattedSize: prefs.sizeBadges ? sizeLabel(entry.stream) : "", badgePlacement: "BOTTOM" }));
}
const filters = search => search.groups.length > 1 ? [{ id: "", label: "Tous" }, ...search.groups] : [];

/**
 * Ouvre le lecteur dans host. first décrit la vidéo : { media, search, file, title, at, engine }.
 * prepare(stream, episode) rend { url, name } ; leave() ferme le lecteur ; link(item, episode) donne l'adresse d'un épisode.
 */
export function openPlayer(host, first, { h, session, account, prepare, leave, link, debrid }) {
  const video = h("video", { autoplay: true, playsinline: true });
  const layer = h("div", { class: "soustitres", "aria-hidden": "true" });
  const frame = h("iframe", { class: "commandes", title: "Commandes du lecteur", allow: "fullscreen; picture-in-picture; autoplay" });
  const notice = h("div", { class: "avis", role: "status" });
  const stage = h("section", { class: "scene", "aria-label": "Lecteur" }, video, layer, frame, notice);

  let media = null, search = null, unwatch = null, file = null, title = "", used = "navigateur";
  let own = null, opened = null; // own : lecture par pistes.js ; opened : fichier dont la page connaît les pistes
  let engine = null, stopEngine = null, stopFollow = null, attempt = 0, closed = false, started = false;
  let passages = [], passage = null, passed = new Set();
  let list = [], next = null, nextBusy = false, nextShown = false, chosen = null; // chosen : épisode ouvert dans le panneau des flux
  let ready = false, queued = false, once = {};
  const state = { ...LABELS, ...themeState(), showExternalPlayer: true, isPlaying: true, isLoading: true, volumeLevel: prefs.volume,
    pipLabel: document.pictureInPictureEnabled || video.webkitSupportsPresentationMode ? "Image dans l’image" : "", closeModalsToken: 0, notificationToken: 0,
    resizeModeLabel: FITS[prefs.fit], pauseOverlayEnabled: prefs.pauseOverlay, holdToSpeedEnabled: prefs.holdSpeed, holdToSpeedValue: Number(prefs.holdValue), blurUnwatchedEpisodes: prefs.blurUnwatched };

  /** Envoie l'état à la page du lecteur ; now ne vaut que pour cet envoi. */
  function push(patch = {}, now = {}) {
    Object.assign(state, patch); Object.assign(once, now);
    if (!ready || queued) return;
    queued = true;
    queueMicrotask(() => { queued = false; if (closed) return; const all = { ...state, ...once }; once = {}; frame.contentWindow.playerControls(all); });
  }
  const toast = text => push({ notificationMessage: text, notificationToken: state.notificationToken + 1 });
  const button = (label, onclick) => h("button", { class: "bouton doux", type: "button", onclick }, label);
  const warn = (text, vlc = false) => { notice.classList.remove("sous-erreur"); notice.replaceChildren(h("p", {}, text), h("div", { class: "actions" }, vlc && file && button("Ouvrir dans VLC", openVlc), button("Masquer", () => notice.replaceChildren()))); };
  const voices = () => wanted(prefs.audio1, prefs.audio2, undefined, media?.item.language);
  /** Safari et Shaka montrent parfois les pistes. Sinon, ce sont celles lues dans le fichier par la page. */
  function audioTracks() {
    const shown = own ? [] : embeddedTracks(video, engine).audio;
    if (shown.length > 1 || !opened) return shown;
    return opened.tracks.map((track, index) => ({ label: trackLabel(track, languageName), language: "", active: index === (own ? own.index : opened.natural), select: () => selectOwn(index) }));
  }
  async function selectOwn(index) {
    if (index === (own ? own.index : opened.natural)) return;
    if (!own) { void play({ media, file, search, at: video.currentTime, track: index, paused: video.paused }); return; }
    const mine = attempt;
    try { await own.select(index); } catch { if (mine === attempt) toast("Ce navigateur ne sait pas lire cette piste"); }
    if (mine === attempt) tick(true);
  }
  function forget() { opened?.close(); opened = null; }
  /** Lit les pistes du fichier, sans jamais retarder la vidéo de plus de quelques secondes. */
  async function readTracks(target, alive) {
    if (opened?.of === file) return;
    forget(); push({ noAudioTracksLabel: "Lecture des pistes audio du fichier…" });
    const of = file, explain = text => { if (alive()) push({ noAudioTracksLabel: text }); };
    if (adaptive(of.url)) { explain(LABELS.noAudioTracksLabel); return; }
    const work = openFile(of.url).then(result => { if (!alive() || file !== of) { result.close(); return; } opened = Object.assign(result, { of }); tick(true); }, error => explain(REASONS[error.reason] || REASONS.format));
    if (!target.engine) await Promise.race([work, new Promise(resolve => setTimeout(resolve, 4000))]);
  }
  function tick(tracks = false) {
    if (!ready || closed) return;
    frame.contentWindow.playerUpdate({ duration: Number.isFinite(video.duration) ? video.duration : 0, position: video.currentTime, paused: video.paused, volumeLevel: video.muted ? 0 : video.volume,
      loading: !state.playbackErrorMessage && (!started || video.seeking || (!video.paused && video.readyState < 3)),
      ...(tracks ? { audioTracks: audioTracks().map((track, index) => ({ id: index, index, label: track.label || languageName(track.language), language: track.language, selected: track.active })), subtitleTracks: subtitles.tracks() } : {}) });
  }
  const subtitles = subtitleMenu({ video, layer, session, warn, engine: () => engine, push: patch => { push(patch); tick(true); } });

  /* ---------- Vidéo ---------- */
  function fail(text) { started = true; push({ playbackErrorMessage: text, showOpeningOverlay: false }); tick(); }
  function describe() {
    const { item, episode, stream } = media || {}, known = episode && list.find(entry => same(entry, episode));
    const name = known?.name || episode?.name || "";
    push({ title: item?.name || title, episodeText: episode ? [code(episode), name].filter(Boolean).join(" • ") : "",
      streamTitle: firstLine(file?.name || stream?.behaviorHints?.filename || stream?.title || stream?.name), providerName: media?.addon || (media ? "" : "AllDebrid"),
      pauseOverlayLogo: item?.logo || "", pauseOverlayEpisodeInfo: episode ? code(episode) : item?.year || "", pauseOverlayEpisodeTitle: name, pauseOverlayDescription: known?.overview || item?.overview || "",
      openingArtwork: item?.backdrop || "", openingLogo: item?.logo || "", openingTitle: item?.name || title, showSources: Boolean(search), showEpisodes: Boolean(episode) });
  }
  async function play(target) {
    const mine = ++attempt, alive = () => mine === attempt && !closed;
    stopFollow?.(); stopFollow = null; passages = []; passed = new Set(); showPassage(null);
    const old = stopEngine; stopEngine = null; engine = null; own = null; started = false; nextBusy = false; nextShown = false;
    subtitles.close(); notice.replaceChildren(); video.pause();
    ({ media = null, file = null } = target); if (target.title) title = target.title;
    if (opened && opened.of !== file) forget();
    if (target.search) bind(target.search);
    describe();
    push({ playbackErrorMessage: "", showOpeningOverlay: prefs.loadingOverlay, openingMessage: "Préparation du flux…", nextEpisodeVisible: false, nextEpisodeStatus: "", playbackSpeedLabel: `${Number(prefs.speed)}x`,
      episodeStreamsVisible: false, closeModalsToken: state.closeModalsToken + 1 });
    showSources(); showNext(); tick(true);
    await old?.();
    video.removeAttribute("src"); video.load();
    try { file ||= await prepare(media.stream, media.episode); } catch (error) { if (alive()) fail(error.message); return; }
    if (!alive()) return;
    describe(); push({ openingMessage: "Mise en mémoire tampon…" });
    if (!file.url.startsWith("https://")) { fail("Ce lien n'est pas sécurisé (http) : le navigateur le bloque. Ouvrez-le dans VLC."); offerVlc(); return; }

    await readTracks(target, alive);
    if (!alive()) return;
    const saved = media && findProgress(session.state.rows, media.item, media.episode);
    const resume = target.at ?? (saved && !isDone(saved) && saved.lastPositionMs >= 10000 ? saved.lastPositionMs / 1000 : 0);
    if (media) {
      const stops = [follow(video, account, session, media.item, media.episode), session.trakt.follow(video, media.item, media.episode)];
      stopFollow = () => { for (const end of stops) end(); };
      if (prefs.skipIntro) void findPassages(media.item, media.episode).then(found => { if (alive()) passages = found; });
    }
    video.addEventListener("loadedmetadata", () => {
      if (!alive()) return;
      video.defaultPlaybackRate = video.playbackRate = Number(prefs.speed);
      if (target.paused) video.pause();
      if (resume && resume < video.duration - 5) { video.currentTime = resume; if (target.at === undefined) toast(`Reprise à ${clock(resume)}`); }
      // Safari montre les pistes audio des fichiers : la langue préférée est choisie d'emblée.
      const languages = voices(), best = !engine && !own && embeddedTracks(video).audio.map(track => ({ track, at: rank(track.language, languages) })).sort((a, b) => a.at - b.at)[0];
      if (best && best.at < languages.length && !best.track.active) best.track.select();
      subtitles.choose(); tick(true);
    }, { once: true });
    subtitles.open(media);
    const languages = voices();
    // Safari change de piste lui-même. Un moteur choisi à la main est respecté.
    const track = target.track ?? (opened && !target.engine && !("audioTracks" in video) ? firstTrack(opened, language => rank(language, languages), languages.length) : -1);
    if (track >= 0 && opened) {
      const again = (error, retry) => { if (alive()) void play({ media, file, search, at: video.currentTime || resume, ...(retry ? { track: own?.index ?? track } : { engine: "navigateur", lost: true }) }); };
      try {
        const playing = await playFile(video, opened, track, resume, again);
        if (!alive()) { playing.stop(); return; }
        own = playing; stopEngine = async () => playing.stop(); used = stage.dataset.moteur = "pistes";
        subtitles.refresh(); subtitles.choose(); tick(true);
      } catch (error) { again(error); }
      return;
    }
    const result = await start(video, file.url, target.engine || prefs.engine, languages, () => {
      if (!alive()) return;
      // Format que ce navigateur n'ouvre pas (MKV dans Firefox ou Safari) : la page le lit elle-même.
      const best = opened ? firstTrack(opened, language => rank(language, languages), languages.length) : -1;
      if (opened && !target.lost) { void play({ media, file, search, at: video.currentTime || target.at, track: best >= 0 ? best : Math.max(0, opened.natural) }); return; }
      fail("Ce navigateur ne peut pas lire ce fichier. Essayez un autre lien, ou ouvrez-le dans VLC."); offerVlc();
    });
    if (!alive()) { void result.stop(); return; }
    stopEngine = result.stop; engine = result.player || null; used = result.engine; stage.dataset.moteur = used;
    subtitles.refresh(); subtitles.choose(); tick(true);
    if (target.lost) toast("Le changement de langue n’a pas marché avec ce fichier");
    if (result.fallback) warn("Shaka Player n'a pas pu ouvrir ce fichier. Le lecteur du navigateur a pris le relais.");
  }
  const offerVlc = () => { notice.classList.add("sous-erreur"); notice.replaceChildren(h("div", { class: "actions" }, button("Ouvrir dans VLC", openVlc))); };
  function openVlc() {
    const target = externalLink(state.title || "Kovelyx", file.url);
    if (target.href) { location.href = target.href; return; }
    const url = URL.createObjectURL(new Blob([target.file], { type: "audio/x-mpegurl" }));
    h("a", { href: url, download: "kovelyx.m3u" }).click(); setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  /* ---------- Sources ---------- */
  function showSources() { if (search) push({ sourceIsLoading: search.loading, sourceFilters: filters(search), sourceItems: sourceItems(search, media?.stream) }); }
  function bind(value) { unwatch?.(); search = value; unwatch = search.watch(showSources); }
  const mediaOf = (entry, episode) => ({ item: media.item, episode, stream: entry.stream, addon: entry.addon, addonId: entry.addonId });

  /* ---------- Épisodes ---------- */
  const watched = episode => isWatched(session.state.rows, media.item, episode);
  function showEpisodes() {
    const seasons = new Map(media.item.seasons.map(season => [season.number, season.name]));
    push({ episodeSeasons: [...new Set(list.map(e => e.season))].map(season => ({ season, label: seasons.get(season) || `Saison ${season}`, isSelected: season === Number(media.episode.season) })),
      episodeItems: list.map((e, index) => ({ index, season: e.season, code: code(e), title: e.name, released: day(e.date), overview: e.overview, thumbnail: e.still || "", isWatched: watched(e), isCurrent: same(e, media.episode) })) });
  }
  function showNext() {
    const at = media?.episode ? list.findIndex(e => same(e, media.episode)) : -1, today = new Date().toISOString().slice(0, 10), following = at >= 0 ? list[at + 1] : null;
    next = following?.season > 0 && following.date && following.date <= today ? following : null;
    push({ nextEpisodePlayable: Boolean(next), nextEpisodeTitle: next ? `${code(next)} • ${next.name}` : "", nextEpisodeThumbnail: next?.still || "", nextEpisodeThumbnailBlurred: Boolean(next && prefs.blurUnwatched && !watched(next)) });
  }
  function openEpisode(episode, value) {
    chosen?.unwatch(); const found = value || new StreamSearch(session, media.item, episode);
    chosen = { episode, search: found };
    push({ episodeStreamsVisible: true, selectedEpisodeLabel: `${code(episode)} • ${episode.name}` });
    chosen.unwatch = found.watch(() => push({ episodeStreamsIsLoading: found.loading, episodeStreamFilters: filters(found), episodeStreamItems: sourceItems(found, media.stream) }));
  }
  function playEpisode(entry, episode, found) {
    history.replaceState(null, "", link(media.item, episode));
    void play({ media: mediaOf(entry, episode), search: found });
  }
  /** Épisode suivant : même groupe de liens dès qu'il apparaît, sinon le premier lien compatible. */
  async function goNext(countdown) {
    if (nextBusy || !next) return;
    nextBusy = true;
    const mine = attempt, episode = next, alive = () => mine === attempt && !closed && nextBusy;
    push({ nextEpisodeVisible: true, nextEpisodeStatus: "Recherche de la source…" });
    const found = new StreamSearch(session, media.item, episode);
    const entry = await found.until(() => found.sameGroup(media, debrid())) || found.usable(debrid())[0];
    if (!alive()) return;
    if (!entry) { nextBusy = false; push({ nextEpisodeStatus: "Aucun flux trouvé" }); if (!countdown) openEpisode(episode, found); return; }
    for (let left = countdown ? 3 : 0; left > 0; left--) {
      push({ nextEpisodeStatus: `Lecture via ${entry.addon} dans ${left}s…` });
      await new Promise(resolve => setTimeout(resolve, 1000));
      if (!alive()) return;
    }
    playEpisode(entry, episode, found);
  }
  function showPassage(found) {
    if (found === passage) return;
    passage = found;
    push(found ? { skipPromptVisible: true, skipPromptLabel: found.label, skipPromptStartMs: found.start * 1000, skipPromptEndMs: found.end * 1000, skipPromptDismissed: false } : { skipPromptVisible: false });
  }
  function skipPassage() { if (!passage) return; const { end } = passage; passed.add(passage); showPassage(null); seek(end); }
  /** Bouton « Passer », ou passage automatique une seule fois : revenir en arrière laisse regarder. */
  function watchPassages() {
    showPassage(started && video.duration >= 121 ? passageAt(passages, video.currentTime, video.duration) : null);
    if (passage && prefs.autoSkip && !passed.has(passage) && !video.seeking) { const { label } = passage; skipPassage(); toast(label.replace("Passer", "Passé :")); }
  }
  function watchEnd() {
    watchPassages();
    if (!next || !(video.duration > 0)) return;
    const credits = creditsStart(passages, video.duration), near = video.ended || (credits !== null && video.currentTime >= credits) || (video.duration > 60 && video.currentTime / video.duration * 100 >= Number(prefs.nextThreshold));
    if (near === nextShown) return;
    nextShown = near; if (!near) nextBusy = false; // retour en arrière : le décompte s'arrête
    push({ nextEpisodeVisible: near, nextEpisodeStatus: "" });
    if (near && prefs.nextEpisode) void goNext(true);
  }

  /* ---------- Fenêtre des options propres au navigateur ---------- */
  function options() {
    const close = () => { box.remove(); frame.contentWindow.focus(); };
    const choice = (label, active, pick) => h("button", { class: "option", type: "button", "aria-pressed": String(active), onclick: () => { close(); pick(); } }, label, active && h("span", { class: "coche", "aria-hidden": "true" }));
    const input = h("input", { type: "file", hidden: true, accept: ".srt,.vtt,.ass,.ssa", onchange: () => { if (input.files[0]) void subtitles.file(input.files[0]); close(); } });
    const panel = h("div", { class: "fenetre", role: "dialog", "aria-modal": "true", "aria-label": "Moteur de lecture", tabindex: "-1" },
      h("h2", {}, "Moteur de lecture"), ["navigateur", "shaka"].map(id => choice(ENGINES[id][0], used === id, () => { if (used !== id) void play({ media, file, search, at: video.currentTime, engine: id }); })),
      h("h2", {}, "Options du navigateur"), choice("Vitesse de lecture", false, () => frame.contentWindow.ouvrirMenu("speed")),
      h("button", { class: "option", type: "button", onclick: () => input.click() }, "Ouvrir un fichier de sous-titres"), input,
      file && choice("Ouvrir dans VLC", false, openVlc),
      file && choice("Copier le lien", false, async () => { try { await navigator.clipboard.writeText(file.url); toast("Lien copié"); } catch { toast("Copie refusée par le navigateur"); } }),
      h("div", { class: "actions" }, button("Fermer", close)));
    const box = h("div", { class: "voile", onclick: event => { if (event.target === box) close(); }, onkeydown: event => { if (event.key === "Escape") close(); } }, panel);
    stage.append(box); panel.focus();
  }

  /* ---------- Commandes de la page du lecteur ---------- */
  const full = () => document.fullscreenElement || document.webkitFullscreenElement;
  const leaveFull = () => { if (full()) return (document.exitFullscreen || document.webkitExitFullscreen).call(document); return undefined; };
  const seek = seconds => { if (video.duration > 0) { video.currentTime = Math.max(0, Math.min(video.duration - 0.1, seconds)); tick(); } };
  const setPlaying = on => { if (on) video.play().catch(() => tick()); else video.pause(); };
  const volume = (level, keep) => { video.muted = false; video.volume = Math.max(0, Math.min(1, level)); if (keep) setPref("volume", video.volume); };
  const back = () => { void leaveFull(); leave(); };
  const commands = {
    controlsReady() { ready = true; push(); tick(true); frame.contentWindow.focus(); },
    back,
    toggleFullscreen(fromEscape) {
      if (full()) { void leaveFull(); return; }
      if (fromEscape) return;
      const request = stage.requestFullscreen || stage.webkitRequestFullscreen;
      if (request) Promise.resolve(request.call(stage)).catch(() => {}); else video.webkitEnterFullscreen?.(); // iPhone : seul le lecteur du système va en plein écran
    },
    pictureInPicture() {
      if (document.pictureInPictureElement) void document.exitPictureInPicture();
      else if (video.requestPictureInPicture) video.requestPictureInPicture().catch(() => toast("Image dans l’image indisponible"));
      else video.webkitSetPresentationMode?.(video.webkitPresentationMode === "picture-in-picture" ? "inline" : "picture-in-picture");
    },
    cursorActivity() { push({}, { controlsVisible: true }); },
    setPlaybackState: setPlaying, setPlaybackStateQuiet: setPlaying,
    seekBack() { seek(video.currentTime - 10); }, seekForward() { seek(video.currentTime + 10); }, keyboardSeekBack() { seek(video.currentTime - 10); }, keyboardSeekForward() { seek(video.currentTime + 10); },
    scrubFinish(ms) { seek(ms / 1000); },
    volumeChange(level) { volume(level, true); }, volumeChangeTemporary(level) { volume(level, false); },
    setPlaybackSpeed(value) { video.playbackRate = value; push({ playbackSpeedLabel: `${value}x` }); },
    resize() { const names = Object.keys(FITS); setPref("fit", names[(names.indexOf(prefs.fit) + 1) % names.length]); video.style.objectFit = prefs.fit; push({ resizeModeLabel: FITS[prefs.fit] }); },
    external: options,
    selectAudioTrack(id) { audioTracks()[id]?.select(); setTimeout(() => tick(true), 200); },
    reloadSources() { bind(new StreamSearch(session, media.item, media.episode)); },
    selectSource(index) { const entry = search.found.find(value => value.index === index); if (entry) void play({ media: mediaOf(entry, media.episode), search, at: video.currentTime > 10 ? video.currentTime : undefined }); },
    episodes() { showEpisodes(); },
    selectEpisode(index) {
      const episode = list[index]; if (!episode) return;
      openEpisode(episode);
      const { search: found } = chosen, mine = attempt;
      if (prefs.autoPlay) void found.until(() => found.sameGroup(media, debrid())).then(entry => { entry ||= found.usable(debrid())[0]; if (entry && mine === attempt && !closed && chosen?.search === found) playEpisode(entry, episode, found); });
    },
    backToEpisodes() { chosen?.unwatch(); chosen = null; push({ episodeStreamsVisible: false }); },
    reloadEpisodeStreams() { if (chosen) openEpisode(chosen.episode); },
    selectEpisodeStream(index) { const entry = chosen?.search.found.find(value => value.index === index); if (entry) { const { episode, search: found } = chosen; commands.backToEpisodes(); playEpisode(entry, episode, found); } },
    skipInterval: skipPassage,
    playNextEpisode() { void goNext(false); },
  };
  // L'état de lecture est rappelé tout de suite : la page du lecteur attend cette réponse.
  frame.addEventListener("commande", ({ detail: { type, value } }) => { if (closed) return; if (Object.hasOwn(commands, type)) commands[type](value); else subtitles.command(type, value); });

  for (const type of ["play", "pause", "playing", "waiting", "seeking", "seeked", "canplay", "durationchange", "volumechange"]) video.addEventListener(type, () => tick());
  video.addEventListener("timeupdate", () => { tick(); watchEnd(); });
  video.addEventListener("ended", () => { tick(); watchEnd(); });
  video.addEventListener("loadeddata", () => { started = true; push({ showOpeningOverlay: false }, { controlsVisible: true }); tick(true); });
  video.addEventListener("webkitbeginfullscreen", () => subtitles.native(true)); video.addEventListener("webkitendfullscreen", () => subtitles.native(false));
  // Certains navigateurs lisent l'image et ignorent en silence un son qu'ils ne connaissent pas.
  let silent = 0;
  video.addEventListener("timeupdate", () => {
    if (video.currentTime < 4 || silent === attempt || video.webkitAudioDecodedByteCount !== 0) return;
    silent = attempt; warn("Le son de ce fichier ne semble pas lisible par ce navigateur. Essayez une autre source, ou ouvrez-le dans VLC.", true);
  });
  const fullChanged = () => push({ isFullscreen: Boolean(full()) });
  document.addEventListener("fullscreenchange", fullChanged); document.addEventListener("webkitfullscreenchange", fullChanged);

  video.style.objectFit = prefs.fit; video.volume = prefs.volume;
  host(stage); document.documentElement.classList.add("en-lecture");
  frame.src = "./lecteur/controls.html";
  void play(first);
  if (first.media?.episode) allEpisodes(session, first.media.item).then(rows => { if (!closed) { list = rows; describe(); showNext(); showEpisodes(); } }).catch(() => {});

  return function stop() {
    if (closed) return;
    closed = true; attempt++; forget(); stopFollow?.(); void stopEngine?.(); subtitles.close(); unwatch?.(); chosen?.unwatch(); void leaveFull();
    video.pause(); video.removeAttribute("src"); video.load();
    document.removeEventListener("fullscreenchange", fullChanged); document.removeEventListener("webkitfullscreenchange", fullChanged);
    document.documentElement.classList.remove("en-lecture");
  };
}
