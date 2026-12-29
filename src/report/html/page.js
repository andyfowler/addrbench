/* report.html: draws the report from the JSON in the page (html.rs says what is in it).
   ?geocoder=<name> shows one geocoder of several; a report of one shows itself that way. */
'use strict';

/* ---------- elements ---------- */
const $ = (selector, root = document) => root.querySelector(selector);
// h('div.a.b', {attributes}, children...): the attributes may be left out; null and false are skipped
function h(tag, attrs, ...kids) {
  const [name, ...classes] = tag.split('.');
  const el = document.createElement(name);
  if (classes.length) el.className = classes.join(' ');
  if (attrs && (attrs.nodeType || Array.isArray(attrs) || typeof attrs !== 'object')) {
    kids.unshift(attrs);
    attrs = null;
  }
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'style') el.style.cssText = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  el.append(...kids.flat(9).filter((x) => x != null && x !== false));
  return el;
}
function svg(tag, attrs = {}, ...kids) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [k, v] of Object.entries(attrs)) if (v != null) el.setAttribute(k, v);
  el.append(...kids.flat(9).filter((x) => x != null));
  return el;
}

/* ---------- data ---------- */
const read = (id) => JSON.parse($('#' + id).textContent);
const D = read('report');
const WORLD = read('world');
const NAMES = read('countries');
const QUERY = new URLSearchParams(location.search);
const MIN = D.min_group;

// what each corpus is: short name, contents, publisher, address
const CORPUS = {
  atp: ['alltheplaces', 'Store and branch locations from company websites', 'All The Places', 'https://www.alltheplaces.xyz/'],
  fsq: ['foursquare', 'Restaurants, shops, offices and other places', 'Foursquare Open Source Places', 'https://opensource.foursquare.com/os-places/'],
  lei: ['gleif', 'Registered company headquarters', 'GLEIF company register', 'https://www.gleif.org/'],
  uls: ['fcc', 'US amateur radio licence holders', 'FCC Universal Licensing System', 'https://catalog.data.gov/dataset/fcc-universal-licensing-system-uls'],
  ppp: ['ppp', 'US businesses with Paycheck Protection loans', 'US Small Business Administration', 'https://data.sba.gov/dataset/ppp-foia'],
  openalex: ['openalex', 'Addresses that authors type into the affiliation lines of scholarly papers', 'OpenAlex', 'https://openalex.org/'],
  uspto: ['uspto', "Owners' addresses on US trademark filings, from companies and individuals", 'US Patent and Trademark Office', 'https://www.uspto.gov/'],
};
const SRC = {};
for (const b of D.batches) {
  const [short, contents, publisher, url] = CORPUS[b.corpus] || [b.corpus];
  const only = D.batches.filter((x) => x.corpus === b.corpus).length === 1;
  SRC[b.id] = {
    b, contents, publisher, url,
    name: only ? short : `${short} (${b.id})`,
    located: b.reference !== 'none',
    open: b.class === 'open',
    rows: Object.fromEntries(b.country_rows.map((c) => [c.country, c.rows])),
  };
}
const SOURCES = D.batches.map((b) => b.id);

const accuracy = (k, sys, form) => D.accuracy.find((a) => a.batch === k && a.system === sys && a.form === form);
// the form the results are for: one line, else the first one sent
const primary = (k, sys) => accuracy(k, sys, 'line') || D.accuracy.find((a) => a.batch === k && a.system === sys);

// a geocoder keeps its colour everywhere; past the eighth they are grey and told apart by name
const COLORS = ['#338ced', '#e76624', '#00a888', '#d28e05', '#e24d8b', '#0aac23', '#9887ef', '#eb6263'];
const GEOCODERS = D.systems
  .map((s, i) => ({ ...s, id: s.name, label: s.name[0].toUpperCase() + s.name.slice(1), c: COLORS[i] || '#8b95a3' }));
const scoredOnes = GEOCODERS.filter((s) => SOURCES.some((k) => primary(k, s.id)));
const OPENED = scoredOnes.length > 1 ? scoredOnes.find((s) => s.id === QUERY.get('geocoder')) : null;
const SYS = OPENED ? [OPENED] : scoredOnes;
const ONE = SYS.length === 1;
const S1 = SYS[0];
const shown = (name) => (OPENED ? name === OPENED.id : true);

// the sources with results, those with locations, those without, and the ones a first look is at
const ORDER = SOURCES.filter((k) => SYS.some((s) => primary(k, s.id)));
const LOCATED = ORDER.filter((k) => SRC[k].located);
const CLAIMED = ORDER.filter((k) => !SRC[k].located);
const FIRST = LOCATED.length ? LOCATED : CLAIMED;
const OPEN = ORDER.filter((k) => SRC[k].open);
const CLOSED = ORDER.filter((k) => !SRC[k].open);
const names = (ks) => ks.map((k) => SRC[k].name);
const FIRST_NAME = names(FIRST).join(' + ');
// the sources every geocoder shown has results for, so that All and Any result compare like with like
const SHARED = ORDER.filter((k) => SYS.every((s) => primary(k, s.id)));
const LEFT = ORDER.filter((k) => !SHARED.includes(k));
const listed = (ks) => new Intl.ListFormat('en-GB').format(names(ks));
// what the hero opens on: All, if it has more than the first look
const HERO = SHARED.some((k) => !FIRST.includes(k)) ? SHARED : FIRST;

// counts per source, country and geocoder, in the order html.rs writes them
const FIELDS = ['n', 'answered', 'level', 'house', 'ref', 'refAnswered', 'd100', 'd1k', 'd10k', 'wrong'];
const CUBE = {};
for (const [batch, system, country, ...values] of D.counts) {
  if (batch == null || system == null) continue;
  const byCountry = (CUBE[SOURCES[batch]] ||= {});
  (byCountry[country] ||= {})[D.systems[system].name] = values;
}
// a choice of country: '' every country, 'XX' that one, '-XX' every country but that one
const inCountry = (c, cc) => !cc || (cc[0] === '-' ? c !== cc.slice(1) : c === cc);
// one geocoder's result over some sources and, if given, a choice of country
function result(sys, ks, cc) {
  const t = FIELDS.map(() => 0);
  for (const k of ks)
    for (const c of Object.keys(CUBE[k] || {}).filter((c) => inCountry(c, cc)))
      CUBE[k][c][sys]?.forEach((v, i) => (t[i] += v));
  const r = Object.fromEntries(FIELDS.map((f, i) => [f, t[i]]));
  const of = (x, n) => (n ? x / n : NaN);
  return {
    n: r.n, ref: r.ref,
    // shares of the addresses with a location
    p100: of(r.d100, r.ref), p1k: of(r.d1k, r.ref), near: of(r.d1k - r.d100, r.ref), far: of(r.refAnswered - r.d1k, r.ref),
    none: of(r.ref - r.refAnswered, r.ref), over10: of(r.refAnswered - r.d10k, r.ref),
    // shares of all addresses
    any: of(r.answered, r.n), house: of(r.house, r.n), broader: of(r.answered - r.level, r.n), doubtful: of(r.level - r.house, r.n),
    noAnswer: of(r.n - r.answered, r.n), wrong: of(r.wrong, r.n),
  };
}
// geocoders in the order the hero opens with, by its first figure
const LEAD = HERO.every((k) => SRC[k].located) ? 'p100' : 'house';
SYS.sort((a, b) => (result(b.id, HERO)[LEAD] || 0) - (result(a.id, HERO)[LEAD] || 0));

const volume = (cc, ks = ORDER) => ks.reduce((t, k) => t + (SRC[k].rows[cc] || 0), 0);
const countriesOf = (ks) => [...new Set(ks.flatMap((k) => Object.keys(SRC[k].rows)))].filter(Boolean);
const COUNTRIES = countriesOf(ORDER);

/* ---------- numbers and names as text ---------- */
const bad = (x) => x == null || Number.isNaN(x);
const pc = (x, digits = 0) => (bad(x) ? '–' : x > 0 && x < 0.005 && !digits ? '<1%' : (x * 100).toFixed(digits) + '%');
const pc1 = (x) => pc(x, 1);
const pct = (x) => (x >= 0.995 && x < 1 ? '>99%' : pc(x)); // never rounded up to 100%
const nf = (x) => Math.round(x).toLocaleString('en-US');
const ms = (x) => (bad(x) ? '–' : x < 10 ? x.toFixed(1) + ' ms' : nf(x) + ' ms');
const dist = (x) => (bad(x) ? '–' : x < 1000 ? Math.round(x) + ' m' : x < 10000 ? (x / 1000).toFixed(1).replace('.0', '') + ' km' : nf(x / 1000) + ' km');
const size = (x) => (x < 1e6 ? Math.ceil(x / 1e3) + ' kB' : nf(x / 1e6) + ' MB');
const addresses = (n) => nf(n) + (n === 1 ? ' address' : ' addresses');
const cname = (c) => NAMES[c] || c || 'Not given';
const byName = (a, b) => cname(a).localeCompare(cname(b));
const unique = (a) => [...new Set(a)];
const LEVEL = { address: 'House', parcel: 'Land parcel', interpolated: 'House, estimated', street: 'Street', postcode: 'Postcode', locality: 'Town', region: 'Region', country: 'Country', unknown: 'Other' };
const PROBLEM = { no_answer: 'No answer', wrong_country: 'Wrong country', over_10km: 'Over 10 km', over_100m: '100 m to 10 km' };
const DATA = { openstreetmap: 'OpenStreetMap', openaddresses: 'OpenAddresses', tiger: 'TIGER', nad: 'NAD', geonames: 'GeoNames', whosonfirst: "Who's On First" };
// a release as a date: 2026-12-05-13-32-33, 20261212-1600 and 240930 are all dates
function release(id) {
  const d = /^(\d{4})-?(\d\d)-?(\d\d)(\D|$)/.exec(id) || /^(\d\d)(\d\d)(\d\d)$/.exec(id);
  return d ? `${d[1].length === 2 ? '20' + d[1] : d[1]}-${d[2]}-${d[3]}` : id;
}

/* ---------- the card that follows the pointer ---------- */
const tip = h('div', { id: 'tip', role: 'status' });
function tipOn(e, make) {
  tip.replaceChildren(...[make()].flat().filter(Boolean));
  tip.style.display = 'block';
  const r = tip.getBoundingClientRect();
  const x = e.clientX + 14 + r.width > innerWidth - 8 ? Math.max(8, e.clientX - r.width - 14) : e.clientX + 14;
  const y = e.clientY + 14 + r.height > innerHeight - 8 ? Math.max(8, e.clientY - r.height - 14) : e.clientY + 14;
  tip.style.left = x + 'px';
  tip.style.top = y + 'px';
}
const tipOff = () => { tip.style.display = 'none'; };
function hover(el, make) {
  el.addEventListener('pointermove', (e) => tipOn(e, make));
  el.addEventListener('pointerleave', tipOff);
  return el;
}
// rows: [colour or null, value, label]
const tipRows = (title, rows, note) => [
  h('div.h', title),
  h('table', h('tbody', rows.map(([c, v, label]) => h('tr', h('td', c && h('i.k', { style: `background:${c}` })), h('td.num', h('b', v)), h('td.muted', label))))),
  note && h('div.muted', note),
];
// a small "i" that explains a label on hover, focus or tap
function info(text) {
  const b = h('button.info', { type: 'button', 'aria-label': text }, 'i');
  const on = () => { const r = b.getBoundingClientRect(); tipOn({ clientX: r.left, clientY: r.bottom - 6 }, () => h('div', text)); };
  b.addEventListener('pointerenter', on);
  b.addEventListener('focus', on);
  b.addEventListener('click', (e) => { e.stopPropagation(); on(); });
  b.addEventListener('pointerleave', tipOff);
  b.addEventListener('blur', tipOff);
  return b;
}

/* ---------- small pieces ---------- */
const chip = (s) => h('span.sys', { style: `--c:${s.c}` }, h('i', { 'aria-hidden': true }), s.label);
const sub = (title, fact) => h('div.sub', h('h3', title), fact && h('span.fact', fact));
const kv = (rows) => h('table.kv', h('tbody', rows.filter(Boolean).map(([a, b]) => h('tr', h('th', { scope: 'row' }, a), h('td', b)))));
const opt = (value, text) => h('option', { value }, text);
// columns: 'name' or {h: name, r: right-aligned}
const table = (cols, rows) => h('div.tw', h('table',
  h('thead', h('tr', cols.map((c) => h(c.r ? 'th.r' : 'th', c.h ?? c)))),
  h('tbody', rows.map((r) => h('tr', r.map((v, i) => h(cols[i].r ? 'td.r' : 'td', v)))))));
// geocoders (or anything else with a chip) down the side, anything across the top
const grid = (cols, cell, rows = SYS) => h('div.tw', h('table.g', { style: `--k:${cols.length}` },
  h('thead', h('tr', h('th'), cols.map((c) => h('th', c.h)))),
  h('tbody', rows.map((s) => h('tr', h('td', s.td || chip(s)), cols.map((c) => h('td', cell(s, c))))))));
const hbar = (v, max, c, label) => (bad(v) ? h('span.muted', '–') : h('div.hbar', h('span', { style: `width:${Math.max(0.4, (v / (max || 1)) * 76)}%;background:${c}` }), h('span.num.small', label)));
// one labelled share: the count behind it shows on hover
function line(label, v, c, n, format = pc) {
  const count = `${nf((v || 0) * n)} of ${addresses(n)}`;
  return hover(h('div.ln', h('span', label), h('span.tr', { role: 'img', 'aria-label': count }, h('i', { style: `width:${(v || 0) * 100}%;background:${c}` })), h('b.num', format(v))), () => [h('div.h', label), h('div', count)]);
}

/* ---------- pickers ---------- */
// items: [value, text], the first one chosen; nothing to choose between gives no picker
function capsules(label, items, on) {
  if (items.length < 2) return null;
  const bs = items.map(([v, t], i) => h('button.cap', { type: 'button', 'aria-pressed': String(i === 0), onclick: () => { bs.forEach((b, j) => b.setAttribute('aria-pressed', i === j)); on(v); } }, t));
  return h('div.caps', { role: 'group', 'aria-label': label }, h('span.cl', label), bs);
}
const each = (ks) => ks.map((k) => [[k], SRC[k].name]);
const sourceCaps = (ks, on) => capsules('Source', [...(ks.length > 1 ? [[ks, 'All']] : []), ...each(ks)], on);
// the same, led by All (the sources in all) if it has more than the first look, then the first look
function scoreCaps(ks, on, all = ks) {
  const lead = all.some((k) => !FIRST.includes(k)) ? [[all, 'All']] : [];
  return capsules('Source', [...lead, ...(FIRST.length > 1 ? [[FIRST, FIRST_NAME]] : []), ...each([...FIRST, ...ks.filter((k) => !FIRST.includes(k))])], on);
}
// All, Non-US (where the US and another country are tested), the five countries with most
// addresses, then a menu with the rest
const TOP = [...COUNTRIES].sort((a, b) => volume(b) - volume(a)).slice(0, 5);
const BUT = COUNTRIES.includes('US') && COUNTRIES.length > 1 ? ['-US'] : [];
function countryCaps(on, chosen = '') {
  const caps = ['', ...BUT, ...TOP];
  const text = (c) => (!c ? 'All' : c[0] === '-' ? 'Non-' + c.slice(1) : cname(c));
  const bs = caps.map((c) => h('button.cap', { type: 'button', onclick: () => { show(c); on(c); } }, text(c)));
  const menu = h('select.cap', { 'aria-label': 'Other country', onchange: () => { show(menu.value); on(menu.value); } });
  function show(c) {
    chosen = c;
    caps.forEach((x, i) => bs[i].setAttribute('aria-pressed', x === c));
    menu.value = caps.includes(c) ? '' : c;
    menu.classList.toggle('on', !!menu.value);
  }
  return {
    el: COUNTRIES.length > 1 && h('div.caps', { role: 'group', 'aria-label': 'Country' }, h('span.cl', 'Country'), bs, menu),
    // offer only these countries; the choice made, or '' if it is no longer offered
    allow(list) {
      const rest = list.filter((c) => !TOP.includes(c));
      menu.replaceChildren(opt('', 'Other'), ...rest.map((c) => opt(c, cname(c))));
      menu.disabled = !rest.length;
      const offered = (c) => (c[0] === '-' ? list.some((x) => inCountry(x, c)) : list.includes(c));
      caps.forEach((c, i) => { if (c) bs[i].disabled = !offered(c); });
      show(chosen && offered(chosen) ? chosen : '');
      return chosen;
    },
  };
}
// one panel per geocoder; with one geocoder, its panel alone
function tabs(draw) {
  const out = h('div.panel');
  if (ONE) { draw(S1, out); return out; }
  out.setAttribute('role', 'tabpanel');
  const bs = SYS.map((s, i) => h('button', {
    type: 'button', role: 'tab', style: `--c:${s.c}`, onclick: () => go(i),
    onkeydown: (e) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (!step) return;
      const j = (i + step + SYS.length) % SYS.length;
      go(j);
      bs[j].focus();
    },
  }, chip(s)));
  function go(i) {
    bs.forEach((b, j) => { b.setAttribute('aria-selected', i === j); b.tabIndex = i === j ? 0 : -1; });
    draw(SYS[i], out);
  }
  go(0);
  return h('div', h('div.tabs', { role: 'tablist', 'aria-label': 'Geocoder' }, bs), out);
}

/* ---------- outcomes: the bar, its key and the table ---------- */
// [colour, name, share in a result()]; hatching means no answer and nothing else
const BY_DISTANCE = [['var(--o1)', 'Within 100 m', 'p100'], ['var(--o2)', '100 m to 1 km', 'near'], ['var(--o3)', 'Over 1 km', 'far'], ['var(--hatch)', 'No answer', 'none']];
const BY_MATCH = [['var(--h1)', 'House match', 'house'], ['var(--h2)', 'Broader match', 'broader'], ['var(--h3)', 'Doubtful addresses', 'doubtful'], ['var(--hatch)', 'No answer', 'noAnswer']];
const LOCATED_TIP = 'These sources publish a location for each address. The distance from that location to each answer is measured.';
const CLAIMED_TIP = 'These sources publish no location, so there is no distance to measure. The bars show the match each geocoder reports. A house with a different number, or in a different country, is a doubtful address.';
const ANY_TIP = 'Any result counts every answer, near or far. It needs no location to check against, so all sources are included' +
  (LEFT.length ? ` but ${listed(LEFT)}, which not every geocoder has results for.` : '.');
const ALL_TIP = 'Not every source publishes a location, so there is no distance to measure. The bars show the match each geocoder reports. A house with a different number, in a different country, or over 1 km from the source\'s location (unless its street and postcode match), is a doubtful address.';
const swatch = (o) => h('i.sw', { 'aria-hidden': true, style: `background:${o[0]}` });
const key = (measured) => h('ul.legend', (measured ? BY_DISTANCE : BY_MATCH).map((o) => h('li', swatch(o), o[1])));
function stack(r, { measured = true, thin, name = '' } = {}) {
  const parts = measured ? BY_DISTANCE : BY_MATCH;
  const bar = h(thin ? 'div.stk.thin' : 'div.stk', { role: 'img', 'aria-label': `${name}: ${parts.map((o) => `${o[1]} ${pc1(r[o[2]])}`).join(', ')}` },
    parts.map((o) => r[o[2]] > 0 && h('span', { style: `flex:${r[o[2]]} 0 0;background:${o[0]}` })));
  return hover(bar, () => tipRows(name, parts.map((o) => [o[0], pc1(r[o[2]]), o[1]]), addresses(measured ? r.ref : r.n)));
}
// The result table of the hero and of each opened country: name, bar, then a column per outcome.
// rows: {name, label: the name as text, r: a result, why: what to say when there is none,
// href: the row's own report, where there is one}
// kind: 'dist' distance from the source, 'house' the match reported, 'any' any result, then the match reported
const COLUMNS = { dist: BY_DISTANCE, house: BY_MATCH, any: [[null, 'Any result', 'any'], ...BY_MATCH] };
const kindOf = (ks) => (ks.every((k) => SRC[k].located) ? 'dist' : 'house');
function outcomes(rows, kind, first, tip) {
  const measured = kind === 'dist';
  const head = (o) => [o[0] && swatch(o), o[1]];
  const links = rows.some((row) => row.href);
  return h('table.out.' + kind + (links ? '.links' : ''),
    h('thead', h('tr', h('th', { scope: 'col' }, first),
      h('th', { scope: 'col' }, measured ? 'Distance from source' : 'Reported match', info(tip || { dist: LOCATED_TIP, house: CLAIMED_TIP, any: ANY_TIP }[kind])),
      COLUMNS[kind].map((o) => h('th', { scope: 'col' }, head(o))), links && h('td'))),
    h('tbody', rows.map(({ name, label, r, why, under, href }) => {
      const n = measured ? r.ref : r.n;
      const enough = n >= MIN;
      return h('tr', h('th', { scope: 'row' }, name, h('span.n', !n ? why || 'No addresses' : under || addresses(n))),
        h('td.vis', enough ? stack(r, { measured, name: label }) : n > 0 && h('span.n', 'Too few addresses to score')),
        COLUMNS[kind].map((o, i) => h('td.num.p' + i, h('span.ml', head(o)), enough ? pc1(r[o[2]]) : '–')),
        links && h('td.to', h('a.btn', { href, 'aria-label': `${label} results` }, 'Results →')));
    })));
}

/* ---------- the hero ---------- */
// from the full report to one geocoder's and back, keeping the country
function link(id, cc) {
  const q = new URLSearchParams();
  if (id) q.set('geocoder', id);
  if (cc) q.set('country', cc);
  return String(q) ? '?' + q : location.pathname;
}
const openReport = (s, cc) => h('a.go', { href: link(s.id, cc), title: `Open the ${s.label} report` }, chip(s));
const notCovered = (s, cc) => cc && s.countries.length > 0 && !s.countries.some((c) => inCountry(c.toUpperCase(), cc.toUpperCase())) && 'Country not covered';
// A short version for the row under a geocoder's name: the system label up to its first
// parenthesis or comma, without the geocoder's own name, "v" before a bare number. A longer one
// falls back to its first x.y.z, else its last word. The full label is in Geocoders tested.
function shortVersion(s) {
  const full = s.version || '';
  let v = full.split(/ \(|, /)[0].trim();
  if (v.toLowerCase().startsWith(s.id + ' ')) v = v.slice(s.id.length + 1);
  if (v.includes(' ') || v.length > 16) v = full.match(/\bv?\d+\.\d+(?:\.\d+)?\b/)?.[0] || v.split(' ').pop();
  if (v.length > 15) v = v.slice(0, 14) + '…';
  return /^\d/.test(v) ? 'v' + v : v;
}
// the time its finished runs of these sources took, end to end: "1h 30m", "5m 39s", "42s"
function runTime(s, ks) {
  const secs = D.runs.filter((r) => r.system === s.id && ks.includes(r.batch) && r.finished)
    .reduce((t, r) => t + (Date.parse(r.finished) - Date.parse(r.started)) / 1000, 0);
  if (!(secs > 0)) return '';
  const hh = Math.floor(secs / 3600), mm = Math.floor((secs % 3600) / 60), ss = Math.round(secs % 60);
  return hh ? `${hh}h ${mm}m` : mm ? `${mm}m ${ss}s` : `${ss}s`;
}
const versionLine = (s, ks) => [shortVersion(s), runTime(s, ks)].filter(Boolean).join(' – ') || null;
// geocoders by the table's first figure, those with too few addresses to score last
function perGeocoder(ks, cc, { go, kind = kindOf(ks) } = {}) {
  const rows = SYS.map((s) => ({ name: go ? openReport(s, cc) : chip(s), href: go && link(s.id, cc), label: s.label, r: result(s.id, ks, cc), why: notCovered(s, cc), under: versionLine(s, ks) }));
  const lead = COLUMNS[kind][0][2], n = kind === 'dist' ? 'ref' : 'n';
  const v = ({ r }) => (r[n] >= MIN && !bad(r[lead]) ? r[lead] : -1);
  return outcomes(rows.sort((a, b) => v(b) - v(a)), kind, 'Geocoder', kind === 'house' && ks.some((k) => SRC[k].located) && ALL_TIP);
}
const perSource = (ks, cc, kind = kindOf(ks)) => outcomes(ks.map((k) => ({ name: SRC[k].name, label: SRC[k].name, r: result(S1.id, [k], cc), why: notCovered(S1, cc) })), kind, 'Source');
// the countries with enough addresses to score for at least one geocoder
const scoredCountries = (ks) => {
  const field = kindOf(ks) === 'dist' ? 'ref' : 'n';
  return countriesOf(ks).filter((cc) => SYS.some((s) => result(s.id, ks, cc)[field] >= MIN)).sort(byName);
};
const back = OPENED && h('a.back', { href: link() }, `← All ${scoredOnes.length} geocoders`);
// addresses not sent, in countries a geocoder does not cover; worth a word from one in a thousand
const notSent = (s) => ORDER.reduce((t, k) => t + (primary(k, s.id)?.out_of_coverage || 0), 0);
const muchNotSent = (s) => notSent(s) >= ORDER.reduce((t, k) => t + SRC[k].b.rows, 0) / 1000;
// what makes the figures not quite like for like, if anything does
function caveats() {
  const out = [];
  for (const s of SYS) {
    const missing = ORDER.reduce((t, k) => t + (primary(k, s.id)?.missing || 0), 0);
    if (missing) out.push(`${s.label}: run not finished, ${addresses(missing)} not answered yet and not counted.`);
    if (muchNotSent(s)) out.push(`${s.label}: ${addresses(notSent(s))} in countries it does not cover, not sent and not counted.`);
    const without = SOURCES.filter((k) => !primary(k, s.id));
    if (without.length) out.push(`${s.label}: no results for ${names(without).join(', ')}.`);
  }
  return out.length > 0 && h('div.caveats', out.map((t) => h('div', t)));
}
// under a choice of All, where it is not every source
const allLeavesOut = () => LEFT.length > 0 && h('div.caveats', `All leaves out ${listed(LEFT)}: not every geocoder has results for ${LEFT.length > 1 ? 'them' : 'it'}.`);
function hero() {
  const out = h('div.outs');
  let cc = QUERY.get('country') || '';
  const countries = countryCaps((v) => { cc = v; draw(); }, cc);
  let draw, sources;
  if (ONE) {
    countries.allow(unique(ORDER.flatMap((k) => scoredCountries([k]))).sort(byName));
    draw = () => {
      out.replaceChildren(...[LOCATED, CLAIMED].filter((ks) => ks.length).map((ks) => perSource(ks, cc)));
      if (back) back.href = link('', cc);
    };
  } else {
    let ks = HERO;
    sources = scoreCaps(ORDER, (v) => { ks = v; draw(); }, SHARED);
    const leftOut = allLeavesOut();
    draw = () => { cc = countries.allow(scoredCountries(ks)); out.replaceChildren(...[perGeocoder(ks, cc, { go: true }), ks === SHARED && leftOut].filter(Boolean)); };
  }
  draw();
  return h('div', (sources || countries.el) && h('div.filters', sources, countries.el), out, caveats());
}

/* ---------- the map ---------- */
// steps: [from, colour, label]
const WITHIN = [[0, '#26334d', 'Under 10%'], [0.1, '#45546f', '10–25%'], [0.25, '#6b7b99', '25–40%'], [0.4, '#95a3bd', '40–55%'], [0.55, '#c5cfe0', '55–70%'], [0.7, '#f4f6fb', '70% or more']];
const ANSWERED = [[0, '#5f5135', 'Under 25%'], [0.25, '#7a6943', '25–50%'], [0.5, '#968257', '50–75%'], [0.75, '#b39d6e', '75–90%'], [0.9, '#d1bd8c', '90–95%'], [0.95, '#f1e4c3', '95% or more']];
const TESTED = [[1, '#2c2657', 'Under 20'], [20, '#43398c', '20–99'], [100, '#5f52ba', '100–999'], [1000, '#7f71dd', '1,000–4,999'], [5000, '#a79cf2', '5,000–14,999'], [15000, '#dcd8fd', '15,000 or more']];
const scale = (steps, none) => h('div.scale', steps.map(([, c, label]) => h('span', h('i', { style: `background:${c}` }), h('em', label))), h('span', h('i.none'), h('em', none)));
function worldMap(label) {
  const shapes = svg('g', { transform: 'scale(.1)' });
  const el = svg('svg', { viewBox: `0 0 ${WORLD.w} ${WORLD.h}`, class: 'map', role: 'img', 'aria-label': label }, shapes);
  const nodes = {};
  for (const [c, [d, x, y, area]] of Object.entries(WORLD.c)) {
    nodes[c] = [];
    if (d) nodes[c].push(svg('path', { d, 'data-c': c }));
    shapes.append(...nodes[c]);
    if (area < 5 && c[0] !== '_') nodes[c].push(svg('circle', { cx: x, cy: y, r: 2.6, 'data-c': c }));
  }
  el.append(...Object.values(nodes).flat().filter((n) => n.tagName === 'circle'));
  let value = () => null, card = null, click = null;
  const at = (e) => { const c = e.target.getAttribute('data-c'); return c && c[0] !== '_' ? c : null; };
  el.addEventListener('pointermove', (e) => { const c = at(e); if (c && card) tipOn(e, () => card(c)); else tipOff(); });
  el.addEventListener('pointerleave', tipOff);
  el.addEventListener('click', (e) => { const c = at(e); if (c && click && value(c) != null) click(c); });
  return {
    el,
    paint(steps, f, t) {
      [value, card] = [f, t];
      for (const c in nodes) {
        const v = f(c);
        const color = bad(v) ? '' : steps.findLast((s) => v >= s[0])?.[1] || '';
        for (const n of nodes[c]) {
          n.setAttribute('class', color ? 'hit' : 'nd');
          n.style.fill = color;
          if (n.tagName === 'circle') n.style.display = color ? '' : 'none';
        }
      }
    },
    onClick(f) { click = f; },
  };
}

/* ---------- tables that open ---------- */
// rows: {name, v: cells} or {group: a heading}; open(row) gives what a row opens to, if rows open
function foldTable(cols, rows, open) {
  const body = h('tbody');
  for (const r of rows) {
    const cells = (r.v || []).map((v, i) => h(cols[i + 1].r ? 'td.r' : 'td', v));
    if (r.group) body.append(h('tr.grow', h('td', { colspan: cols.length }, h('div.ck', r.group))));
    else if (!open) body.append(h('tr', h('td.flat', r.name), cells));
    else {
      const button = h('button.x', { type: 'button', 'aria-expanded': 'false' }, r.name);
      const inside = h('td.sunk', { colspan: cols.length });
      const more = h('tr', { hidden: true }, inside);
      const toggle = () => {
        more.hidden = !more.hidden;
        button.setAttribute('aria-expanded', !more.hidden);
        if (!inside.firstChild) inside.append(open(r));
      };
      body.append(h('tr.click', { onclick: toggle }, h('td', button), cells), more);
    }
  }
  return h('div.tw', h('table', h('thead', h('tr', cols.map((c) => h(c.r ? 'th.r' : 'th', c.h)))), body));
}
// Countries, sorted by a click on a heading. cols: {h, r, v: sort value, d: cell, asc: first A to Z}
function countryTable(cols, rows, { limit, sort, open }) {
  let by = sort, down = true, all = false, atLeast = limit;
  const opened = new Set();
  const heads = h('tr'), body = h('tbody');
  const more = h('button.btn', { type: 'button', onclick: () => { all = !all; draw(); } });
  cols.forEach((c, i) => heads.append(h(c.r ? 'th.r' : 'th', { scope: 'col' }, h('button', { type: 'button', onclick: () => { [by, down] = by === i ? [i, !down] : [i, !c.asc]; draw(); } }, c.h))));
  function draw() {
    const v = cols[by].v;
    const sorted = [...rows].sort((a, b) => {
      const x = v(a), y = v(b);
      if (bad(x) || bad(y)) return bad(x) - bad(y);
      return (typeof x === 'string' ? x.localeCompare(y) : x - y) * (down ? -1 : 1);
    });
    [...heads.children].forEach((t, i) => (i === by ? t.setAttribute('aria-sort', down ? 'descending' : 'ascending') : t.removeAttribute('aria-sort')));
    body.replaceChildren();
    for (const r of all ? sorted : sorted.slice(0, atLeast)) {
      const inside = h('td', { colspan: cols.length });
      const second = h('tr', inside);
      const first = h('tr.click', { 'data-id': r.cc, onclick: () => { if (!opened.delete(r.cc)) opened.add(r.cc); set(); } }, cols.map((c) => h(c.r ? 'td.r' : 'td', c.d(r))));
      const set = () => {
        const on = opened.has(r.cc);
        $('button.x', first).setAttribute('aria-expanded', on);
        second.hidden = !on;
        if (on && !inside.firstChild) inside.append(open(r));
      };
      set();
      body.append(first, second);
    }
    more.textContent = all ? `Show the first ${limit}` : `Show all ${rows.length}`;
    more.hidden = rows.length <= limit;
  }
  draw();
  return {
    el: h('div.ct', h('div.tw', h('table', h('thead', heads), body)), h('div.more', more)),
    openRow(cc) {
      opened.add(cc);
      draw();
      if (!$(`[data-id="${cc}"]`, body)) { all = true; draw(); }
      $(`[data-id="${cc}"]`, body)?.scrollIntoView({ block: 'start' });
    },
  };
}

/* ---------- line chart ---------- */
// series: {label, c, v: one share per x}; xs on a log scale
function lineChart({ xs, xText, series, xLabel, label, tipTitle }) {
  const narrow = innerWidth < 760;
  const w = narrow ? 600 : 1080, height = narrow ? 300 : 340;
  const [left, right, top, bottom] = [68, ONE ? 40 : 118, 14, 42];
  const along = Math.log10;
  const X = (x) => left + ((along(x) - along(xs[0])) / (along(xs.at(-1)) - along(xs[0]))) * (w - left - right);
  const Y = (y) => height - bottom - y * (height - top - bottom);
  const text = (x, y, s, attrs) => { const t = svg('text', { x, y, ...attrs }); t.textContent = s; return t; };
  const el = svg('svg', { viewBox: `0 0 ${w} ${height}`, width: '100%', role: 'img', 'aria-label': label, class: 'chart', style: `min-width:${narrow ? 560 : 600}px` });
  for (const y of [0, 0.25, 0.5, 0.75, 1]) el.append(svg('line', { x1: left, x2: w - right, y1: Y(y), y2: Y(y), class: 'rule' }), text(left - 8, Y(y) + 4, pc(y), { 'text-anchor': 'end' }));
  for (const x of xs) el.append(text(X(x), height - bottom + 18, xText(x), { 'text-anchor': 'middle' }));
  el.append(text((left + w - right) / 2, height - 4, xLabel, { 'text-anchor': 'middle' }));
  // names at the line ends, kept apart
  const ends = series.map((s) => ({ s, y: Y(s.v.findLast((v) => !bad(v))) })).sort((a, b) => a.y - b.y);
  for (let i = 1; i < ends.length; i++) ends[i].y = Math.max(ends[i].y, ends[i - 1].y + 15);
  for (const s of series) {
    const points = s.v.map((v, i) => (bad(v) ? null : [X(xs[i]), Y(v)])).filter(Boolean);
    el.append(svg('polyline', { points: points.map((p) => p.join()).join(' '), fill: 'none', stroke: s.c, 'stroke-width': 2, 'stroke-linejoin': 'round' }));
    for (const [x, y] of points) el.append(svg('circle', { cx: x, cy: y, r: 4, fill: s.c, class: 'dot' }));
    if (ONE) points.forEach(([x, y], i) => el.append(text(x + (i ? 0 : 8), y - 12, pc(s.v[i]), { 'text-anchor': i ? 'middle' : 'start', class: 'ink strong' })));
    else {
      const [x, y] = points.at(-1), end = ends.find((e) => e.s === s).y;
      if (Math.abs(end - y) > 6) el.append(svg('line', { x1: x + 6, y1: y, x2: x + 12, y2: end, class: 'cross' }));
      el.append(text(x + 14, end + 4, s.label, { class: 'ink' }));
    }
  }
  const cross = svg('line', { y1: top, y2: height - bottom, class: 'cross', visibility: 'hidden' });
  el.append(cross);
  el.addEventListener('pointermove', (e) => {
    const box = el.getBoundingClientRect(), px = ((e.clientX - box.left) / box.width) * w;
    const i = xs.reduce((best, x, j) => (Math.abs(X(x) - px) < Math.abs(X(xs[best]) - px) ? j : best), 0);
    cross.setAttribute('x1', X(xs[i]));
    cross.setAttribute('x2', X(xs[i]));
    cross.setAttribute('visibility', 'visible');
    tipOn(e, () => tipRows(tipTitle(xs[i]), series.filter((s) => !bad(s.v[i])).sort((a, b) => b.v[i] - a.v[i]).map((s) => [s.c, pc1(s.v[i]), s.label])));
  });
  el.addEventListener('pointerleave', () => { cross.setAttribute('visibility', 'hidden'); tipOff(); });
  return h('div.tw', el);
}
const folded = (title, body, note) => h('details.q.tb', h('summary', h('span.mk'), title), h('div.in', body, note));

/* ---------- failed addresses ---------- */
// each geocoder's first of every source, then its second of every source, and so on
const MISSES = (() => {
  const place = {};
  return D.misses
    .filter((m) => m[0] != null && m[1] != null)
    .map(([batch, system, cc, problem, text, level, d, returned]) => {
      const i = (place[`${batch} ${system}`] = (place[`${batch} ${system}`] || 0) + 1);
      return { k: SOURCES[batch], sys: D.systems[system].name, cc: cc || '', problem, text, level, d, returned, i };
    })
    .sort((a, b) => a.i - b.i);
})();
function missTable(rows, { max, noCountry }) {
  if (!rows.length) return h('p.muted', 'No examples in the sample for this choice.');
  const answered = rows.some((r) => r.problem !== 'no_answer');
  const mixed = new Set(rows.map((r) => r.problem)).size > 1;
  const body = h('tbody');
  const more = h('button.btn', { type: 'button', onclick: () => add(50) });
  let n = 0;
  function add(count) {
    for (const r of rows.slice(n, n + count)) {
      body.append(h('tr', h('td.text', { dir: 'auto' }, r.text), !noCountry && h('td', cname(r.cc)), h('td', SRC[r.k].name), mixed && h('td.nw', PROBLEM[r.problem]), answered && [
        h('td.text', { dir: 'auto' }, r.returned || (r.problem === 'no_answer' ? '–' : '(no name given)')),
        h('td', r.level ? LEVEL[r.level] || r.level : '–'),
        h('td.r', dist(r.d)),
      ]));
    }
    n += count;
    more.hidden = n >= rows.length;
    more.textContent = `Show ${Math.min(50, rows.length - n)} more of ${nf(rows.length)} examples`;
  }
  add(max);
  const heads = ['Address sent', !noCountry && 'Country', 'Source', mixed && 'Problem', answered && 'Place returned', answered && 'Match level'].filter(Boolean);
  return h('div', h('div.tw', h('table', h('thead', h('tr', heads.map((t) => h('th', t)), answered && h('th.r', 'Distance'))), body)), h('div.more', more));
}
function fullLists(s) {
  const files = D.miss_files.filter((f) => f.system === s.id && f.file);
  const href = (f) => f.file.split('/').map(encodeURIComponent).join('/');
  return files.length > 0 && h('p.files', 'Full lists: ', files.map((f, i) => [i > 0 && ', ', h('a', { href: href(f), download: '' }, `${SRC[f.batch].name} (${nf(f.rows)} rows, ${size(f.bytes)})`)]));
}
const misses = (pick, { max = 15, noCountry, files } = {}) => tabs((s, out) => out.replaceChildren(...[missTable(MISSES.filter((r) => r.sys === s.id && pick(r)), { max, noCountry }), files && fullLists(s)].filter(Boolean)));
const keptLocal = (ks = CLOSED) => ks.length > 0 && h('div.cap-n', `${names(ks).join(' and ')}: failed addresses are available locally (`, h('code', 'misses.jsonl'), ' in each run folder), but not published in report files.');

/* ---------- address sources ---------- */
function sources() {
  const list = foldTable(
    [{ h: 'Source' }, { h: 'Contents' }, { h: 'Addresses', r: 1 }, { h: 'Countries', r: 1 }, { h: 'Release' }, { h: 'Has location' }],
    SOURCES.map((k) => ({ k, name: SRC[k].name, v: [SRC[k].contents || '–', nf(SRC[k].b.rows), countriesOf([k]).length, h('span.nw', release(SRC[k].b.snapshot)), SRC[k].located ? 'Yes' : 'No'] })),
    ({ k }) => {
      const { publisher, url, located, open, b } = SRC[k];
      const heads = ['Address', 'City', 'Postcode', 'Country', ...(located ? ['Location'] : [])];
      const place = (x) => (bad(x.lat) || bad(x.lon) ? '–' : `${x.lat.toFixed(5)}, ${x.lon.toFixed(5)}`);
      return h('div',
        h('div.small.muted.publisher', publisher && ['Publisher: ', h('a', { href: url }, publisher), ' · '], `addrbench batch: ${b.id}`),
        open ? table(heads, (b.examples || []).map((x) => [x.address || '–', x.city || '–', h('span.nw', x.postcode || '–'), cname(x.country), h('span.nw.num', place(x))].slice(0, heads.length)))
          : h('span.muted', 'Addresses are available locally, but not published in report files.'));
    });
  return h('div', list, countriesOf(SOURCES).length > 1 && [sub('Addresses tested'), testedMap()]);
}
function testedMap() {
  const map = worldMap('World map of addresses tested per country');
  const note = h('div.cap-n');
  const draw = (ks) => {
    map.paint(TESTED, (cc) => volume(cc, ks) || null, (cc) => tipRows(cname(cc), ks.map((k) => [null, nf(volume(cc, [k])), SRC[k].name]), ks.length > 1 && addresses(volume(cc, ks)) + ' in all'));
    const n = countriesOf(ks).length;
    note.textContent = `${addresses(ks.reduce((t, k) => t + SRC[k].b.rows, 0))}, ${n} ${n === 1 ? 'country' : 'countries'}`;
  };
  draw(SOURCES);
  return h('div', h('div.filters', sourceCaps(SOURCES, draw)), map.el, h('div.under', scale(TESTED, 'None'), note));
}

/* ---------- geocoders tested ---------- */
const runsOf = (s) => D.runs.filter((r) => r.system === s.id);
// "OpenStreetMap 2026-12-07, TIGER 2025"
const dataOf = (s) => (s.declared?.data || []).map((d) => [DATA[d.name.toLowerCase()] || d.name, d.date].filter(Boolean).join(' ')).join(', ');
// facts: [name, f]; value(f, s) is what the fact is for a geocoder
const perSystem = (facts, value) => (ONE ? kv(facts.map(([t, f]) => [t, value(f, S1) || '–'])) : table(['Geocoder', ...facts.map(([t]) => ({ h: t }))], SYS.map((s) => [openReport(s), ...facts.map(([, f]) => value(f, s) || '–')])));
function geocoders() {
  const facts = [
    ['Version', (s) => s.version],
    ['Data', dataOf],
    ['Tested', (s) => { const t = runsOf(s).map((r) => r.started.slice(0, 10)).sort()[0]; return t && h('span.nw', t); }],
    [h('span.nw', 'Not covered', info('Addresses in countries the geocoder does not cover. They are not sent and not counted.')), (s) => muchNotSent(s) && h('span.nw', addresses(notSent(s)))],
  ].filter(([, f]) => SYS.some(f));
  return h('div', perSystem(facts, (f, s) => f(s)),
    h('p.files', h('a', { href: '#system', onclick: () => openBox('method') }, 'See methodology for system information')));
}

/* ---------- scores ---------- */
// a share over several sources, each weighted by its rows
function weighted(ks, sys, share, rows, form) {
  let sum = 0, n = 0;
  for (const k of ks) {
    const a = form ? accuracy(k, sys, form) : primary(k, sys);
    if (!a || bad(share(a))) continue;
    sum += share(a) * rows(a);
    n += rows(a);
  }
  return n ? sum / n : NaN;
}
const of = (name) => (sys, ks) => result(sys, ks)[name];
const SCORES = [ // name, value, format, better: 1 high, -1 low, 0 neither; sources
  ['Within 100 m', of('p100'), pc, 1, LOCATED],
  ['Within 1 km', of('p1k'), pc, 1, LOCATED],
  ['Within 100 m, no postcode', (sys, ks) => weighted(ks, sys, (a) => a.within_m?.['100'], (a) => a.with_reference, 'line-nopostcode'), pc, 1, LOCATED],
  ['House match', of('house'), pc, 0, ORDER],
  ['Doubtful addresses', of('doubtful'), pc1, -1, ORDER],
  ['No answer', (sys, ks) => of(kindOf(ks) === 'dist' ? 'none' : 'noAnswer')(sys, ks), pc, -1, ORDER],
  ['Failed requests', (sys, ks) => weighted(ks, sys, (a) => a.errors, (a) => a.counted), pc1, -1, ORDER],
  ['Over 10 km off', of('over10'), pc1, -1, LOCATED],
  ['Wrong country', of('wrong'), pc1, -1, ORDER],
].filter(([name, f, , , ks]) => ks.length && SYS.some((s) => !bad(f(s.id, ks)) && (name !== 'Failed requests' || f(s.id, ks) >= 0.0005)));
function scores() {
  const sent = (ks) => ks.reduce((t, k) => { const r = result(S1.id, [k]); return t + (SRC[k].located ? r.ref : r.n); }, 0);
  if (ONE) return h('div', SCORES.map(([name, f, format, , ks]) => {
    const top = line(name, f(S1.id, FIRST), S1.c, sent(FIRST), format);
    if (ks.length < 2) return h('div.q.flat', top);
    top.firstChild.prepend(h('span.mk'));
    return h('details.q', h('summary', top), h('div.in', ks.map((k) => line(SRC[k].name, f(S1.id, [k]), S1.c, sent([k]), format))));
  }));
  return h('div.ledger', { style: `--n:${SYS.length}` }, h('div.lr.lh', h('span'), SYS.map(chip)), SCORES.map(([name, f, format, better, ks]) => {
    const v = SYS.map((s) => f(s.id, FIRST)), known = v.filter((x) => !bad(x));
    const best = better && known.length ? format(Math[better > 0 ? 'max' : 'min'](...known)) : null;
    const cells = v.map((x, i) => h('span.v.num' + (format(x) === best ? '.hi' : ''), { 'data-s': SYS[i].label }, format(x)));
    if (ks.length < 2) return h('div.q', h('div.lr.only', h('span.t', name), cells));
    const top = Math.max(...SYS.flatMap((s) => ks.map((k) => f(s.id, [k]) || 0)));
    const max = top < 0.2 ? top : 1;
    return h('details.q', h('summary.lr', h('span.t', h('span.mk'), name), cells),
      h('div.in', grid(ks.map((k) => ({ h: SRC[k].name, k })), (s, c) => { const x = f(s.id, [c.k]); return hbar(x, max, s.c, format(x)); })));
  }));
}
function distances() {
  const curve = (s, ks) => {
    const rows = ks.map((k) => primary(k, s.id)).filter((a) => a?.distance_cdf.length);
    const n = rows.reduce((t, a) => t + a.with_reference, 0);
    return n && rows[0].distance_cdf.map(([, v], i) => rows.reduce((t, a) => t + a.distance_cdf[i][1] * a.with_reference, 0) / n);
  };
  const xs = ORDER.flatMap((k) => SYS.map((s) => primary(k, s.id))).find((a) => a?.distance_cdf.length)?.distance_cdf.map((p) => p[0]);
  if (!xs) return null;
  const out = h('div');
  const draw = (ks) => {
    const series = SYS.map((s) => ({ ...s, v: curve(s, ks) })).filter((s) => s.v);
    const table = !ONE && folded('Table', grid(xs.map((x, i) => ({ h: dist(x), i })), (s, c) => h('span.num', pc1(s.v[c.i])), series));
    if (table) table.open = !!$('details', out)?.open;
    out.replaceChildren(lineChart({ xs, series, xText: dist, xLabel: 'distance from the source location', label: 'Share of addresses found within each distance', tipTitle: (x) => 'Within ' + dist(x) }), ...(table ? [table] : []));
  };
  draw(FIRST);
  return [sub('Found within each distance'), h('div.filters', scoreCaps(LOCATED, draw)), out];
}

/* ---------- agreement ---------- */
// how often two geocoders put an address in the same place: all there is to compare without a location.
// PAIRS[source][country]['a b'] = [addresses both answer with a house, those within 100 m of each other]
const PAIRS = {};
for (const [batch, a, b, cc, both, close] of D.agreement) {
  if (batch == null || a == null || b == null) continue;
  const key = [D.systems[a].name, D.systems[b].name].sort().join(' ');
  ((PAIRS[SOURCES[batch]] ||= {})[cc] ||= {})[key] = [both, close];
}
// two geocoders over some sources and, if given, a choice of country
function agreed(x, y, ks, cc) {
  const key = [x, y].sort().join(' ');
  let both = 0, close = 0;
  for (const k of ks)
    for (const c of Object.keys(PAIRS[k] || {}).filter((c) => inCountry(c, cc))) {
      const v = PAIRS[k][c][key];
      if (v) { both += v[0]; close += v[1]; }
    }
  return { both, share: both >= MIN ? close / both : NaN };
}
const AGREE = [[0, '#26334d', 'Under 60%'], [0.6, '#45546f', '60–70%'], [0.7, '#6b7b99', '70–80%'], [0.8, '#95a3bd', '80–90%'], [0.9, '#c5cfe0', '90–95%'], [0.95, '#f4f6fb', '95% or more']];
const AGREE_TIP = 'How often two geocoders put the same address within 100 m of each other, where both answer with a house. Two built from the same data agree more easily.';
// geocoders down the side and across the top
function agreement() {
  const ks = ORDER.filter((k) => PAIRS[k]);
  if (ONE || !ks.length) return null;
  const all = SHARED.filter((k) => PAIRS[k]);
  const choices = [...(all.length > 1 ? [[all, 'All']] : []), ...each(ks)];
  let sel = choices[0][0], cc = '';
  const out = h('div');
  const countries = countryCaps((v) => { cc = v; draw(); });
  function draw() {
    const gs = SYS.filter((s) => sel.every((k) => primary(k, s.id)));
    const scored = (c) => gs.some((x, i) => gs.slice(i + 1).some((y) => agreed(x.id, y.id, sel, c).both >= MIN));
    cc = countries.allow(countriesOf(sel).filter(scored).sort(byName));
    const cell = (x, y) => {
      if (x === y) return h('td.self');
      const { both, share } = agreed(x.id, y.id, sel, cc);
      if (bad(share)) return h('td.none', '–');
      const i = AGREE.findLastIndex((s) => share >= s[0]);
      return hover(h(i >= 3 ? 'td.lit' : 'td', { style: `background:${AGREE[i][1]}` }, pc(share)),
        () => [h('div.h', `${x.label} and ${y.label}`), h('div', `${pc1(share)} within 100 m of each other`), h('div.muted', `of ${addresses(both)} where both answer with a house`)]);
    };
    out.replaceChildren(...[
      h('div.tw', h('table.mx',
        h('thead', h('tr', h('td', info(AGREE_TIP)), gs.map((s) => h('th', { scope: 'col' }, chip(s))))),
        h('tbody', gs.map((x) => h('tr', h('th', { scope: 'row' }, chip(x)), gs.map((y) => cell(x, y))))))),
      h('div.under', scale(AGREE, 'Too few to score')),
      sel === all && allLeavesOut(),
    ].filter(Boolean));
  }
  draw();
  return h('div', h('div.filters', capsules('Source', choices, (v) => { sel = v; draw(); }), countries.el), out);
}

/* ---------- by source ---------- */
function bySource() {
  const row = (k) => ({ name: SRC[k].name, v: [nf(mostScored([k])), ...SYS.map((s) => {
    const r = result(s.id, [k]), measured = SRC[k].located;
    return h('div.cell', stack(r, { thin: true, measured, name: `${s.label}, ${SRC[k].name}` }), h('span.num', pct(measured ? r.p100 : r.house)));
  })] });
  const group = (ks, title, text) => (ks.length ? [{ group: [h('b', title), info(text), key(ks === LOCATED)] }, ...ks.map(row)] : []);
  return h('div.ct', foldTable([{ h: 'Source' }, { h: 'Addresses', r: 1 }, ...SYS.map((s) => ({ h: chip(s) }))],
    [...group(LOCATED, 'Checked against source location', LOCATED_TIP), ...group(CLAIMED, 'House match', CLAIMED_TIP)]));
}
// addresses scored: the most any geocoder was scored on, since each may leave out countries
const mostScored = (ks, cc) => Math.max(0, ...SYS.map((s) => result(s.id, ks, cc)[kindOf(ks) === 'dist' ? 'ref' : 'n']));

/* ---------- by country ---------- */
const VIEWS = [
  { title: 'Within 100 m', ks: LOCATED, kind: 'dist', share: 'p100', steps: WITHIN, where: FIRST_NAME, failed: (r) => SRC[r.k].located },
  { title: 'Any result', ks: SHARED, kind: 'any', share: 'any', steps: ANSWERED, where: LEFT.length ? `${SHARED.length} of ${ORDER.length} sources` : ORDER.length > 1 ? `all ${ORDER.length} sources` : FIRST_NAME, failed: (r) => SHARED.includes(r.k) && r.problem === 'no_answer' },
].filter((v) => v.ks.length);
for (const view of VIEWS) {
  view.at = (sys, cc) => { const r = result(sys, view.ks, cc); return (view.kind === 'dist' ? r.ref : r.n) >= MIN ? r : null; };
  view.n = (cc) => Math.max(0, ...SYS.map((s) => result(s.id, view.ks, cc)[view.kind === 'dist' ? 'ref' : 'n']));
  view.table = () => (view.made ||= countryTable([
    { h: 'Country', v: (c) => c.name, asc: true, d: (c) => h('button.x', { type: 'button' }, c.name) },
    { h: 'Addresses', r: 1, v: (c) => c.n, d: (c) => nf(c.n) },
    ...SYS.map((s) => ({
      h: ONE ? view.title : chip(s),
      v: (c) => view.at(s.id, c.cc)?.[view.share],
      d: (c) => {
        const r = view.at(s.id, c.cc);
        return r ? h('div.cell', stack(r, { thin: true, measured: view.kind === 'dist', name: ONE ? c.name : `${s.label}, ${c.name}` }), h('span.num', pct(r[view.share]))) : '–';
      },
    })),
  ], COUNTRIES.filter((cc) => SYS.some((s) => view.at(s.id, cc))).map((cc) => ({ cc, name: cname(cc), n: view.n(cc) })).sort((a, b) => a.name.localeCompare(b.name)), {
    limit: 15, sort: 1,
    open: ({ cc }) => {
      const here = view.ks.filter((k) => SRC[k].rows[cc]);
      const closed = here.filter((k) => !SRC[k].open);
      return h('div', ONE ? perSource(here, cc, view.kind) : perGeocoder(view.ks, cc, { kind: view.kind }),
        (MISSES.length > 0 || closed.length > 0) && folded('Failed addresses', misses((r) => r.cc === cc && view.failed(r), { max: 5, noCountry: true }), keptLocal(closed)));
    },
  }));
}
function byCountry() {
  let view = VIEWS[0], s = S1;
  const map = worldMap('World map of results by country. The table below has the same figures.');
  const under = h('div.under'), list = h('div'), keys = h('span'), fact = h('span');
  const card = (cc) => {
    const n = view.n(cc);
    if (n < MIN) return tipRows(cname(cc), [], n ? `${addresses(n)}, too few to score` : 'No addresses');
    return tipRows(cname(cc), SYS.map((x) => [x.c, pct(view.at(x.id, cc)?.[view.share]), x.label]), `${view.title.toLowerCase()}, ${addresses(n)}`);
  };
  const paint = () => map.paint(view.steps, (cc) => view.at(s.id, cc)?.[view.share], card);
  const show = (v) => {
    view = v;
    paint();
    under.replaceChildren(scale(view.steps, 'Too few to score'));
    list.replaceChildren(view.table().el);
    keys.replaceChildren(key(view.kind === 'dist'));
    fact.textContent = `${view.title}, ${view.where}`;
  };
  map.onClick((cc) => view.table().openRow(cc));
  const panel = tabs((x, out) => { s = x; paint(); if (!out.firstChild) out.append(map.el, under); });
  const pick = capsules('Show', VIEWS.map((v) => [v, v.title]), show);
  pick?.append(info(ANY_TIP));
  show(view);
  return { fact, el: h('div', pick && h('div.filters', pick), panel, sub('All countries', keys), list) };
}

/* ---------- by geocoder ---------- */
const FORMS = { line: 'One line', fielded: 'Separate fields', 'line-nopostcode': 'One line, no postcode' };
const FORMS_TIP = 'The same address is sent three ways: as one line of text, as separate street, city and postcode fields, and as one line with the postcode left out.';
const INVENTED_TIP = 'A test for false confidence. 100,000 is added to each real house number, so 12 Main St becomes 100012 Main St, which almost certainly does not exist. This is how often the geocoder still answers with a house, whatever its number, instead of falling back to the street.';
// the groups one geocoder has figures for
function breakdown(s) {
  const group = (title, note, lines) => h('div.grp', h('h3', title, h('span.of', note)), lines);
  const out = [];
  // the forms on the same addresses, over the sources that were sent in the most of them
  const paired = D.paired_forms.filter((p) => p.system === s.id), most = Math.max(0, ...paired.map((p) => Object.keys(p.within_100m).length));
  const alike = paired.filter((p) => Object.keys(p.within_100m).length === most), rows = alike.reduce((t, p) => t + p.rows, 0);
  if (rows >= MIN) {
    const forms = Object.keys(FORMS).filter((f) => f in alike[0].within_100m);
    out.push(group(['Address format', info(FORMS_TIP)], 'within 100 m', forms.map((f) => line(FORMS[f], alike.reduce((t, p) => t + (p.within_100m[f] || 0), 0) / rows, s.c, rows))));
  }
  const invented = weighted(FIRST, s.id, (a) => a.made_up_at_house, (a) => a.counted, 'made-up-number');
  if (!bad(invented)) {
    const n = FIRST.reduce((t, k) => { const a = accuracy(k, s.id, 'made-up-number'); return t + (bad(a?.made_up_at_house) ? 0 : a.counted); }, 0);
    out.push(group(['Invented house numbers', info(INVENTED_TIP)], 'lower is better', line('Answers with a house', invented, s.c, n, pc1)));
  }
  const ranked = COUNTRIES.map((cc) => ({ cc, r: result(s.id, LOCATED, cc) })).filter((c) => c.r.ref >= 100).sort((a, b) => b.r.p100 - a.r.p100 || byName(a.cc, b.cc));
  const each = Math.min(5, Math.floor(ranked.length / 2));
  const lines = (list) => list.map((c) => line(cname(c.cc), c.r.p100, s.c, c.r.ref));
  if (each) out.push(group('Best countries', 'within 100 m', lines(ranked.slice(0, each))), group('Worst countries', 'within 100 m', lines(ranked.slice(-each).reverse())));
  return out;
}

/* ---------- speed ---------- */
const P = [['p50', 'p50_ms'], ['p90', 'p90_ms'], ['p99', 'p99_ms']].map(([t, field]) => ({ h: h('b', t), field }));
function latency(sys, ks) {
  if (ks.length > 1) return D.latency.find((l) => l.system === sys) || {};
  const a = primary(ks[0], sys);
  return a ? { p50_ms: a.latency_p50_ms, p90_ms: a.latency_p90_ms, p99_ms: a.latency_p99_ms } : {};
}
function responseTimes() {
  const SLOW = 'Timed during the accuracy run, not a controlled test';
  const parallel = (s, ks) => unique(runsOf(s).filter((r) => ks.includes(r.batch) && r.concurrency).map((r) => r.concurrency)).join(', ');
  const times = (rows, extra = []) => {
    const max = Object.fromEntries(P.map((p) => [p.field, Math.max(0, ...rows.map((r) => r.times[p.field] || 0))]));
    return grid([...P, ...extra], (r, c) => (c.cell ? h('span.num', c.cell(r) || '–') : hbar(r.times[c.field], max[c.field] * 1.25, r.c, ms(r.times[c.field]))), rows);
  };
  if (ONE) {
    const rows = [...(ORDER.length > 1 ? [ORDER] : []), ...ORDER.map((k) => [k])];
    const n = parallel(S1, ORDER);
    return h('div', times(rows.map((ks) => ({ c: S1.c, times: latency(S1.id, ks), td: ks.length > 1 ? h('b', 'All sources') : h('span', SRC[ks[0]].name) }))), h('div.cap-n', SLOW + (n ? `. ${n} requests at once.` : '')));
  }
  const out = h('div');
  const draw = (ks) => out.replaceChildren(times(SYS.map((s) => ({ ...s, times: latency(s.id, ks) })), SYS.some((s) => parallel(s, ks)) ? [{ h: h('b', 'Parallel requests'), cell: (s) => parallel(s, ks) }] : []));
  draw(ORDER);
  return h('div', h('div.filters', sourceCaps(ORDER, draw)), out, h('div.cap-n', SLOW));
}
// the controlled test: requests sent at fixed rates, whatever the geocoder manages
function requestRates() {
  const test = D.speed.filter((r) => shown(r.system));
  const HELD = `The highest rate with p99 at most ${D.held.p99_ms} ms and errors at most ${+(D.held.errors * 100).toFixed(2)}%. The test stops at the first rate that fails.`;
  return unique(test.map((r) => r.batch)).map((k, _, all) => {
    const here = test.filter((r) => r.batch === k), who = GEOCODERS.filter((s) => here.some((r) => r.system === s.id));
    const sums = D.speed_summary.filter((x) => x.batch === k && !x.remote), sum = (s) => sums.find((x) => x.system === s.id) || {};
    const at = (s, rate) => here.find((r) => r.system === s.id && r.rate === rate);
    const rates = unique(here.map((r) => r.rate)).sort((a, b) => a - b);
    const runs = Math.max(...here.map((r) => r.runs)), first = sums[0];
    const held = { h: h('span', h('b', 'Keeps up with'), info(HELD)), held: true };
    return [
      sub('p99 by request rate', all.length > 1 && SRC[k].name),
      grid([...rates.map((rate) => ({ h: nf(rate) + '/s', rate })), held], (s, c) => {
        if (c.held) return h('b.num', sum(s).held_rate ? nf(sum(s).held_rate) + '/s' : 'None');
        const r = at(s, c.rate);
        return !r ? h('span.muted', '–') : hover(h('span.num' + (r.held ? '' : '.muted'), r.held ? ms(r.p99_ms) : 'failed'), () => tipRows(`${s.label}, ${nf(r.rate)}/s`, [[null, ms(r.p99_ms), 'p99'], [null, (r.errors * 100).toFixed(2) + '%', 'errors']]));
      }, who),
      first && h('div.cap-n', `${nf(first.duration_s)} s at each rate, after ${nf(first.warmup_s)} s of warm-up${runs > 1 ? `. Median of ${runs} runs` : ''}.`),
      folded('Every rate', table(['Geocoder', { h: 'Rate', r: 1 }, { h: 'Achieved', r: 1 }, { h: 'p50', r: 1 }, { h: 'p99', r: 1 }, { h: 'p99.9', r: 1 }, ...(runs > 1 ? [{ h: 'p99 spread', r: 1 }] : []), { h: 'Errors', r: 1 }, 'Kept up'],
        who.flatMap((s) => rates.map((rate) => at(s, rate)).filter(Boolean).map((r) => [chip(s), nf(r.rate) + '/s', nf(r.achieved) + '/s', ms(r.p50_ms), ms(r.p99_ms), ms(r.p999_ms), ...(runs > 1 ? [ms(r.p99_spread_ms)] : []), (r.errors * 100).toFixed(2) + '%', r.held ? 'Yes' : 'No']))),
      sums.some((x) => x.per_vcpu) && h('div.cap-n', 'Highest rate per vCPU: ' + who.filter((s) => sum(s).per_vcpu).map((s) => `${s.label} ${nf(sum(s).per_vcpu)}/s (${sum(s).vcpus} vCPUs)`).join(', ') + '.')),
    ];
  });
}

/* ---------- failed addresses, with their filters ---------- */
function failures() {
  let ks = OPEN, cc = '', problem = '';
  const out = h('div');
  // the filters outside, the geocoder's tab inside: a new choice keeps the tab
  let tab = 0;
  const draw = () => {
    const panel = misses((r) => ks.includes(r.k) && inCountry(r.cc, cc) && (!problem || r.problem === problem), { files: true, noCountry: !!cc && cc[0] !== '-' });
    const bs = [...panel.querySelectorAll('[role=tab]')];
    bs.forEach((b, i) => b.addEventListener('click', () => { tab = i; }));
    if (tab) bs[tab].click();
    out.replaceChildren(panel);
  };
  const countries = countryCaps((v) => { cc = v; draw(); });
  countries.allow(unique(MISSES.map((r) => r.cc)).filter(Boolean).sort(byName));
  const problems = unique(MISSES.map((r) => r.problem));
  draw();
  return h('div', h('div.filters', sourceCaps(OPEN, (v) => { ks = v; draw(); }), countries.el,
    capsules('Problem', [...(problems.length > 1 ? [['', 'All']] : []), ...Object.entries(PROBLEM).filter(([k]) => problems.includes(k))], (v) => { problem = v; draw(); })), out);
}

/* ---------- method ---------- */
// the machine, then what each operator's disclosure file says, none of it measured
function systemInformation() {
  const m = D.machine;
  const machine = [m.cpu.replace(/ \d+-Cores?$/, ''), m.cores && `${m.cores} cores`, m.memory_gb && `${m.memory_gb} GB memory`, m.notes].filter(Boolean).join(', ');
  const remote = SYS.filter((s) => s.hosting === 'remote').map((s) => s.label);
  const gb = (v) => !bad(v) && `${v < 10 ? +v.toFixed(1) : nf(v)} GB`;
  const declared = [
    ['Size on disk', (d) => gb(d.index_gb)],
    ['Memory in use', (d) => gb(d.resident_gb)],
    ['Time to build', (d) => !bad(d.build_hours) && `${+d.build_hours.toFixed(1)} h`],
    ['Time to start', (d) => !bad(d.startup_s) && `${nf(d.startup_s)} s`],
    ['Started with', (d) => d.started],
    ['Tuning', (d) => d.tuning],
  ].filter(([, f]) => SYS.some((s) => s.declared && f(s.declared)));
  const heading = sub('System information');
  heading.id = 'system';
  return [heading,
    kv([[remote.length ? 'Tests sent from' : 'Self-hosted on', machine], m.os && ['Operating system', m.os], remote.length > 0 && ['Remote service', remote.join(', ')]]),
    declared.length > 0 && [sub('Disclosures', 'Reported by the operator, not measured'), perSystem(declared, (f, s) => s.declared && f(s.declared))],
    !SYS.some((s) => s.declared) && [sub('Disclosures'), h('div.cap-n', 'None provided.')]];
}
function method() {
  // one value where the sources share it, else each value with its sources; null: not limited
  const per = (value, text) => {
    const groups = new Map();
    for (const b of D.batches) { const v = value(b); groups.set(v, [...(groups.get(v) || []), SRC[b.id].name]); }
    const limited = [...groups].filter(([v]) => v != null);
    return groups.size === 1 ? limited.length > 0 && text(limited[0][0]) : limited.map(([v, ks]) => `${text(v)} (${ks.join(', ')})`).join(', ');
  };
  const cap = (share) => (b) => (b[share] > 0 && b[share] < 1 ? b[share] : null);
  const aside = D.batches.flatMap((b) => b.set_aside || []);
  const several = D.batches.length > 1;
  const sampling = [
    ['Size', per((b) => b.size, (v) => nf(v) + (several ? ' per source' : ' addresses'))],
    [['Seed', info('The number that starts the random draw. With the same release and limits, the same seed picks the same addresses.')], per((b) => b.seed, String)],
    ['Countries', per((b) => b.countries.map(cname).join(', ') || null, String)],
    ['Max per country', per(cap('max_country_share'), (v) => +(v * 100).toFixed(2) + '%')],
    ['Max per chain or city', per(cap('max_source_share'), (v) => +(v * 100).toFixed(2) + '%')],
    ['Max per address', per((b) => b.max_per_address || null, String)],
    ['Min per country score', MIN],
    ['Excluded', aside.length > 0 && unique(aside.map((x) => x.reason)).map((why) => `${nf(aside.filter((x) => x.reason === why).reduce((t, x) => t + x.rows, 0))} (${why})`).join(', ')],
  ].filter(([, v]) => v);
  const commands = D.commands.filter((c) => !c.system || shown(c.system)), width = Math.max(0, ...commands.map((c) => (c.system || '').length));
  const text = commands.map((c) => (c.system ? c.text.replace(/^(addrbench \S+ )(\S+)/, (_, verb, name) => verb + name.padEnd(width)) : c.text) + (c.text.startsWith('BATCHES=') ? '\n' : '')).join('\n');
  return h('div', sub('Sampling'), kv(sampling), SYS.length > 0 && systemInformation(), sub('Commands to reproduce this report'), h('pre.cmd', text), h('div.cap-n', 'See Address sources for releases and report.json for the recorded commands.'));
}

/* ---------- the page ---------- */
// The pin on its bench, as in docs/img/logo.svg, in colours for the dark header.
const logo = () => svg('svg', { viewBox: '0 0 35 42', width: 30, height: 36, 'aria-hidden': 'true' },
  [['#0c423b', 'M7.61 22.5 14.79 19.02 27.39 22.42 20.21 25.9Z'],
    ['#0f5d53', 'M33.96 24.48 33.96 22.78 23.04 28.07 23.04 29.77ZM24.37 29.13 23.04 29.77 22.99 29.76 22.99 40.54 24.37 39.88ZM4.44 24.75 4.44 35.53 5.82 34.87 5.82 25.12ZM30.64 36.84 32.01 36.17 32.01 25.43 30.64 26.09ZM12.09 31.83 13.46 31.16 13.46 27.19 12.09 26.82Z'],
    ['#127a6b', 'M23.04 28.07 33.96 22.78 11.96 16.84 1.04 22.13ZM7.61 22.5 14.79 19.02 27.39 22.42 20.21 25.9Z'],
    ['#18a18d', 'M23.04 29.77 23.04 28.07 1.04 22.13 1.04 23.83ZM22.99 29.76 21.54 29.37 21.54 40.15 22.99 40.54ZM2.99 24.36 2.99 35.14 4.44 35.53 4.44 24.75ZM29.19 36.45 30.64 36.84 30.64 26.09 29.19 26.8ZM10.64 31.44 12.09 31.83 12.09 26.82 10.64 26.42Z'],
  ].map(([fill, d]) => svg('path', { d, fill })),
  svg('path', { d: 'M17.5 1.46A9 9 0 0 0 8.5 10.46C8.5 15.46 17.5 22.46 17.5 22.46S26.5 15.46 26.5 10.46A9 9 0 0 0 17.5 1.46Z', fill: '#c4f3e9', stroke: '#0d1117', 'stroke-width': 1.6, 'paint-order': 'stroke' }),
  svg('circle', { cx: 17.5, cy: 10.46, r: 3.7, fill: '#0d1117' }));
const TITLE = 'addrbench run' + (ONE ? ': ' + S1.label : '');
const DATE = new Date(D.run + 'T00:00:00Z').toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' });
const TESTED_LINE = `Tested ${addresses(SOURCES.reduce((t, k) => t + SRC[k].b.rows, 0))} from ${SOURCES.length} ${SOURCES.length === 1 ? 'source' : 'sources'}`;
document.title = `${TITLE.replace(' ', ' ')}, ${DATE}`;

const country = VIEWS.length > 0 && COUNTRIES.length > 1 && byCountry();
const parts = SYS.length > 0 && SYS.some((s) => breakdown(s).length);
const agreeing = agreement();
// [id, title, fact beside it, contents], leaving out what the report has nothing for
const SECTIONS = [
  ['sources', 'Address sources', `${SOURCES.length} ${SOURCES.length === 1 ? 'source' : 'sources'}, ${addresses(SOURCES.reduce((t, k) => t + SRC[k].b.rows, 0))}`, sources()],
  SYS.length > 0 && ['geocoders', ONE ? 'Geocoder tested' : 'Geocoders tested', '', geocoders()],
  SYS.length > 0 && ['scores', 'Scores', '', h('div', scores(), h('div.wide', distances()))],
  !ONE && ORDER.length > 1 && ['by-source', 'By source', '', bySource()],
  country && ['by-country', 'By country', '', country.el],
  parts && ['by-geocoder', ONE ? 'Breakdown' : 'By geocoder', FIRST_NAME, tabs((s, out) => out.replaceChildren(...breakdown(s)))],
  agreeing && ['agreement', 'Agreement', '', agreeing],
  SYS.length > 0 && ['speed', 'Speed', '', h('div', responseTimes(), requestRates())],
  (MISSES.length > 0 || CLOSED.length > 0) && ['failed', 'Failed addresses', LOCATED.length ? 'No answer, or over 100 m off' : 'No answer', h('div', MISSES.length > 0 && failures(), keptLocal())],
  ['method', 'Methodology', '', method()],
].filter(Boolean);
const openBox = (id) => { $(`#${id}>details`).open = true; };
const section = ([id, title, fact, body]) => h('section.sec', { id }, h('details', h('summary', h('span.mk'), h('h2', title), fact && h('span.fact', fact)), h('div.in', body)));

const CREDIT = { fsq: 'Foursquare Open Source Places data (Apache 2.0)', atp: 'All The Places data (CC0)', lei: 'GLEIF data (CC0)', openalex: 'OpenAlex data (CC0)' };
const credits = Object.keys(CREDIT).filter((c) => D.batches.some((b) => b.corpus === c)).map((c) => CREDIT[c]);

if (ONE) document.body.classList.add('single');
document.body.append(
  h('header.top', h('div.wrap', h('a.logo', { href: link() }, logo(), 'addrbench'),
    h('nav', SECTIONS.map(([id, title]) => h('a', { href: '#' + id, onclick: () => openBox(id) }, title))))),
  h('main.wrap', h('section.hero', back, h('h1', TITLE, ' ', h('span.date', DATE)), h('p.tested', TESTED_LINE), SYS.length > 0 && hero()), SECTIONS.map(section)),
  h('footer.foot', h('div.wrap', h('p', `addrbench ${D.tool}, run ${D.run}. `, credits.length > 0 && `Contains ${new Intl.ListFormat('en-GB').format(credits)}. `, 'Map shapes: Natural Earth.'))),
  tip);
const start = location.hash.length > 1 && document.getElementById(decodeURIComponent(location.hash.slice(1)));
const startBox = start && start.closest('.sec');
if (startBox) { openBox(startBox.id); start.scrollIntoView(); }
