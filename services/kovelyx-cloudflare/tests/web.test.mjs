import assert from "node:assert/strict";
import {test} from "node:test";
import {addonUrl,arrangeCollections,compatibility,discoverQuery,flatten,normalizeLanguage,pickFile,sortItems,supportsStream} from "../public/web/core.js";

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
