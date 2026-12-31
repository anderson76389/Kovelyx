// Moteurs de lecture de Kovelyx Web.
export const ENGINES = {
  auto: ["Automatique", "Utilise le lecteur du navigateur, et Shaka Player pour les flux HLS et DASH."],
  navigateur: ["Lecteur du navigateur", "Le lecteur de base, intégré à votre navigateur."],
  shaka: ["Shaka Player", "Le lecteur web de Google, qui fait aussi ExoPlayer pour Android. ExoPlayer lui-même n'existe pas pour navigateur."],
};
export const adaptive = url => { try { return /\.(m3u8|mpd)$/i.test(new URL(url).pathname); } catch { return false; } };
export const chooseEngine = (preference, url) => preference === "navigateur" || preference === "shaka" ? preference : adaptive(url) ? "shaka" : "navigateur";

let library = null;
function loadShaka() {
  library ??= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "./vendor/shaka/shaka-player.js";
    script.onload = () => { globalThis.shaka.polyfill.installAll(); resolve(globalThis.shaka); };
    script.onerror = () => { library = null; script.remove(); reject(new Error("Shaka Player indisponible")); };
    document.head.append(script);
  });
  return library;
}

/** Lance la lecture et rend { engine, stop, player }. Shaka cède la place au lecteur de base s'il échoue. */
export async function start(video, url, preference, languages, onError) {
  let engine = chooseEngine(preference, url), player = null, stopped = false;
  const stop = async () => { stopped = true; video.removeEventListener("error", onError); const old = player; player = null; await old?.destroy().catch(() => {}); };
  if (engine === "shaka") {
    try {
      const shaka = await loadShaka();
      if (!shaka.Player.isBrowserSupported()) throw new Error("Navigateur non pris en charge");
      if (stopped || !video.isConnected) return { engine, stop };
      player = new shaka.Player();
      await player.attach(video);
      if (languages.length) player.configure({ preferredAudio: languages.map(language => ({ language })) });
      player.addEventListener("error", event => { if (event.detail?.severity === 2) onError(); });
      // Type annoncé d'avance : sinon Shaka interroge le débrideur, qui refuse souvent les pages web.
      const extension = /\.([a-z0-9]+)$/i.exec(new URL(url).pathname)?.[1].toLowerCase();
      const type = { m3u8: "application/x-mpegurl", mpd: "application/dash+xml", webm: "video/webm" }[extension] || "video/mp4";
      await player.load(url, null, type);
      return { engine, stop, player };
    } catch {
      const old = player; player = null;
      await old?.destroy().catch(() => {});
      if (stopped || !video.isConnected) return { engine, stop };
      engine = "navigateur";
    }
  }
  video.addEventListener("error", onError);
  video.src = url;
  return { engine, stop, fallback: preference === "shaka" };
}

/** Piste à demander à pistes.js dès l'ouverture, ou -1 si le navigateur fait déjà ce qu'il faut. */
export function firstTrack({ tracks, natural }, rankOf, count) {
  const best = tracks.map((track, index) => ({ index, at: rankOf(track.language), own: !track.native, chosen: index !== natural })).filter(entry => tracks[entry.index].codec !== "truehd")
    .sort((a, b) => a.at - b.at || a.chosen - b.chosen || a.own - b.own)[0];
  if (!best) return -1;
  // Langue voulue absente du fichier : la piste habituelle, ou une piste décodée si le navigateur resterait muet.
  if (best.at >= count) return natural >= 0 ? -1 : Math.max(0, tracks.findIndex(track => track.isDefault && track.codec !== "truehd"));
  return best.index === natural ? -1 : best.index;
}

/** Pistes contenues dans la vidéo, quand le navigateur ou Shaka les montre. */
export function embeddedTracks(video, player, own) {
  const name = track => ({ label: track.label || "", language: track.language || "" });
  if (player) {
    // Un fichier simple passe aussi par ici : Shaka relaie alors les pistes du navigateur.
    return {
      audio: player.getAudioTracks().map(track => ({ ...name(track), active: track.active, select: () => player.selectAudioTrack(track) })),
      text: player.getTextTracks().map(track => ({ ...name(track), forced: track.forced, active: track.active, select: on => player.selectTextTrack(on ? track : null) })),
    };
  }
  const audio = [...video.audioTracks || []], text = [...video.textTracks].filter(track => track !== own && ["subtitles", "captions"].includes(track.kind));
  return {
    audio: audio.map(track => ({ ...name(track), active: track.enabled, select: () => audio.forEach(other => { other.enabled = other === track; }) })),
    text: text.map(track => ({ ...name(track), active: track.mode === "showing", select: on => { track.mode = on ? "showing" : "disabled"; } })),
  };
}

/** Adresse qui ouvre VLC, selon l'appareil. Sur ordinateur : un petit fichier de liste. */
export function externalLink(title, url, agent = navigator.userAgent) {
  if (/android/i.test(agent)) {
    const { protocol } = new URL(url);
    return { href: `intent:${url.slice(protocol.length)}#Intent;scheme=${protocol.slice(0, -1)};action=android.intent.action.VIEW;type=video/*;S.title=${encodeURIComponent(title)};end` };
  }
  if (/iphone|ipad/i.test(agent)) return { href: `vlc-x-callback://x-callback-url/stream?url=${encodeURIComponent(url)}` };
  const clean = text => text.replace(/[\r\n]/g, " ");
  return { file: `#EXTM3U\n#EXTINF:-1,${clean(title)}\n${clean(url)}\n` };
}
