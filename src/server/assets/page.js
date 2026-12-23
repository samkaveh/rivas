// rivas web preview ─ progressive enhancement over server-rendered HTML.
(() => {
  'use strict';

  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const body = document.body;
  const narrow = () => window.matchMedia('(max-width: 900px)').matches;
  const typing = () => {
    const el = document.activeElement;
    return el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable);
  };
  const icon = (name) => {
    const tpl = document.getElementById('icon-' + name);
    return tpl ? tpl.innerHTML : '';
  };
  const store = {
    get(k) { try { return localStorage.getItem(k); } catch { return null; } },
    set(k, v) { try { localStorage.setItem(k, v); } catch { /* private mode */ } },
  };

  // ── Toast ───────────────────────────────────────────────────────────────
  let toastTimer;
  function toast(text) {
    const el = $('#toast');
    el.textContent = text;
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 1800);
  }

  // ── Theme ───────────────────────────────────────────────────────────────
  function currentTheme() { return document.documentElement.dataset.theme; }
  function setTheme(theme, persist = true) {
    document.documentElement.dataset.theme = theme;
    if (persist) store.set('rivas-theme', theme);
    $('#theme-btn')?.setAttribute('aria-label', theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme');
  }
  function toggleTheme() {
    setTheme(currentTheme() === 'dark' ? 'light' : 'dark');
    // Diagrams bake in their colors; re-render them for the new theme.
    if ($('.markdown-body .mermaid')) refresh();
  }
  window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', (e) => {
    if (!store.get('rivas-theme')) setTheme(e.matches ? 'dark' : 'light', false);
  });

  // ── Sidebar ─────────────────────────────────────────────────────────────
  function toggleSidebar(force) {
    if (narrow()) {
      const open = force ?? !body.classList.contains('sidebar-open');
      body.classList.toggle('sidebar-open', open);
      if (open) setTimeout(() => $('#filter')?.focus({ preventScroll: true }), 50);
    } else {
      const hidden = force === undefined ? !body.classList.contains('sidebar-hidden') : !force;
      body.classList.toggle('sidebar-hidden', hidden);
      store.set('rivas-sidebar', hidden ? 'hidden' : 'shown');
    }
  }
  if (store.get('rivas-sidebar') === 'hidden') body.classList.add('sidebar-hidden');

  // ── File filter ─────────────────────────────────────────────────────────
  function applyFilter(q) {
    q = q.trim().toLowerCase();
    let shown = 0;
    $$('.tree .tree-file').forEach((a) => {
      const hit = !q || a.dataset.path.toLowerCase().includes(q);
      a.hidden = !hit;
      if (hit) shown++;
    });
    $$('.tree details').forEach((d) => {
      if (!q) { d.hidden = false; return; }
      const any = $$('.tree-file', d).some((a) => !a.hidden);
      d.hidden = !any;
      if (any) d.open = true;
    });
    const empty = $('.tree-empty');
    if (empty) empty.hidden = shown > 0;
  }

  // ── Progress ────────────────────────────────────────────────────────────
  const progress = {
    start() {
      const bar = $('#progress');
      bar.classList.add('active');
      bar.style.width = '30%';
      this.t = setTimeout(() => { bar.style.width = '75%'; }, 150);
    },
    done() {
      const bar = $('#progress');
      clearTimeout(this.t);
      bar.style.width = '100%';
      setTimeout(() => { bar.classList.remove('active'); bar.style.width = '0'; }, 250);
    },
  };

  // ── Live status ─────────────────────────────────────────────────────────
  function setLive(state, label) {
    const el = $('#live');
    if (!el) return;
    el.className = 'live hide-narrow ' + state;
    $('.label', el).textContent = label;
  }

  // ── Enhancements applied to freshly rendered markdown ───────────────────
  function slugify(text, used) {
    let base = text.toLowerCase().trim()
      .replace(/[^\p{L}\p{N}\s-]/gu, '')
      .replace(/\s+/g, '-') || 'section';
    let slug = base, n = 1;
    while (used.has(slug)) slug = `${base}-${n++}`;
    used.add(slug);
    return slug;
  }

  function enhanceHeadings(root) {
    const used = new Set();
    $$('h1, h2, h3, h4, h5, h6', root).forEach((h) => {
      if (!h.id) h.id = slugify(h.textContent, used); else used.add(h.id);
      if (!$('.anchor', h)) {
        const a = document.createElement('a');
        a.className = 'anchor';
        a.href = '#' + h.id;
        a.setAttribute('aria-label', 'Link to this section');
        a.textContent = '#';
        h.prepend(a);
      }
    });
  }

  let tocObserver;
  function buildToc(root) {
    const toc = $('#toc');
    if (!toc) return;
    const heads = $$('h2, h3', root);
    tocObserver?.disconnect();
    if (heads.length < 2) { toc.hidden = true; return; }
    toc.hidden = false;
    const links = heads.map((h) => {
      const a = document.createElement('a');
      a.href = '#' + h.id;
      a.className = 'depth-' + h.tagName[1];
      a.textContent = h.textContent.replace(/^#/, '').trim();
      return a;
    });
    toc.replaceChildren(Object.assign(document.createElement('p'), { className: 'toc-title', textContent: 'On this page' }), ...links);
    // The current section is the last heading above the top third of the
    // viewport — correct even after large jumps (search, anchors, End key).
    const scroller = $('#scroller');
    let raf = 0;
    const update = () => {
      raf = 0;
      const line = scroller.getBoundingClientRect().top + scroller.clientHeight / 3;
      let idx = 0;
      heads.forEach((h, i) => { if (h.getBoundingClientRect().top <= line) idx = i; });
      links.forEach((a, i) => a.classList.toggle('active', i === idx));
    };
    const onScroll = () => { if (!raf) raf = requestAnimationFrame(update); };
    scroller.addEventListener('scroll', onScroll, { passive: true });
    tocObserver = { disconnect: () => scroller.removeEventListener('scroll', onScroll) };
    update();
  }

  function enhanceCode(root) {
    $$('pre > code', root).forEach((code) => {
      const pre = code.parentElement;
      const lang = (code.className.match(/language-([\w+#-]+)/) || [])[1] || '';
      if (lang === 'mermaid') return;
      // Highlighting is independent of wrapping so it can be applied later,
      // once highlight.js has loaded.
      if (window.hljs && !code.dataset.highlighted) {
        try {
          if (lang && hljs.getLanguage(lang)) hljs.highlightElement(code);
          else { code.classList.add('hljs'); code.dataset.highlighted = 'yes'; }
        } catch { /* leave plain */ }
      }
      if (pre.parentElement.classList.contains('codeblock') || pre.parentElement.classList.contains('code-body')) return;
      const wrap = document.createElement('div');
      wrap.className = 'codeblock';
      const head = document.createElement('div');
      head.className = 'codeblock-head';
      // A whole file (rather than a fenced block) gets its name in the header
      // and a line-number gutter.
      const fileView = pre.parentElement.closest('.file-view');
      const label = fileView
        ? `${(body.dataset.rel || '').split('/').pop()} · ${fileView.dataset.lines} lines${lang && lang !== 'plaintext' ? ' · ' + lang : ''}`
        : (lang || 'text');
      head.innerHTML = `<span></span><button class="btn" type="button" aria-label="Copy code">${icon('copy')}<span class="label">Copy</span></button>`;
      $('button', head).addEventListener('click', async (e) => {
        await navigator.clipboard.writeText(code.textContent);
        const btn = e.currentTarget;
        btn.innerHTML = `${icon('check')}<span class="label">Copied</span>`;
        setTimeout(() => { btn.innerHTML = `${icon('copy')}<span class="label">Copy</span>`; }, 1500);
      });
      head.firstChild.textContent = label;
      pre.replaceWith(wrap);
      if (fileView) {
        const n = Number(fileView.dataset.lines) || 1;
        const gutter = document.createElement('div');
        gutter.className = 'line-numbers';
        gutter.setAttribute('aria-hidden', 'true');
        gutter.textContent = Array.from({ length: n }, (_, i) => i + 1).join('\n');
        const codeBody = document.createElement('div');
        codeBody.className = 'code-body';
        codeBody.append(gutter, pre);
        wrap.append(head, codeBody);
      } else {
        wrap.append(head, pre);
      }
    });
  }

  function enhanceTables(root) {
    $$('table', root).forEach((t) => {
      if (t.parentElement.classList.contains('table-wrap')) return;
      const wrap = document.createElement('div');
      wrap.className = 'table-wrap';
      t.replaceWith(wrap);
      wrap.append(t);
    });
  }

  const ALERTS = { note: 'Note', tip: 'Tip', important: 'Important', warning: 'Warning', caution: 'Caution' };
  function enhanceAlerts(root) {
    $$('blockquote[class*="markdown-alert-"]', root).forEach((q) => {
      if ($('.alert-title', q)) return;
      const kind = (q.className.match(/markdown-alert-(\w+)/) || [])[1];
      const title = document.createElement('p');
      title.className = 'alert-title';
      title.innerHTML = `${icon('info')}${ALERTS[kind] || kind}`;
      q.prepend(title);
    });
  }

  function renderMath(root) {
    if (!window.renderMathInElement) return;
    try {
      renderMathInElement(root, {
        delimiters: [
          { left: '$$', right: '$$', display: true },
          { left: '\\[', right: '\\]', display: true },
          { left: '$', right: '$', display: false },
          { left: '\\(', right: '\\)', display: false },
        ],
        throwOnError: false,
      });
    } catch (e) { console.error('KaTeX:', e); }
  }

  async function renderMermaid(root) {
    const blocks = $$('pre > code.language-mermaid', root);
    if (!blocks.length || !window.mermaid) return;
    mermaid.initialize({ startOnLoad: false, theme: currentTheme() === 'dark' ? 'dark' : 'default', securityLevel: 'strict' });
    const nodes = blocks.map((code) => {
      const div = document.createElement('div');
      div.className = 'mermaid';
      div.textContent = code.textContent;
      code.parentElement.replaceWith(div);
      return div;
    });
    try { await mermaid.run({ nodes }); } catch (e) { console.error('Mermaid:', e); }
  }

  // Structure first (instant, no dependencies), then the CDN-backed passes
  // (math, diagrams, highlighting) as soon as each library is available.
  // Every pass is idempotent, so running enhance() again is always safe.
  async function enhance() {
    const root = $('#markdown-body');
    if (!root) return;
    enhanceHeadings(root);
    enhanceTables(root);
    enhanceAlerts(root);
    buildToc(root);
    setLive('busy', 'Rendering');
    renderMath(root);
    await renderMermaid(root);
    enhanceCode(root);
    const src = $('#source-code');
    if (src && window.hljs && !src.dataset.highlighted) {
      try { hljs.highlightElement(src); } catch { /* plain */ }
    }
    showFound(false);
    setLive('', 'Live');
  }

  // ── Navigation (fetch + swap, no full reload) ───────────────────────────
  async function navigate(url, { push = true, keepScroll = false } = {}) {
    if (editor.dirty && !confirm('Discard unsaved changes?')) return;
    const scroller = $('#scroller');
    const top = scroller.scrollTop;
    progress.start();
    $('.page')?.classList.add('loading');
    try {
      const res = await fetch(url, { headers: { 'X-Rivas-Partial': '1' } });
      if (!res.ok) { location.href = url; return; }
      const doc = new DOMParser().parseFromString(await res.text(), 'text/html');
      for (const id of ['markdown-body', 'source', 'crumbs']) {
        const next = doc.getElementById(id), cur = document.getElementById(id);
        if (next && cur) cur.replaceWith(next);
      }
      body.dataset.rel = doc.body.dataset.rel || '';
      body.dataset.kind = doc.body.dataset.kind || '';
      body.dataset.format = doc.body.dataset.format || '';
      exportMenu.toggle(false);
      syncChrome();
      document.title = doc.title;
      if (push) history.pushState(null, '', url);
      markActive();
      if (narrow()) toggleSidebar(false);
      await enhance();
      editor.load();
      const hash = new URL(url, location.href).hash;
      if (keepScroll) scroller.scrollTop = top;
      else if (new URL(url, location.href).searchParams.has('line')) showFound(true);
      else if (hash) document.getElementById(decodeURIComponent(hash.slice(1)))?.scrollIntoView();
      else scroller.scrollTop = 0;
    } catch (e) {
      console.error('Navigation failed:', e);
      location.href = url;
    } finally {
      $('.page')?.classList.remove('loading');
      progress.done();
    }
  }
  const refresh = () => navigate(location.href, { push: false, keepScroll: true });

  function markActive() {
    const path = decodeURIComponent(location.pathname);
    $$('.tree-file').forEach((a) => {
      const on = decodeURIComponent(a.getAttribute('href')) === path.replace(/^\/diff\//, '/view/');
      a.classList.toggle('active', on);
      if (on) {
        a.setAttribute('aria-current', 'page');
        for (let d = a.closest('details'); d; d = d.parentElement.closest('details')) d.open = true;
      } else a.removeAttribute('aria-current');
    });
  }

  // ── Source view & copy ──────────────────────────────────────────────────
  function toggleSource(force) {
    const on = force ?? !body.classList.contains('view-source');
    body.classList.toggle('view-source', on);
    $('#source-btn')?.setAttribute('aria-pressed', String(on));
    showFound(false);
  }
  async function copyMarkdown() {
    const text = editor.active ? $('#editor-input').value : ($('#source-code')?.textContent ?? '');
    await navigator.clipboard.writeText(text);
    toast(body.dataset.format === 'markdown' ? 'Markdown copied' : 'Copied');
  }

  // ── Export (Markdown → standalone HTML / PDF) ───────────────────────────
  const exportUrl = (query) => '/export/' + encodeURI(body.dataset.rel || '') + '?' + query;
  const exportMenu = {
    get el() { return $('#export-menu'); },
    toggle(force) {
      const list = $('.menu-list', this.el);
      const on = force ?? list.hidden;
      list.hidden = !on;
      $('[data-action="export-menu"]', this.el).setAttribute('aria-expanded', String(on));
      if (on) $('.menu-item', list)?.focus();
    },
  };
  function canExport() {
    if (body.dataset.format === 'markdown') return true;
    toast('Export works on Markdown files');
    return false;
  }
  function download(url) {
    const a = document.createElement('a');
    a.href = url;
    a.download = '';
    document.body.append(a);
    a.click();
    a.remove();
  }
  function warnUnsaved() {
    if (editor.dirty) toast('Exporting the saved file — save to include your edits');
  }
  function exportHtml() {
    if (!canExport()) return;
    warnUnsaved();
    download(exportUrl('format=html'));
  }
  function exportPrint() {
    if (!canExport()) return;
    warnUnsaved();
    window.open(exportUrl('format=html&print=1'), '_blank', 'noopener');
  }
  async function exportPdf() {
    if (!canExport()) return;
    warnUnsaved();
    setLive('busy', 'Exporting');
    try {
      const res = await fetch(exportUrl('format=pdf'));
      if (res.status === 501) {
        // No headless browser on this machine: print to PDF from here instead.
        toast('Choose “Save as PDF” in the print dialog');
        exportPrint();
        return;
      }
      if (!res.ok) throw new Error(await res.text());
      const url = URL.createObjectURL(await res.blob());
      const a = document.createElement('a');
      a.href = url;
      a.download = (body.dataset.rel || 'document').split('/').pop().replace(/\.[^.]+$/, '') + '.pdf';
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
      toast('PDF exported');
    } catch (e) {
      console.error('PDF export failed:', e);
      toast('PDF export failed — opening print view');
      exportPrint();
    } finally {
      setLive('', 'Live');
    }
  }

  // ── Diff (compare any two versions of a file) ──────────────────────────
  const encPath = (p) => (p || '').split('/').map(encodeURIComponent).join('/');
  function syncChrome() {
    $('#diff-btn')?.setAttribute('aria-pressed', String(body.dataset.format === 'diff'));
  }
  function toggleDiff() {
    const rel = body.dataset.rel || '';
    if (body.dataset.format === 'diff') { navigate('/view/' + encPath(rel)); return; }
    if (body.dataset.kind !== 'file' || !['markdown', 'code'].includes(body.dataset.format)) {
      toast('Open a text file to compare its versions');
      return;
    }
    const view = store.get('rivas-diff-view');
    navigate('/diff/' + encPath(rel) + (view === 'split' ? '?view=split' : ''));
  }
  const diffForm = () => $('#diff-form');
  // Picking another file while comparing shows that file's diff. Sides that
  // name a specific file don't carry over.
  function keepDiff(href) {
    if (body.dataset.format !== 'diff' || !href.startsWith('/view/')) return href;
    const params = new URLSearchParams(location.search);
    if (['a', 'b'].some((k) => (params.get(k) || '').includes(':'))) {
      params.delete('a');
      params.delete('b');
    }
    const query = params.toString();
    return '/diff/' + href.slice('/view/'.length) + (query ? '?' + query : '');
  }
  function diffGo({ keepScroll = false } = {}) {
    const form = diffForm();
    if (!form) return;
    const params = new URLSearchParams(new FormData(form));
    if (params.get('ctx') === '3') params.delete('ctx');
    if (params.get('view') === 'unified') params.delete('view');
    navigate('/diff/' + encPath(body.dataset.rel) + '?' + params.toString(), { keepScroll });
  }
  // "Another file…" / "Revision…" ask for a value, then select it.
  function askSide(select) {
    const prev = select.dataset.prev ?? '';
    let spec = null;
    if (select.value === '__file') {
      const p = prompt('Compare with which file? Path from the workspace root:', '');
      if (p && p.trim()) spec = 'file:' + p.trim().replace(/^\/+/, '');
    } else if (select.value === '__rev') {
      const r = prompt('Compare with which revision? A commit, branch, tag, HEAD~3, or rev:path for another file at that revision:', 'HEAD~1');
      if (r && r.trim()) spec = r.trim();
    } else {
      return true;
    }
    if (!spec) { select.value = prev; return false; }
    let opt = Array.from(select.options).find((o) => o.value === spec);
    if (!opt) {
      opt = new Option(spec.replace(/^file:/, ''), spec);
      select.prepend(opt);
    }
    select.value = spec;
    return true;
  }
  function swapSides() {
    const a = $('select[name="a"]', diffForm()), b = $('select[name="b"]', diffForm());
    if (!a || !b) return;
    const va = a.value, vb = b.value;
    const la = a.selectedOptions[0]?.text || va, lb = b.selectedOptions[0]?.text || vb;
    const ensure = (sel, v, label) => {
      if (!Array.from(sel.options).some((o) => o.value === v)) sel.prepend(new Option(label, v));
      sel.value = v;
    };
    ensure(a, vb, lb);
    ensure(b, va, la);
    diffGo({ keepScroll: true });
  }
  function toggleDiffLayout() {
    const form = diffForm();
    if (!form) return;
    const next = form.elements.view.value === 'split' ? 'unified' : 'split';
    form.elements.view.value = next;
    store.set('rivas-diff-view', next);
    diffGo({ keepScroll: true });
  }
  function jumpHunk(dir) {
    const heads = $$('.diff-table tr.hunk-head');
    if (!heads.length) return;
    const scroller = $('#scroller');
    const bar = $('.diff-bar');
    const line = scroller.getBoundingClientRect().top + (bar ? bar.offsetHeight + 16 : 16);
    const tops = heads.map((h) => h.getBoundingClientRect().top - line);
    let idx = -1;
    if (dir > 0) idx = tops.findIndex((t) => t > 2);
    else tops.forEach((t, i) => { if (t < -2) idx = i; });
    if (idx < 0) { toast(dir > 0 ? 'Last change' : 'First change'); return; }
    scroller.scrollTo({ top: scroller.scrollTop + tops[idx], behavior: 'smooth' });
    heads.forEach((h, i) => h.classList.toggle('current', i === idx));
  }
  document.addEventListener('change', (e) => {
    const form = diffForm();
    if (!form || !form.contains(e.target)) return;
    if (e.target.matches('[data-diff-side]') && !askSide(e.target)) return;
    if (e.target.name === 'view') store.set('rivas-diff-view', e.target.value);
    diffGo({ keepScroll: e.target.name === 'view' || e.target.name === 'ctx' });
  });
  document.addEventListener('focusin', (e) => {
    if (e.target.matches?.('[data-diff-side]')) e.target.dataset.prev = e.target.value;
  });
  document.addEventListener('submit', (e) => {
    if (e.target.id !== 'diff-form') return;
    e.preventDefault();
    diffGo();
  });

  // ── Editor with live preview ────────────────────────────────────────────
  const editor = {
    active: false,
    dirty: false,
    timer: null,
    get input() { return $('#editor-input'); },
    state(text, cls = '') {
      const el = $('#save-state');
      el.textContent = text;
      el.className = 'save-state ' + cls;
    },
    load() {
      if (!this.active) return;
      this.input.value = $('#source-code')?.textContent ?? '';
      $('#editor-title').textContent = body.dataset.rel || '';
      this.dirty = false;
      this.state('Saved');
    },
    toggle(force) {
      if (body.dataset.kind !== 'file' || !['markdown', 'code'].includes(body.dataset.format)) { toast('Open a Markdown or text file to edit it'); return; }
      const on = force ?? !this.active;
      if (!on && this.dirty && !confirm('Discard unsaved changes?')) return;
      this.active = on;
      body.classList.toggle('editing', on);
      body.classList.remove('preview-tab');
      $('#edit-btn')?.setAttribute('aria-pressed', String(on));
      if (on) {
        toggleSource(false);
        this.load();
        this.input.focus();
      } else if (this.dirty) {
        this.dirty = false;
        refresh();
      }
    },
    changed() {
      this.dirty = true;
      this.state('Unsaved', 'dirty');
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.preview(), 250);
    },
    async preview() {
      try {
        const res = await fetch('/api/render/' + encodeURI(body.dataset.rel), {
          method: 'POST',
          headers: { 'Content-Type': 'text/plain; charset=utf-8', 'X-Rivas-Render': '1' },
          body: this.input.value,
        });
        if (!res.ok) return;
        const mdBody = $('#markdown-body');
        mdBody.innerHTML = await res.text();
        await enhance();
      } catch { /* keep the last preview */ }
    },
    async save() {
      if (!this.active) return;
      this.state('Saving…');
      try {
        const res = await fetch('/api/save/' + encodeURI(body.dataset.rel), {
          method: 'PUT',
          headers: { 'Content-Type': 'text/plain; charset=utf-8', 'X-Rivas-Save': '1' },
          body: this.input.value,
        });
        if (!res.ok) throw new Error(res.status);
        this.dirty = false;
        $('#source-code').textContent = this.input.value;
        this.state('Saved');
        toast('Saved');
      } catch {
        this.state('Save failed', 'error');
      }
    },
  };

  // ── Live reload (server-sent events) ────────────────────────────────────
  // Browsers allow only about six connections per server, shared by all its
  // tabs, and this one never closes. Only visible tabs hold it, or a handful
  // of open tabs would leave every later request waiting forever.
  let es = null;
  function connectLive() {
    if (es || document.hidden) return;
    es = new EventSource('/api/events');
    es.onopen = () => setLive('', 'Live');
    es.onerror = () => setLive('offline', 'Offline');
    es.onmessage = (e) => {
      if (e.data !== 'reload') return;
      // Never clobber text the user is typing; saving re-syncs the editor.
      if (editor.active && editor.dirty) return;
      refresh();
    };
  }
  function disconnectLive() {
    es?.close();
    es = null;
  }
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) { disconnectLive(); return; }
    connectLive();
    // Catch up on anything saved while the tab was in the background.
    if (!(editor.active && editor.dirty)) refresh();
  });
  window.addEventListener('pagehide', disconnectLive);
  window.addEventListener('pageshow', connectLive);

  // ── Search in files ─────────────────────────────────────────────────────
  const finder = {
    timer: null,
    request: null,
    regex: false,
    index: -1,
    get dialog() { return $('#search'); },
    get input() { return $('#search-input'); },
    get list() { return $('#search-results'); },
    get hits() { return $$('.search-hit', this.list); },
    replacing: false,
    truncated: false,
    // The listed hits that are ticked, once the list fits what was typed.
    get chosen() { return this.hits.filter((row) => !row.classList.contains('left-out')).map((row) => row.hit); },
    toggleReplace(on = !this.replacing) {
      if (on === this.replacing) return;
      this.replacing = on;
      $('#replace-toggle').setAttribute('aria-pressed', String(on));
      $('#replace-bar').hidden = !on;
      if (!this.dialog.open) return;
      (on && this.input.value ? $('#replace-input') : this.input).focus();
      this.search(true);
    },
    syncReplace(ready) {
      $('#replace-all').disabled = !(ready && this.replacing && !this.truncated && this.chosen.length);
    },
    async replaceAll() {
      if ($('#replace-all').disabled) return;
      if (editor.dirty) { this.status('Save or discard your edits first', true); return; }
      const hits = this.chosen;
      const count = hits.reduce((n, h) => n + h.new.length, 0);
      const files = new Set(hits.map((h) => h.path)).size;
      const text = $('#replace-input').value;
      if (!confirm(`Replace ${count} ${count === 1 ? 'match' : 'matches'} in ${files} ${files === 1 ? 'file' : 'files'} ${text ? `with “${text}”` : 'with nothing (delete them)'}?\n\nThis changes the files on disk and cannot be undone here.`)) return;
      this.syncReplace(false);
      try {
        const res = await fetch('/api/replace', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'X-Rivas-Replace': '1' },
          body: JSON.stringify({ q: this.input.value, regex: this.regex, replace: text, lines: hits.map((h) => [h.path, h.line, h.check]) }),
        });
        if (!res.ok) throw new Error(res.status);
        const data = await res.json();
        await this.search();
        this.status(data.error || data.summary, !data.complete);
      } catch {
        this.status('Replacing failed', true);
      }
    },
    open(replacing = false) {
      if (this.dialog.open) return;
      this.toggleReplace(replacing);
      this.dialog.showModal();
      this.input.focus();
      this.input.select();
      // Files may have changed since the results were listed.
      if (this.input.value) this.search(true);
    },
    status(text, error = false) {
      const el = $('#search-status');
      el.textContent = text;
      el.classList.toggle('error', error);
    },
    queue() {
      clearTimeout(this.timer);
      this.syncReplace(false);
      this.timer = setTimeout(() => this.search(), 120);
    },
    toggleRegex() {
      this.regex = !this.regex;
      $('#search-regex').setAttribute('aria-pressed', String(this.regex));
      this.input.focus();
      this.search();
    },
    async search(keepIndex = false) {
      clearTimeout(this.timer);
      this.request?.abort();
      this.syncReplace(false);
      const request = this.request = new AbortController();
      const q = this.input.value;
      if (!q) { this.show([]); this.status('Lowercase finds any case; a capital letter matches exactly'); return; }
      try {
        const params = new URLSearchParams({ q });
        if (this.regex) params.set('regex', '1');
        if (this.replacing) params.set('replace', $('#replace-input').value);
        const res = await fetch('/api/search?' + params, { signal: request.signal });
        if (!res.ok) throw new Error(res.status);
        const data = await res.json();
        if (data.error) { this.show([]); this.status('Invalid regex: ' + data.error, true); return; }
        this.truncated = data.truncated;
        this.show(data.hits, keepIndex ? this.index : 0);
        this.status(!data.hits.length ? 'No matches'
          : this.replacing && data.truncated ? data.summary + ' · too many to replace, narrow the search' : data.summary);
        this.syncReplace(true);
      } catch (e) {
        if (e.name === 'AbortError') return;
        this.show([]);
        this.status('Search failed', true);
      }
    },
    show(hits, index = 0) {
      const make = (tag, cls, text = '') => Object.assign(document.createElement(tag), { className: cls, textContent: text });
      const rows = [];
      let file = null;
      hits.forEach((hit, i) => {
        if (hit.path !== file) {
          file = hit.path;
          const cut = file.lastIndexOf('/') + 1;
          const head = make('div', 'search-file');
          head.setAttribute('role', 'presentation');
          head.append(make('span', 'dir', file.slice(0, cut)), file.slice(cut));
          rows.push(head);
        }
        const row = make('a', 'search-hit');
        row.id = 'search-hit-' + i;
        row.tabIndex = -1;
        row.setAttribute('role', 'option');
        row.href = '/view/' + encPath(hit.path) + '?' + new URLSearchParams({ line: hit.line, find: hit.match });
        const text = make('span', 'text');
        let n = 0;
        text.append(...hit.segments.flatMap(([found, part]) => {
          if (!found) return [part];
          return this.replacing ? [make('del', '', part), make('ins', '', hit.new[n++] ?? '')] : [make('mark', '', part)];
        }));
        row.hit = hit;
        if (this.replacing) {
          const tick = Object.assign(document.createElement('input'), { type: 'checkbox', checked: true, tabIndex: -1 });
          tick.setAttribute('aria-label', 'Replace on this line');
          row.append(tick);
        }
        row.append(make('span', 'ln', hit.line), text);
        rows.push(row);
      });
      this.list.replaceChildren(...rows);
      this.list.scrollTop = 0;
      this.select(Math.min(Math.max(index, 0), hits.length - 1));
    },
    select(index) {
      const hits = this.hits;
      hits[this.index]?.removeAttribute('aria-selected');
      this.index = index;
      const row = hits[index];
      if (!row) { this.input.removeAttribute('aria-activedescendant'); return; }
      row.setAttribute('aria-selected', 'true');
      this.input.setAttribute('aria-activedescendant', row.id);
      row.scrollIntoView({ block: 'nearest' });
    },
    move(by) {
      const last = this.hits.length - 1;
      if (last >= 0) this.select(Math.min(Math.max(this.index + by, 0), last));
    },
    // Ticks or unticks a line: only ticked ones are replaced.
    leaveOut(row) {
      const out = row.classList.toggle('left-out');
      $('input', row).checked = !out;
      this.syncReplace(true);
    },
    key(e) {
      if (e.isComposing) return;
      // Buttons keep their own keys.
      if (e.key === 'Enter' && e.target.closest('button')) return;
      const ctrl = e.ctrlKey && !e.metaKey && !e.altKey;
      if (e.key === 'ArrowDown' || (ctrl && (e.key === 'j' || e.key === 'n'))) this.move(1);
      else if (e.key === 'ArrowUp' || (ctrl && (e.key === 'k' || e.key === 'p'))) this.move(-1);
      else if (e.key === 'PageDown') this.move(10);
      else if (e.key === 'PageUp') this.move(-10);
      else if (e.key === 'Enter') this.hits[this.index]?.click();
      else if (e.altKey && e.code === 'KeyR') this.toggleRegex();
      else if (e.altKey && e.code === 'KeyH') this.toggleReplace();
      else if (e.altKey && e.code === 'KeyX' && this.replacing) { if (this.hits[this.index]) { this.leaveOut(this.hits[this.index]); this.move(1); } }
      else return;
      e.preventDefault();
      e.stopPropagation();
    },
  };

  // The range of the `n`th line (from 0) of an element's text.
  function lineRange(el, n) {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    let started = false;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      let at = 0;
      while (!started && n > 0) {
        const nl = node.data.indexOf('\n', at);
        if (nl < 0) break;
        at = nl + 1;
        n--;
      }
      if (!started && n > 0) continue;
      if (!started) { range.setStart(node, at); started = true; }
      const end = node.data.indexOf('\n', at);
      range.setEnd(node, end < 0 ? node.length : end);
      if (end >= 0) break;
    }
    return started ? range : null;
  }

  // The first place in `scope` (a range) that reads `text`, even when it is
  // spread over several elements.
  function findText(scope, text) {
    const root = scope.commonAncestorContainer;
    const nodes = [];
    if (root.nodeType === Node.TEXT_NODE) nodes.push(root);
    else {
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let n = walker.nextNode(); n; n = walker.nextNode()) if (scope.intersectsNode(n)) nodes.push(n);
    }
    const parts = nodes.map((n) => n.data.slice(
      n === scope.startContainer ? scope.startOffset : 0, n === scope.endContainer ? scope.endOffset : n.length));
    const start = parts.join('').indexOf(text);
    if (!text || start < 0) return null;
    const range = document.createRange();
    let at = 0;
    nodes.forEach((n, i) => {
      const from = n === scope.startContainer ? scope.startOffset : 0;
      const next = at + parts[i].length;
      if (start >= at && start < next) range.setStart(n, from + start - at);
      if (start + text.length > at && start + text.length <= next) range.setEnd(n, from + start + text.length - at);
      at = next;
    });
    return range;
  }

  // Opened from a search result (`?line=N&find=text`): highlight the match
  // and, unless the reader has moved on, bring it into view.
  function showFound(scroll) {
    const marks = window.Highlight && CSS.highlights;
    marks?.delete('found');
    marks?.delete('found-line');
    const params = new URLSearchParams(location.search);
    const line = Number(params.get('line')) - 1;
    if (!(line >= 0) || body.dataset.format === 'diff') return;
    const text = params.get('find') || '';
    let row = null;
    let target = null;
    if (body.classList.contains('view-source')) {
      row = lineRange($('#source-code'), line);
    } else if ($('.file-view')) {
      row = lineRange($('.file-view pre code'), line);
    } else {
      target = $('#line-target');
      if (!target) return;
      const block = target.nextElementSibling;
      const code = block?.matches('pre, .codeblock') && $('code', block);
      // Lines of a fenced block start after its opening fence.
      if (code) row = lineRange(code, Math.max(line - Number(target.dataset.line) - 1, 0));
    }
    let found = null;
    if (row) {
      found = findText(row, text);
      marks?.set('found-line', new Highlight(row));
    } else if (target) {
      const rest = document.createRange();
      rest.setStartAfter(target);
      const block = target.closest('p, li, h1, h2, h3, h4, h5, h6, tr, blockquote') || target.parentElement;
      rest.setEnd(block, block.childNodes.length);
      found = findText(rest, text);
    }
    if (found) marks?.set('found', new Highlight(found));
    if (!scroll) return;
    const at = found || row || target;
    if (!at) return;
    const scroller = $('#scroller');
    const view = scroller.getBoundingClientRect();
    const top = at.getBoundingClientRect().top - view.top - view.height * 0.35;
    scroller.scrollTo({ top: scroller.scrollTop + top, behavior: 'instant' });
  }

  // ── Events ──────────────────────────────────────────────────────────────
  document.addEventListener('click', (e) => {
    const act = e.target.closest('[data-action]');
    if (act) {
      const a = act.dataset.action;
      if (a === 'sidebar') toggleSidebar();
      else if (a === 'search') { if (narrow()) toggleSidebar(false); finder.open(); }
      else if (a === 'theme') toggleTheme();
      else if (a === 'source') toggleSource();
      else if (a === 'edit') editor.toggle();
      else if (a === 'copy') copyMarkdown();
      else if (a === 'save') editor.save();
      else if (a === 'shortcuts') $('#shortcuts').showModal();
      else if (a === 'close-dialog') $('#shortcuts').close();
      else if (a === 'preview-tab') body.classList.toggle('preview-tab');
      else if (a === 'export-menu') exportMenu.toggle();
      else if (a === 'export-html') { exportMenu.toggle(false); exportHtml(); }
      else if (a === 'export-pdf') { exportMenu.toggle(false); exportPdf(); }
      else if (a === 'export-print') { exportMenu.toggle(false); exportPrint(); }
      else if (a === 'diff') toggleDiff();
      else if (a === 'diff-swap') swapSides();
      return;
    }
    if (!e.target.closest('#export-menu')) exportMenu.toggle(false);
    const link = e.target.closest('a[href]');
    if (!link || e.metaKey || e.ctrlKey || e.shiftKey || link.target === '_blank') return;
    const href = link.getAttribute('href');
    if (href.startsWith('/view/') || href.startsWith('/diff/') || href === '/changes' || href === '/') {
      e.preventDefault();
      if (finder.dialog.open) finder.dialog.close();
      navigate(link.matches('.tree-file') ? keepDiff(href) : href);
    }
  });
  $('#backdrop').addEventListener('click', () => toggleSidebar(false));
  window.addEventListener('popstate', () => navigate(location.href, { push: false }));

  const filter = $('#filter');
  filter.addEventListener('input', () => applyFilter(filter.value));
  filter.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      const first = $$('.tree .tree-file').find((a) => !a.hidden);
      if (first) { filter.blur(); navigate(keepDiff(first.getAttribute('href'))); }
    } else if (e.key === 'Escape') {
      filter.value = '';
      applyFilter('');
      filter.blur();
    }
  });

  finder.input.addEventListener('input', () => finder.queue());
  $('#replace-input').addEventListener('input', () => finder.queue());
  $('#replace-toggle').addEventListener('click', () => finder.toggleReplace());
  $('#replace-all').addEventListener('click', () => finder.replaceAll());
  // A checkbox inside the link must not open it. The browser reverts the box
  // after a cancelled click, so it is set once that is over.
  finder.list.addEventListener('click', (e) => {
    if (!e.target.matches('input')) return;
    e.preventDefault();
    e.stopPropagation();
    setTimeout(() => finder.leaveOut(e.target.closest('.search-hit')));
  });
  finder.dialog.addEventListener('keydown', (e) => finder.key(e));
  // A click on the backdrop lands on the dialog itself.
  finder.dialog.addEventListener('click', (e) => { if (e.target === finder.dialog) finder.dialog.close(); });
  $('#search-regex').addEventListener('click', () => finder.toggleRegex());

  const input = editor.input;
  input.addEventListener('input', () => editor.changed());
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Tab' && !e.shiftKey) {
      e.preventDefault();
      input.setRangeText('  ', input.selectionStart, input.selectionEnd, 'end');
      editor.changed();
    }
  });
  // Keep the preview roughly aligned with the editor while scrolling.
  input.addEventListener('scroll', () => {
    const s = $('#scroller');
    const ratio = input.scrollTop / Math.max(1, input.scrollHeight - input.clientHeight);
    s.scrollTop = ratio * (s.scrollHeight - s.clientHeight);
  });

  window.addEventListener('keydown', (e) => {
    const mod = e.metaKey || e.ctrlKey;
    if (mod && e.key.toLowerCase() === 's') { e.preventDefault(); editor.save(); return; }
    if (mod && e.shiftKey && e.key.toLowerCase() === 'f') { e.preventDefault(); finder.open(); return; }
    if (finder.dialog.open) return;
    if (mod && e.key.toLowerCase() === 'k') { e.preventDefault(); if (narrow()) toggleSidebar(true); filter.focus(); filter.select(); return; }
    if (e.key === 'Escape') {
      if (!$('.menu-list', exportMenu.el).hidden) exportMenu.toggle(false);
      else if (body.classList.contains('sidebar-open')) toggleSidebar(false);
      return;
    }
    if (typing() || mod || e.altKey) return;
    switch (e.key) {
      case '/': e.preventDefault(); if (narrow()) toggleSidebar(true); filter.focus(); break;
      case '\\': e.preventDefault(); toggleSidebar(); break;
      case 'f': e.preventDefault(); finder.open(); break;
      case 'h': e.preventDefault(); finder.open(true); break;
      case 'e': e.preventDefault(); editor.toggle(); break;
      case 'r': toggleSource(); break;
      case 't': toggleTheme(); break;
      case 'c': copyMarkdown(); break;
      case 'x': if (canExport()) exportMenu.toggle(); break;
      case 'd': e.preventDefault(); toggleDiff(); break;
      case 'g': e.preventDefault(); navigate('/changes'); break;
      case 's': if (diffForm()) { e.preventDefault(); swapSides(); } break;
      case 'v': if (diffForm()) { e.preventDefault(); toggleDiffLayout(); } break;
      case ']': if (diffForm()) { e.preventDefault(); jumpHunk(1); } break;
      case '[': if (diffForm()) { e.preventDefault(); jumpHunk(-1); } break;
      case '?': $('#shortcuts').showModal(); break;
    }
  });
  window.addEventListener('beforeunload', (e) => {
    if (editor.dirty) { e.preventDefault(); e.returnValue = ''; }
  });

  // ── Boot ────────────────────────────────────────────────────────────────
  setTheme(currentTheme(), false);
  syncChrome();
  markActive();
  // A page opened at a search result shows it, again once everything above it
  // has its final height, unless the reader has scrolled meanwhile.
  let moved = false;
  for (const type of ['wheel', 'touchmove', 'keydown']) window.addEventListener(type, () => { moved = true; }, { once: true, passive: true });
  const start = () => enhance().then(() => showFound(!moved));
  start();
  connectLive();
  // Re-run once the deferred libraries (KaTeX, Mermaid, highlight.js) load.
  if (document.readyState === 'complete') start();
  else window.addEventListener('load', start);
})();
