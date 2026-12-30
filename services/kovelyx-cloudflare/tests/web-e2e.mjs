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
  await api("/v1/catalogue-access",{profileId,consent:true,tmdbKey:"0123456789abcdef0123456789abcdef",traktClientId:"",revision:0},token);
  const setting=(itemKey,payload)=>api("/v1/sync",{profileId,category:"profile_settings",itemKey,revision:0,deleted:false,payload},token);
  await setting("visual_custom_poster_v1",{pattern:"https://btttr.cc/poster/imdb/poster-default/{imdb_id}.jpg?lang=fr",screens:[],allScreens:true});
  await setting("visual_theme_v1",{selected_theme:{type:"string",value:"OCEAN"},amoled_enabled:{type:"boolean",value:false}});

  const video=join(dir,"film.webm");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-f","lavfi","-i","testsrc2=s=640x360:d=8","-f","lavfi","-i","sine=d=8","-c:v","libvpx","-b:v","600k","-c:a","libopus","-shortest",video]).status,0);

  const dash=join(dir,"flux.mpd");
  assert.equal(spawnSync("ffmpeg",["-loglevel","error","-i",video,"-c:v","libvpx-vp9","-b:v","400k","-deadline","realtime","-cpu-used","8","-c:a","copy","-strict","-2","-f","dash","-seg_duration","2","-use_template","1","-dash_segment_type","mp4",dash]).status,0);

  browser=await chromium.launch();
  const context=await browser.newContext({viewport:{width:1280,height:800},locale:"fr-FR"});
  context.setDefaultTimeout(12000);
  const page=await context.newPage(),problems=[],outside=[],posters=[];
  page.on("pageerror",e=>problems.push(String(e)));
  page.on("console",m=>{if(/Content Security|CSP/i.test(m.text()))problems.push(m.text())});
  page.on("dialog",d=>{problems.push("alerte ouverte");void d.dismiss()});
  const json=(route,body)=>route.fulfill({json:body,headers:{"access-control-allow-origin":"*","access-control-allow-headers":"*"}});
  let language="fr-FR";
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
      if(at==="/3/movie/11")return json(route,{...film,overview:"Un résumé.",poster_path:"/p.jpg",runtime:90,genres:[{name:"Animation"}],external_ids:{imdb_id:"tt0000011"}});
      if(at==="/3/search/multi")return json(route,{results:[{...film,media_type:"movie"},{id:5,name:"Quelqu'un",media_type:"person"}]});
    }
    if(url.host==="addon.example") {
      if(at==="/cfg/manifest.json")return json(route,{id:"demo",name:"Démo",types:["movie"],resources:["stream"],catalogs:[]});
      if(at==="/cfg/stream/movie/tt0000011.json")return json(route,{streams:[
        {name:"4K",title:"Film.2160p.DTS-HD.x265.mkv",url:"https://files.example/dts.mkv"},
        {name:"Débrideur",title:"Film.1080p.webm",infoHash:"a".repeat(40)},
        {name:"Adaptatif",title:"Film.720p",url:"https://files.example/flux/flux.mpd"},
        {name:"Direct",title:"Film.720p.webm",url:"https://files.example/film.webm"}]});
    }
    if(url.host==="files.example"&&at==="/film.webm") {
      const data=readFileSync(video),range=/bytes=(\d+)-/.exec(route.request().headers().range||""),from=Number(range?.[1]||0);
      return route.fulfill({status:206,contentType:"video/webm",headers:{"accept-ranges":"bytes","content-range":`bytes ${from}-${data.length-1}/${data.length}`},body:data.subarray(from)});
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
  await page.getByRole("button",{name:"Salon"}).click();
  await page.getByRole("heading",{name:"Studios"}).waitFor();
  assert.equal(await page.getByText("Masquée").count(),0);
  assert.equal(await page.locator("main img[src=x]").count(),0,"Aucun HTML venant des données");
  await shot("3-collections");
  await page.getByRole("link",{name:"Studio Démo"}).click();
  await page.getByRole("link",{name:/Film Démo/}).waitFor();
  await page.getByRole("button",{name:"Afficher la suite"}).click();
  await page.waitForFunction(()=>document.querySelectorAll(".grille .tuile").length===2);
  await page.waitForFunction(()=>[...document.querySelectorAll(".grille img")].map(i=>new URL(i.src).host).sort().join()==="btttr.cc,image.tmdb.org");
  assert.ok(posters.includes("/poster/tmdb/poster-default/movie-11.jpg?lang=fr"));
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--lav").trim()),"#1e88e5","Thème du profil");
  await shot("3b-affiches");
  await page.getByRole("button",{name:"Trakt"}).click();
  await page.getByText(/listes Trakt ne sont pas encore/).waitFor();
  await page.getByRole("button",{name:"Films"}).click();
  await page.getByRole("link",{name:/Film Démo/}).first().click();
  await page.getByRole("heading",{name:"Film Démo"}).waitFor();
  await page.getByText(/En panne :/).waitFor();
  await page.locator('.affiche img[src="https://btttr.cc/poster/imdb/poster-default/tt0000011.jpg?lang=fr"]').waitFor();
  const links=page.locator(".ligne");
  assert.equal(await links.count(),4);
  assert.match(await links.last().innerText(),/Illisible ici : son DTS/);
  await shot("4-liens");
  await page.getByRole("button",{name:/Direct/}).click();await playing();await shot("5-lecture");
  await page.getByText("Moteur : navigateur").waitFor();
  await page.getByRole("button",{name:"Changer de moteur"}).click();
  await page.getByText("Moteur : Shaka Player").waitFor();await playing();await shot("5b-shaka");
  await page.getByRole("button",{name:"Retour"}).click();
  await page.getByRole("button",{name:/Adaptatif/}).click();
  await page.getByText("Moteur : Shaka Player").waitFor();await playing();
  await page.getByRole("button",{name:"Retour"}).click();
  await page.getByRole("button",{name:/Débrideur/}).click();
  await page.getByLabel("Clé API AllDebrid").fill("cle-de-test");
  await page.getByRole("button",{name:"Connecter",exact:true}).click();await playing();
  await page.getByRole("button",{name:"Mon AllDebrid"}).click();
  await page.getByRole("button",{name:/Film\.1080p\.webm/}).click();await playing();
  await page.getByLabel("Rechercher").fill("démo");await page.getByLabel("Rechercher").press("Enter");
  await page.getByText("Résultats pour « démo »").waitFor();
  assert.equal(await page.locator(".grille .tuile").count(),1);
  await page.reload();await page.getByText("Résultats pour « démo »").waitFor();

  // Paramètres : chaque page s'ouvre, puis affiches, langue, lecteur et moteur changent vraiment.
  await page.getByRole("button",{name:"Paramètres"}).click();
  await page.getByText(email).waitFor();
  const section=async name=>{await page.getByRole("navigation",{name:"Catégories des paramètres"}).getByRole("link",{name,exact:true}).click();await page.getByRole("heading",{name,level:2}).waitFor();};
  for(const [index,name] of ["Compte et profils","Apparence","Personnalisation des affiches","Contenu et sources","Lecture","Services connectés","TMDB et langue","Avancé","À propos"].entries()) {
    await section(name);await page.waitForTimeout(200);await shot("7-parametres-"+index);
  }
  await section("Contenu et sources");await page.getByText("Ne répond pas au navigateur").waitFor();
  await section("Apparence");await page.getByLabel("Thème").selectOption("CRIMSON");
  await section("Personnalisation des affiches");
  assert.ok(await page.getByRole("radio",{name:/Better Posters/}).isChecked());
  await page.getByLabel("Qualité sur l'affiche").check();
  await page.getByLabel("Recherche",{exact:true}).uncheck();
  await page.getByRole("button",{name:"Enregistrer"}).click();await page.getByText("Réglage enregistré.").waitFor();
  await section("TMDB et langue");language="en-US";
  await page.getByLabel("Langue préférée").selectOption("en-US");await page.getByText("Réglage enregistré.").waitFor();
  await section("Lecture");await page.getByRole("radio",{name:/^Externe/}).check();
  await page.goto(base+"/web/#/titre/movie/tmdb:11");await page.reload();
  await page.locator('.affiche img[src*="btttr.cc/poster-q/"]').waitFor();
  assert.equal(await page.evaluate(()=>getComputedStyle(document.documentElement).getPropertyValue("--lav").trim()),"#e53935");
  await page.getByRole("button",{name:/Direct/}).click();
  assert.equal(await page.locator("video").count(),0);await shot("8-externe");
  const [download]=await Promise.all([page.waitForEvent("download"),page.getByRole("button",{name:"Ouvrir dans VLC"}).click()]);
  assert.match(readFileSync(await download.path(),"utf8"),/^#EXTM3U\n.*\nhttps:\/\/files\.example\/film\.webm\n$/);
  await page.goto(base+"/web/#/parametres/lecture");
  await page.getByRole("radio",{name:/^Interne/}).check();await page.getByLabel("Masquer les liens illisibles").check();
  await page.goto(base+"/web/#/titre/movie/tmdb:11");await page.getByText("Liens illisibles masqués : 1.").waitFor();
  assert.equal(await page.locator(".ligne").count(),3);

  await page.setViewportSize({width:390,height:844});
  await page.goto(base+"/web/#/");await page.getByRole("heading",{name:"Studios"}).waitFor();await shot("6-telephone");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),"Pas de débordement sur téléphone");
  await page.getByRole("button",{name:"Paramètres"}).click();await page.getByText(email).waitFor();await shot("9-parametres-telephone");
  await section("Personnalisation des affiches");await shot("9b-affiches-telephone");
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),"Pas de débordement dans Paramètres");
  await section("Compte et profils");
  await page.getByRole("button",{name:"Se déconnecter"}).click();
  await page.getByLabel("Adresse e-mail").waitFor();
  assert.deepEqual(await page.evaluate(()=>[Object.keys(localStorage),Object.keys(sessionStorage)]),[["kovelyx.web.reglages"],[]],"Seuls les réglages d'affichage restent");
  assert.deepEqual(problems,[]);
  // Seuls les deux réglages changés ont été écrits, au format des applications, et l'API reste servie par le Worker.
  const rows=(await api(`/v1/sync?profileId=${profileId}&mode=delta&since=0`,null,token)).data.items;
  assert.deepEqual(Object.fromEntries(rows.filter(r=>r.revision!==1).map(r=>[r.itemKey,[r.revision,r.payload]])),{
    visual_custom_poster_v1:[2,{pattern:"https://btttr.cc/poster-q/imdb/poster-default/{imdb_id}.jpg?lang=fr",screens:["collections","continue_watching","details","home","library"],allScreens:false}]});
  assert.deepEqual(rows.find(r=>r.itemKey==="metadata_language_v1").payload,{language:"en-US"});
  const headers=(await fetch(base+"/web/")).headers;
  assert.match(headers.get("content-security-policy")||"",/frame-ancestors 'none'/);
  assert.equal((await fetch(base+"/inconnu")).status,404);
  console.log("OK : connexion, PIN, collections, fiche, lecture directe et AllDebrid, recherche, affiches, moteurs, paramètres, téléphone, déconnexion.");
  console.log("Hôtes contactés :",[...new Set(outside)].join(", "));
} catch(error) {
  if(shots)await browser?.contexts()[0]?.pages()[0]?.screenshot({path:join(shots,"echec.png")}).catch(()=>{});
  throw error;
} finally {
  await browser?.close();
  if(worker?.pid)try{process.kill(-worker.pid,"SIGTERM")}catch{}
  rmSync(config,{force:true});rmSync(dir,{recursive:true,force:true});
}
