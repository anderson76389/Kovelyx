// Lit un fichier à plusieurs langues (MKV, MP4) sans relais : la page lit elle-même le fichier chez l'hébergeur,
// garde l'image et la piste audio choisie, puis les donne au lecteur du navigateur (Media Source).
// Les vidéos ne passent jamais par Kovelyx. L'hébergeur doit accepter les pages web (CORS).
const AHEAD = 40, BEHIND = 15, AHEAD_BYTES = 80 << 20; // Chrome garde environ 150 Mo d'image
const NAMES = { ac3: "Dolby Digital", eac3: "Dolby Digital Plus", dts: "DTS", truehd: "Dolby TrueHD", aac: "AAC", mp3: "MP3", opus: "Opus", flac: "FLAC", vorbis: "Vorbis" };
const LAYOUTS = { 1: "mono", 2: "stéréo", 6: "5.1", 8: "7.1" };
const DECODERS = { ac3: "ac3", eac3: "ac3", dts: "dts" };
const Source = () => globalThis.MediaSource || globalThis.ManagedMediaSource;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const plays = mime => Boolean(mime) && Source().isTypeSupported(mime);

export class PistesError extends Error { constructor(reason, message) { super(message || reason); this.reason = reason; } }
/** Pourquoi les langues du fichier ne sont pas proposées. */
export const REASONS = {
  refus: "L'hébergeur de ce fichier ne laisse pas une page web lire ses pistes. Pour une autre langue, choisissez une autre source ou ouvrez ce fichier dans VLC.",
  format: "Kovelyx n'a pas pu lire les pistes de ce fichier. Pour une autre langue, choisissez une autre source ou ouvrez ce fichier dans VLC.",
};

const loaded = {};
const load = name => loaded[name] ??= import(`./vendor/mediabunny/${name}.js`).catch(error => { delete loaded[name]; throw error; });
/** Ajoute le décodeur Dolby ou DTS, chargé seulement pour un fichier qui en a besoin. */
async function decoder(codec) {
  const name = DECODERS[codec]; if (!name) return;
  const module = await load(name);
  loaded[name + "+"] ??= Promise.resolve(name === "ac3" ? module.registerAc3Decoder() : module.registerDtsDecoder());
  await loaded[name + "+"];
}

export function trackLabel({ label, language, codec, channels }, languageName) {
  const name = language ? languageName(language) : "", own = label && label.toLowerCase() !== name.toLowerCase() ? label : "";
  return [name || own || "Langue inconnue", name && own, [NAMES[codec] || String(codec || "").toUpperCase(), LAYOUTS[channels]].filter(Boolean).join(" ")].filter(Boolean).join(" • ");
}

/** Un AAC 5.1 dont la disposition des canaux est écrite à part (configuration 0) : Chrome le refuse dans Media Source. */
export function unusualAac(codec, description) {
  if (codec !== "aac" || !description) return false;
  const bytes = ArrayBuffer.isView(description) ? new Uint8Array(description.buffer, description.byteOffset, description.byteLength) : new Uint8Array(description);
  const custom = ((bytes[0] & 7) << 1 | bytes[1] >> 7) === 15; // fréquence écrite en entier : 24 bits de plus
  return bytes.length >= (custom ? 5 : 2) && ((custom ? bytes[4] : bytes[1]) >> 3 & 15) === 0;
}

/** Une petite lecture suffit pour savoir si l'hébergeur accepte les pages web et les lectures partielles. */
async function probe(url, signal) {
  const stop = new AbortController(), cancel = () => stop.abort(), timer = setTimeout(cancel, 6000);
  signal.addEventListener("abort", cancel, { once: true });
  try { if ((await fetch(url, { headers: { Range: "bytes=0-1" }, signal: stop.signal, credentials: "omit", cache: "no-store" })).status !== 206) throw new Error(); }
  catch { throw new PistesError("refus"); }
  finally { clearTimeout(timer); signal.removeEventListener("abort", cancel); stop.abort(); }
}

/** Ouvre le fichier et rend ses pistes : { tracks: [{ label, language, codec, channels, isDefault, native }], natural, duration, close } ; natural : piste que le navigateur jouerait seul (-1 si aucune). */
export async function openFile(url) {
  if (!Source()) throw new PistesError("format");
  const life = new AbortController();
  await probe(url, life.signal);
  let input;
  try {
    const { ALL_FORMATS, Input, UrlSource } = await load("mediabunny");
    input = new Input({ formats: ALL_FORMATS, source: new UrlSource(url, { requestInit: { credentials: "omit" }, getRetryDelay: tries => tries < 4 ? tries + .5 : null }) });
    const video = await input.getPrimaryVideoTrack(), sound = await input.getAudioTracks();
    if (!video || !sound.length) throw new PistesError("format");
    const codec = await video.getCodecParameterString(), mime = codec && `video/mp4; codecs="${codec}"`;
    if (!plays(mime)) throw new PistesError("format");
    const tracks = await Promise.all(sound.map(async track => {
      const [language, label, kind, channels, sampleRate, parameter, disposition, config] = await Promise.all([track.getLanguageCode(), track.getName(), track.getCodec(), track.getNumberOfChannels(), track.getSampleRate(), track.getCodecParameterString(), track.getDisposition(), track.getDecoderConfig().catch(() => null)]);
      const direct = parameter && `audio/mp4; codecs="${parameter}"`;
      return { track, language: language === "und" ? "" : language, label: label || "", codec: kind, channels, sampleRate, isDefault: disposition.default, native: plays(direct) && !unusualAac(kind, config?.description), mime: direct };
    }));
    const duration = await input.getDurationFromMetadata() || await input.computeDuration();
    // Sans choix, Chrome joue la première piste lisible d'un MKV, et la piste activée d'un MP4.
    const heard = tracks.filter(track => track.native), mp4 = /mp4|quicktime/.test((await input.getFormat()).mimeType);
    const natural = tracks.indexOf(mp4 && heard.find(track => track.isDefault) || heard[0]);
    return { input, video, mime, tracks, natural, duration, close: () => input.dispose() };
  } catch (error) { input?.dispose(); throw error instanceof PistesError ? error : new PistesError("format", error.message); }
}

/** Format dans lequel réécrire un son que le navigateur ne lit pas. */
async function outputFormat() {
  const { canEncodeAudio } = await load("mediabunny");
  for (const [codec, mime] of [["aac", "mp4a.40.2"], ["opus", "opus"]]) {
    const type = `audio/mp4; codecs="${mime}"`;
    if (plays(type) && await canEncodeAudio(codec, { numberOfChannels: 2, sampleRate: 48000, bitrate: 192000 })) return { codec, mime: type };
  }
  throw new PistesError("son");
}
/** Prépare une piste : telle quelle si le navigateur la lit, sinon décodée puis réécrite en stéréo. */
async function prepareTrack(entry) {
  if (entry.native) return { track: entry.track, mime: entry.mime };
  await decoder(entry.codec);
  if (!entry.codec || !await entry.track.canDecode()) throw new PistesError("son");
  return { track: entry.track, ...await outputFormat() };
}

/** Remplit un tampon du lecteur, image ou son, à partir d'un moment du film. */
class Lane {
  constructor(player, buffer, plan, isVideo) { Object.assign(this, { player, buffer, plan, isVideo, run: 0, start: 0, head: 0, done: false, sent: [], queue: Promise.resolve() }); }
  alive(run) { return run === this.run && !this.player.closed; }
  covers(time) { return time >= this.start && time <= this.head + 1; }
  /** Une opération à la fois sur le tampon ; celles d'une lecture abandonnée sont sautées. */
  operate(run, action) {
    const next = this.queue.then(() => {
      if (!this.alive(run)) return;
      return new Promise((resolve, reject) => {
        const end = error => { this.buffer.removeEventListener("updateend", done); this.buffer.removeEventListener("error", failed); if (error) reject(error); else resolve(); };
        const done = () => end(), failed = () => end(new Error("Données refusées par le lecteur"));
        this.buffer.addEventListener("updateend", done); this.buffer.addEventListener("error", failed);
        try { action(this.buffer); if (!this.buffer.updating) end(); } catch (error) { end(error); }
      });
    });
    this.queue = next.catch(() => {});
    return next;
  }
  async append(run, bytes) {
    for (;;) {
      try { return await this.operate(run, buffer => buffer.appendBuffer(bytes)); }
      catch (error) {
        if (error.name !== "QuotaExceededError" || !this.alive(run)) throw error;
        await this.trim(run, 3); await pause(500); // tampon plein : attendre que la lecture avance
      }
    }
  }
  /** Oublie ce qui est déjà passé. */
  async trim(run, keep = BEHIND) {
    const until = this.player.video.currentTime - keep;
    if (until < this.start + 5 && keep === BEHIND || until <= this.start) return;
    this.start = until; await this.operate(run, buffer => buffer.remove(0, until));
  }
  full() {
    const { currentTime } = this.player.video, ahead = this.head - currentTime;
    if (!this.isVideo) return ahead > AHEAD || (ahead > 2 && this.head > this.player.lanes[0].head + 1 && !this.player.lanes[0].done); // le son suit l'image : un seul téléchargement
    while (this.sent.length && this.sent[0][0] < currentTime) this.sent.shift();
    return ahead > AHEAD || (ahead > 4 && this.sent.reduce((sum, [, size]) => sum + size, 0) > AHEAD_BYTES);
  }
  async *packets(at) {
    const { EncodedPacketSink, AudioSampleSink, EncodedVideoPacketSource, EncodedAudioPacketSource, AudioSampleSource } = await load("mediabunny"), { track, codec } = this.plan;
    if (codec) {
      const source = new AudioSampleSource({ codec, bitrate: 192000, transform: { numberOfChannels: 2, sampleRate: 48000 } });
      yield source;
      for await (const sample of new AudioSampleSink(track).samples(Math.max(0, at))) {
        try { if (sample.timestamp >= 0) yield { time: sample.timestamp, size: 0, add: () => source.add(sample) }; } finally { sample.close(); }
      }
      return;
    }
    const sink = new EncodedPacketSink(track), config = await track.getDecoderConfig();
    const source = new (this.isVideo ? EncodedVideoPacketSource : EncodedAudioPacketSource)(await track.getCodec());
    yield source;
    const first = await (this.isVideo ? sink.getKeyPacket(at, { verifyKeyPackets: true }) : sink.getPacket(at)) || await sink.getFirstKeyPacket();
    if (!first) return;
    for await (const packet of sink.packets(first)) if (packet.timestamp >= 0) yield { time: packet.timestamp, size: packet.byteLength, add: () => source.add(packet, { decoderConfig: config }) };
  }
  /** Repart d'un autre moment, ou avec une autre piste (plan). */
  restart(at, plan, emptied) {
    const run = ++this.run, changed = plan && plan.mime !== this.plan.mime;
    if (plan) this.plan = plan;
    Object.assign(this, { start: at, head: at, done: false, sent: [] });
    this.fill(run, at, changed, emptied).catch(error => { if (this.alive(run)) this.player.fail(error, this); });
  }
  async fill(run, at, changed, emptied) {
    const { Output, Mp4OutputFormat, AppendOnlyStreamTarget } = await load("mediabunny");
    await this.queue; if (!this.alive(run)) return;
    if (this.player.source.readyState === "open") this.buffer.abort();
    await this.operate(run, buffer => buffer.remove(0, Infinity));
    if (!this.alive(run)) return;
    if (changed) this.buffer.changeType(this.plan.mime);
    emptied?.();
    const packets = this.packets(at), output = new Output({ format: new Mp4OutputFormat({ fastStart: "fragmented", minimumFragmentDuration: .5 }), target: new AppendOnlyStreamTarget(new WritableStream({ write: bytes => this.append(run, bytes) })) });
    try {
      const source = (await packets.next()).value;
      if (this.isVideo) output.addVideoTrack(source); else output.addAudioTrack(source);
      await output.start();
      for (let first = true; ; first = false) {
        const { value, done } = await packets.next();
        if (!this.alive(run)) return;
        if (done) break;
        if (first) this.start = Math.min(at, value.time);
        await value.add();
        this.head = Math.max(this.head, value.time); if (this.isVideo) this.sent.push([value.time, value.size]);
        while (this.alive(run) && this.full()) { await this.trim(run); await pause(250); }
        if (!this.alive(run)) return;
      }
      await output.finalize(); await this.queue;
      if (this.alive(run)) { this.done = true; this.head = Infinity; this.player.finish(); }
    } finally {
      if (output.state !== "finalized") output.cancel().catch(() => {});
      packets.return().catch(() => {});
    }
  }
}

/** Joue file avec la piste index à partir de at. Rend { index, select, stop } ; onError(error) si la lecture casse. */
export async function playFile(video, file, index, at, onError) {
  const plan = await prepareTrack(file.tracks[index]);
  const source = new (Source())(), player = { video, source, lanes: [], closed: false, finish, fail };
  const result = { index, stop, select };
  let wish = 0;
  function finish() { if (player.lanes.every(lane => lane.done) && source.readyState === "open") source.endOfStream(); }
  function fail(error, lane) {
    if (player.closed) return;
    // Un son annoncé lisible mais refusé : la prochaine tentative le décodera.
    const entry = file.tracks[result.index], again = lane && !lane.isVideo && entry.native;
    if (again) entry.native = false;
    stop(); onError(error, again);
  }
  const broken = () => fail(new Error(video.error?.message || "Lecture impossible"));
  const seeking = () => { for (const lane of player.lanes) if (!lane.covers(video.currentTime)) lane.restart(video.currentTime); };
  const url = URL.createObjectURL(source);
  function stop() {
    if (player.closed) return;
    player.closed = true; video.removeEventListener("seeking", seeking); video.removeEventListener("error", broken); URL.revokeObjectURL(url);
  }
  if (!globalThis.MediaSource) video.disableRemotePlayback = true; // demandé par Safari sur iPhone
  const opened = new Promise(resolve => source.addEventListener("sourceopen", resolve, { once: true }));
  video.addEventListener("error", broken); video.src = url;
  await opened;
  if (player.closed) return result;
  try {
    source.duration = file.duration;
    player.lanes = [new Lane(player, source.addSourceBuffer(file.mime), { track: file.video }, true), new Lane(player, source.addSourceBuffer(plan.mime), plan, false)];
  } catch (error) { stop(); throw error; }
  video.addEventListener("seeking", seeking);
  for (const lane of player.lanes) lane.restart(at);
  return result;
  async function select(value) {
    const mine = ++wish, next = await prepareTrack(file.tracks[value]);
    if (mine !== wish || player.closed) return;
    result.index = value; player.lanes[1].restart(video.currentTime, next, () => { video.currentTime = video.currentTime; }); // vide aussi le son déjà décodé dans l'ancienne langue
  }
}
