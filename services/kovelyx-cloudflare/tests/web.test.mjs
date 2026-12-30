import assert from "node:assert/strict";
import {test} from "node:test";
import {addonUrl,arrangeCollections,compatibility,discoverQuery,flatten,normalizeLanguage,pickFile,sortItems,supportsStream} from "../public/web/core.js";
import {buildBttr,parseBttr,posterFor,posterIds,resolvePoster} from "../public/web/posters.js";
import {adaptive,chooseEngine,externalLink} from "../public/web/player.js";

// Navigateur type Chrome récent : MKV et HEVC oui, Dolby non.
const chrome=type=>!/ec-3|ac-3/.test(type);
const none=()=>false;
test("compatibilité : son, vidéo et conteneur illisibles sont signalés",()=>{
  assert.equal(compatibility("Film.2024.1080p.WEB.DDP5.1.H264.mkv",chrome).level,2);
  assert.equal(compatibility("Film.2024.1080p.WEB.DD+5.1.H264.mkv",chrome).level,2);
  assert.equal(compatibility("Film.2024.BluRay.DTS-HD.MA.5.1.x264.mkv",()=>true).level,2);
  assert.equal(compatibility("Film 2160p TrueHD Atmos x265.mkv",()=>true).level,2);
  assert.match(compatibility("Film.1080p.x265.AAC.mp4",none).label,/HEVC/);
  assert.match(compatibility("Film.1080p.x264.AAC.mkv",none).label,/MKV/);
  assert.equal(compatibility("Film.DVDRip.XviD.avi",()=>true).level,2);
  assert.equal(compatibility("Film.1080p.WEB.x264.AAC.mp4",none).level,0);
  assert.equal(compatibility("Film.1080p.WEB.x264.mkv",chrome).level,1);
  assert.equal(compatibility("Addams Family 1991.mp4",none).level,0,"Un titre n'est pas un codec");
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
