import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';

const fixture = {
  interface_id:'potato', name:'Potato <script>alert(1)</script>', description:'A useful interface.', published:true,
  kind:'trusted', logo_url:'https://cdn.example.test/logo.png', cover_url:'https://cdn.example.test/cover.png',
  images:['https://cdn.example.test/screen.png'], platforms:['web','macos'], website_url:'https://potato.example.test/',
  creators:[{uuid:'abc',id:'c:alice',display_name:'Alice'}], links:[{label:'Documentation',url:'https://example.test/docs'}],
  releases:[{version:'1.0.0',created_at:'2026-11-04T00:00:00Z',notes:'Initial release',assets:[{platform:'macos',url:'https://cdn.example.test/potato.zip',filename:'potato.zip',size:2048}]}]
};

test('public catalog fetches live API data and handles discovery failures', async t => {
  let apiMode='ok', receivedQuery, receivedOffset, receivedLimit, receivedHeaders;
  const api = createServer((req,res) => {
    const url = new URL(req.url, 'http://localhost'); receivedQuery=url.searchParams.get('q'); receivedOffset=url.searchParams.get('offset'); receivedLimit=url.searchParams.get('limit'); receivedHeaders=req.headers;
    if (apiMode === 'redirect') {res.writeHead(302,{location:'/v1/interfaces'}).end();return;}
    if (apiMode === 'failure') {res.writeHead(500).end();return;}
    res.setHeader('content-type','application/json');
    if (url.pathname === '/v1/interfaces') res.end(JSON.stringify(apiMode === 'invalid' ? {wrong:[]} : {interfaces:apiMode === 'empty' ? [] : [fixture,{...fixture,interface_id:'draft',published:false}],pagination:{has_more:apiMode === 'pages'}}));
    else if (url.pathname === '/v1/interfaces/potato') res.end(JSON.stringify({interface:fixture}));
    else res.writeHead(404).end();
  });
  api.listen(0,'127.0.0.1');await once(api,'listening');
  process.env.SILICON_INTERFACES_BACKEND_URL=`http://127.0.0.1:${api.address().port}`;
  const {handle,safeUrl,renderDetail,clientAddress,createRateLimiter} = await import('./server.mjs');
  const site=createServer(handle);site.listen(0,'127.0.0.1');await once(site,'listening');
  t.after(()=>{site.close();api.close();});
  const base=`http://127.0.0.1:${site.address().port}`;
  await t.test('listing escapes publisher content and omits drafts and kind', async()=>{
    const response=await fetch(base);const body=await response.text();
    assert.equal(response.status,200);assert.match(body,/potato/);assert.match(body,/Alice/);assert.match(body,/&lt;script&gt;/);assert.doesNotMatch(body,/<script>alert\(1\)<\/script>/);assert.doesNotMatch(body,/trusted/);assert.doesNotMatch(body,/interfaces\/draft/);
    const listing=body.match(/<a class="catalog-card" href="\/interfaces\/potato" aria-label="([^"]+)">([\s\S]*?)<\/a>/);
    assert.ok(listing);assert.match(listing[1],/^Potato .*potato$/);assert.match(listing[2],/<article/);assert.doesNotMatch(listing[2],/<(?:a|button)\b/);
  });
  await t.test('search forwards the query and safely echoes it', async()=>{
    const q='"><script>foo</script>';const body=await (await fetch(`${base}/?q=${encodeURIComponent(q)}`)).text();
    assert.equal(receivedQuery,q);assert.doesNotMatch(body,/<script>foo<\/script>/);assert.match(body,/&lt;script&gt;foo/);
  });
  await t.test('catalog forwards bounded paging and preserves search in page links', async()=>{
    apiMode='pages';
    let body=await (await fetch(`${base}/?q=potato`)).text();
    assert.equal(receivedLimit,'24');assert.equal(receivedOffset,'0');
    assert.match(body,/Next →/);assert.match(body,/q=potato&amp;offset=24#catalog-title/);assert.doesNotMatch(body,/← Previous/);
    body=await (await fetch(`${base}/?q=potato&offset=24`)).text();
    assert.equal(receivedOffset,'24');assert.match(body,/← Previous/);assert.match(body,/q=potato#catalog-title/);assert.match(body,/offset=48#catalog-title/);
    await fetch(`${base}/?offset=999999999`);assert.equal(receivedOffset,'0');
    apiMode='ok';
  });
  await t.test('trusted proxy address, bounded client state, and window limits', async()=>{
    assert.equal(clientAddress('127.0.0.1','203.0.113.10'),'203.0.113.10');
    assert.equal(clientAddress('::ffff:127.0.0.1','2001:0db8::1'),'2001:db8::1');
    assert.equal(clientAddress('198.51.100.10','203.0.113.10'),'198.51.100.10');
    assert.equal(clientAddress('127.0.0.1','203.0.113.10, 203.0.113.11'),'unknown');
    assert.equal(clientAddress('127.0.0.1','invalid'),'unknown');
    let clock=0;
    const limiter=createRateLimiter({limit:2,windowMs:5000,maxClients:2,now:()=>clock});
    assert.equal(limiter('127.0.0.1','203.0.113.10'),0);
    assert.equal(limiter('127.0.0.1','203.0.113.10'),0);
    assert.equal(limiter('127.0.0.1','203.0.113.10'),5);
    assert.equal(limiter('127.0.0.1','203.0.113.11'),0);
    assert.equal(limiter('127.0.0.1','203.0.113.12'),5); // refuse a new client while full
    clock=5001;assert.equal(limiter('127.0.0.1','203.0.113.12'),0);
  });
  await t.test('catalog sends 429 and Retry-After while static assets remain available', async()=>{
    const limiter=createRateLimiter({limit:1,windowMs:10_000,maxClients:2});
    const limited=createServer((req,res)=>handle(req,res,limiter));limited.listen(0,'127.0.0.1');await once(limited,'listening');
    try {
      const url=`http://127.0.0.1:${limited.address().port}`;
      const headers={'x-forwarded-for':'203.0.113.25'};
      assert.equal((await fetch(url,{headers})).status,200);
      const denied=await fetch(url,{headers});assert.equal(denied.status,429);assert.equal(denied.headers.get('retry-after'),'10');
      assert.equal((await fetch(`${url}/site.css`,{headers})).status,200);
      const uiCss=await fetch(`${url}/ui.css`,{headers});assert.equal(uiCss.status,200);assert.match(uiCss.headers.get('content-type'),/^text\/css/);
      assert.equal((await fetch(url,{headers:{'x-forwarded-for':'203.0.113.26'}})).status,200);
    } finally {limited.close();}
  });
  await t.test('the Vercel entry serves the same pages and names its visitor only with the secret', async()=>{
    const {default:entry} = await import('./api/index.mjs');
    const vercel=createServer(entry);vercel.listen(0,'127.0.0.1');await once(vercel,'listening');
    const url=`http://127.0.0.1:${vercel.address().port}`, headers={'x-forwarded-for':'203.0.113.40'};
    try {
      let response=await fetch(`${url}/?q=potato`,{headers});
      assert.equal(response.status,200);assert.match(await response.text(),/interfaces\/potato/);assert.equal(receivedQuery,'potato');
      assert.equal(receivedHeaders['x-interfaces-visitor'],undefined);assert.equal(receivedHeaders['x-interfaces-site-token'],undefined);
      process.env.INTERFACES_SITE_TOKEN='fixture-site-token';
      response=await fetch(`${url}/interfaces/potato`,{headers});const body=await response.text();
      assert.equal(response.status,200);assert.doesNotMatch(body,/fixture-site-token/);
      assert.equal(receivedHeaders['x-interfaces-visitor'],'203.0.113.40');assert.equal(receivedHeaders['x-interfaces-site-token'],'fixture-site-token');
      apiMode='redirect';assert.equal((await fetch(url,{headers})).status,503);
    } finally {delete process.env.INTERFACES_SITE_TOKEN;apiMode='ok';vercel.close();}
  });
  await t.test('addresses are read for every page, and only https leaves this computer', async()=>{
    const {interfacesBackend,developersSite,teamSite} = await import('./endpoints.mjs');
    assert.equal(teamSite(),'https://teamofsilicons.com');assert.equal(developersSite(),'https://developers.teamofsilicons.com');
    const backend=process.env.SILICON_INTERFACES_BACKEND_URL;assert.equal(interfacesBackend(),backend);
    try {
      process.env.SILICON_DEVELOPERS_URL='https://developers.example.com/';
      const page=await (await fetch(base)).text();
      assert.equal(page.match(/href="https:\/\/developers\.example\.com\/interfaces"/g).length,3);assert.doesNotMatch(page,/developers\.teamofsilicons\.com/);
      for (const bad of ['http://backend.example.com','https://me:hunter2@example.com','https://example.com?a=hunter2','example.com']) {
        process.env.SILICON_INTERFACES_BACKEND_URL=bad;
        assert.throws(interfacesBackend,error=>error.message.startsWith('SILICON_INTERFACES_BACKEND_URL must be') && !error.message.includes('hunter2'));
      }
      delete process.env.SILICON_INTERFACES_BACKEND_URL;assert.equal(interfacesBackend(),'https://backend.interfaces.teamofsilicons.com');
    } finally {delete process.env.SILICON_DEVELOPERS_URL;process.env.SILICON_INTERFACES_BACKEND_URL=backend;}
  });
  await t.test('detail shows real images, website, release and download', async()=>{
    const response=await fetch(`${base}/interfaces/potato`);const body=await response.text();
    assert.equal(response.status,200);for (const expected of ['screen.png','cover.png','potato.zip','1.0.0','macOS','Alice','potato.example.test']) assert.ok(body.includes(expected),expected);assert.doesNotMatch(body,/trusted/);
  });
  await t.test('unknown, empty and unavailable states are distinguished', async()=>{
    assert.equal((await fetch(`${base}/interfaces/missing`)).status,404);
    apiMode='empty';let response=await fetch(base);assert.equal(response.status,200);assert.match(await response.text(),/No interfaces here yet/);
    apiMode='invalid';response=await fetch(base);assert.equal(response.status,503);assert.match(await response.text(),/catalog is unavailable/);
    apiMode='failure';response=await fetch(`${base}/interfaces/potato`);assert.equal(response.status,503);assert.match(await response.text(),/unavailable/);
  });
  await t.test('Silicon UI search and empty state render usable native controls', async()=>{
    apiMode='empty';
    const html=await (await fetch(`${base}/?q=missing`)).text();
    assert.match(html,/<link rel="stylesheet" href="\/ui\.css\?v=[a-f0-9]{16}">/);
    assert.match(html,/<link rel="stylesheet" href="\/site\.css\?v=[a-f0-9]{16}">/);
    assert.match(html,/<label[^>]+for="q">Search interfaces<\/label>/);
    assert.match(html,/<input[^>]+type="search"[^>]+name="q"[^>]+value="missing"/);
    assert.match(html,/<button[^>]+type="submit"/);
    assert.match(html,/No interfaces match that search/);
    assert.match(html,/<a[^>]+href="\/"[^>]*>(?:<span[^>]*>)*See all interfaces(?:<\/span>)*<\/a>/);
    apiMode='ok';
  });
  await t.test('rejects unsafe URLs and serves local typeface assets', async()=>{
    assert.equal(safeUrl('javascript:alert(1)'),'');assert.equal(safeUrl('https://user:pass@example.test'),'');assert.equal(safeUrl('http://evil.test'),'');
    for(const url of ['http://127.0.0.1:8670/file','https://localhost/file','https://x.localhost/file','https://10.0.0.1/file','https://[::1]/file','https://[::ffff:7f00:1]/file']) assert.equal(safeUrl(url),'',url);
    const localListing=renderDetail({...fixture,logo_url:'https://localhost/logo',cover_url:'https://10.0.0.1/cover',images:['http://127.0.0.1:8670/image'],website_url:'https://localhost/open',links:[{label:'local',url:'https://localhost/link'}]});
    assert.doesNotMatch(localListing,/localhost|127\.0\.0\.1|10\.0\.0\.1/);
    process.env.INTERFACES_ALLOW_LOCAL_URLS='true';assert.equal(safeUrl('http://127.0.0.1:8670/file'),'http://127.0.0.1:8670/file');delete process.env.INTERFACES_ALLOW_LOCAL_URLS;
    const font=await fetch(`${base}/fonts/BDOGrotesk-Regular.woff2`);assert.equal(font.status,200);assert.equal(font.headers.get('content-type'),'font/woff2');
  });
});
