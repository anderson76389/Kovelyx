#!/usr/bin/env node
/**
 * Version web dans un vrai Chromium, contre le vrai Worker + D1 LOCAUX jetables.
 * TMDB, l'extension et AllDebrid sont simulés. Demande playwright et ffmpeg.
 *   node tests/web-e2e.mjs [dossier-captures]
 */
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {createHash,randomUUID} from "node:crypto";
import {createRequire} from "node:module";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {setTimeout as sleep} from "node:timers/promises";
const {chromium}=createRequire(import.meta.url)("playwright");
const root=resolve(new URL("../",import.meta.url).pathname),shots=process.argv[2];
process.chdir(root);
const dir=mkdtempSync(join(tmpdir(),"kovelyx-web-")),config=".wrangler-web-e2e.toml",base="http://127.0.0.1:8766";
const env={...process.env,WRANGLER_SEND_METRICS:"false"},password="Kovelyx-"+randomUUID(),email="web@example.test";
let worker,browser,logs="";
async function api(path,body,token,method=body?"POST":"GET") {
  const r=await fetch(base+path,{method,headers:{origin:base,"content-type":"application/json",...(token&&{authorization:"Bearer "+token})},body:body&&JSON.stringify(body)});
  const data=await r.json();assert.ok(r.ok,`${path} ${r.status} ${JSON.stringify(data)}`);
  return {data,headers:r.headers};
}
try {
  writeFileSync(config,readFileSync("wrangler.toml","utf8").replace("REPLACE_WITH_YOUR_D1_DATABASE_ID","00000000-0000-4000-8000-000000000001"));
  const migrated=spawnSync("npx",["wrangler","d1","migrations","apply","DB","--local","--persist-to",dir,"--config",config],{env,encoding:"utf8"});
  assert.equal(migrated.status,0,migrated.stderr);
  worker=spawn("npx",["wrangler","dev","--local","--config",config,"--persist-to",dir,"--ip","127.0.0.1","--port","8766",
    "--var","BETTER_AUTH_SECRET:local-only-"+randomUUID(),"--var","KOVELYX_REGISTRATION_OPEN:true"],{env,detached:true,stdio:["ignore","pipe","pipe"]});
  for(const s of [worker.stdout,worker.stderr])s.on("data",b=>{logs=(logs+b).slice(-4000)});
  for(let i=0;;i++){try{if((await fetch(base+"/ready")).ok)break;}catch{} if(i>80)throw Error("Worker local absent : "+logs);await sleep(500);}

  // Compte, deux profils dont un protégé, collections, extension et clé TMDB de test.
  const token=(await api("/api/auth/sign-up/email",{email,password,name:"Essai"})).headers.get("set-auth-token");
  const profileId=(await api("/v1/profiles",{displayName:"Salon"},token)).data.profile.id;
  const lockedId=(await api("/v1/profiles",{displayName:"Privé"},token)).data.profile.id;
  await api("/v1/profile-pin",{profileId:lockedId,pin:"2468"},token);
  const collections=[{id:"studios",title:"Studios",folders:[
    {id:"f1",title:"Studio Démo",tileShape:"landscape",coverImageUrl:"https://image.tmdb.org/cover.png",sources:[
      {provider:"tmdb",tmdbSourceType:"COMPANY",tmdbId:3,mediaType:"movie",title:"Films"},
      {provider:"trakt",traktListId:9,title:"Trakt"}]},
    {id:"f2",title:"<img src=x onerror=alert(1)>",coverEmoji:"🎬",sources:[]}]},
    // Assez long pour demander plusieurs pages de blocs.
    {id:"cachee",title:"Masquée",folders:[{id:"x",title:"é".repeat(170000),sources:[]}]}];
  const layout={items:[{is_collection:true,collection_id:"cachee",enabled:false,order:0}]};
  for(const [kind,value] of [["collections",collections],["layout",layout]]) {
    const text=JSON.stringify(value),sha256=createHash("sha256").update(text).digest("hex"),parts=text.match(/[\s\S]{1,6000}/g);
    for(const [index,part] of parts.entries())await api("/v1/catalogue-chunk",{profileId,category:"catalogues",itemKey:`snapshot:${kind}:${sha256}:${String(index).padStart(6,"0")}`,revision:0,deleted:false,payload:{index,text:part}},token);
    await api("/v1/catalogue-manifest",{profileId,kind,sha256,parts:parts.length,utf8Bytes:Buffer.byteLength(text),revision:0},token);
  }
  await api("/v1/sync",{profileId,category:"addons",itemKey:"installed",revision:0,deleted:false,payload:{items:[{url:"https://addon.example/cfg/manifest.json",name:"Démo",enabled:true},{url:"https://panne.example/manifest.json",name:"En panne",enabled:true}]}},token);
  await api("/v1/catalogue-access",{profileId,consent:true,tmdbKey:"0123456789abcdef0123456789abcdef",traktClientId:"a".repeat(64),revision:0},token);
  await api("/v1/sync",{profileId,category:"watch_progress",itemKey:"tt0000020_s1e1",revision:0,deleted:false,payload:{contentType:"series",parentMetaId:"tt0000020",parentMetaType:"series",videoId:"tt0000020:1:1",title:"Série Démo",lastPositionMs:1290000,durationMs:1300000,lastUpdatedEpochMs:1700000000000,isCompleted:true,seasonNumber:1,episodeNumber:1}},token);
  await api("/v1/sync",{profileId,category:"library",itemKey:"movie:tt0000011",revision:0,deleted:false,payload:{id:"tt0000011",type:"movie",name:"Film gardé",savedAtEpochMs:1}},token);
  const setting=(itemKey,payload,revision=0)=>api("/v1/sync",{profileId,category:"profile_settings",itemKey,revision,deleted:false,payload},token);
  await setting("visual_custom_poster_v1",{pattern:"https://btttr.cc/poster/imdb/poster-default/{imdb_id}.jpg?lang=fr",screens:[],allScreens:true});
  await setting("visual_theme_v1",{selected_theme:{type:"string",value:"OCEAN"},amoled_enabled:{type:"boolean",value:false},autre:{type:"int",value:7}});
  await setting("visual_continue_watching_v1",{value:JSON.stringify({isVisible:true,style:"Wide"})});
  await setting("player_choices_v1",{preferred_audio_language:"fr",skip_intro_enabled:true});

  const video=join(dir,"film.webm");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-f","lavfi","-i","testsrc2=s=640x360:d=8","-f","lavfi","-i","sine=d=8","-c:v","libvpx","-b:v","600k","-c:a","libopus","-shortest",video]).status,0);

  // Assez longue pour compter comme un vrai film (plus de 121 secondes).
  const long=join(dir,"long.webm");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-f","lavfi","-i","testsrc2=s=320x180:r=5:d=150","-f","lavfi","-i","sine=d=150","-c:v","libvpx","-deadline","realtime","-cpu-used","8","-g","25","-b:v","60k","-c:a","libopus","-b:a","16k","-shortest",long]).status,0);
  const dash=join(dir,"flux.mpd");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-i",video,"-c:v","libvpx-vp9","-b:v","400k","-deadline","realtime","-cpu-used","8","-c:a","copy","-strict","-2","-f","dash","-seg_duration","2","-use_template","1","-dash_segment_type","mp4",dash]).status,0);

  // Trois langues, une note par langue : anglais 440 Hz (Opus), français 880 Hz (Dolby), espagnol 1760 Hz (DTS).
  const languages=join(dir,"langues.mkv");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-f","lavfi","-i","testsrc2=s=320x180:r=10:d=60",...[440,880,1760].flatMap(f=>["-f","lavfi","-i",`sine=f=${f}:d=60`]),"-map","0","-map","1","-map","2","-map","3","-c:v","libvpx-vp9","-deadline","realtime","-cpu-used","8","-g","20","-b:v","150k",
    "-c:a:0","libopus","-c:a:1","ac3","-ac:a:1","6","-c:a:2","dca","-strict","-2",...["eng","fre","spa"].flatMap((l,i)=>["-metadata:s:a:"+i,"language="+l]),languages]).status,0);

  browser=await chromium.launch();
  const context=await browser.newContext({viewport:{width:1280,height:800},locale:"fr-FR",deviceScaleFactor:shots?2:1});
  context.setDefaultTimeout(12000);
  const page=await context.newPage(),problems=[],outside=[],posters=[],calls=[];
  page.on("request",q=>{const url=new URL(q.url());if(url.origin===base&&!url.pathname.startsWith("/web/"))calls.push(url.pathname+url.search);});
  page.on("pageerror",e=>problems.push(String(e)));
  page.on("console",m=>{if(/Content Security|CSP/i.test(m.text()))problems.push(m.text())});
  page.on("dialog",d=>{problems.push("alerte ouverte");void d.dismiss()});
  const json=(route,body)=>route.fulfill({json:body,headers:{"access-control-allow-origin":"*","access-control-allow-headers":"*"}});
  let language="fr-FR",traktOpen=false;const trakt=[];
  const episodeRows=[1,2,3].map(n=>({episode_number:n,name:"Épisode "+n,air_date:"2020-01-0"+n,still_path:"/e.jpg",overview:"Résumé "+n}));
  const film={id:11,title:"Film Démo",release_date:"2024-05-01",poster_path:"/p.jpg",vote_average:7.5};
  await context.route(url=>url.protocol==="https:",async route=>{
    const url=new URL(route.request().url()),at=url.pathname;outside.push(url.host);
    if(route.request().method()==="OPTIONS")return json(route,{});
    if(url.host==="image.tmdb.org")return route.fulfill({contentType:"image/svg+xml",body:'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 9"><rect width="16" height="9" fill="#6b4bd8"/></svg>'});
    if(url.host==="btttr.cc") { // Le film 12 est inconnu du service : l'affiche d'origine doit revenir.
      posters.push(url.pathname+url.search);
      return at.includes("movie-12.")?route.fulfill({status:404}):route.fulfill({contentType:"image/svg+xml",body:'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 3"><rect width="2" height="3" fill="#0a7"/></svg>'});
    }
    if(url.host==="files.example"&&at.startsWith("/flux/")) {
      const name=at.slice(6);assert.match(name,/^[\w.-]+$/);
      return route.fulfill({contentType:name.endsWith(".mpd")?"application/dash+xml":"video/mp4",headers:{"access-control-allow-origin":"*"},body:readFileSync(join(dir,name))});
    }
    if(url.host==="api.themoviedb.org") {
      assert.equal(url.searchParams.get("language"),language);
      if(at==="/3/discover/movie")return json(route,{total_pages:2,results:[{...film,id:url.searchParams.get("page")==="1"?11:12}]});
      if(at==="/3/movie/11")return json(route,{...film,overview:"Un résumé.",backdrop_path:"/fond.jpg",poster_path:"/p.jpg",runtime:90,genres:[{name:"Animation"}],external_ids:{imdb_id:"tt0000011"}});
      if(at==="/3/company/3")return json(route,{id:3,name:"Studio Démo TMDB"});
      if(at==="/3/search/multi")return json(route,{results:[{...film,media_type:"movie"},{id:5,name:"Quelqu'un",media_type:"person"}]});
    }
    if(url.host==="api.themoviedb.org"&&at==="/3/find/tt0000020")return json(route,{tv_results:[{id:20}]});
    if(url.host==="api.themoviedb.org"&&at==="/3/find/tt0000011")return json(route,{movie_results:[{id:11}]});
    if(url.host==="api.themoviedb.org"&&at==="/3/tv/20")return json(route,{id:20,name:"Série Démo",first_air_date:"2020-01-01",poster_path:"/s.jpg",backdrop_path:"/fond.jpg",seasons:[{season_number:1,name:"Saison 1",episode_count:3}],external_ids:{imdb_id:"tt0000020"},
      ...(url.searchParams.get("append_to_response")==="season/1"&&{"season/1":{episodes:episodeRows}})});
    if(url.host==="api.themoviedb.org"&&at==="/3/tv/20/season/1")return json(route,{episodes:episodeRows});
    if(url.host==="api.theintrodb.org")return url.searchParams.get("tmdb_id")==="20"?json(route,{intro:[{start_ms:null,end_ms:40000}],credits:[{start_ms:140000,end_ms:null}]}):route.fulfill({status:404,json:{}});
    if(url.host==="api.trakt.tv"&&!at.startsWith("/lists/")) {
      const body=route.request().postDataJSON();trakt.push([at,body]);
      if(at==="/oauth/device/code")return json(route,{device_code:"d",user_code:"ABCD1234",verification_url:"https://trakt.tv/activate",expires_in:600,interval:1});
      if(at==="/oauth/device/token")return trakt.filter(([p])=>p===at).length<2?route.fulfill({status:400,json:{}}):json(route,{access_token:"jeton",refresh_token:"r",expires_in:86400});
      if(at!=="/oauth/revoke")assert.equal(route.request().headers().authorization,"Bearer jeton");
      return json(route,{});
    }
    if(url.host==="api.trakt.tv") {
      assert.equal(route.request().headers()["trakt-api-key"],"a".repeat(64));assert.equal(at,"/lists/9/items/movie");
      return traktOpen?json(route,[{movie:{title:"Film Trakt",year:2023,ids:{tmdb:11,imdb:"tt0000011"}}}]):route.fulfill({json:[],headers:{"access-control-allow-origin":"https://autre.example"}});
    }
    if(url.host==="sous-titres.example")return route.fulfill({headers:{"access-control-allow-origin":"*"},contentType:"text/plain",
      body:Buffer.from(at==="/fr.srt"?"1\r\n00:00:00,500 --> 00:02:00,000\r\n<i>Déjà</i> [bruit] vu\r\n":"1\n00:00:00,500 --> 00:02:00,000\nHello\n","latin1")});
    if(url.host==="addon.example") {
      if(at==="/cfg/manifest.json")return json(route,{id:"demo",name:"Démo",types:["movie","series"],resources:["stream","subtitles"],catalogs:[]});
      if(at.startsWith("/cfg/subtitles/"))return json(route,{subtitles:[{id:"1",url:"https://sous-titres.example/en.srt",lang:"eng"},{id:"2",url:"https://sous-titres.example/fr.srt",lang:"fre"}]});
      if(at.startsWith("/cfg/stream/series/tt0000020%3A1%3A"))return json(route,{streams:[
        {name:"Autre",title:"Serie.VOSTFR.webm",url:"https://files.example/film.webm"},
        {name:"Groupe",title:"Serie.VF.webm",url:"https://files.example/long.webm",behaviorHints:{bingeGroup:"g1"}}]});
      if(at==="/cfg/stream/movie/tt0000011.json")return json(route,{streams:[
        {name:"4K",title:"Film.2160p.DTS-HD.x265.mkv",url:"https://files.example/dts.mkv"},
        {name:"Débrideur",title:"Film.1080p.webm",infoHash:"a".repeat(40)},
        {name:"Adaptatif",title:"Film.720p",url:"https://files.example/flux/flux.mpd"},
        {name:"Langues",title:"Film.MULTI.720p.x264.mkv",url:"https://files.example/langues.mkv"},
        {name:"Direct",title:"Film.720p.webm",url:"https://files.example/film.webm"}]});
    }
    if(url.host==="files.example"&&/^\/(film|long)\.webm$/.test(at)) {
      const data=readFileSync(at==="/long.webm"?long:video),range=/bytes=(\d+)-/.exec(route.request().headers().range||""),from=Number(range?.[1]||0);
      return route.fulfill({status:206,contentType:"video/webm",headers:{"access-control-allow-origin":"https://autre.example","accept-ranges":"bytes","content-range":`bytes ${from}-${data.length-1}/${data.length}`},body:data.subarray(from)});
    }
    if(url.host==="files.example"&&at==="/langues.mkv") { // Cet hébergeur accepte les pages web, sans montrer Content-Range.
      const data=readFileSync(languages),range=/bytes=(\d+)-(\d*)/.exec(route.request().headers().range||""),from=Number(range?.[1]||0),to=Math.min(range?.[2]?Number(range[2]):data.length-1,data.length-1);
      return route.fulfill({status:206,contentType:"video/x-matroska",headers:{"access-control-allow-origin":"*","accept-ranges":"bytes","content-range":`bytes ${from}-${to}/${data.length}`},body:data.subarray(from,to+1)});
    }
    if(url.host==="api.alldebrid.com") {
      assert.equal(route.request().headers().authorization,"Bearer cle-de-test");
      const ok=data=>json(route,{status:"success",data});
      if(at==="/v4/user")return ok({user:{isPremium:true}});
      if(at==="/v4/magnet/upload")return ok({magnets:[{id:7,ready:true}]});
      if(at==="/v4/magnet/files")return ok({magnets:[{id:"7",files:[{n:"Film",e:[{n:"Film.1080p.webm",s:5,l:"https://alldebrid.com/f/x"}]}]}]});
      if(at==="/v4/link/unlock")return ok({link:"https://files.example/film.webm",filename:"Film.1080p.webm"});
      if(at==="/v4.1/magnet/status")return ok({magnets:[{id:7,filename:"Film",statusCode:4}]});
    }
    return route.abort();
  });
  const shot=async name=>{if(shots)await page.screenshot({path:join(shots,name+".png")})};
  const playing=async()=>{await page.waitForFunction(()=>document.querySelector("video")?.currentTime>1,null,{timeout:15000})};

  await page.goto(base+"/web/");
  await page.getByLabel("Adresse e-mail").fill(email);
  await page.getByLabel("Mot de passe").fill("mauvais-mot-de-passe");
  await page.getByRole("button",{name:"Se connecter"}).click();
  await page.getByText("Adresse ou mot de passe incorrect.").waitFor();
  await shot("1-connexion");
  await page.getByLabel("Mot de passe").fill(password);
  await page.getByRole("button",{name:"Se connecter"}).click();
  await page.getByText("Qui regarde ?").waitFor();await shot("2-profils");
  await page.getByRole("button",{name:"Privé"}).click();
  await page.getByLabel("Code PIN de Privé").fill("1111");await page.getByRole("button",{name:"Ouvrir"}).click();
  await page.getByText("Code incorrect.").waitFor();
  await page.getByLabel("Code PIN de Privé").fill("2468");await page.getByRole("button",{name:"Ouvrir"}).click();
  await page.getByText("Aucune collection").waitFor();
  await page.getByRole("button",{name:"Profil : Privé"}).click();
  calls.length=0;
  await page.getByRole("button",{name:"Salon"}).click();
  await page.getByRole("heading",{name:"Studios"}).waitFor();
  assert.equal(await page.getByText("Masquée").count(),0);
  assert.equal(await page.locator("main img[src=x]").count(),0,"Aucun HTML venant des données");
  await page.getByRole("heading",{name:"Continuer à regarder"}).waitFor();
  await page.getByRole("link",{name:/Série Démo/}).getByText("Suivant : S1 E2").waitFor();
  console.log("Première ouverture du profil :",calls.length,"requêtes");
  // Menu de gauche, comme sur TV : replié, ouvert au survol, refermé après un choix.
  const menu0=page.getByRole("navigation",{name:"Menu principal"}),wide=()=>menu0.evaluate(n=>Math.round(n.getBoundingClientRect().width));
  assert.deepEqual(await menu0.getByRole("link").allTextContents(),["Accueil","Rechercher","Bibliothèque","Mon AllDebrid","Paramètres"]);
  await page.mouse.move(700,400);await page.waitForTimeout(300);assert.equal(await wide(),72);await shot("3-collections");
  await page.mouse.move(30,400);await page.waitForTimeout(300);assert.equal(await wide(),208);await shot("3c-menu-ouvert");
  assert.equal(await menu0.locator("[aria-current]").innerText(),"Accueil");await page.mouse.move(700,400);
  await page.getByRole("link",{name:"Studio Démo"}).click();
  await page.getByRole("link",{name:/Film Démo/}).waitFor();
  await page.getByRole("button",{name:"Afficher la suite"}).click();
  await page.waitForFunction(()=>document.querySelectorAll(".grille .tuile").length===2);
  await page.waitForFunction(()=>[...document.querySelectorAll(".grille img")].map(i=>new URL(i.src).host).sort().join()==="btttr.cc,image.tmdb.org");
  assert.ok(posters.includes("/poster/tmdb/poster-default/movie-11.jpg?lang=fr"));
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--lav").trim()),"#1e88e5","Thème du profil");
  await shot("3b-affiches");
  await page.getByRole("button",{name:"Trakt"}).click();
  await page.getByText(/Trakt ne répond pas à cette page/).waitFor();traktOpen=true;
  await page.getByRole("button",{name:"Films"}).click();await page.getByRole("button",{name:"Trakt"}).click();await page.getByRole("link",{name:/Film Trakt/}).waitFor();
  await page.getByRole("button",{name:"Films"}).click();
  await page.getByRole("link",{name:/Film Démo/}).first().click();
  await page.getByRole("heading",{name:"Film Démo"}).waitFor();
  await page.getByText(/En panne :/).waitFor();
  await page.locator('.affiche img[src="https://btttr.cc/poster/imdb/poster-default/tt0000011.jpg?lang=fr"]').waitFor();
  // Bibliothèque et « vu » : écrits dans le compte, effacés de même.
  const row=async(category,key)=>(await api(`/v1/sync?profileId=${profileId}&mode=delta&since=0`,null,token)).data.items.find(r=>r.category===category&&r.itemKey===key);
  await page.getByRole("button",{name:"Retirer de la bibliothèque"}).click();await page.getByRole("button",{name:"Ajouter à la bibliothèque"}).waitFor();
  assert.equal((await row("library","movie:tt0000011")).deleted,true);
  await page.getByRole("button",{name:"Ajouter à la bibliothèque"}).click();await page.getByRole("button",{name:"Retirer de la bibliothèque"}).waitFor();
  assert.equal((await row("library","movie:tt0000011")).payload.name,"Film Démo");
  await page.getByRole("button",{name:"Marquer comme vu"}).click();await page.getByRole("button",{name:"Marquer comme non vu"}).click();await page.getByRole("button",{name:"Marquer comme vu"}).waitFor();
  assert.equal((await row("watched_items","movie:tt0000011:-1:-1")).deleted,true);
  const links=page.locator(".ligne");
  assert.equal(await links.count(),5);
  assert.match(await links.last().innerText(),/Illisible ici : vidéo HEVC/);
  await shot("4-liens");
  // Lecteur : la page de l'application PC, posée sur la vidéo.
  const player=page.frameLocator("iframe.commandes"),control=name=>player.getByRole("button",{name,exact:true}),engine=name=>page.locator(`.scene[data-moteur=${name}]`).waitFor();
  const reveal=async()=>{await page.mouse.move(400,300);await page.mouse.move(420,310);await player.locator("#playerRoot:not(.chrome-hidden)").waitFor();};
  const quit=async()=>{await reveal();await control("Fermer le lecteur").click();await page.locator(".scene").waitFor({state:"detached"});};
  await page.getByRole("button",{name:/Direct/}).click();await playing();await engine("navigateur");
  await reveal();assert.equal(await player.locator("#title").innerText(),"Film Démo");
  await page.waitForTimeout(400);await shot("5-lecture");
  assert.deepEqual(await player.locator(".action-pill .action:visible").evaluateAll(all=>all.map(b=>b.dataset.command)),["toggle","resize","external","subtitles","audio","sources"]);
  await control("Pause").click();await page.waitForFunction(()=>document.querySelector("video").paused);
  await control("Lire").click();await page.waitForFunction(()=>!document.querySelector("video").paused);
  await control("Ajuster").click();assert.equal(await page.evaluate(()=>document.querySelector("video").style.objectFit),"cover");
  await control("Plein écran").click();await page.waitForFunction(()=>document.fullscreenElement?.className==="scene");
  await reveal();await control("Quitter le plein écran").click();await page.waitForFunction(()=>!document.fullscreenElement);
  // Cet hébergeur refuse les pages web : le menu Audio dit pourquoi il n'y a pas de choix.
  await reveal();await control("Audio").click();await player.getByText(/ne laisse pas une page web lire ses pistes/).waitFor();await page.waitForTimeout(400);await shot("5d-audio-refus");await page.keyboard.press("Escape");
  await quit();
  // Fichier à trois langues : le français démarre seul, puis on change pendant la lecture.
  await page.getByRole("button",{name:/Langues/}).click();await engine("pistes");await playing();
  const note=async hertz=>{
    await page.evaluate(async()=>{const v=document.querySelector("video");if(globalThis.ecoute?.v===v)return;
      const c=new AudioContext(),a=c.createAnalyser();a.fftSize=8192;a.smoothingTimeConstant=0;c.createMediaElementSource(v).connect(a);a.connect(c.destination);await c.resume();globalThis.ecoute={v,a,c};});
    await page.waitForFunction(wanted=>{const {a,c}=ecoute,d=new Float32Array(a.frequencyBinCount);a.getFloatFrequencyData(d);const top=Math.max(...d);return top>-80&&Math.abs(d.indexOf(top)*c.sampleRate/8192-wanted)<15;},hertz,{polling:200});
  };
  await note(880);
  const menu=async()=>{await reveal();await control("Audio").click();};
  await menu();const voices=player.locator("#audioTrackList .track-row");await voices.nth(2).waitFor();await page.waitForTimeout(400);await shot("5e-langues");
  assert.deepEqual((await voices.allInnerTexts()).map(t=>t.split("\n")[0]),["Anglais • Opus mono","Français • Dolby Digital 5.1","Espagnol • DTS mono"]);
  assert.match(await player.locator("#audioTrackList .track-row.selected").innerText(),/Français/);
  const moment=()=>page.evaluate(()=>document.querySelector("video").currentTime);
  let was=await moment();await voices.nth(0).click();await note(440);assert.ok(await moment()>=was&&await moment()<was+8,"La lecture continue au même endroit");
  await menu();await player.locator("#audioTrackList .track-row.selected",{hasText:"Anglais"}).waitFor();
  await voices.nth(2).click();await note(1760);
  await page.evaluate(()=>{document.querySelector("video").currentTime=50});await page.waitForFunction(()=>document.querySelector("video").currentTime>50.5);await note(1760);
  await page.evaluate(()=>{document.querySelector("video").currentTime=5});await page.waitForFunction(()=>{const t=document.querySelector("video").currentTime;return t>5.5&&t<20});await note(1760);
  // Moteur du navigateur choisi à la main : la première piste, puis retour à une autre langue.
  await reveal();await control("Moteur de lecture et options du navigateur").click();await page.getByRole("dialog").getByRole("button",{name:"Lecteur du navigateur"}).click();await engine("navigateur");
  await page.waitForFunction(()=>document.querySelector("video").currentTime>5.5);
  await menu();await player.locator("#audioTrackList .track-row.selected",{hasText:"Anglais"}).waitFor();
  was=await moment();await voices.nth(1).click();await engine("pistes");await page.waitForFunction(at=>document.querySelector("video").currentTime>at+1,was);await note(880);{const now=await moment();assert.ok(now>=was-1,`${was} puis ${now}`);}
  await quit();
  await page.getByRole("button",{name:/Direct/}).click();await playing();await reveal();
  await control("Moteur de lecture et options du navigateur").click();await page.waitForTimeout(200);await shot("5a-options");
  await page.getByRole("dialog").getByRole("button",{name:"Shaka Player"}).click();await engine("shaka");await playing();
  await reveal();await control("Sources").click();await player.locator("#sourceList .track-row").nth(4).waitFor();await page.waitForTimeout(400);await shot("5b-sources");
  await player.locator("#sourceList .track-row",{hasText:"Adaptatif"}).click();
  await page.waitForFunction(()=>document.querySelector("video").currentTime<1||document.querySelector("video").currentTime>1.5);await playing();
  await quit();
  await page.getByRole("button",{name:/4K/}).click(); // illisible : même écran d'erreur que sur PC, avec VLC en secours
  await player.getByText(/Ce navigateur ne peut pas lire ce fichier/).waitFor();await page.getByRole("button",{name:"Ouvrir dans VLC"}).waitFor();await page.waitForTimeout(300);await shot("5c-erreur");
  await player.locator("#playbackErrorAction").click();
  await page.getByRole("button",{name:/Débrideur/}).click();
  await page.getByLabel("Clé API AllDebrid").fill("cle-de-test");
  await page.getByRole("button",{name:"Connecter",exact:true}).click();await playing();await quit();
  await page.getByRole("link",{name:"Mon AllDebrid",exact:true}).click();
  await page.getByRole("button",{name:/Film\.1080p\.webm/}).click();await playing();await quit();
  await page.getByRole("link",{name:"Rechercher",exact:true}).click();await page.getByRole("searchbox").fill("démo");await page.getByRole("searchbox").press("Enter");
  await page.getByText("Résultats pour « démo »").waitFor();
  assert.equal(await page.locator(".grille .tuile").count(),1);
  calls.length=0;
  await page.reload();await page.getByText("Résultats pour « démo »").waitFor();
  // Rien n'a changé : les profils et un seul contrôle de nouveautés, sans recharger les collections.
  assert.equal(calls.length,2,calls.join(" "));
  await page.getByRole("link",{name:"Bibliothèque",exact:true}).click();await page.getByRole("link",{name:/Film Démo/}).waitFor();

  // Paramètres : chaque page s'ouvre, puis affiches, langue, lecteur et moteur changent vraiment.
  await page.getByRole("link",{name:"Paramètres",exact:true}).click();
  const rail=page.getByRole("navigation",{name:"Catégories des paramètres"});
  assert.deepEqual(await rail.getByRole("link").allInnerTexts(),["Vous","Affichage","Médias","Services","Système"]);
  const section=async name=>{await page.goto(`${base}/web/#/parametres/${name}`);await page.locator(".r-tete h1").waitFor();},pick=async(row,option)=>{await page.getByRole("button",{name:row}).click();await page.getByRole("dialog").getByRole("button",{name:option}).click();};
  for(const name of ["vous","affichage","medias","services","systeme"]) {
    await rail.locator(`[href$="/${name}"]`).click();await page.locator(`.r-cote [aria-current][href$="/${name}"]`).waitFor();await shot("7-parametres-"+name);
  }
  for(const name of ["compte","apparence","disposition","continuer","affiches","flux","fiches","contenu","addons","lecture","lecteur","selection","episodes","audio","soustitres","integrations","debrid","tmdb","avance","licences"]) {
    await section(name);await page.locator(".r-ligne").first().waitFor();await page.waitForTimeout(150);await shot("7-page-"+name);
  }
  await section("compte");await page.getByText(email).waitFor();
  await section("addons");await page.getByText("Ne répond pas au navigateur").waitFor();
  await page.goto(base+"/web/#/parametres");await page.getByLabel("Rechercher dans les paramètres").fill("theme");
  await page.locator(".r-colonne").getByRole("link",{name:/^Apparence/}).click();
  await page.getByRole("button",{name:"Cramoisi"}).click();await page.locator('.r-theme[aria-pressed=true]',{hasText:"Cramoisi"}).waitFor();await page.getByText("Réglage enregistré sur le profil.").waitFor();
  // Un autre appareil change le thème et la langue entre-temps : la valeur choisie ici est reposée sans effacer le reste, et l'accueil suit.
  // Le message d'un envoi précédent peut encore être affiché : on attend la ligne du compte.
  const themeRow=async(name,amoled)=>{for(let i=0;;i++){const found=await row("profile_settings","visual_theme_v1"),got=[found.payload.selected_theme.value,found.payload.amoled_enabled.value];if(got.join()===[name,amoled].join())return found;assert.ok(i<40,"Compte : "+got);await sleep(100);}};
  const theme=await themeRow("CRIMSON",false);assert.equal(theme.payload.autre.value,7,"Les clés inconnues restent");
  await setting("visual_theme_v1",{...theme.payload,selected_theme:{type:"string",value:"JADE"}},theme.revision);
  await page.getByLabel("Noir AMOLED").check();await themeRow("JADE",true);
  await page.reload();await page.locator('.r-theme[aria-pressed=true]',{hasText:"Jade"}).waitFor();
  await page.getByLabel("Noir AMOLED").uncheck();await page.getByRole("button",{name:"Cramoisi"}).click();await themeRow("CRIMSON",false);
  // Collections : masquage levé, dossier et liste ajoutés, puis un seul envoi. Les clés inconnues restent.
  await section("collections");await page.getByLabel("Afficher Masquée").check();await page.getByRole("button",{name:"Descendre Studios"}).click();
  await page.getByRole("button",{name:"Modifier Studios"}).click();await page.getByRole("button",{name:"Nouveau dossier"}).click();
  await page.getByLabel("Nom",{exact:true}).fill("Ajouté ici");await page.getByLabel("Emoji, sans image").fill("🍿");
  await page.getByLabel("Type de liste").selectOption("COMPANY");await page.getByLabel("Numéro ou adresse").fill("https://www.themoviedb.org/company/3-demo");await shot("16-dossier");await page.getByRole("button",{name:"Ajouter",exact:true}).click();
  await page.getByRole("button",{name:"Retirer Studio Démo TMDB"}).waitFor();await page.getByRole("button",{name:/Studios$/}).first().click();await page.getByRole("button",{name:/Toutes les collections/}).click();await shot("17-collections");
  await page.getByRole("button",{name:"Enregistrer"}).click();await page.getByText("Collections enregistrées sur le profil.").waitFor();
  await page.goto(base+"/web/#/");await page.reload();await page.getByRole("link",{name:"Ajouté ici"}).waitFor();
  assert.deepEqual(await page.locator(".rangee h2").allInnerTexts(),["Continuer à regarder","Masquée","Studios"]);
  const head=(await row("preferences","catalogue_collections"));assert.equal(head.revision,2);
  await section("affiches");await page.getByRole("button",{name:/^Source des affiches Better Posters/}).waitFor();
  await page.getByLabel("Qualité sur l'affiche").check();
  await page.getByLabel("Recherche",{exact:true}).uncheck();
  await page.getByRole("button",{name:"Enregistrer"}).click();await page.getByText("Réglage enregistré sur le profil.").waitFor();
  await section("tmdb");language="en-US";
  await pick(/^Langue préférée/,"Anglais");await page.getByText("Réglage enregistré sur le profil.").waitFor();
  await section("lecteur");await pick(/^Lecteur/,/^Externe/);
  await page.goto(base+"/web/#/titre/movie/tmdb:11");await page.reload();
  await page.locator('.affiche img[src*="btttr.cc/poster-q/"]').waitFor();
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--lav").trim()),"#e53935");
  await page.getByRole("button",{name:/Direct/}).click();
  assert.equal(await page.locator("video").count(),0);await shot("8-externe");
  const [download]=await Promise.all([page.waitForEvent("download"),page.getByRole("button",{name:"Ouvrir dans VLC"}).click()]);
  assert.match(readFileSync(await download.path(),"utf8"),/^#EXTM3U\n.*\nhttps:\/\/files\.example\/film\.webm\n$/);
  await section("lecteur");await pick(/^Lecteur/,/^Interne/);
  await section("selection");await page.getByLabel("Masquer les liens illisibles").check();
  await page.goto(base+"/web/#/titre/movie/tmdb:11");await page.getByText("Liens illisibles masqués : 1.").waitFor();
  assert.equal(await page.locator(".ligne").count(),4);

  // Sous-titres : français choisi tout seul, bruitages retirés, délai, puis choix à la main.
  await section("soustitres");await pick(/^Langue des sous-titres préférée/,"Français");
  await page.getByLabel("Nettoyer les sous-titres pour malentendants").check();
  await section("episodes");await page.getByLabel("Lecture automatique de l’épisode suivant").check();
  // Trakt : connexion par code, puis suivi de la lecture.
  await section("suivi");await page.getByLabel("Secret client").fill("secret");await page.getByRole("button",{name:"Obtenir un code"}).click();await page.getByText("ABCD1234").waitFor();await shot("18-trakt");
  await page.getByText("Trakt est connecté.").waitFor();
  await page.goto(base+"/web/#/titre/series/tmdb:20");
  await page.getByRole("button",{name:/Épisode 1/}).getByText("Vu").waitFor();
  await page.getByRole("button",{name:/Épisode 2/}).click();
  await page.getByRole("button",{name:/Serie\.VF/}).waitFor();
  assert.match(await page.locator(".ligne").first().innerText(),/Serie\.VF/,"Le lien en français passe devant");
  await page.getByRole("button",{name:/Serie\.VF/}).click();await playing();
  // Intro : bouton « Passer », qui saute à la fin du passage.
  await player.getByRole("button",{name:"Passer l’intro"}).waitFor();await page.waitForTimeout(400);await shot("19-intro");
  await player.getByRole("button",{name:"Passer l’intro"}).click();await page.waitForFunction(()=>document.querySelector("video").currentTime>=40);await player.locator("#skipPrompt:not(.visible)").waitFor();
  await page.evaluate(()=>{document.querySelector("video").currentTime=1});
  const cue=page.locator(".scene .soustitres");
  await page.waitForFunction(()=>document.querySelector(".scene .soustitres").innerText==="Déjà vu");assert.equal(await cue.locator("i").innerText(),"Déjà");await shot("10b-sous-titre");
  await reveal();await control("Sous-titres").click();
  await player.getByRole("button",{name:/^Français/}).waitFor();await page.waitForTimeout(400);await shot("10-sous-titres");
  await player.locator("#subtitleDelayPlus").click();
  assert.equal(await page.evaluate(()=>[...document.querySelector("video").textTracks].find(t=>t.mode==="hidden").cues[0].startTime),.6);
  await player.locator("#fontSizePlus").click();await player.locator("#fontSizeValue",{hasText:"20sp"}).waitFor();
  await player.getByRole("button",{name:/^Anglais/}).click();await player.locator("#addonSubtitleList .track-row").click();
  await page.waitForFunction(()=>document.querySelector(".scene .soustitres").innerText==="Hello");
  await player.locator("#autoSyncCapture").click();await player.locator("#autoSyncCueList .cue-row, #autoSyncCueList button").first().waitFor();
  await player.locator("#subtitleTrackList").getByRole("button",{name:"Aucun"}).click();await page.waitForFunction(()=>!document.querySelector(".scene .soustitres").innerText);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Shift+Period");await page.waitForFunction(()=>document.querySelector("video").playbackRate===1.25);
  // Épisodes : les mêmes panneaux que sur PC.
  await reveal();await control("Épisodes").click();await player.locator(".episode-row").nth(2).waitFor();await page.waitForTimeout(400);await shot("11-episodes");
  assert.equal(await player.locator(".episode-row.selected").innerText().then(t=>/Épisode 2/.test(t)),true);
  await player.locator(".episode-row").first().click();await player.locator("#episodeStreamList .track-row").nth(1).waitFor();
  await player.locator("#episodeBackButton").click();await player.locator("#episodesCloseButton").click();
  // Reprise : position envoyée une fois en quittant, puis relue.
  const position=()=>page.evaluate(()=>document.querySelector("video").currentTime);
  await page.evaluate(()=>{document.querySelector("video").currentTime=60});
  await page.waitForFunction(()=>document.querySelector("video").currentTime>60.5);
  calls.length=0;
  await quit();
  await page.getByRole("button",{name:/Serie\.VF/}).click();await playing();
  await player.getByText(/Reprise à 1:0/).waitFor();assert.ok(await position()>59);
  assert.deepEqual(calls,["/v1/sync-batch"]);
  // Fin : l'épisode suivant démarre seul, avec le même groupe de liens, sans quitter le lecteur.
  await page.evaluate(()=>{const v=document.querySelector("video");v.playbackRate=1;v.currentTime=141});
  await player.locator("#nextEpisodeStatus",{hasText:/Lecture via Démo dans/}).waitFor();await shot("12-suivant");
  await player.locator("#episode",{hasText:"S1 E3 • Épisode 3"}).waitFor();await playing();
  assert.equal(await page.evaluate(()=>location.hash),"#/episode/20/1/3");
  await quit();await page.getByRole("heading",{name:/épisode 3/}).waitFor();
  await page.waitForTimeout(300);

  // Retrait de l'épisode suivant, retenu sur le profil. Un épisode vu depuis la liste, puis non vu.
  await page.goto(base+"/web/#/titre/series/tmdb:20");await page.getByRole("button",{name:/Marquer l'épisode 3 comme vu/}).click();await page.getByRole("button",{name:/Marquer l'épisode 3 comme non vu/}).click();await page.getByRole("button",{name:/Marquer l'épisode 3 comme vu/}).waitFor();await shot("14-serie");
  await page.goto(base+"/web/#/");await page.getByRole("link",{name:/Série Démo/}).getByText("Suivant : S1 E3").waitFor();await page.locator(".reprise").hover();await shot("15-reprise");
  await page.getByRole("button",{name:/^Retirer Série Démo/}).click();await page.getByRole("heading",{name:"Continuer à regarder"}).waitFor({state:"detached"});

  assert.ok(trakt.some(([p,b])=>p==="/scrobble/start"&&b.episode.number===2&&b.show.ids.tmdb===20));assert.ok(trakt.some(([p,b])=>p==="/scrobble/stop"&&b.progress>80));assert.ok(trakt.some(([p])=>p==="/sync/history/remove"));
  await section("suivi");await page.getByRole("button",{name:/Se déconnecter de Trakt/}).click();await page.getByText("Trakt est déconnecté.").waitFor();
  await page.setViewportSize({width:390,height:844});
  await page.goto(base+"/web/#/");await page.getByRole("heading",{name:"Studios"}).waitFor();await shot("6-telephone");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),"Pas de débordement sur téléphone");
  // Au doigt, un toucher montre ou cache les commandes sans mettre en pause.
  await page.goto(base+"/web/#/titre/series/tmdb:20");await page.getByRole("button",{name:/Épisode 2/}).click();await page.getByRole("button",{name:/Serie\.VF/}).click();await playing();
  const cdp=await context.newCDPSession(page);await cdp.send("Emulation.setTouchEmulationEnabled",{enabled:true});
  const tap=async()=>{await cdp.send("Input.dispatchTouchEvent",{type:"touchStart",touchPoints:[{x:190,y:300}]});await cdp.send("Input.dispatchTouchEvent",{type:"touchEnd",touchPoints:[]});await page.waitForTimeout(350);};
  const hidden=()=>player.locator("#playerRoot").evaluate(root=>root.classList.contains("chrome-hidden"));
  const before=await hidden();await tap();assert.equal(await hidden(),!before);await tap();assert.equal(await hidden(),before);
  if(before)await tap();
  assert.equal(await page.evaluate(()=>document.fullscreenElement),null,"Deux touchers ne changent pas le plein écran");
  assert.equal(await page.evaluate(()=>document.querySelector("video").paused),false);await shot("13-lecteur-telephone");
  await control("Sous-titres").click();await page.waitForTimeout(400);await shot("13b-sous-titres-telephone");
  await cdp.send("Emulation.setTouchEmulationEnabled",{enabled:false});await page.goto(base+"/web/#/");await page.getByRole("heading",{name:"Studios"}).waitFor();
  assert.equal(await menu0.isVisible(),false);await page.getByRole("button",{name:"Menu",exact:true}).click();await menu0.waitFor();await page.waitForTimeout(300);await shot("6b-menu-telephone");
  await page.keyboard.press("Escape");await menu0.waitFor({state:"hidden"});await page.getByRole("button",{name:"Menu",exact:true}).click();
  await page.getByRole("link",{name:"Paramètres",exact:true}).click();await menu0.waitFor({state:"hidden"});await page.locator(".r-tout").getByRole("link",{name:/^Lecture/}).waitFor();await shot("9-parametres-telephone");
  await section("affiches");await pick(/^Largeur de carte/,"Grand");assert.equal(await page.evaluate(()=>document.documentElement.style.getPropertyValue("--affiche")),"168px");await shot("9b-affiches-telephone");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),"Pas de débordement dans Paramètres");
  await section("soustitres");await shot("9c-sous-titres-telephone");
  await section("compte");
  await page.getByRole("button",{name:/^Se déconnecter/}).click();
  await page.getByLabel("Adresse e-mail").waitFor();
  assert.deepEqual(await page.evaluate(()=>[Object.keys(localStorage),Object.keys(sessionStorage)]),[["kovelyx.web.reglages"],[]],"Seuls les réglages d'affichage restent");
  assert.deepEqual(await page.evaluate(()=>caches.keys()),[]);
  // « Rester connecté » : la copie survit à un nouvel onglet, puis disparaît à la déconnexion.
  await page.getByLabel("Adresse e-mail").fill(email);await page.getByLabel("Mot de passe").fill(password);
  await page.getByLabel("Rester connecté sur ce navigateur").check();
  await page.getByRole("button",{name:"Se connecter"}).click();await page.getByRole("button",{name:"Salon"}).click();
  await page.getByRole("heading",{name:"Studios"}).waitFor();
  await page.goto("about:blank");calls.length=0;await page.goto(base+"/web/#/");
  await page.getByRole("heading",{name:"Studios"}).waitFor();assert.equal(calls.length,2,calls.join(" "));
  await section("compte");await page.getByRole("button",{name:/^Se déconnecter/}).click();
  await page.getByLabel("Adresse e-mail").waitFor();
  await page.waitForFunction(async()=>!(await caches.keys()).length);
  assert.deepEqual(problems,[]);
  // Les réglages changés ont été écrits, au format des applications, et l'API reste servie par le Worker.
  const rows=(await api(`/v1/sync?profileId=${profileId}&mode=delta&since=0`,null,token)).data.items;
  assert.deepEqual(Object.fromEntries(rows.filter(r=>r.itemKey==="visual_custom_poster_v1").map(r=>[r.itemKey,[r.revision,r.payload]])),{
    visual_custom_poster_v1:[2,{pattern:"https://btttr.cc/poster-q/imdb/poster-default/{imdb_id}.jpg?lang=fr",screens:["collections","continue_watching","details","home","library"],allScreens:false}]});
  assert.deepEqual(rows.find(r=>r.itemKey==="player_choices_v1").payload,{preferred_audio_language:"fr",skip_intro_enabled:true,subtitle_preferred_language:"fr",subtitle_strip_sdh:true,stream_auto_play_next_episode_enabled:true});
  assert.deepEqual(JSON.parse(rows.find(r=>r.itemKey==="visual_continue_watching_v1").payload.value),{isVisible:true,style:"Wide",dismissedNextUpKeys:["tt0000020|1|2"]});
  assert.ok(!rows.some(r=>r.itemKey==="visual_posters_v1"),"Une ligne d'apparence absente n'est pas créée");
  assert.deepEqual(rows.find(r=>r.itemKey==="metadata_language_v1").payload,{language:"en-US"});
  const progress=rows.find(r=>r.itemKey==="tt0000020_s1e2").payload;
  assert.equal(progress.isCompleted,true);assert.equal(progress.videoId,"tt0000020:1:2");assert.ok(progress.durationMs>149000);
  assert.ok(rows.find(r=>r.category==="watched_items"&&r.itemKey==="series:tt0000020:1:2"));
  const headers=(await fetch(base+"/web/")).headers;
  assert.match(headers.get("content-security-policy")||"",/frame-ancestors 'self'/);
  assert.equal((await fetch(base+"/inconnu")).status,404);
  console.log("OK : connexion, PIN, collections, fiche, lecture directe et AllDebrid, recherche, affiches, moteurs, sous-titres, reprise, épisode suivant, paramètres, téléphone, déconnexion.");
  console.log("Hôtes contactés :",[...new Set(outside)].join(", "));
} catch(error) {
  if(shots)await browser?.contexts()[0]?.pages()[0]?.screenshot({path:join(shots,"echec.png")}).catch(()=>{});
  throw error;
} finally {
  await browser?.close();
  if(worker?.pid)try{process.kill(-worker.pid,"SIGTERM")}catch{}
  rmSync(config,{force:true});rmSync(dir,{recursive:true,force:true});
}
