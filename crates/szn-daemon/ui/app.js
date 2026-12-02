// Sazanami web UI. Plain script, no dependencies.
//
// Everything shown that came from the node is put in the page as text nodes (h() below): titles, names, paths, logs
// and notes come from other peers and may hold markup. No HTML is ever parsed from data; links and image sources
// are checked against fixed patterns.
'use strict';

(() => {
  // ---- DOM ----

  const SAFE_HREF = /^(#\/[^\s]*|\/api\/image\/[0-9a-f]{64})$/;
  const SAFE_SRC = /^\/(api\/image\/[0-9a-f]{64}|ui\/icon\.png)$/;
  const HEX = /^[0-9a-f]{8,64}$/;
  const KEY = /^szn1[0-9a-z]{8,200}$/;
  const PROPS = new Set(['checked', 'disabled', 'selected', 'hidden', 'readOnly', 'open', 'value', 'multiple']);

  function h(tag, attrs, ...kids) {
    const el = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (v === null || v === undefined || v === false) continue;
        if (k === 'class') el.className = v;
        else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
        else if (k === 'href') { if (typeof v === 'string' && SAFE_HREF.test(v)) el.setAttribute('href', v); }
        else if (k === 'src') { if (typeof v === 'string' && SAFE_SRC.test(v)) el.setAttribute('src', v); }
        else if (PROPS.has(k)) el[k] = k === 'value' ? String(v) : !!v;
        else el.setAttribute(k, v === true ? '' : String(v));
      }
    }
    return add(el, kids);
  }

  function add(el, kids) {
    for (const c of [kids].flat(Infinity)) {
      if (c === null || c === undefined || c === false || c === '') continue;
      el.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return el;
  }

  const $ = (sel, root) => (root || document).querySelector(sel);
  const bdi = (t) => h('bdi', null, t);
  const enc = encodeURIComponent;
  const short = (hex) => (hex || '').slice(0, 12);

  // ---- Formatting ----

  function size(n) {
    if (n === null || n === undefined) return '';
    const u = ['B', 'KB', 'MB', 'GB', 'TB'];
    let x = n;
    let i = 0;
    while (x >= 1000 && i < u.length - 1) { x /= 1000; i++; }
    return (i === 0 ? String(x) : x.toFixed(x < 10 ? 1 : 0)) + ' ' + u[i];
  }

  function length(frames, rate) {
    if (!frames || !rate) return '';
    const s = Math.round(frames / rate);
    return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0');
  }

  function day(ms) {
    if (!ms) return '';
    const d = new Date(ms);
    return isNaN(d) ? '' : d.toISOString().slice(0, 10);
  }

  const KINDS = { cd: 'CD', digital: 'Digital', vinyl: 'Vinyl', cassette: 'Cassette' };
  const ROLES = { log: 'Log', cue: 'Cue', playlist: 'Playlist', cover: 'Cover', scan: 'Scan', booklet: 'Booklet', other: 'Other', audio: 'Audio', tags: 'Tags', thumb: 'Thumbnail' };
  const NOTE_KINDS = { preferred: 'Preferred', bad_rip: 'Bad rip', metadata: 'Corrections', same_release: 'Same release', comment: 'Comment' };
  const RIPPERS = { Eac: 'EAC', Xld: 'XLD', Whipper: 'whipper' };
  const FIELDS = { ALBUM: 'Title', ALBUMARTIST: 'Artist', DATE: 'Date', CATALOGNUMBER: 'Catalog', LABEL: 'Label', EVENT: 'Event', TITLE: 'Title', ARTIST: 'Artist' };

  // ---- API ----

  class ApiError extends Error {
    constructor(msg, status) { super(msg); this.status = status; }
  }

  async function api(path, body) {
    const init = { credentials: 'same-origin', headers: {} };
    if (body !== undefined) {
      init.method = 'POST';
      init.headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    let r;
    try {
      r = await fetch(path, init);
    } catch (_) {
      throw new ApiError('The node does not answer.', 0);
    }
    let data = null;
    try { data = await r.json(); } catch (_) { /* not JSON */ }
    if (r.status === 401) {
      loggedOut();
      throw new ApiError('Logged out.', 401);
    }
    if (!r.ok) throw new ApiError((data && data.error) || r.statusText || String(r.status), r.status);
    return data;
  }

  function url(path, params) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(params || {})) if (v !== null && v !== undefined && v !== '') q.set(k, v);
    const s = q.toString();
    return s ? path + '?' + s : path;
  }

  // ---- State ----

  const S = { status: null, identities: [], as: null };

  function store(k, v) {
    try { if (v === null) localStorage.removeItem(k); else localStorage.setItem(k, v); } catch (_) { /* no storage */ }
  }
  function load(k) {
    try { return localStorage.getItem(k); } catch (_) { return null; }
  }

  const mainKey = () => (S.identities[0] || {}).key;
  const asKey = () => S.as || mainKey();
  const asParam = () => (S.as ? { as: S.as } : {});
  const withAs = (b) => (S.as ? Object.assign({ as: S.as }, b) : b);
  const local = (key) => S.identities.find((i) => i.key === key);
  const actingName = () => { const i = local(asKey()); return i ? (i.name || i.fp) : ''; };
  const signing = (verb) => (S.as ? verb + ' as ' + actingName() : verb);

  // ---- Terms ----

  const TERMS = {
    version: ['Version', 'One exact set of audio, identified by hashes of the audio itself. Two rips that differ by one sample are two versions.'],
    record: ['Record', 'A signed description of a release by one person: names, files and log. Several people can sign records of one version.'],
    trusted: ['Trusted', 'Trusted by someone you follow. Their releases count for you; their own trusts reach no further.'],
    unknown: ['Unknown', 'Neither followed by you nor trusted by anyone you follow.'],
  };

  let pop = null;
  let popAnchor = null;

  function hidePop() {
    if (pop) pop.remove();
    pop = null;
    popAnchor = null;
  }

  function showPop(anchor, word) {
    if (popAnchor === anchor) { hidePop(); return; }
    hidePop();
    const [title, text] = TERMS[word];
    pop = h('div', { class: 'pop', role: 'tooltip' }, h('b', null, title), text);
    document.body.append(pop);
    popAnchor = anchor;
    const r = anchor.getBoundingClientRect();
    const vw = document.documentElement.clientWidth;
    const left = Math.max(12, Math.min(r.left, vw - pop.offsetWidth - 12));
    pop.style.left = (window.scrollX + left) + 'px';
    pop.style.top = (window.scrollY + r.bottom + 6) + 'px';
  }

  function term(word, label, cls) {
    return h('button', { type: 'button', class: 'term' + (cls ? ' ' + cls : ''), 'aria-label': (label || word) + ': what it means', onclick: (e) => { e.stopPropagation(); showPop(e.currentTarget, word); } }, label || word);
  }

  document.addEventListener('click', (e) => {
    if (pop && !e.target.closest('.pop')) hidePop();
  });
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape') hidePop(); });
  window.addEventListener('resize', hidePop);

  // ---- Small parts ----

  function classBadge(cls) {
    switch (cls) {
      case 'own': return h('span', { class: 'badge own' }, 'you');
      case 'trusted': return term('trusted', 'trusted', 'badge trusted');
      case 'unknown': return term('unknown', 'unknown', 'badge unknown');
      case 'blocked': return h('span', { class: 'badge blocked' }, 'blocked');
      default: return null;
    }
  }

  function authorName(a) {
    return a ? (a.name || a.fp || '') : '';
  }

  // Names of the keys seen in answers, for lists that give keys only.
  const NAMES = new Map();
  const remember = (list) => { for (const a of list || []) if (a && a.key && !NAMES.has(a.key)) NAMES.set(a.key, a); };

  function authorEl(a, badge = true) {
    if (!a) return null;
    if (a.key && (a.name || a.fp)) NAMES.set(a.key, a);
    const name = bdi(authorName(a));
    return h('span', { class: 'author' }, KEY.test(a.key || '') ? h('a', { href: '#/key/' + a.key }, name) : name, badge && a.class ? [' ', classBadge(a.class)] : null);
  }

  function placeholder(seed, title, cls) {
    const n = (parseInt((seed || '00').slice(0, 2), 16) % 8) + 1;
    const first = Array.from((title || '').trim())[0] || '';
    return h('div', { class: 'cover ph ph' + n + (cls ? ' ' + cls : ''), 'aria-hidden': 'true' }, first.toUpperCase());
  }

  function picture(blob, seed, title, cls) {
    if (!blob || !HEX.test(blob)) return placeholder(seed, title, cls);
    const img = h('img', { class: 'cover' + (cls ? ' ' + cls : ''), src: '/api/image/' + blob, alt: '', loading: 'lazy', decoding: 'async' });
    img.addEventListener('error', () => img.replaceWith(placeholder(seed, title, cls)), { once: true });
    return img;
  }

  function errorBox(e) {
    return h('div', { class: 'msg error', role: 'alert' }, e && e.message ? e.message : String(e));
  }

  function facts(rows) {
    const dl = h('dl', { class: 'facts' });
    for (const [k, v] of rows) {
      if (v === null || v === undefined || v === '' || (Array.isArray(v) && !v.length)) continue;
      add(dl, [h('dt', null, k), h('dd', null, v)]);
    }
    return dl;
  }

  function seg(options, current, onpick) {
    return h('div', { class: 'seg', role: 'group' }, options.map(([value, label]) =>
      h('button', { type: 'button', class: value === current ? 'on' : null, 'aria-pressed': value === current ? 'true' : 'false', onclick: () => onpick(value) }, label)));
  }

  // Runs an action from a button: disables it while it runs, shows the error next to it.
  async function act(btn, fn) {
    const box = btn.closest('.panel, dialog, li, .item, td, .version, .note, .dl') || btn.parentElement;
    const old = box && box.querySelector(':scope > .msg.error');
    if (old) old.remove();
    btn.disabled = true;
    try {
      return await fn();
    } catch (e) {
      if (e.status !== 401 && box) box.append(errorBox(e));
      return undefined;
    } finally {
      btn.disabled = false;
    }
  }

  // ---- Dialogs ----

  // A dialog: a title, optional fields, buttons. Resolves with the value of the button pressed (null on Escape).
  // A button's `run` may return false to keep the dialog open (its errors are shown in the dialog).
  function dialog(title, body, buttons) {
    return new Promise((resolve) => {
      const dlg = h('dialog', { 'aria-label': title });
      const done = (v) => { dlg.close(); dlg.remove(); resolve(v); };
      const btns = buttons.map((b) => h('button', {
        type: 'button', class: b.class || null,
        onclick: async (e) => {
          if (b.run) {
            const ok = await act(e.currentTarget, b.run);
            if (ok === false || ok === undefined) return;
          }
          done(b.value);
        },
      }, b.label));
      add(dlg, [h('h2', null, title), body, h('div', { class: 'buttons' }, btns)]);
      dlg.addEventListener('cancel', (e) => { e.preventDefault(); done(null); });
      document.body.append(dlg);
      dlg.showModal();
      const first = dlg.querySelector('input, select, textarea') || btns[0];
      if (first) first.focus();
    });
  }

  const confirm = (title, yes, cls, no) => dialog(title, null, [
    { label: yes, value: true, class: cls || 'primary' },
    { label: no || 'Cancel', value: false },
  ]);

  // ---- Router ----

  let gen = 0;
  let timers = [];

  function every(ms, fn) {
    const id = setInterval(fn, ms);
    timers.push(id);
  }

  function tabOf(path) {
    if (path.startsWith('/files') || path.startsWith('/import')) return 'files';
    if (path.startsWith('/downloads')) return 'downloads';
    if (path.startsWith('/following') || path.startsWith('/key')) return 'following';
    if (path.startsWith('/identity')) return 'identity';
    return 'library';
  }

  function route() {
    const raw = location.hash.replace(/^#/, '') || '/';
    const i = raw.indexOf('?');
    return { path: i < 0 ? raw : raw.slice(0, i), q: new URLSearchParams(i < 0 ? '' : raw.slice(i + 1)) };
  }

  const ROUTES = [
    [/^\/$/, pageLibrary],
    [/^\/search$/, pageSearch],
    [/^\/release\/([0-9a-f]{8,64})$/, pageRelease],
    [/^\/log\/([0-9a-f]{8,64})$/, pageLog],
    [/^\/files$/, pageFiles],
    [/^\/import\/(\d+)$/, pageImport],
    [/^\/downloads$/, pageDownloads],
    [/^\/following$/, pageFollowing],
    [/^\/key\/(szn1[0-9a-z]+)$/, pageKey],
    [/^\/identity$/, pageIdentity],
  ];

  let lastPath = null;

  async function render() {
    const my = ++gen;
    timers.forEach(clearInterval);
    timers = [];
    hidePop();
    const { path, q } = route();
    for (const a of document.querySelectorAll('#nav a')) a.classList.toggle('on', a.dataset.tab === tabOf(path));
    if (path !== '/search') $('#q').value = '';
    const main = $('#main');
    const live = () => my === gen;
    let node;
    const found = ROUTES.find(([re]) => re.test(path));
    if (!found) {
      node = h('p', { class: 'empty' }, 'No such page.');
    } else {
      try {
        node = await found[1](path.match(found[0]).slice(1), q, live);
      } catch (e) {
        if (e.status === 401) return;
        node = errorBox(e);
      }
    }
    if (!live()) return;
    if (node.dataset.title) document.title = node.dataset.title + ' – Sazanami';
    else document.title = 'Sazanami';
    main.replaceChildren(node);
    main.dataset.route = path;
    if (path !== lastPath) window.scrollTo(0, 0);
    lastPath = path;
  }

  const refresh = () => render();

  function loggedOut() {
    gen++;
    timers.forEach(clearInterval);
    timers = [];
    $('#main').replaceChildren(h('div', { class: 'panel' }, h('h1', null, 'Logged out'), h('p', null, 'Run ', h('code', null, 'szn ui'), ' for a new login link.')));
  }

  // ---- Release cards ----

  function card(r) {
    const title = r.title || '';
    const meta = [];
    if (r.author && r.author.class && r.author.class !== 'followed') meta.push(classBadge(r.author.class));
    const year = (r.date || '').slice(0, 4);
    const bits = [year, KINDS[r.kind] || null].filter(Boolean).join(' · ');
    if (bits) meta.push(bits);
    if (r.tracks && r.held_tracks === r.tracks) meta.push(h('span', { class: 'badge' }, 'in your folders'));
    return h('div', { class: 'card' },
      h('a', { href: '#/release/' + r.record },
        picture(r.thumb, r.version || r.record, title),
        h('div', { class: 't' }, bdi(title)),
        h('div', { class: 'a' }, bdi(r.artist || ''))),
      meta.length ? h('div', { class: 'm' }, meta.map((m) => (typeof m === 'string' ? h('span', null, m) : m))) : null);
  }

  function cards(list) {
    return h('div', { class: 'grid' }, list.map(card));
  }

  // ---- Library ----

  async function pageLibrary(_, q) {
    const f = await api(url('/api/follows', asParam()));
    if (!f.following.length) return firstRun();
    const held = q.get('held') === '1';
    const sort = q.get('sort') === 'new' ? 'new' : 'name';
    const go = (o) => { location.hash = url('#/', Object.assign({ held: held ? '1' : null, sort: sort === 'new' ? 'new' : null }, o)); };
    const first = await api(url('/api/releases', { held: held ? 'true' : null, sort, limit: 60 }));
    const grid = cards(first.releases);
    const more = h('div', { class: 'more' });
    let next = first.next;
    const moreBtn = () => (next === null || next === undefined ? null : h('button', {
      type: 'button',
      onclick: (e) => act(e.currentTarget, async () => {
        const r = await api(url('/api/releases', { held: held ? 'true' : null, sort, limit: 60, offset: next }));
        add(grid, r.releases.map(card));
        next = r.next;
        more.replaceChildren(moreBtn() || '');
      }),
    }, 'More'));
    more.replaceChildren(moreBtn() || '');
    return h('div', null,
      h('div', { class: 'toolbar' },
        h('h1', null, 'Library'),
        seg([['all', 'All'], ['held', 'In your folders']], held ? 'held' : 'all', (v) => go({ held: v === 'held' ? '1' : null })),
        seg([['name', 'By artist'], ['new', 'Newest']], sort, (v) => go({ sort: v === 'new' ? 'new' : null }))),
      first.releases.length ? grid : h('p', { class: 'empty' }, 'Nothing here.'),
      more);
  }

  async function firstRun() {
    const me = S.status.identity;
    const [own, lib] = await Promise.all([api(url('/api/releases', { by: me, limit: 500 })), api('/api/library')]);
    redrawAfterScans(lib.folders);
    return h('div', null,
      h('h1', null, 'Library'),
      h('p', { class: 'lead' }, 'Your own library, before you follow anyone.'),
      followForm(),
      own.releases.length ? [h('h2', null, 'Your releases'), cards(own.releases)] : null,
      lib.folders.length ? await candidates(true) : h('section', null, h('h2', null, 'In your folders'), addFolderForm()));
  }

  function followForm() {
    const input = h('input', { type: 'text', placeholder: 'Follow link or szn1… key', 'aria-label': 'Follow link or key', spellcheck: 'false' });
    return h('form', {
      class: 'panel row',
      onsubmit: (e) => {
        e.preventDefault();
        const btn = e.currentTarget.querySelector('button');
        act(btn, async () => {
          const r = await api('/api/follow', { key: input.value.trim() });
          input.value = '';
          await api('/api/sync', {}).catch(() => null);
          location.hash = '#/key/' + r.following;
          refresh();
        });
      },
    }, input, h('button', { type: 'submit', class: 'primary' }, 'Follow'));
  }

  // A library folder is scanned in the background after it is added: while one is being scanned (or waits for its
  // first scan), check every 1.5 s and redraw the page once none is, so the releases found show up.
  function redrawAfterScans(folders) {
    const pending = (fs) => fs.some((f) => f.scanning || !f.last_scan_ms);
    if (!pending(folders)) return;
    every(1500, async () => {
      const l = await api('/api/library').catch(() => null);
      if (l && !pending(l.folders)) refresh();
    });
  }

  function addFolderForm() {
    const path = h('input', { type: 'text', placeholder: 'Folder path', 'aria-label': 'Folder path', spellcheck: 'false' });
    const shared = h('input', { type: 'checkbox', checked: true });
    return h('form', {
      class: 'panel',
      onsubmit: (e) => {
        e.preventDefault();
        act(e.currentTarget.querySelector('button'), async () => {
          await api('/api/library/add', { path: path.value.trim(), shared: shared.checked, scan: true });
          refresh();
        });
      },
    }, h('h3', null, 'Add a library folder'),
    h('div', { class: 'row' }, path, h('label', { class: 'check' }, shared, 'Shared'), h('button', { type: 'submit', class: 'primary' }, 'Add')));
  }

  // The releases found in the library folders: import them, or look up records others signed of them. `offerAdd`:
  // with no audio found, the form to add a folder follows (the first-run view; every node already has its download
  // folder, so "no folders" never happens there).
  async function candidates(offerAdd) {
    const c = (await api('/api/import/candidates')).candidates;
    const head = h('div', { class: 'toolbar' }, h('h2', null, 'In your folders'));
    if (!c.length) return h('section', null, head, h('p', { class: 'empty' }, 'No audio in your library folders.'), offerAdd ? addFolderForm() : null);
    const rows = c.map((x) => candidateRow(x));
    const orphans = rows.filter((r) => r.lookup);
    if (orphans.length > 1) {
      add(head, h('button', {
        type: 'button',
        onclick: (e) => act(e.currentTarget, async () => {
          for (const r of orphans) await r.lookup();
        }),
      }, 'Look up all'));
    }
    return h('section', null, head, h('ul', { class: 'plain', id: 'candidates' }, rows.map((r) => r.el)));
  }

  function candidateRow(x) {
    const name = x.path.split('/').filter(Boolean).pop() || x.path;
    const kind = x.kind === 'rip' ? 'CD rip' : x.kind === 'store' ? (x.store ? x.store + ' download' : 'Store download') : null;
    const found = h('div');
    const info = [kind, x.tracks + (x.tracks === 1 ? ' track' : ' tracks')].filter(Boolean);
    if (x.logs) info.push(x.logs === 1 ? 'log' : x.logs + ' logs');
    const acts = h('div', { class: 'acts' });
    const r = { el: null, lookup: null };
    if (x.imported && x.records.length) {
      add(acts, h('a', { href: '#/release/' + x.records[0] }, 'Your record'));
    } else {
      r.lookup = async () => {
        const res = await api('/api/lookup', { pcm_ids: x.pcm_ids });
        found.replaceChildren(res.records.length
          ? h('ul', { class: 'plain' }, res.records.map((rec) => h('li', null,
            h('a', { href: '#/release/' + rec.entry }, bdi(rec.title)), ' · ', bdi(rec.artist), ' · ', authorEl(rec.author))))
          : h('p', { class: 'empty' }, 'Nothing found.'));
      };
      add(acts, [
        h('button', { type: 'button', onclick: (e) => act(e.currentTarget, r.lookup) }, 'Look up'),
        h('button', {
          type: 'button',
          onclick: (e) => act(e.currentTarget, async () => {
            const res = await api('/api/import', { path: x.path });
            location.hash = '#/import/' + res.id;
          }),
        }, 'Import'),
      ]);
    }
    r.el = h('li', { class: 'item' },
      h('div', { class: 'body' },
        h('div', null, h('b', null, bdi(name))),
        h('div', { class: 'muted small' }, bdi(x.path)),
        h('div', { class: 'small' }, info.join(' · ')),
        found),
      acts);
    return r;
  }

  // ---- Search ----

  async function pageSearch(_, q) {
    const text = q.get('q') || '';
    $('#q').value = text;
    const head = h('h1', null, 'Search');
    if (!text.trim()) return h('div', null, head);
    const hits = await api(url('/api/search', { q: text, limit: 200 }));
    const seen = new Set();
    const list = [];
    for (const x of hits) {
      if (seen.has(x.version)) continue;
      seen.add(x.version);
      list.push({ record: x.entry, version: x.version, title: x.title, artist: x.artist, author: x.author, thumb: x.thumb, kind: x.kind, date: x.date });
    }
    const page = h('div', null, head, list.length ? cards(list) : h('p', { class: 'empty' }, 'Nothing found.'));
    page.dataset.title = text;
    return page;
  }

  // ---- Release ----

  async function pageRelease([id]) {
    const d = await api('/api/show/' + id);
    if (!d.records) return entryView(d.entry);
    const rec = d.records[d.record];
    const page = h('div');
    page.dataset.title = rec.shown.title;
    const files = rec.files || [];
    const cover = files.find((f) => f.role === 'cover');
    const pictures = files.filter((f) => f.role === 'cover' || f.role === 'scan');
    const missing = pictures.filter((f) => !f.held);
    const logs = files.filter((f) => f.role === 'log');
    const c = rec.corrections || { album: {}, tracks: {} };

    // Head: cover, names, facts, actions.
    const art = h('div', { class: 'art' });
    if (cover && cover.held) add(art, h('a', { href: '/api/image/' + cover.blob, target: '_blank', rel: 'noopener' }, picture(cover.blob, rec.version, rec.shown.title)));
    else add(art, picture(rec.thumb, rec.version, rec.shown.title));
    const scans = pictures.filter((f) => f.held && f !== cover);
    if (scans.length) {
      add(art, h('div', { class: 'scans' }, scans.map((f) => h('a', { href: '/api/image/' + f.blob, target: '_blank', rel: 'noopener', title: f.path }, picture(f.blob, f.blob, '')))));
    }
    const kind = [KINDS[rec.kind] || rec.kind, rec.digital && rec.digital.store].filter(Boolean).join(' · ');
    const total = rec.track_count;
    const buttons = h('div', { class: 'row' },
      h('button', { type: 'button', class: 'primary', onclick: () => downloadDialog(d, rec) }, 'Download'),
      logs.length ? h('a', { href: '#/log/' + d.record, class: 'nowrap' }, logs.length > 1 ? 'Logs' : 'Log') : null,
      missing.length ? h('button', {
        type: 'button',
        onclick: (e) => act(e.currentTarget, async () => {
          const r = await api('/api/files/fetch', { record: d.record });
          if (r.files.some((f) => !f.held)) throw new Error('Not every picture was found on the connected peers.');
          refresh();
        }),
      }, missing.length === 1 && missing[0].role === 'cover' ? 'Fetch cover' : 'Fetch pictures') : null);
    add(page, h('div', { class: 'release-head' }, art, h('div', null,
      h('h1', null, bdi(rec.shown.title)),
      h('div', { class: 'artist' }, bdi(rec.shown.artist)),
      facts([
        ['Date', c.album.DATE || rec.date],
        ['Label', c.album.LABEL || rec.label],
        ['Catalog', rec.shown.catalog],
        ['Event', c.album.EVENT || rec.event],
        ['Kind', kind],
        ['Tracks', rec.held_tracks ? total + ' (' + rec.held_tracks + ' in your folders)' : String(total)],
        ['Signed by', [authorEl(rec.author), ' · ', day(rec.ts)]],
        [term('record', 'Record'), h('span', { class: 'mono' }, short(d.record))],
        [term('version', 'Version'), h('span', { class: 'mono' }, short(rec.version))],
        ['Comment', rec.comment ? h('span', { class: 'text' }, rec.comment) : null],
      ]),
      buttons)));

    // Suggested corrections.
    const rows = [];
    const orig = { ALBUM: rec.title, ALBUMARTIST: rec.artist, DATE: rec.date, CATALOGNUMBER: rec.catalog, LABEL: rec.label, EVENT: rec.event };
    for (const [k, v] of Object.entries(c.album || {})) rows.push([FIELDS[k] || k, orig[k] || '', v]);
    const tracks = (rec.discs || []).flatMap((disc) => disc.tracks.map((t) => Object.assign({ disc: disc.n }, t)));
    for (const [pcm, m] of Object.entries(c.tracks || {})) {
      const t = tracks.find((x) => x.pcm_id === pcm);
      for (const [k, v] of Object.entries(m)) {
        const was = t ? (k === 'TITLE' ? t.title : k === 'ARTIST' ? t.artist : '') : '';
        rows.push([(t ? 'Track ' + trackNo(rec, t) + ' ' : '') + (FIELDS[k] || k).toLowerCase(), was || '', v]);
      }
    }
    if (rows.length) {
      const by = [];
      for (const n of d.notes) if (n.kind === 'metadata' && n.applied && !by.some((a) => a.key === n.author.key)) by.push(n.author);
      add(page, h('section', null,
        h('h2', null, 'Suggested corrections'),
        h('div', { class: 'tablewrap' }, h('table', null,
          h('thead', null, h('tr', null, h('th', null, 'Field'), h('th', null, 'In this record'), h('th', null, 'Suggested'))),
          h('tbody', null, rows.map(([f, a, b]) => h('tr', null, h('td', null, f), h('td', null, bdi(a)), h('td', null, bdi(b))))))),
        by.length ? h('p', { class: 'small muted' }, 'From ', by.map((a, i) => [i ? ', ' : '', authorEl(a, false)])) : null));
    }

    // Tracks.
    const fixed = (t, k, v) => ((c.tracks || {})[t.pcm_id] || {})[k] || v || '';
    const albumArtist = rec.shown.artist;
    const showArtist = tracks.some((t) => { const a = fixed(t, 'ARTIST', t.artist); return a && a !== albumArtist; });
    const multi = (rec.discs || []).length > 1;
    const body = h('tbody');
    for (const disc of rec.discs || []) {
      if (multi) add(body, h('tr', null, h('th', { colspan: showArtist ? 4 : 3 }, 'Disc ' + disc.n)));
      for (const t of disc.tracks) {
        add(body, h('tr', null,
          h('td', { class: 'num' }, String(t.n)),
          h('td', null, bdi(fixed(t, 'TITLE', t.title))),
          showArtist ? h('td', null, bdi(fixed(t, 'ARTIST', t.artist))) : null,
          h('td', { class: 'num' }, length(t.frames, t.rate))));
      }
    }
    add(page, h('section', null, h('h2', null, 'Tracks'), h('div', { class: 'tablewrap' }, h('table', { class: 'tracks' },
      h('thead', null, h('tr', null, h('th', { class: 'num' }, '#'), h('th', null, 'Title'), showArtist ? h('th', null, 'Artist') : null, h('th', { class: 'num' }, 'Length'))),
      body))));

    // Versions and their records.
    if (d.versions.length) {
      add(page, h('section', null, h('h2', null, term('version', 'Versions')),
        d.versions.map((v) => versionBlock(d, v))));
    }

    // Files.
    const shown = files.filter((f) => f.path);
    if (shown.length) add(page, h('section', null, h('h2', null, 'Files'), filesTable(d, shown)));

    // Notes.
    add(page, h('section', null, h('h2', null, 'Notes'), notesList(d, rec, tracks), noteForm(d, rec)));

    // Also on.
    if (d.also_on.length) {
      add(page, h('section', null, h('h2', null, 'Also on'), h('ul', { class: 'plain' }, d.also_on.map((a) => h('li', null,
        h('div', null, (multi ? a.disc + '.' : '') + a.n + '. ', bdi(a.title || '')),
        h('ul', { class: 'plain small' }, a.records.map((r) => h('li', null,
          h('a', { href: '#/release/' + r.entry }, bdi(r.title)), ' · ', bdi(r.artist), ' · ', authorEl(r.author)))))))));
    }
    return page;
  }

  function trackNo(rec, t) {
    return (rec.discs || []).length > 1 ? t.disc + '.' + t.n : String(t.n);
  }

  function versionBlock(d, v) {
    const recs = v.records.map((id) => [id, d.records[id]]).filter(([, r]) => r);
    const current = v.records.includes(d.record);
    const flags = [
      v.preferred ? h('span', { class: 'badge' }, 'preferred') : null,
      v.flagged ? h('span', { class: 'badge blocked' }, 'bad rip') : null,
      v.verified ? h('span', { class: 'badge' }, 'verified') : null,
    ];
    return h('div', { class: 'version' + (current ? ' cur' : '') },
      h('div', { class: 'vh' }, h('span', { class: 'rank' }, v.rank + '.'), h('span', { class: 'mono' }, short(v.version)), flags),
      v.reasons.length ? h('ul', { class: 'reasons small' }, v.reasons.map((r) => h('li', null, r.text))) : null,
      h('div', { class: 'small muted' }, term('record', recs.length === 1 ? 'Record' : 'Records')),
      h('ul', { class: 'plain' }, recs.map(([id, r]) => h('li', { class: 'row' },
        authorEl(r.author), h('span', { class: 'muted small' }, day(r.ts)),
        r.shown.title !== d.records[d.record].shown.title || r.shown.artist !== d.records[d.record].shown.artist
          ? h('span', { class: 'small' }, bdi(r.shown.title), ' · ', bdi(r.shown.artist)) : null,
        h('span', { class: 'spacer' }),
        id === d.record ? h('span', { class: 'badge' }, 'shown') : h('a', { href: '#/release/' + id }, 'Show')))));
  }

  function filesTable(d, list) {
    const body = h('tbody');
    for (const f of list) {
      const row = h('tr');
      const view = h('td', { class: 'act' });
      if (f.role === 'log') {
        add(view, h('a', { href: '#/log/' + d.record }, 'View'));
      } else if ((f.role === 'cover' || f.role === 'scan') && f.held) {
        add(view, h('a', { href: '/api/image/' + f.blob, target: '_blank', rel: 'noopener' }, 'Open'));
      } else if (textual(f)) {
        let shownRow = null;
        add(view, h('button', {
          type: 'button', class: 'small',
          onclick: (e) => act(e.currentTarget, async () => {
            if (shownRow) { shownRow.remove(); shownRow = null; return; }
            if (!f.held) {
              const r = await api('/api/files/fetch', { record: d.record, paths: [f.path] });
              if (!r.files.every((x) => x.held)) throw new Error('Not found on the connected peers.');
              f.held = true;
            }
            const t = await api('/api/text/' + f.blob);
            shownRow = h('tr', null, h('td', { colspan: 4 }, h('pre', { class: 'text' }, t.text)));
            row.after(shownRow);
          }),
        }, 'View'));
      } else if (!f.held) {
        add(view, h('span', { class: 'muted small' }, 'not fetched'));
      }
      add(row, [h('td', { class: 'p' }, bdi(f.path)), h('td', null, ROLES[f.role] || f.role), h('td', { class: 'num' }, size(f.size)), view]);
      add(body, row);
    }
    return h('div', { class: 'tablewrap' }, h('table', null,
      h('thead', null, h('tr', null, h('th', null, 'Path'), h('th', null, 'Role'), h('th', { class: 'num' }, 'Size'), h('th'))),
      body));
  }

  function textual(f) {
    if (f.role === 'cue' || f.role === 'playlist') return true;
    return f.role === 'other' && /\.(txt|nfo|md|accurip|sfv|ffp|md5|m3u8?|json)$/i.test(f.path || '');
  }

  function noteTarget(d, rec, tracks, t) {
    if (t.entry) return t.entry === d.record ? 'this record' : 'record ' + short(t.entry);
    if (t.version) return t.version === rec.version ? 'this version' : 'version ' + short(t.version);
    if (t.track) {
      const x = tracks.find((y) => y.pcm_id === t.track);
      return x ? 'track ' + trackNo(rec, x) : 'track ' + short(t.track);
    }
    if (t.toc) return 'disc ' + short(t.toc);
    return '';
  }

  function notesList(d, rec, tracks) {
    if (!d.notes.length) return h('p', { class: 'empty' }, 'No notes.');
    const list = d.notes.slice().sort((a, b) => b.ts - a.ts);
    return h('div', null, list.map((n) => {
      const mine = local(n.author && n.author.key);
      return h('div', { class: 'note' },
        h('div', { class: 'nh' },
          h('b', null, NOTE_KINDS[n.kind] || n.kind),
          h('span', { class: 'muted' }, noteTarget(d, rec, tracks, n.target || {})),
          authorEl(n.author),
          h('span', { class: 'muted' }, day(n.ts)),
          n.applied && n.kind !== 'comment' ? h('span', { class: 'badge' }, 'applied') : null,
          mine ? h('button', {
            type: 'button', class: 'small link',
            onclick: async (e) => {
              const btn = e.currentTarget;
              if (await confirm('Retract this note?', 'Retract', 'danger')) {
                act(btn, async () => { await api('/api/retract', { entry: n.id, as: n.author.key }); refresh(); });
              }
            },
          }, 'Retract') : null),
        n.text ? h('div', { class: 'text' }, n.text) : null,
        n.fields ? h('div', { class: 'tablewrap' }, h('table', { class: 'small' }, h('tbody', null,
          Object.entries(n.fields).map(([k, v]) => h('tr', null, h('td', { class: 'key' }, FIELDS[k] || k), h('td', null, bdi(v))))))) : null);
    }));
  }

  function noteForm(d, rec) {
    const kind = h('select', { 'aria-label': 'Kind' },
      h('option', { value: 'comment' }, 'Comment'),
      h('option', { value: 'preferred' }, 'Preferred version'),
      h('option', { value: 'bad_rip' }, 'Bad rip'));
    const text = h('textarea', { 'aria-label': 'Note', rows: 2 });
    return h('form', {
      class: 'panel',
      onsubmit: (e) => {
        e.preventDefault();
        act(e.currentTarget.querySelector('button'), async () => {
          const target = kind.value === 'comment' ? d.record : 'version:' + rec.version;
          const body = { target, kind: kind.value };
          if (text.value.trim()) body.text = text.value.trim();
          await api('/api/note', withAs(body));
          refresh();
        });
      },
    }, h('h3', null, 'Add a note'), h('div', { class: 'row' }, kind), text, h('div', { class: 'row end' }, h('button', { type: 'submit', class: 'primary' }, signing('Publish'))));
  }

  function entryView(e) {
    const page = h('div', null, h('h1', null, 'Entry'), facts([
      ['Type', e.type], ['Author', authorEl(e.author)], ['Date', day(e.ts)], ['ID', h('span', { class: 'mono' }, e.id)],
    ]));
    return page;
  }

  // ---- Download dialog ----

  async function downloadDialog(d, rec) {
    const st = await api('/api/status').catch(() => S.status);
    S.status = st;
    const files = (rec.files || []).filter((f) => f.path);
    const kindsHere = ['log', 'cue', 'playlist', 'cover', 'scan', 'booklet', 'other'].filter((k) => files.some((f) => f.role === k));
    const to = h('input', { type: 'text', value: st.download_dir || '', spellcheck: 'false' });
    const name = h('input', { type: 'text', value: st.download_name || '', placeholder: 'Original layout', spellcheck: 'false' });
    const pre = (st.download_extras || 'auto').trim();
    const preset = ['auto', 'all', 'none'].includes(pre) ? pre : 'choose';
    const extras = h('select', null, [['auto', 'Auto'], ['all', 'All'], ['none', 'None'], ['choose', 'Choose']].map(([v, l]) => h('option', { value: v, selected: v === preset }, l)));
    const kindBoxes = kindsHere.map((k) => {
      const box = h('input', { type: 'checkbox', checked: preset === 'choose' ? pre.split(',').map((s) => s.trim()).includes(k) : true, value: k });
      return h('label', { class: 'check' }, box, ROLES[k] + (k === 'scan' ? 's' : ''));
    });
    const kinds = h('div', { class: 'kinds', hidden: preset !== 'choose' }, kindBoxes);
    extras.addEventListener('change', () => { kinds.hidden = extras.value !== 'choose'; });
    const tracks = (rec.discs || []).flatMap((disc) => disc.tracks.map((t) => ({ disc: disc.n, t })));
    const multi = (rec.discs || []).length > 1;
    const trackBoxes = tracks.map(({ disc, t }) => {
      const box = h('input', { type: 'checkbox', checked: true, value: disc + '.' + t.n });
      return h('label', null, box, h('span', null, (multi ? disc + '.' : '') + t.n + '. ', bdi(t.title || '')));
    });
    const allTracks = h('input', { type: 'checkbox', checked: true });
    allTracks.addEventListener('change', () => { for (const l of trackBoxes) l.querySelector('input').checked = allTracks.checked; });
    for (const l of trackBoxes) {
      l.querySelector('input').addEventListener('change', () => {
        allTracks.checked = trackBoxes.every((x) => x.querySelector('input').checked);
      });
    }
    const hasCover = files.some((f) => f.role === 'cover');
    const embed = h('input', { type: 'checkbox', checked: !!st.download_embed_cover });
    const zip = h('input', { type: 'checkbox' });
    const c = rec.corrections || { album: {}, tracks: {} };
    const hasCorr = Object.keys(c.album || {}).length + Object.keys(c.tracks || {}).length > 0;
    const corr = h('input', { type: 'checkbox' });
    const whole = [name, extras, embed, allTracks, corr, ...trackBoxes.map((l) => l.querySelector('input')), ...kindBoxes.map((l) => l.querySelector('input'))];
    zip.addEventListener('change', () => { for (const el of whole) el.disabled = zip.checked; });

    const body = h('div', { class: 'fields' },
      h('label', null, h('span', null, 'Save to'), to),
      h('label', null, h('span', null, 'Name template'), name),
      h('label', null, h('span', null, 'Extras'), extras),
      kinds,
      tracks.length > 1 ? h('div', null,
        h('label', { class: 'check' }, allTracks, 'All tracks'),
        h('div', { class: 'tracks' }, trackBoxes)) : null,
      hasCover ? h('label', { class: 'check' }, embed, 'Embed cover') : null,
      hasCorr ? h('label', { class: 'check' }, corr, 'Apply suggested corrections') : null,
      h('label', { class: 'check' }, zip, 'One ZIP, as published'));

    const run = async () => {
      const req = { target: d.record, record: d.record };
      if (to.value.trim()) req.to = to.value.trim();
      if (zip.checked) {
        req.zip = true;
      } else {
        req.name = name.value;
        req.extras = extras.value === 'choose'
          ? (kindBoxes.map((l) => l.querySelector('input')).filter((b) => b.checked).map((b) => b.value).join(',') || 'none')
          : extras.value;
        if (hasCover) req.embed_cover = embed.checked;
        if (hasCorr && corr.checked) req.apply_corrections = true;
        const chosen = trackBoxes.map((l) => l.querySelector('input')).filter((b) => b.checked).map((b) => b.value);
        if (!chosen.length) throw new Error('No track chosen.');
        if (chosen.length < tracks.length) req.tracks = chosen;
      }
      await api('/api/get', req);
      return true;
    };
    const ok = await dialog('Download ' + rec.shown.title, body, [
      { label: 'Download', value: true, class: 'primary', run },
      { label: 'Cancel', value: false },
    ]);
    if (ok) location.hash = '#/downloads';
  }

  // ---- Log ----

  async function pageLog([id]) {
    const d = await api('/api/log/' + id);
    const page = h('div', null,
      h('div', { class: 'toolbar' }, h('h1', null, d.logs.length > 1 ? 'Logs' : 'Log'), h('a', { href: '#/release/' + d.record }, bdi(d.title), ' · ', bdi(d.artist))));
    page.dataset.title = 'Log · ' + d.title;
    for (const l of d.logs) {
      const b = l.binding;
      add(page, h('section', { class: 'panel' },
        h('h2', null, bdi(l.path)),
        facts([
          ['Ripper', [RIPPERS[l.ripper] || l.ripper, l.version].filter(Boolean).join(' ')],
          ['Language', l.language],
          ['Score', l.score === null || l.score === undefined ? '' : String(l.score)],
          ['Checksum', l.checksum ? 'present' : 'none'],
          ['Matches the audio', b ? (b.ok ? h('span', { class: 'check-ok' }, 'yes') : h('span', { class: 'check-bad' }, 'no')) : null],
          ['Problem', l.problem ? h('span', { class: 'check-bad' }, l.problem) : null],
        ]),
        l.deductions && l.deductions.length ? [h('h3', null, 'Deductions'), h('ul', null, l.deductions.map((x) => h('li', null, x)))] : null,
        b && b.checks.length ? [h('h3', null, 'Checks against the audio'), h('div', { class: 'tablewrap' }, h('table', { class: 'compact' },
          h('thead', null, h('tr', null, h('th', { class: 'num' }, '#'), h('th', null, 'Value'), h('th', null, 'Log'), h('th', null, 'Audio'), h('th'))),
          h('tbody', null, b.checks.map((x) => h('tr', null,
            h('td', { class: 'num' }, String(x.track)), h('td', null, x.value), h('td', { class: 'mono' }, x.log), h('td', { class: 'mono' }, x.audio),
            h('td', null, x.ok ? h('span', { class: 'check-ok' }, 'match') : h('span', { class: 'check-bad' }, 'differs')))))))] : null,
        b && b.missing && b.missing.length ? h('p', { class: 'check-bad' }, 'Tracks not in the log: ' + b.missing.join(', ')) : null,
        l.accuraterip ? [h('h3', null, 'AccurateRip'), h('div', { class: 'tablewrap' }, h('table', { class: 'compact' },
          h('thead', null, h('tr', null, h('th', { class: 'num' }, '#'), h('th', { class: 'num' }, 'v1'), h('th', { class: 'num' }, 'v2'), h('th', { class: 'num' }, 'Total'), h('th'))),
          h('tbody', null, l.accuraterip.map((x) => h('tr', null,
            h('td', { class: 'num' }, String(x.track)), h('td', { class: 'num' }, String(x.v1)), h('td', { class: 'num' }, String(x.v2)), h('td', { class: 'num' }, String(x.total)),
            h('td', null, x.accurate ? h('span', { class: 'check-ok' }, 'accurate') : h('span', { class: 'check-bad' }, 'not found'))))))) ] : null,
        h('h3', null, 'Text'),
        h('pre', { class: 'text full' }, l.text || '')));
    }
    return page;
  }

  // ---- Files ----

  async function pageFiles() {
    const [lib, imports] = await Promise.all([api('/api/library'), api('/api/import')]);
    redrawAfterScans(lib.folders);
    const page = h('div', null, h('h1', null, 'Files'));
    // Library folders.
    const folders = lib.folders.map((f) => {
      const facts = [
        f.shared ? 'Shared' : 'Not shared',
        f.tracks === 1 ? '1 track' : f.tracks + ' tracks',
        size(f.bytes),
        f.scanning ? 'scanning ' + f.scanning.done + '/' + f.scanning.seen : f.last_scan_ms ? 'scanned ' + day(f.last_scan_ms) : null,
      ].filter(Boolean).join(' · ');
      return h('li', { class: 'item' },
        h('div', { class: 'body' },
          h('div', { class: 'p' }, h('b', null, bdi(f.path))),
          h('div', { class: 'muted small' }, facts),
          f.errors && f.errors.length ? h('div', { class: 'small check-bad' }, f.errors.length === 1 ? '1 error' : f.errors.length + ' errors') : null,
          f.watch_error ? h('div', { class: 'small check-bad' }, f.watch_error) : null),
        h('div', { class: 'acts' },
          h('button', { type: 'button', class: 'small', onclick: (e) => act(e.currentTarget, async () => { await api('/api/library/add', { path: f.path, shared: !f.shared, scan: false }); refresh(); }) }, f.shared ? 'Stop sharing' : 'Share'),
          h('button', { type: 'button', class: 'small', onclick: (e) => act(e.currentTarget, async () => { await api('/api/library/scan', { path: f.path }); refresh(); }) }, 'Scan'),
          h('button', {
            type: 'button', class: 'small danger',
            onclick: async (e) => {
              const btn = e.currentTarget;
              if (await confirm('Remove ' + f.path + ' from the library?', 'Remove', 'danger')) act(btn, async () => { await api('/api/library/remove', { path: f.path }); refresh(); });
            },
          }, 'Remove')));
    });
    add(page, h('section', null, h('h2', null, 'Library folders'),
      folders.length ? h('ul', { class: 'plain', id: 'folders' }, folders) : null,
      addFolderForm()));
    // Import by path.
    const path = h('input', { type: 'text', placeholder: 'Release folder or ZIP', 'aria-label': 'Release folder or ZIP', spellcheck: 'false' });
    add(page, h('section', null, h('h2', null, 'Import'), h('form', {
      class: 'panel row',
      onsubmit: (e) => {
        e.preventDefault();
        act(e.currentTarget.querySelector('button'), async () => {
          const r = await api('/api/import', { path: path.value.trim() });
          location.hash = '#/import/' + r.id;
        });
      },
    }, path, h('button', { type: 'submit', class: 'primary' }, 'Review')),
    imports.length ? h('ul', { class: 'plain' }, imports.map((i) => h('li', { class: 'row' },
      h('a', { href: '#/import/' + i.id }, bdi(i.path)), h('span', { class: 'badge' }, i.state)))) : null));
    // Releases in the folders.
    if (lib.folders.length) add(page, await candidates());
    return page;
  }

  // ---- Import review ----

  function sharingText(s) {
    if (s.library) return 'The library folder ' + s.folder + ' is not shared: others cannot download this release.';
    return s.folder + ' is not in a library folder: others cannot download this release.';
  }

  function shareQuestion(s) {
    if (s.library) return 'Share the library folder ' + s.folder + '?';
    const n = s.others || 0;
    if (n === 0) return 'Share ' + s.folder + ' as a new library folder?';
    if (n === 1) return 'Share ' + s.folder + ' as a new library folder, with the 1 other file or folder in it?';
    return 'Share ' + s.folder + ' as a new library folder, with the ' + n + ' other files and folders in it?';
  }

  async function pageImport([id], _, live) {
    const page = h('div');
    const draw = (v) => page.replaceChildren(...importView(v));
    const v = await api('/api/import/' + id);
    draw(v);
    if (v.state === 'running') {
      every(700, async () => {
        if (!live()) return;
        const n = await api('/api/import/' + id).catch(() => null);
        if (!n || !live()) return;
        if (n.state !== 'running') { timers.forEach(clearInterval); timers = []; }
        draw(n);
      });
    }
    return page;
  }

  function importView(v) {
    const out = [
      h('h1', null, 'Import review'),
      h('p', { class: 'lead' }, 'The record you are about to sign, as read from your files.'),
      facts([['Path', bdi(v.path)]]),
    ];
    if (v.state === 'running') return out.concat(h('p', { class: 'muted' }, 'Reading the files…'));
    if (v.state === 'failed') return out.concat(errorBox({ message: v.error }));
    if (v.state === 'signed') {
      return out.concat(h('div', { class: 'msg ok' }, 'Signed. ', h('a', { href: '#/release/' + v.entry }, 'Open the release')));
    }
    const r = v.release || {};
    if (v.sharing) out.push(h('div', { class: 'msg warn' }, sharingText(v.sharing)));
    out.push(h('section', { class: 'panel' },
      h('h2', null, bdi(r.title || '')),
      h('div', { class: 'artist muted' }, bdi(r.artist || '')),
      facts([['Kind', KINDS[r.kind] || r.kind], ['Date', r.date], ['Label', r.label], ['Catalog', r.catalog], ['Event', r.event], ['Folder', r.folder ? bdi(r.folder) : null]])));

    // Findings.
    const order = { blocking: 0, warning: 1, highlight: 2, info: 3 };
    const findings = (v.findings || []).slice().sort((a, b) => order[a.severity] - order[b.severity]);
    const texts = v.texts || {};
    const textRows = new Map();
    out.push(h('section', null, h('h2', null, 'Findings'), findings.length ? h('ul', { class: 'plain' }, findings.map((f) => h('li', null,
      h('span', { class: 'badge ' + f.severity }, f.severity), ' ', f.message,
      f.file ? h('div', { class: 'small muted' },
        texts[f.file] && f.span ? h('button', { type: 'button', class: 'link', onclick: () => showText(f.file, f.span.line) }, bdi(f.file + ':' + f.span.line))
          : bdi(f.file + (f.span ? ':' + f.span.line : ''))) : null))) : h('p', { class: 'empty' }, 'None.')));

    // Files.
    const body = h('tbody');
    function showText(path, line) {
      const tr = textRows.get(path);
      if (!tr) return;
      if (tr.hidden || line) tr.hidden = false; else { tr.hidden = true; return; }
      const pre = tr.querySelector('pre');
      for (const s of pre.querySelectorAll('.hl')) s.classList.remove('hl');
      if (line) {
        const el = pre.children[line - 1];
        if (el) { el.classList.add('hl'); el.scrollIntoView({ block: 'center' }); }
      }
    }
    for (const f of v.files || []) {
      if (!f.path) continue;
      const tr = h('tr', { class: f.dropped ? 'dropped' : null },
        h('td', { class: 'p' }, bdi(f.path)),
        h('td', null, ROLES[f.role] || f.role),
        h('td', { class: 'num' }, size(f.size)),
        h('td', { class: 'act' },
          texts[f.path] ? [h('button', { type: 'button', class: 'small', onclick: () => showText(f.path) }, 'View'), ' '] : null,
          f.role === 'audio' ? null : h('button', {
            type: 'button', class: 'small',
            onclick: (e) => act(e.currentTarget, async () => {
              await api('/api/import/' + v.id + '/edit', f.dropped ? { undrop: [f.path] } : { drop: [f.path] });
              refresh();
            }),
          }, f.dropped ? 'Undo' : 'Drop')));
      add(body, tr);
      if (texts[f.path]) {
        const pre = h('pre', { class: 'text' }, texts[f.path].map((l) => [h('span', null, l), '\n']));
        const row = h('tr', { hidden: true }, h('td', { colspan: 4 }, pre));
        textRows.set(f.path, row);
        add(body, row);
      }
    }
    out.push(h('section', null, h('h2', null, 'Files'), h('div', { class: 'tablewrap' }, h('table', null,
      h('thead', null, h('tr', null, h('th', null, 'Path'), h('th', null, 'Role'), h('th', { class: 'num' }, 'Size'), h('th'))),
      body))));

    // Tracks.
    const tracks = v.tracks || [];
    const multi = new Set(tracks.map((t) => t.disc)).size > 1;
    out.push(h('section', null, h('h2', null, 'Tracks'), h('div', { class: 'tablewrap' }, h('table', null,
      h('thead', null, h('tr', null, h('th', { class: 'num' }, '#'), h('th', null, 'File'), h('th', { class: 'num' }, 'Length'), h('th', null, 'CRC32'))),
      h('tbody', null, tracks.map((t) => h('tr', null,
        h('td', { class: 'num' }, (multi ? t.disc + '.' : '') + t.n),
        h('td', null, bdi(t.file)),
        h('td', { class: 'num' }, length(t.frames, t.rate)),
        h('td', { class: 'mono' }, t.crc32 || ''))))))));

    // Sign or discard.
    const sign = h('button', {
      type: 'button', class: 'primary', disabled: !!v.blocked,
      onclick: async (e) => {
        const btn = e.currentTarget;
        let share = false;
        if (v.sharing) {
          const a = await dialog(shareQuestion(v.sharing), null, [
            { label: 'Share', value: 'yes', class: 'primary' },
            { label: 'Don’t share', value: 'no' },
          ]);
          if (a === null) return;
          share = a === 'yes';
        }
        act(btn, async () => {
          if (share) await api('/api/library/add', { path: v.sharing.folder, shared: true, scan: true });
          const r = await api('/api/import/' + v.id + '/sign', withAs({}));
          location.hash = '#/release/' + r.entry;
        });
      },
    }, signing('Sign'));
    const discard = h('button', {
      type: 'button',
      onclick: async (e) => {
        const btn = e.currentTarget;
        if (await confirm('Discard this import?', 'Discard', 'danger')) act(btn, async () => { await api('/api/import/' + v.id + '/discard', {}); location.hash = '#/files'; });
      },
    }, 'Discard');
    out.push(h('div', { class: 'panel row end' }, discard, sign));
    return out;
  }

  // ---- Downloads ----

  async function pageDownloads(_, __, live) {
    const box = h('div');
    const draw = async () => {
      const d = await api('/api/downloads');
      if (!live()) return;
      box.replaceChildren(d.downloads.length ? h('div', { class: 'panel' }, d.downloads.map(downloadRow)) : h('p', { class: 'empty' }, 'No downloads.'));
    };
    await draw();
    every(1000, () => { if (live()) draw().catch(() => null); });
    return h('div', null, h('h1', null, 'Downloads'), box);
  }

  function downloadRow(j) {
    const running = j.state === 'running';
    const total = j.bytes_total || 0;
    const done = Math.min(j.bytes_done || 0, total);
    const title = j.title || j.record || '';
    return h('div', { class: 'dl', 'data-id': String(j.id) },
      h('div', { class: 'dh' },
        HEX.test(j.record || '') ? h('a', { class: 't', href: '#/release/' + j.record }, bdi(title)) : h('span', { class: 't' }, bdi(title)),
        h('span', { class: 'badge' + (j.state === 'failed' ? ' blocked' : '') }, j.state),
        h('span', { class: 'spacer' }),
        running ? h('button', {
          type: 'button', class: 'small',
          onclick: async (e) => {
            const btn = e.currentTarget;
            if (await confirm('Cancel the download of ' + title + '?', 'Cancel download', 'danger', 'Keep downloading')) {
              act(btn, async () => { await api('/api/downloads/' + j.id + '/cancel', {}); });
            }
          },
        }, 'Cancel') : null),
      running || j.state === 'rebuilding' ? [
        h('progress', { max: total || 1, value: running ? done : total, 'aria-label': 'Progress' }),
        h('div', { class: 'small muted' }, [size(done) + ' / ' + size(total), j.peers ? (j.peers === 1 ? '1 peer' : j.peers + ' peers') : null].filter(Boolean).join(' · ')),
      ] : null,
      j.state === 'done' && (j.output || j.out_dir) ? h('div', { class: 'small muted' }, bdi(j.output || j.out_dir)) : null,
      j.error ? h('div', { class: 'small check-bad' }, j.error) : null,
      j.missing && j.missing.length ? h('div', { class: 'small check-bad' }, 'Missing: ', j.missing.map((m, i) => [i ? '; ' : '', bdi(m)])) : null);
  }

  // ---- Following ----

  async function pageFollowing() {
    const f = await api(url('/api/follows', asParam()));
    remember(S.identities);
    remember(f.following);
    remember(f.trusted);
    remember(f.blocked);
    remember((f.own || {}).trusts);
    remember((f.own || {}).blocks);
    const page = h('div', null, h('h1', null, 'Following'), followForm());
    const keys = f.following.map((a) => a.key);
    const move = async (i, dir) => {
      const k = keys.slice();
      const [x] = k.splice(i, 1);
      k.splice(i + dir, 0, x);
      await api('/api/follows/order', { keys: k });
      refresh();
    };
    add(page, h('section', null, h('h2', null, 'Followed'), f.following.length ? h('ul', { class: 'plain' }, f.following.map((a, i) => h('li', { class: 'item' },
      h('div', { class: 'body' },
        h('div', null, authorEl(a)),
        h('div', { class: 'small muted mono' }, a.fp),
        quotaWarning(a),
        a.trusts && a.trusts.length ? h('div', { class: 'small' }, 'Trusts ', keyList(a.trusts)) : null,
        a.blocks && a.blocks.length ? h('div', { class: 'small' }, 'Blocks ', keyList(a.blocks)) : null),
      h('div', { class: 'acts' },
        h('button', { type: 'button', class: 'small icon', 'aria-label': 'Move up', title: 'Move up', disabled: i === 0, onclick: (e) => act(e.currentTarget, () => move(i, -1)) }, '↑'),
        h('button', { type: 'button', class: 'small icon', 'aria-label': 'Move down', title: 'Move down', disabled: i === keys.length - 1, onclick: (e) => act(e.currentTarget, () => move(i, 1)) }, '↓'),
        h('button', {
          type: 'button', class: 'small',
          onclick: async (e) => {
            const btn = e.currentTarget;
            if (await confirm('Unfollow ' + authorName(a) + '?', 'Unfollow', 'danger')) act(btn, async () => { await api('/api/unfollow', { key: a.key }); refresh(); });
          },
        }, 'Unfollow'))))) : h('p', { class: 'empty' }, 'Nobody.')));

    if (f.trusted.length) {
      add(page, h('section', null, h('h2', null, term('trusted', 'Trusted')), h('ul', { class: 'plain' }, f.trusted.map((a) => h('li', null,
        authorEl(a, false), a.by && a.by.length ? h('span', { class: 'small muted' }, ' · by ', keyList(a.by)) : null, quotaWarning(a))))));
    }
    if (f.blocked.length) {
      add(page, h('section', null, h('h2', null, 'Blocked'), h('ul', { class: 'plain' }, f.blocked.map((a) => h('li', null,
        authorEl(a, false), a.by && a.by.length ? h('span', { class: 'small muted' }, ' · by ', keyList(a.by)) : null)))));
    }

    // The acting identity's own trusts and blocks.
    const own = f.own || { trusts: [], blocks: [] };
    const input = h('input', { type: 'text', placeholder: 'szn1… key or follow link', 'aria-label': 'Key or follow link', spellcheck: 'false' });
    const reg = (what) => (e) => act(e.currentTarget, async () => {
      await api('/api/' + what, withAs({ key: input.value.trim() }));
      refresh();
    });
    const regList = (list, undo, label) => h('ul', { class: 'plain' }, list.map((a) => h('li', { class: 'row' },
      authorEl(a), h('span', { class: 'spacer' }),
      h('button', { type: 'button', class: 'small', onclick: (e) => act(e.currentTarget, async () => { await api('/api/' + undo, withAs({ key: a.key })); refresh(); }) }, label))));
    add(page, h('section', null,
      h('h2', null, S.as ? 'Trusts and blocks of ' + actingName() : 'Your trusts and blocks'),
      own.trusts.length ? [h('h3', null, 'Trusted'), regList(own.trusts, 'untrust', 'Untrust')] : null,
      own.blocks.length ? [h('h3', null, 'Blocked'), regList(own.blocks, 'unblock', 'Unblock')] : null,
      h('div', { class: 'panel row' }, input,
        h('button', { type: 'button', onclick: reg('trust') }, signing('Trust')),
        h('button', { type: 'button', class: 'danger', onclick: reg('block') }, signing('Block')))));
    return page;
  }

  // What a followed or trusted key uses of its quota, on the measure closest to the limit: 812 MB of 1 GB.
  function quotaText(q) {
    const n = (x) => Number(x).toLocaleString('en-US');
    if (q.measure === 'entries') return n(q.used) + ' of ' + n(q.of) + ' entries';
    if (q.measure === 'per_day') return n(q.used) + ' of ' + n(q.of) + ' entries in one day';
    return size(q.used).replace('.0 ', ' ') + ' of ' + size(q.of).replace('.0 ', ' ');
  }

  // The warning of a key near or over its quota, with the button that doubles its limit.
  function quotaWarning(a) {
    const q = a.quota;
    if (!q || q.level === 'ok') return null;
    const over = q.level === 'over';
    return h('div', { class: 'row quota' },
      h('span', { class: 'badge ' + (over ? 'blocking' : 'warning') }, over ? 'over quota' : 'near quota'),
      h('span', { class: 'small' }, quotaText(q)),
      h('button', {
        type: 'button', class: 'small',
        onclick: (e) => act(e.currentTarget, async () => { await api('/api/limit', { key: a.key, limit: 'double' }); refresh(); }),
      }, 'Double the limit'));
  }

  function keyList(list) {
    return list.map((k, i) => {
      const a = typeof k === 'string' ? (NAMES.get(k) || { key: k, fp: k.slice(0, 12) + '…' }) : k;
      return [i ? ', ' : '', authorEl(a, false)];
    });
  }

  // ---- Key ----

  async function pageKey([key]) {
    const k = await api(url('/api/key/' + key, asParam()));
    const rel = await api(url('/api/releases', { by: k.key, limit: 120 }));
    const page = h('div');
    page.dataset.title = authorName(k);
    const isMain = k.key === mainKey();
    const follow = k.local ? null : k.followed
      ? h('button', {
        type: 'button',
        onclick: async (e) => {
          const btn = e.currentTarget;
          if (await confirm('Unfollow ' + authorName(k) + '?', 'Unfollow', 'danger')) act(btn, async () => { await api('/api/unfollow', { key: k.key }); refresh(); });
        },
      }, 'Unfollow')
      : h('button', { type: 'button', class: 'primary', onclick: (e) => act(e.currentTarget, async () => { await api('/api/follow', { key: k.key }); await api('/api/sync', {}).catch(() => null); refresh(); }) }, 'Follow');
    const self = k.key === asKey();
    const trust = self ? null : h('button', { type: 'button', onclick: (e) => act(e.currentTarget, async () => { await api('/api/' + (k.you_trust ? 'untrust' : 'trust'), withAs({ key: k.key })); refresh(); }) }, signing(k.you_trust ? 'Untrust' : 'Trust'));
    const block = self ? null : h('button', { type: 'button', class: 'danger', onclick: (e) => act(e.currentTarget, async () => { await api('/api/' + (k.you_block ? 'unblock' : 'block'), withAs({ key: k.key })); refresh(); }) }, signing(k.you_block ? 'Unblock' : 'Block'));
    add(page, [
      h('div', { class: 'toolbar' }, h('h1', null, bdi(authorName(k))), classBadge(k.class), isMain ? h('span', { class: 'badge' }, 'main identity') : null),
      k.about ? h('p', { class: 'text' }, k.about) : null,
      facts([
        ['Key', h('span', { class: 'mono' }, k.key)],
        ['Fingerprint', h('span', { class: 'mono' }, k.fp)],
        ['Records', String(k.records)],
        [term('trusted', 'Trusted by'), k.trusted_by.length ? keyList(k.trusted_by) : null],
        ['Blocked by', k.blocked_by.length ? keyList(k.blocked_by) : null],
        ['Trusts', k.trusts.length ? keyList(k.trusts) : null],
        ['Blocks', k.blocks.length ? keyList(k.blocks) : null],
        ['Quota', quotaWarning(k)],
      ]),
      h('div', { class: 'row' }, follow, trust, block),
      h('h2', null, 'Releases'),
      rel.releases.length ? cards(rel.releases) : h('p', { class: 'empty' }, 'None.'),
    ]);
    return page;
  }

  // ---- Identity ----

  async function pageIdentity() {
    const asq = asParam();
    const [ids, link, profile, devices, st] = await Promise.all([
      api('/api/identities'), api(url('/api/link', asq)), api(url('/api/profile', asq)), api(url('/api/devices', asq)), api('/api/status'),
    ]);
    S.identities = ids.identities;
    S.status = st;
    const page = h('div', null, h('h1', null, 'Identity'));
    const acting = asKey();

    if (ids.identities.length > 1) {
      add(page, h('section', null, h('h2', null, 'Identities'), h('ul', { class: 'plain' }, ids.identities.map((i) => h('li', { class: 'item' },
        h('div', { class: 'body' },
          h('div', null, h('a', { href: '#/key/' + i.key }, bdi(i.name || i.fp)), ' ',
            i.main ? h('span', { class: 'badge' }, 'main') : null, ' ',
            i.state !== 'active' ? h('span', { class: 'badge unknown' }, i.state) : null),
          h('div', { class: 'small muted mono' }, i.fp)),
        h('div', { class: 'acts' }, i.key === acting ? h('span', { class: 'badge own' }, 'signing') : h('button', { type: 'button', class: 'small', onclick: () => setAs(i.key) }, 'Sign as')))))));
    }

    const linkIn = h('input', { type: 'text', value: link.link, readOnly: true, 'aria-label': 'Follow link', spellcheck: 'false' });
    add(page, h('section', null, h('h2', null, 'Follow link'), h('div', { class: 'panel' },
      h('div', { class: 'row' }, linkIn, h('button', {
        type: 'button',
        onclick: (e) => act(e.currentTarget, async () => {
          linkIn.select();
          try { await navigator.clipboard.writeText(link.link); } catch (_) { document.execCommand('copy'); }
          e.target.textContent = 'Copied';
        }),
      }, 'Copy')),
      facts([['Key', h('span', { class: 'mono' }, link.key)], ['Fingerprint', h('span', { class: 'mono' }, link.fp)]]))));

    const name = h('input', { type: 'text', value: (profile && profile.name) || '', 'aria-label': 'Name' });
    const about = h('textarea', { 'aria-label': 'About', rows: 3 }, (profile && profile.about) || '');
    add(page, h('section', null, h('h2', null, 'Profile'), h('form', {
      class: 'panel',
      onsubmit: (e) => {
        e.preventDefault();
        act(e.currentTarget.querySelector('button'), async () => {
          await api('/api/profile', withAs({ name: name.value, about: about.value }));
          const fresh = await api('/api/identities');
          S.identities = fresh.identities;
          setupAs();
          refresh();
        });
      },
    }, h('div', { class: 'fields' },
      h('label', null, h('span', { class: 'muted small' }, 'Name'), h('div', { class: 'row' }, name)),
      h('label', null, h('span', { class: 'muted small' }, 'About'), about)),
    h('div', { class: 'row end' }, h('button', { type: 'submit', class: 'primary' }, signing('Save'))))));

    add(page, h('section', null, h('h2', null, 'Devices'), h('div', { class: 'tablewrap' }, h('table', null,
      h('thead', null, h('tr', null, h('th', null, 'Fingerprint'), h('th', null, 'Label'), h('th', null, 'Added'))),
      h('tbody', null, devices.devices.map((dv) => h('tr', null,
        h('td', null, h('span', { class: 'mono' }, dv.fp),
          dv.this ? [' ', h('span', { class: 'badge own' }, 'this computer')] : null, dv.revoked ? [' ', h('span', { class: 'badge blocked' }, 'revoked')] : null),
        h('td', null, bdi(dv.label || '')), h('td', { class: 'nowrap' }, day(dv.added)))))))));

    const net = st.net || {};
    add(page, h('section', null, h('h2', null, 'Node'), h('div', { class: 'panel' }, facts([
      ['Data folder', st.data_dir],
      ['Download folder', st.download_dir],
      ['Peers', net.running ? String(net.connected) : 'network off'],
      ['Library folders', String(st.library_folders)],
      ['Version', st.version],
    ]))));
    return page;
  }

  // ---- Header ----

  function setAs(key) {
    S.as = key && key !== mainKey() ? key : null;
    store('szn.as', S.as);
    setupAs();
    refresh();
  }

  function setupAs() {
    const sel = $('#as');
    const wrap = $('#as-wrap');
    if (S.as && !local(S.as)) S.as = null;
    wrap.hidden = S.identities.length < 2;
    sel.replaceChildren(...S.identities.map((i) => h('option', { value: i.key, selected: i.key === asKey() }, i.name || i.fp)));
  }

  function setupTheme() {
    const btn = $('#theme');
    const root = document.documentElement;
    const system = () => (window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
    const saved = load('szn.theme');
    if (saved === 'dark' || saved === 'light') root.dataset.theme = saved;
    const draw = () => {
      const dark = (root.dataset.theme || system()) === 'dark';
      btn.textContent = dark ? '☀' : '☾';
      btn.setAttribute('aria-label', dark ? 'Light theme' : 'Dark theme');
      btn.title = dark ? 'Light theme' : 'Dark theme';
    };
    btn.addEventListener('click', () => {
      const next = (root.dataset.theme || system()) === 'dark' ? 'light' : 'dark';
      root.dataset.theme = next;
      store('szn.theme', next === system() ? null : next);
      if (next === system()) delete root.dataset.theme;
      draw();
    });
    if (window.matchMedia) window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', draw);
    draw();
  }

  async function boot() {
    setupTheme();
    $('#search').addEventListener('submit', (e) => {
      e.preventDefault();
      const q = $('#q').value.trim();
      if (q) location.hash = url('#/search', { q });
    });
    $('#as').addEventListener('change', (e) => setAs(e.target.value));
    try {
      const [st, ids] = await Promise.all([api('/api/status'), api('/api/identities')]);
      S.status = st;
      S.identities = ids.identities;
    } catch (e) {
      if (e.status !== 401) $('#main').replaceChildren(errorBox(e));
      return;
    }
    const saved = load('szn.as');
    if (saved && local(saved) && saved !== mainKey()) S.as = saved;
    setupAs();
    window.addEventListener('hashchange', render);
    render();
  }

  boot();
})();
