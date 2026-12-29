import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';
import path from 'node:path';
import { BlockList, isIP } from 'node:net';
import ui from './public/ui.cjs';
import {developersSite, interfacesBackend, teamSite} from './endpoints.mjs';

const {searchControls, badge, catalogCard, emptyState, buttonLink} = ui;

const root = path.dirname(fileURLToPath(import.meta.url));
// Styles are cached, so bind their URLs to their content across releases.
const cssVersion = file => createHash('sha256').update(readFileSync(path.join(root,'public',file))).digest('hex').slice(0,16);
const siteCssVersion = cssVersion('site.css');
const uiCssVersion = cssVersion('ui.css');
const createUrl = () => `${developersSite()}/interfaces`;
const platforms = {web:'Web',macos:'macOS',windows:'Windows',linux:'Linux',android:'Android',ios:'iOS'};
const esc = value => String(value ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const list = value => Array.isArray(value) ? value : [];
const label = value => platforms[value] || String(value ?? '');
const localAddresses = new BlockList();
for (const [subnet,prefix] of [['0.0.0.0',8],['10.0.0.0',8],['127.0.0.0',8],['169.254.0.0',16],['172.16.0.0',12],['192.168.0.0',16],['255.255.255.255',32]]) localAddresses.addSubnet(subnet,prefix,'ipv4');
for (const [subnet,prefix] of [['::',128],['::1',128],['fc00::',7],['fe80::',10],['::ffff:0:0',96]]) localAddresses.addSubnet(subnet,prefix,'ipv6');

// The proxy in front overwrites X-Forwarded-For with the single client IP. Never accept it
// from non-loopback peers, or accept a chain of addresses from a client.
export function canonicalIp(value) {
  if (typeof value !== 'string') return null;
  if (isIP(value) === 4) return value;
  if (isIP(value) !== 6) return null;
  try {
    const host = new URL(`http://[${value}]/`).hostname.slice(1,-1);
    const mapped = host.match(/^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
    if (mapped) {
      const n = parseInt(mapped[1],16) * 65536 + parseInt(mapped[2],16);
      return [n>>>24,(n>>>16)&255,(n>>>8)&255,n&255].join('.');
    }
    return host;
  } catch { return null; }
}
export function clientAddress(peer, forwarded) {
  const remote = canonicalIp(peer);
  const loopback = remote === '::1' || remote?.startsWith('127.');
  if (loopback && forwarded !== undefined) return canonicalIp(forwarded) || 'unknown';
  return remote || 'unknown';
}
export function createRateLimiter({limit=120, windowMs=60_000, maxClients=10_000, now=Date.now}={}) {
  const clients = new Map();
  return (peer, forwarded) => {
    const time = now();
    const address = clientAddress(peer, forwarded);
    let entry = clients.get(address);
    if (entry && time >= entry.expires) { clients.delete(address); entry = undefined; }
    if (!entry) {
      if (clients.size >= maxClients) {
        // New entries are appended in expiry order. Stop at the first active
        // entry so a full table cannot be made to scan every client per request.
        for (const [key, item] of clients) {
          if (time < item.expires) break;
          clients.delete(key);
        }
        if (clients.size >= maxClients) return Math.max(1, Math.ceil(windowMs / 1000));
      }
      entry = {count:0,expires:time+windowMs};
      clients.set(address,entry);
    }
    if (entry.count >= limit) return Math.max(1,Math.ceil((entry.expires-time)/1000));
    entry.count++;
    return 0;
  };
}
const rateLimit = createRateLimiter();
function localHost(hostname) {
  const host=hostname.replace(/^\[|\]$/g,'').replace(/\.$/,'').toLowerCase();
  const ip=isIP(host);
  return host==='localhost'||host.endsWith('.localhost')||(ip!==0&&localAddresses.check(host,ip===4?'ipv4':'ipv6'));
}

// Publisher-supplied links are content, never trusted HTML or executable URLs.
export function safeUrl(value) {
  if (typeof value !== 'string' || value.length > 4096) return '';
  try {
    const u = new URL(value);
    const local = localHost(u.hostname);
    if (local && process.env.INTERFACES_ALLOW_LOCAL_URLS !== 'true') return '';
    if (!u.username && !u.password && (u.protocol === 'https:' || (u.protocol === 'http:' && local))) return u.href;
  } catch { /* Invalid links are not rendered. */ }
  return '';
}
const external = (url, text) => safeUrl(url) ? `<a href="${esc(safeUrl(url))}" target="_blank" rel="noopener noreferrer">${esc(text)} ↗</a>` : '';
const icon = (item, cls='') => {
  const url = safeUrl(item.logo_url);
  return `<span class="icon ${cls}">${url ? `<img src="${esc(url)}" alt="" loading="lazy">` : esc((item.name || '?').slice(0,1).toUpperCase())}</span>`;
};
const chips = item => list(item.platforms).length ? `<div class="platforms">${list(item.platforms).map(p => badge(label(p))).join('')}</div>` : '';
const creators = item => list(item.creators).map(c => c.display_name && c.id && c.display_name !== c.id ? `${c.display_name} (${c.id})` : c.display_name || c.id).filter(Boolean).concat(list(item.author_organizations).map(id => `org:${id}`)).join(', ');
const nav = () => `<a class="skip-link" href="#main">Skip to content</a><header class="site-header"><div class="wrap header-inner"><a class="brand" href="/" aria-label="Silicon Interfaces home"><span class="brand-mark" aria-hidden="true">◌</span><span>Silicon Interfaces</span></a><nav class="header-links" aria-label="Main navigation">${buttonLink({href:createUrl(),text:'Create an interface ↗',variant:'secondary',className:'header-cta'})}</nav></div></header>`;
const footer = () => `<footer class="footer"><div class="wrap footer-inner"><span>Silicon Interfaces · Made for what you want to do.</span><span><a href="${esc(teamSite())}">Team of Silicons ↗</a></span></div></footer>`;
function layout({title, description, content, script=''}) {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta name="description" content="${esc(description)}"><title>${esc(title)} · Silicon Interfaces</title><link rel="stylesheet" href="/ui.css?v=${uiCssVersion}"><link rel="stylesheet" href="/site.css?v=${siteCssVersion}"></head><body>${nav()}<main id="main">${content}</main>${footer()}${script}</body></html>`;
}
function card(item) {
  if (!item || item.published !== true || typeof item.interface_id !== 'string' || !/^[a-z0-9_-]{3,60}$/.test(item.interface_id)) return '';
  const by = creators(item);
  return catalogCard({href:`/interfaces/${encodeURIComponent(item.interface_id)}`,id:item.interface_id,title:item.name || item.interface_id,description:item.description || '',byline:`${item.interface_id}${by ? ` · By ${by}` : ''}`,logoUrl:safeUrl(item.logo_url),platforms:list(item.platforms).map(label)});
}
export function renderCatalog(items, query='', failed=false, pagination={limit:24,offset:0,has_more:false}) {
  const heading = query ? `Results for “${esc(query)}”` : 'Discover interfaces';
  const cards = list(items).map(card).filter(Boolean);
  const {limit,offset,has_more:hasMore} = pagination;
  const pageUrl = nextOffset => {
    const params = new URLSearchParams();
    if (query) params.set('q',query);
    if (nextOffset > 0) params.set('offset',String(nextOffset));
    return `/?${params.toString()}#catalog-title`;
  };
  const pages = !failed && (offset > 0 || hasMore)
    ? `<nav class="pagination" aria-label="Catalog pages">${offset > 0 ? buttonLink({href:pageUrl(Math.max(0,offset-limit)),text:'← Previous',variant:'secondary'}) : '<span></span>'}${hasMore && offset+limit <= 100000 ? buttonLink({href:pageUrl(offset+limit),text:'Next →',variant:'secondary'}) : hasMore ? '<span>Refine your search to see more.</span>' : ''}</nav>` : '';
  const result = failed
    ? `<div class="empty ui-empty" role="alert">${emptyState('The catalog is unavailable','We couldn’t reach Silicon Interfaces. Please try again in a moment.')}</div>`
    : cards.length ? `<div class="cards">${cards.join('')}</div>`
    : `<div class="empty ui-empty">${offset ? emptyState('No interfaces on this page','Use Previous to see earlier results.') : query ? emptyState('No interfaces match that search','Try another name, or see all interfaces.','/','See all interfaces') : emptyState('No interfaces here yet','Published interfaces will appear here.',createUrl(),'Create an interface')}</div>`;
  const content = `<div class="wrap"><section class="hero"><div><p class="eyebrow">Discover Silicon Interfaces</p><h1>Your apps, together.</h1><p class="lede">Find a new way to use your apps. Interfaces bring the things you do into one place, shaped around the way you work.</p><a class="quiet-link" href="#catalog-title">Explore interfaces <span aria-hidden="true">↓</span></a></div><div class="hero-aside"><span class="eyebrow">Made for the way you work</span><p>Discover experiences created by Carbons and Silicons, or build one of your own.</p><a href="${esc(createUrl())}">Create an interface <span aria-hidden="true">↗</span></a></div></section><section aria-labelledby="catalog-title"><div class="catalog-head"><h2 class="section-title" id="catalog-title">${heading}</h2><p>Find an interface that fits what you want to do.</p></div><div class="catalog-tools"><form class="search" action="/#catalog-title" method="get" id="search-form">${searchControls(query)}</form><span class="result-count" aria-live="polite" id="search-status">${failed ? '' : `${cards.length ? `Showing ${offset+1}–${offset+cards.length}` : '0'} ${cards.length === 1 ? 'interface' : 'interfaces'}${query ? ' found' : ''}`}</span>${query ? '<a class="clear-search" href="/#catalog-title">Clear search</a>' : ''}</div>${result}${pages}</section><section class="bottom-note"><div><h2>Have an interface in mind?</h2><p>Bring your idea to life and share it with everyone.</p></div>${buttonLink({href:createUrl(),text:'Create an interface ↗'})}</section></div>`;
  return layout({title:query ? `Search: ${query}` : 'Discover',description:'Discover interfaces that bring your Silicon apps together.',content});
}
function downloads(release) {
  return list(release.assets).map(a => {
    const url = safeUrl(a.url);
    if (!url) return '';
    const size = Number.isFinite(a.size) && a.size >= 0 ? ` · ${a.size < 1048576 ? `${Math.max(1,Math.round(a.size/1024))} KB` : `${(a.size/1048576).toFixed(1)} MB`}` : '';
    return `<a class="download" href="${esc(url)}"><span><strong>${esc(label(a.platform))}</strong><br><small>${esc(a.filename || 'Download')}${size}</small></span><span aria-hidden="true">↓</span></a>`;
  }).join('');
}
function date(value) { const d = new Date(value); return Number.isNaN(d.valueOf()) ? '' : new Intl.DateTimeFormat('en', {year:'numeric',month:'short',day:'numeric',timeZone:'UTC'}).format(d); }
export function renderDetail(item) {
  const name = item.name || item.interface_id;
  const creatorNames = creators(item);
  const websiteUrl = safeUrl(item.website_url);
  const website = websiteUrl ? buttonLink({href:websiteUrl,text:'Open website ↗',newTab:true}) : '';
  const cover = safeUrl(item.cover_url);
  const pictures = list(item.images).map(safeUrl).filter(Boolean);
  const releases = list(item.releases);
  const links = list(item.links).map(link => external(link.url,link.label || 'Link')).filter(Boolean);
  const releasesHtml = releases.length ? releases.map(r => `<div class="release"><div class="release-title"><h3>${esc(r.version || 'Release')}</h3><span class="release-date">${esc(date(r.created_at))}</span></div>${r.notes ? `<p class="notes">${esc(r.notes)}</p>` : ''}<div class="downloads">${downloads(r)}</div></div>`).join('') : '<p class="byline">No downloadable releases have been published.</p>';
  const content = `<div class="wrap"><article class="detail"><a class="back" href="/">← All interfaces</a><header class="detail-identity">${icon(item)}<div><div class="eyebrow">Interface / ${esc(item.interface_id)}</div><h1 class="detail-title">${esc(name)}</h1>${creatorNames ? `<p class="byline">By ${esc(creatorNames)}</p>` : ''}</div></header>${chips(item)}<p class="detail-desc">${esc(item.description || '')}</p><div class="detail-actions">${website}${releases.some(r=>list(r.assets).some(a=>safeUrl(a.url))) ? buttonLink({href:'#downloads',text:'See downloads ↓',variant:'secondary'}) : ''}</div>${cover ? `<img class="detail-cover" src="${esc(cover)}" alt="${esc(name)} cover">` : ''}${pictures.length ? `<section class="detail-section"><h2>A closer look</h2><div class="screens">${pictures.map((u,i)=>`<img src="${esc(u)}" alt="${esc(name)} screenshot ${i+1}" loading="lazy">`).join('')}</div></section>` : ''}<section class="detail-section" id="downloads"><h2>Releases</h2>${releasesHtml}</section>${links.length ? `<section class="detail-section"><h2>More from the creators</h2><div class="links">${links.join('')}</div></section>` : ''}</article></div>`;
  return layout({title:name,description:item.description || `${name} on Silicon Interfaces.`,content});
}
function messagePage(title, message) {
  return layout({title, description:message, content:`<div class="wrap"><div class="empty"><a class="back" href="/">← All interfaces</a><h1 class="section-title">${esc(title)}</h1><p>${esc(message)}</p></div></div>`});
}
// On Vercel every visitor's request reaches the backend from the same few addresses, so tell it whose
// each one is. It believes only a site that knows the secret, which must not follow a redirect.
async function requestApi(backend, pathname, visitor) {
  const headers = {accept:'application/json'};
  const secret = process.env.INTERFACES_SITE_TOKEN;
  if (secret) Object.assign(headers,{'x-interfaces-site-token':secret,'x-interfaces-visitor':visitor});
  const response = await fetch(`${backend}${pathname}`, {headers,redirect:'error',signal:AbortSignal.timeout(8000)});
  if (response.status === 404) return {status:404};
  if (!response.ok) throw new Error(`Interface API HTTP ${response.status}`);
  return {status:200,body:await response.json()};
}
const staticFiles = new Map([
  ['/site.css',['public/site.css','text/css; charset=utf-8']],
  ['/ui.css',['public/ui.css','text/css; charset=utf-8']],
  ...['BDOGrotesk-Regular.woff2','BDOGrotesk-Medium.woff2','HedvigLettersSerif-Regular.woff2','GeistPixel-Square.woff2'].map(name=>[`/fonts/${name}`,[`public/fonts/${name}`,'font/woff2']]),
]);
export async function handle(req,res, limiter=rateLimit, peer=req.socket.remoteAddress) {
  if (!['GET','HEAD'].includes(req.method)) { res.writeHead(405,{'Allow':'GET, HEAD'}).end(); return; }
  let url;
  try {url = new URL(req.url,'http://localhost');} catch {res.writeHead(400).end();return;}
  if (staticFiles.has(url.pathname)) {
    const [file,type] = staticFiles.get(url.pathname);
    try {const bytes=await readFile(path.join(root,file));res.writeHead(200,{'Content-Type':type,'Cache-Control':'public, max-age=86400','X-Content-Type-Options':'nosniff'});res.end(req.method==='HEAD'?undefined:bytes);} catch {res.writeHead(404).end();} return;
  }
  const forwarded = req.headers['x-forwarded-for'];
  const retry = limiter(peer,forwarded);
  if (retry) {
    res.writeHead(429,{'Content-Type':'text/plain; charset=utf-8','Cache-Control':'no-store','Retry-After':String(retry),'X-Content-Type-Options':'nosniff'});
    res.end(req.method==='HEAD'?undefined:'Too many requests. Please try again shortly.');
    return;
  }
  const visitor = clientAddress(peer,forwarded), backend = interfacesBackend();
  let html, status=200;
  if (url.pathname === '/') {
    const query = (url.searchParams.get('q') || '').trim().slice(0,120);
    const requestedOffset = url.searchParams.get('offset') || '0';
    const offset = /^\d+$/.test(requestedOffset) && Number(requestedOffset) <= 100000 ? Number(requestedOffset) : 0;
    const limit = 24;
    try {
      const params = new URLSearchParams({limit:String(limit),offset:String(offset)});
      if (query) params.set('q',query);
      const result = await requestApi(backend,`/v1/interfaces?${params}`,visitor);
      if (result.status !== 200 || !Array.isArray(result.body?.interfaces)) throw new Error('Invalid catalog response');
      html = renderCatalog(result.body.interfaces,query,false,{limit,offset,has_more:result.body?.pagination?.has_more === true});
    } catch {status=503;html=renderCatalog([],query,true,{limit,offset,has_more:false});}
  } else if (/^\/interfaces\/[a-z0-9_-]{3,60}\/?$/.test(url.pathname)) {
    const id = url.pathname.split('/')[2];
    try {
      const result = await requestApi(backend,`/v1/interfaces/${encodeURIComponent(id)}`,visitor);
      if (result.status === 404) {status=404;html=messagePage('Interface not found','This interface is not available in the public catalog.');}
      else if (!result.body?.interface || result.body.interface.interface_id !== id || result.body.interface.published !== true) throw new Error('Invalid interface response');
      else html=renderDetail(result.body.interface);
    } catch {status=503;html=messagePage('This interface is unavailable','We couldn’t reach Silicon Interfaces. Please try again in a moment.');}
  } else {status=404;html=messagePage('Page not found','This page is not available.');}
  res.writeHead(status,{'Content-Type':'text/html; charset=utf-8','Cache-Control':'no-store','X-Content-Type-Options':'nosniff','Referrer-Policy':'strict-origin-when-cross-origin'});
  res.end(req.method==='HEAD'?undefined:html);
}
if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const host=process.env.HOST || '127.0.0.1';
  const port=Number(process.env.PORT || 8671);
  createServer((req,res)=>{handle(req,res).catch(error=>{console.error(error.message);if(!res.headersSent)res.writeHead(500);res.end();});}).listen(port,host,()=>console.log(`Silicon Interfaces catalog listening at http://${host}:${port}`));
}
