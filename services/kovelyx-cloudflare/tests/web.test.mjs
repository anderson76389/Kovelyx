import assert from "node:assert/strict";
import {test} from "node:test";
import {splitCatalogue,traktItem,addonUrl,arrangeCollections,compatibility,discoverQuery,flatten,normalizeLanguage,pickFile,sortItems,supportsStream} from "../public/web/core.js";
import {buildBttr,parseBttr,posterFor,posterIds,resolvePoster} from "../public/web/posters.js";
import {continueWatching,findProgress,historyRows,isWatched,markRows} from "../public/web/progress.js";
import {audioRank,decode,languageCode,languageName,parseSubtitles,rank,stripSdh,styleRule,wanted} from "../public/web/subtitles.js";
import {REASONS,trackLabel,unusualAac} from "../public/web/pistes.js";
import {adaptive,chooseEngine,externalLink,firstTrack} from "../public/web/player.js";
import {StreamSearch,sizeLabel} from "../public/web/liens.js";
import {sourceItems,themeState} from "../public/web/lecteur.js";
import {migrate,palette} from "../public/web/prefs.js";
import {FIELDS,readShared} from "../public/web/synchro.js";
import {moveCollection,newDraft,numberIn,ordered,problemIn,removeCollection,rename,setEnabled} from "../public/web/collections.js";
import {creditsStart,passageAt,readPassages} from "../public/web/passages.js";
import {Trakt,historyBody,scrobbleBody} from "../public/web/trakt.js";
import {CATEGORIES,PAGES,searchSettings} from "../public/web/settings.js";
import {outdated} from "../scripts/sync-web-player.mjs";

// Navigateur type Chrome récent : MKV et HEVC oui, Dolby non.
const chrome=type=>!/ec-3|ac-3/.test(type);
const none=()=>false;
test("compatibilité : son, vidéo et conteneur illisibles sont signalés",()=>{
  assert.equal(compatibility("Film.2024.1080p.WEB.DDP5.1.H264.mkv",chrome).level,1.5);
  assert.equal(compatibility("Film.2024.1080p.WEB.DD+5.1.H264.mkv",chrome).level,1.5);
  assert.equal(compatibility("Film.2024.BluRay.DTS-HD.MA.5.1.x264.mkv",()=>true).label,"À essayer : son DTS");
  assert.equal(compatibility("Film 2160p TrueHD Atmos x265.mkv",()=>true).level,2);
  assert.match(compatibility("Film.1080p.x265.AAC.mp4",none).label,/HEVC/);
  assert.match(compatibility("Film.1080p.x264.AAC.mkv",none).label,/MKV/);
  assert.equal(compatibility("Film.DVDRip.XviD.avi",()=>true).level,2);
  assert.equal(compatibility("Film.1080p.WEB.x264.AAC.mp4",none).level,0);
  assert.equal(compatibility("Film.1080p.WEB.x264.mkv",chrome).level,1);
  assert.equal(compatibility("Addams Family 1991.mp4",none).level,0,"Un titre n'est pas un codec");
});
test("langue du son : piste choisie à l'ouverture d'un fichier",()=>{
  const track=(language,codec="aac",native=true,isDefault=false)=>({language,codec,native,isDefault}),fr=language=>rank(language,["fr","en"]);
  const pick=(tracks,natural=0)=>firstTrack({tracks,natural},fr,2);
  assert.equal(pick([track("eng"),track("fre")]),1);
  assert.equal(pick([track("fre"),track("eng")]),-1,"Le navigateur joue déjà la bonne piste");
  assert.equal(pick([track("fre"),track("fre"),track("eng")],1),-1);
  assert.equal(pick([track("fre","ac3",false),track("eng")],1),0,"Le français en Dolby passe avant l'anglais");
  assert.equal(pick([track("fre","truehd",false),track("fre","ac3",false),track("eng")],2),1,"TrueHD n'est pas décodé");
  assert.equal(pick([track("jpn")]),-1);
  assert.equal(pick([track("jpn","ac3",false),track("kor","dts",false,true)],-1),1,"Sans piste lisible, la piste par défaut est décodée");
  assert.equal(firstTrack({tracks:[track("eng"),track("fre")],natural:0},()=>0,0),-1,"Aucune langue voulue");
  assert.equal(trackLabel({language:"fre",label:"VFF",codec:"eac3",channels:6},languageName),"Français • VFF • Dolby Digital Plus 5.1");
  assert.equal(trackLabel({language:"",label:"",codec:"aac",channels:2},languageName),"Langue inconnue • AAC stéréo");
  assert.equal(unusualAac("aac",new Uint8Array([0x11,0x90])),false);assert.equal(unusualAac("aac",new Uint8Array([0x12,0x00,5])),true);
  assert.match(REASONS.refus,/VLC/);
});
test("adresses d'extension : jeton de configuration conservé à l'octet près",()=>{
  assert.equal(addonUrl("https://a.example/Config%2FAbC/manifest.json?lang=fr&key=T%2B%3D","/stream/movie/tt1.json"),
    "https://a.example/Config%2FAbC/stream/movie/tt1.json?lang=fr&key=T%2B%3D");
});
test("extensions : ressources courtes, détaillées et préfixes",()=>{
  assert.ok(supportsStream({types:["movie"],resources:["stream"]},"movie","tt1"));
  assert.ok(!supportsStream({types:["movie"],resources:["stream"]},"series","tt1:1:1"));
  assert.ok(!supportsStream({resources:[{name:"stream",types:["movie"],idPrefixes:["kitsu"]}]},"movie","tt1"));
  assert.ok(!supportsStream({types:["movie"],resources:["catalog"]},"movie","tt1"));
});
test("packs : le bon épisode, jamais un épisode au hasard",()=>{
  const files=flatten([{n:"Serie",e:[{n:"Serie.S01E01.mkv",s:9,l:"a"},{n:"Serie.S01E10.mkv",s:8,l:"b"},{n:"info.txt",s:99,l:"c"}]}]);
  assert.equal(pickFile(files,{}, {season:"1",number:"1"}).link,"a");
  assert.equal(pickFile(files,{}, {season:1,number:10}).link,"b");
  assert.equal(pickFile(files,{}, {season:1,number:2}),null);
  assert.equal(pickFile(files,{}).link,"a","Film : la plus grande vidéo");
  assert.equal(pickFile(files,{behaviorHints:{filename:"Serie.S01E10.mkv"}}).link,"b");
});
test("collections : ordre, titre et masquage de l'accueil",()=>{
  const folders=[{id:"f"}];
  const rows=arrangeCollections([{id:"a",title:"A",folders},{id:"b",title:"B",folders},{id:"c",title:"C",folders},{id:"d",title:"D",folders,pinToTop:true}],
    {items:[{is_collection:true,collection_id:"a",order:5},{is_collection:true,collection_id:"b",order:1,custom_title:"Bis"},{is_collection:true,collection_id:"c",enabled:false}]});
  assert.deepEqual(rows.map(r=>r.title),["D","Bis","A"]);
});
test("TMDB : requêtes de découverte identiques aux applications",()=>{
  const net=discoverQuery({tmdbSourceType:"NETWORK",tmdbId:213,sortBy:"original"},2);
  assert.deepEqual(net,{type:"tv",query:{page:2,sort_by:"popularity.desc",with_networks:213}});
  const movie=discoverQuery({tmdbSourceType:"DISCOVER",mediaType:"movie",sortBy:"first_air_date.desc",filters:{withWatchProviders:"8",year:2026}},1);
  assert.deepEqual(movie.query,{page:1,sort_by:"primary_release_date.desc",with_watch_providers:"8",watch_region:"US",with_watch_monetization_types:"flatrate|free|ads|rent|buy",year:2026});
  assert.equal(normalizeLanguage(""),"fr-FR");
  assert.deepEqual(sortItems([{rating:1},{rating:9}],"vote_average.desc").map(i=>i.rating),[9,1]);
});
test("affiches : mêmes adresses que CustomPosterUrlResolver",()=>{
  const rpdb="https://api.ratingposterdb.com/t1-key/imdb/poster-default/{imdb_id}.jpg?fallback=true";
  assert.equal(resolvePoster(rpdb,posterIds({id:"tt0137523"}),"movie"),"https://api.ratingposterdb.com/t1-key/imdb/poster-default/tt0137523.jpg?fallback=true");
  assert.equal(resolvePoster(rpdb,posterIds({tmdbId:1396}),"series"),"https://api.ratingposterdb.com/t1-key/tmdb/poster-default/series-1396.jpg?fallback=true");
  assert.equal(resolvePoster("https://x.example/p?id={id}&id_type={id_type}&type={type}",posterIds({tmdbId:1396}),"series"),"https://x.example/p?id=tmdb:1396&id_type=tmdb&type=series");
  assert.equal(resolvePoster("https://x.example/{imdb_id}.jpg",posterIds({tmdbId:1}),"movie"),null);
  assert.equal(resolvePoster("https://x.example/{imdb_id?}.jpg",posterIds({tmdbId:1}),"movie"),"https://x.example/.jpg");
  assert.equal(resolvePoster("https://x.example/{imdb_id|kitsu_id}.jpg",posterIds({id:"kitsu:7"}),"series"),"https://x.example/7.jpg");
  assert.equal(resolvePoster("https://api.top-posters.com/k/tmdb/poster/movie-{tmdb_id}.jpg",posterIds({id:"tt5"}),"movie"),"https://api.top-posters.com/k/imdb/poster/tt5.jpg");
  assert.equal(resolvePoster("https://x.example/fixe.jpg",posterIds({id:"a"}),"movie"),"https://x.example/fixe.jpg");
});
test("affiches BTTR : adresses de Ma-Collection, aller et retour",()=>{
  assert.equal(buildBttr({genre:false,quality:true,source:"IM"}),"https://btttr.cc/poster-rq/imdb/poster-default/{imdb_id}.jpg?lang=fr&rs=IM");
  for(const value of [{},{genre:false,rating:false},{rating:false,age:true,language:"en"},{quality:true,source:"RT"}])
    assert.equal(buildBttr(parseBttr(buildBttr(value))),buildBttr(value));
  const item={tmdbId:11,type:"movie",poster:"origine"},pattern=buildBttr();
  assert.equal(posterFor({pattern,allScreens:true,screens:[]},"collections",item),"https://btttr.cc/poster/tmdb/poster-default/movie-11.jpg?lang=fr");
  assert.equal(posterFor({pattern,allScreens:false,screens:["search"]},"collections",item),"origine");
  assert.equal(posterFor({},"collections",item),"origine");
});
test("lecteurs : choix du moteur et ouverture dans VLC",()=>{
  assert.ok(adaptive("https://a.example/x.m3u8?t=1"));assert.ok(!adaptive("https://a.example/x.mkv"));
  assert.equal(chooseEngine("auto","https://a.example/x.mpd"),"shaka");
  assert.equal(chooseEngine("auto","https://a.example/x.mp4"),"navigateur");
  assert.equal(chooseEngine("shaka","https://a.example/x.mp4"),"shaka");
  assert.match(externalLink("Film","https://a.example/x.mkv","Android 15").href,/^intent:\/\/a\.example\/x\.mkv#Intent;scheme=https;/);
  assert.match(externalLink("Film","https://a.example/x?a=1&b=2","iPhone").href,/url=https%3A%2F%2Fa\.example%2Fx%3Fa%3D1%26b%3D2$/);
  assert.equal(externalLink("A\nB","https://a.example/x","Windows").file,"#EXTM3U\n#EXTINF:-1,A B\nhttps://a.example/x\n");
});
test("sous-titres : formats, encodage, langues et nettoyage",()=>{
  assert.deepEqual(parseSubtitles("\uFEFF1\r\n00:00:01,500 --> 00:00:02,000\r\nUn\r\ndeux\r\n\r\n2\r\n00:00:03,000 --> 00:00:02,000\r\nfaux"),[{start:1.5,end:2,text:"Un\ndeux"}]);
  assert.deepEqual(parseSubtitles("WEBVTT\n\nid\n01:02.000 --> 01:03.250 line:10%\nOui"),[{start:62,end:63.25,text:"Oui"}]);
  assert.deepEqual(parseSubtitles("[Script Info]\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.50,D,{\\\\i1}Oui, non\\\\Nfin".replaceAll("\\\\","\\")),[{start:1,end:2.5,text:"Oui, non\nfin"}]);
  assert.equal(decode(Uint8Array.from([0xe9])),"é");
  assert.deepEqual(["fre","fr-FR","pob","und","French",""].map(languageCode),["fr","fr","pt-br","","fr",""]);
  assert.deepEqual(wanted("appareil","en","fr-CA"),["fr","en"]);assert.deepEqual(wanted("aucun","en"),[]);
  assert.equal(rank("eng",["fr","en"]),1);assert.equal(rank("ita",["fr"]),1);
  assert.equal(stripSdh("[musique] Oui\nMARC: Non (rires)\n- [bruit]").replace(/ +$/gm,""),"Oui\nNon");
  assert.equal(audioRank("Film.TRUEFRENCH.1080p",["fr"]),0);assert.equal(audioRank("Film.MULTi.1080p",["fr"]),1);
  assert.equal(audioRank("Film.VOSTFR",["fr"]),2);assert.equal(audioRank("Film.1080p",["fr"]),2);
  const rule=styleRule({font:18,bottom:20,text:"#80FFFFFF",background:"transparent",outline:false,outlineColor:"#FF000000",bold:true});
  assert.match(rule,/bottom:10%;font-size:min\(6\.00cqh,/);assert.match(rule,/rgba\(255,255,255,0\.5\)/);assert.match(rule,/video::cue\{font-size:120%.*text-shadow:none;font-weight:700/);
});
test("reprise : clés, seuils et format des applications",()=>{
  const item={type:"series",imdbId:"tt5",tmdbId:9,name:"Série"},episode={season:"1",number:"2"};
  assert.deepEqual(historyRows({},item,episode,5000,120000,true),[],"Une vidéo d'attente n'est jamais notée");
  assert.deepEqual(historyRows({},item,episode,500,2e6,false),[]);
  const [half]=historyRows({},item,episode,1e6,2e6,false,7);
  assert.equal(half.itemKey,"tt5_s1e2");
  assert.deepEqual(half.payload,{contentType:"series",parentMetaId:"tt5",parentMetaType:"series",videoId:"tt5:1:2",title:"Série",lastPositionMs:1e6,durationMs:2e6,lastUpdatedEpochMs:7,isCompleted:false,seasonNumber:1,episodeNumber:2});
  const rows={a:{category:"watch_progress",itemKey:"tmdb:9_s1e2",payload:{...half.payload,parentMetaId:"tmdb:9",videoId:"tmdb:9:1:2"}}};
  assert.equal(findProgress(rows,item,episode).parentMetaId,"tmdb:9");
  const done=historyRows(rows,item,episode,1.9e6,2e6,false,8);
  assert.deepEqual(done.map(row=>row.itemKey),["tmdb:9_s1e2","series:tmdb:9:1:2"],"La ligne déjà connue est réutilisée");
  assert.ok(isWatched({"watched_items|series:tt5:1:2":{payload:{}}},item,episode));
  assert.ok(!isWatched({"watched_items|series:tt5:1:2":{deleted:true}},item,episode));
  const film={category:"watch_progress",payload:{contentType:"movie",parentMetaId:"tt1",lastPositionMs:95,durationMs:100,lastUpdatedEpochMs:9,isCompleted:true}};
  assert.deepEqual(continueWatching({...rows,film}).map(e=>[e.parentMetaId,e.next]),[["tmdb:9",false]]);
});
test("compte : seules les nouveautés sont demandées, et une écriture ancienne cède",async()=>{
  const {Account}=await import("../public/web/core.js"),kept={},calls=[];
  const account=new Account("t",{get:async n=>structuredClone(kept[n]??null),set:async(n,v)=>{kept[n]=structuredClone(v)}});
  const row=(syncSeq,itemKey,at)=>({syncSeq,category:"watch_progress",itemKey,revision:1,deleted:false,updatedAt:at,payload:{lastUpdatedEpochMs:at}});
  let answers=[{syncVersion:1,items:[row(1,"a",1)],nextSince:1,partial:true},{syncVersion:1,items:[row(2,"b",1)],nextSince:2,partial:false}];
  account.call=async(path,body)=>{calls.push(path);const answer=answers.shift();if(answer instanceof Error)throw answer;return answer;};
  assert.equal(Object.keys((await account.profileRows("p")).rows).length,2);
  answers=[{syncVersion:1,items:[],nextSince:2,partial:false}];calls.length=0;
  assert.equal(Object.keys((await account.profileRows("p")).rows).length,2);
  assert.deepEqual(calls,["/v1/sync?profileId=p&mode=delta&since=2"]);
  answers=[{syncVersion:1,items:[],nextSince:0,partial:false,reset:true},{syncVersion:1,items:[row(1,"c",1)],nextSince:1,partial:false}];
  assert.deepEqual(Object.keys((await account.profileRows("p")).rows),["watch_progress|c"]);
  const session={profile:{id:"p"},state:kept["profil:p"]},conflict=Object.assign(new Error("conflit"),{status:409});
  answers=[conflict,{syncVersion:1,items:[row(5,"c",50)],nextSince:5,partial:false}];calls.length=0;
  await account.saveHistory(session,[{category:"watch_progress",itemKey:"c",payload:{lastUpdatedEpochMs:10}}]);
  assert.equal(calls.length,2,"La position plus récente de l'autre appareil est gardée");
});
test("réglages partagés : valeurs des applications lues et rendues telles quelles",()=>{
  const line=(key,payload)=>({[`profile_settings|${key}`]:{payload}});
  const shared=readShared({...line("player_choices_v1",{preferred_audio_language:"device",subtitle_preferred_language:"none",secondary_preferred_audio_language:"pt-br",subtitle_bold:true,subtitle_strip_sdh:"oui"}),...line("visual_posters_v1",{value:'{"widthDp":104}'}),...line("visual_meta_v1",{value:"abîmé"})});
  assert.deepEqual([shared.audio1,shared.sub1,shared.audio2,shared.subBold,shared.subSdh,shared.posterWidth,shared.blurUnwatched],["appareil","aucun","pt-br",true,false,104,false]);
  assert.equal(FIELDS.sub1.put({},"aucun").subtitle_preferred_language,"none");assert.equal(FIELDS.audio2.put({a:1},"").secondary_preferred_audio_language,"");
  assert.deepEqual(JSON.parse(FIELDS.posterWidth.put({value:'{"x":1}'},134).value),{x:1,widthDp:134,heightDp:201});
  assert.deepEqual(JSON.parse(FIELDS.dismissed.put({value:'{"dismissedNextUpKeys":["a"]}'},["b"]).value).dismissedNextUpKeys,["a","b"]);
  assert.equal(palette({name:"CUSTOM",colors:"#000000,#ffffff,#ff0000"}).onAccent,"#000000");
});
test("vu, non vu : mêmes lignes que l'application, reprise effacée",()=>{
  const item={type:"series",imdbId:"tt5",tmdbId:9,name:"Série"},[half]=historyRows({},item,{season:1,number:2},1e6,2e6,false,7),rows={"watch_progress|tt5_s1e2":half};
  const on=markRows(rows,item,[{season:1,number:2}],true,8);
  assert.deepEqual(on.map(r=>[r.itemKey,Boolean(r.deleted)]),[["series:tt5:1:2",false],["tt5_s1e2",true]]);
  const after={"watched_items|series:tt5:1:2":on[0],"watched_items|series:tt5:-1:-1":{category:"watched_items",payload:{}}};
  assert.deepEqual(continueWatching(after).map(e=>[e.episodeNumber,e.next]),[[2,true]]);assert.deepEqual(continueWatching(after,["tt5|1|2"]),[]);
  assert.deepEqual(markRows(after,item,[{season:1,number:2}],false).map(r=>r.itemKey),["series:tt5:1:2","series:tt5:-1:-1"]);
});
test("collections : ordre, masquage et suppression sans toucher aux catalogues d'extensions",()=>{
  const item=(id,order,more)=>({is_collection:true,collection_id:id,enabled:true,order,...more}),addon={addon_id:"x",type:"movie",catalog_id:"top",enabled:true,order:1};
  const session={state:{rows:{"preferences|catalogue_layout":{revision:4}}},catalogue:{collections:["a","b","c"].map(id=>({id,title:id,inconnu:1,folders:[]})),layout:{autre:true,items:[item("a",0,{custom_title:"Alias"}),addon,item("b",2)]}}};
  const draft=newDraft(session),names=()=>ordered(draft).map(e=>e.collection.id).join("");
  assert.deepEqual(draft.revisions,{collections:0,layout:4});assert.equal(names(),"abc");
  assert.ok(moveCollection(draft,"b",-1));assert.equal(names(),"bac");assert.equal(draft.layout.items[1].addon_id,"x");
  assert.ok(!moveCollection(draft,"b",-1));setEnabled(draft,"c",false);assert.equal(ordered(draft)[2].on,false);
  assert.deepEqual([...draft.dirty],["layout"],"Un changement d'ordre n'envoie pas toutes les collections");
  rename(draft,draft.collections[0],"Neuf");assert.equal(draft.layout.items.find(i=>i.collection_id==="a").custom_title,"");
  removeCollection(draft,"b");assert.equal(names(),"ac");assert.equal(draft.collections[0].inconnu,1);assert.equal(draft.layout.autre,true);
  assert.equal(session.catalogue.collections.length,3,"L'original ne change qu'à l'enregistrement");
  assert.equal(problemIn(draft.collections),"");assert.match(problemIn([{id:"a",title:"A",folders:[{id:"f",title:"F",sources:[{provider:"trakt"}]}]}]),/incomplète/);
  assert.deepEqual([numberIn("12"),numberIn("https://www.themoviedb.org/list/34-nom"),numberIn("nom")],[12,34,0]);
  const text="a".repeat(5999)+"🎬"+"b".repeat(10),parts=splitCatalogue(text);assert.equal(parts.join(""),text);assert.equal(parts[0].length,5999);
});
test("passages : intro proposée, générique final laissé à l'épisode suivant",()=>{
  const list=readPassages({intro:[{start_ms:null,end_ms:60000}],credits:[{start_ms:1500000,end_ms:null}],recap:null,preview:[{start_ms:1,end_ms:2}]});
  assert.deepEqual(list.map(r=>[r.type,r.start,r.end]),[["intro",0,60],["credits",1500,null]]);
  assert.equal(passageAt(list,10,1600).label,"Passer l’intro");assert.equal(passageAt(list,60,1600),null);assert.equal(passageAt(list,1550,1600),null);
  assert.equal(creditsStart(list,1600),1500);assert.equal(creditsStart(list,1400),null);assert.deepEqual(readPassages({error:"x"}),[]);
});
test("Trakt : formats, jeton renouvelé une fois, connexion perdue oubliée",async()=>{
  const item={type:"series",imdbId:"tt5",tmdbId:9};
  assert.deepEqual(scrobbleBody(item,{season:"1",number:"2"},33.333),{show:{ids:{imdb:"tt5",tmdb:9}},episode:{season:1,number:2},progress:33.33});
  assert.deepEqual(historyBody(item,[{season:1,number:2},{season:1,number:3}]).shows[0].seasons,[{number:1,episodes:[{number:2},{number:3}]}]);
  let kept={clientId:"c",secret:"s",access:"vieux",refresh:"r",until:0},paths=[];
  const trakt=new Trakt(()=>kept,value=>{kept=value}),old=globalThis.fetch;
  try {
    globalThis.fetch=async(url,o)=>{paths.push(new URL(url).pathname);return paths.at(-1)==="/oauth/token"?Response.json({access_token:"neuf",refresh_token:"r2",expires_in:86400}):Response.json({},{status:o.headers.authorization==="Bearer neuf"?201:401});};
    await Promise.all([trakt.mark(item,[{season:1,number:2}],true),trakt.mark(item,[{season:1,number:2}],false)]);
    assert.deepEqual(paths.sort(),["/oauth/token","/sync/history","/sync/history/remove"]);
    kept.access="refusé";await assert.rejects(trakt.mark(item,[],true),/expiré/);assert.equal(trakt.connected,false);
  } finally {globalThis.fetch=old;}
});
test("listes Trakt : fiche au format de la page",()=>{
  const got=traktItem({title:"F",year:2020,ids:{tmdb:3},images:{poster:["media.trakt.tv/a.webp"]}},false);
  assert.deepEqual([got.tmdbId,got.type,got.poster],[3,"movie","https://media.trakt.tv/a.webp"]);assert.equal(traktItem({title:"F",ids:{}},false),null);
});
test("lecteur : la page copiée est celle de l'application PC",()=>{
  assert.deepEqual(outdated(),[],"Lancez npm run lecteur");
});
test("lecteur : sources triées, filtres et même groupe pour l'épisode suivant",async()=>{
  let end;const item={type:"series",imdbId:"tt1"},asked=[];
  const search=new StreamSearch({},item,{season:"1",number:"2"},(session,type,id,onResult,onStart)=>{
    asked.push(type,id);onStart([{id:"a",label:"A"},{id:"b",label:"B"}]);
    onResult({addon:"A",id:"a",streams:[{name:"x",title:"Film DTS",url:"https://a.example/1"},{name:"y",title:"ok",url:"https://a.example/2",behaviorHints:{bingeGroup:"g",videoSize:2254857830}}]});
    return new Promise(resolve=>{end=()=>{onResult({addon:"B",id:"b",error:"panne"});resolve();}});
  });
  assert.deepEqual(asked,["series","tt1:1:2"]);
  const media={addonId:"a",stream:{behaviorHints:{bingeGroup:"g"}}};
  assert.equal((await search.until(()=>search.sameGroup(media,null))).stream.name,"y","Trouvé avant la fin de la recherche");
  assert.equal(search.sameGroup({...media,addonId:"b"},null),undefined);
  end();await search.done;
  assert.deepEqual(search.groups,[{id:"a",label:"A",isLoading:false,hasError:false},{id:"b",label:"B",isLoading:false,hasError:true}]);
  const items=sourceItems(search,search.found[0].stream);
  assert.deepEqual(items.map(row=>[row.index,row.label,row.isCurrent,row.formattedSize]),[[1,"y",true,"TAILLE 2,1 Go"],[0,"x",false,""]]);
  assert.match(items[1].subtitle,/^À essayer : son DTS/);
  assert.equal(sizeLabel({}),"");
  assert.equal(themeState({name:"OCEAN"}).themeSelectedSurfaceColor,"rgba(30,136,229,0.24)");
});
test("paramètres : anciens réglages gardés, pages reliées et recherche",()=>{
  assert.deepEqual(migrate({subSize:"130",subColor:"#ffd700",subOffset:"3",speed:"2"}),{speed:"2",subFont:24,subText:"#FFFFD700",subBottom:70});
  assert.deepEqual(migrate({subFont:18}),{subFont:18});
  const listed=Object.values(CATEGORIES).flatMap(category=>category.groups.flatMap(([,ids])=>ids));
  for(const [id,page] of Object.entries(PAGES))assert.ok(CATEGORIES[page.parent]?listed.includes(id):PAGES[page.parent],id);
  assert.deepEqual(Object.values(CATEGORIES).map(category=>category.title),["Vous","Affichage","Médias","Services","Système"]);
  assert.ok(searchSettings(["thème"]).includes("apparence"));assert.deepEqual(searchSettings(["exoplayer"]),["lecteur"]);
});
