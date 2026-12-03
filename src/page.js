// Injected into every page by Larp Browser.
(() => {
  if (window.top !== window) return; // main page only, not iframes
  const send = (m) => window.ipc.postMessage(m);

  // Tell Larp the page has keyboard focus (used to restore focus after Alt+Tab).
  window.addEventListener('focus', () => send('pagefocus'));

  // The window has no system frame: grabbing its left / right / bottom edge
  // (a few pixels over the page) resizes it.
  {
    const EDGE = 4;
    const CURSORS = { s: 'ns-resize', w: 'ew-resize', e: 'ew-resize', sw: 'nesw-resize', se: 'nwse-resize' };
    let dir = '';
    window.addEventListener('mousemove', (e) => {
      let d = '';
      if (!window.__larpMaximized && !e.buttons) {
        if (e.clientY >= innerHeight - EDGE) d += 's';
        if (e.clientX < EDGE) d += 'w'; else if (e.clientX >= innerWidth - EDGE) d += 'e';
      }
      if (d !== dir) {
        dir = d;
        if (document.documentElement) document.documentElement.style.cursor = d ? CURSORS[d] : '';
      }
    }, true);
    window.addEventListener('mousedown', (e) => {
      if (dir && e.button === 0) { e.preventDefault(); e.stopPropagation(); send('resize:' + dir); }
    }, true);
  }

  // ---- Ad element hiding (cosmetic filters) ----
  // Larp replies with CSS via window.__larpHide(css). If the site allows generic
  // rules it also calls window.__larpStartScan(), and then we report the CSS
  // classes / ids used on the page so Larp can find matching hiding rules.
  window.__larpHide = (css) => {
    let style = document.getElementById('__larp_hide');
    if (!style) {
      style = document.createElement('style');
      style.id = '__larp_hide';
      (document.head || document.documentElement).appendChild(style);
    } else if (!style.isConnected) {
      (document.head || document.documentElement).appendChild(style);
    }
    style.textContent += css;
  };

  let scanning = false;
  window.__larpStartScan = () => {
    if (scanning) return;
    scanning = true;
    const seenClasses = new Set(), seenIds = new Set();
    let newClasses = [], newIds = [], timer = null;

    const collect = (el) => {
      if (el.id && !seenIds.has(el.id)) { seenIds.add(el.id); newIds.push(el.id); }
      if (el.classList) for (const c of el.classList) {
        if (!seenClasses.has(c)) { seenClasses.add(c); newClasses.push(c); }
      }
    };
    const scan = (root) => {
      if (root.nodeType !== 1) return;
      collect(root);
      root.querySelectorAll('[class],[id]').forEach(collect);
    };
    const flush = () => {
      timer = null;
      if (!newClasses.length && !newIds.length) return;
      send('classes:' + JSON.stringify({ c: newClasses, i: newIds }));
      newClasses = []; newIds = [];
    };
    const schedule = () => { if (!timer) timer = setTimeout(flush, 150); };

    const start = () => {
      scan(document.documentElement);
      flush();
      new MutationObserver((mutations) => {
        for (const m of mutations) {
          if (m.type === 'attributes') collect(m.target);
          else m.addedNodes.forEach(scan);
        }
        schedule();
      }).observe(document.documentElement, {
        childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'id'],
      });
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
    else start();
  };

  send('cosmetic:' + location.href);

  // Styles Larp adds to pages (constructed sheet: works even with strict CSP).
  const larpSheet = new CSSStyleSheet();
  larpSheet.replaceSync(`
    ::highlight(larp-find) { background: #ffe066; color: #000; }
    ::highlight(larp-find-cur) { background: #ff9632; color: #000; }
    html.larp-dark { filter: invert(.92) hue-rotate(180deg) !important; background: #fff !important; }
    html.larp-dark img, html.larp-dark video, html.larp-dark picture, html.larp-dark canvas,
    html.larp-dark iframe, html.larp-dark svg image, html.larp-dark [style*="background-image"] {
      filter: invert(1) hue-rotate(180deg) !important; }
  `);
  const addSheet = () => {
    if (!document.adoptedStyleSheets.includes(larpSheet)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, larpSheet];
  };
  addSheet();
  document.addEventListener('DOMContentLoaded', addSheet);

  // ---- Find in page (Ctrl+F) ----
  let fRanges = [], fIdx = -1;
  const reportFind = () => send('find-result:' + (fRanges.length ? fIdx + 1 : 0) + ':' + fRanges.length);
  const showCurrent = () => {
    if (!window.CSS || !CSS.highlights) return;
    CSS.highlights.set('larp-find', new Highlight(...fRanges));
    if (fIdx >= 0 && fRanges[fIdx]) {
      CSS.highlights.set('larp-find-cur', new Highlight(fRanges[fIdx]));
      const r = fRanges[fIdx].getBoundingClientRect();
      if (r.top < 60 || r.bottom > innerHeight - 40) window.scrollBy({ top: r.top - innerHeight / 3, behavior: 'smooth' });
    } else CSS.highlights.delete('larp-find-cur');
  };
  window.__larpFind = (q) => {
    fRanges = []; fIdx = -1;
    addSheet();
    if (q) {
      const needle = q.toLocaleLowerCase();
      const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT, {
        acceptNode: (n) => {
          const p = n.parentElement;
          if (!p || /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA)$/.test(p.tagName)) return NodeFilter.FILTER_REJECT;
          return p.offsetParent !== null || p.getClientRects().length ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
        },
      });
      let n;
      while ((n = walker.nextNode()) && fRanges.length < 3000) {
        const text = n.data.toLocaleLowerCase();
        let i = text.indexOf(needle);
        while (i !== -1 && fRanges.length < 3000) {
          const r = document.createRange(); r.setStart(n, i); r.setEnd(n, i + q.length); fRanges.push(r);
          i = text.indexOf(needle, i + needle.length);
        }
      }
      // start from the first match below the current scroll position
      fIdx = fRanges.length ? Math.max(0, fRanges.findIndex((r) => r.getBoundingClientRect().top >= 0)) : -1;
    }
    if (window.CSS && CSS.highlights && !fRanges.length) { CSS.highlights.delete('larp-find'); CSS.highlights.delete('larp-find-cur'); }
    showCurrent(); reportFind();
  };
  window.__larpFindStep = (d) => {
    if (!fRanges.length) return;
    fIdx = (fIdx + d + fRanges.length) % fRanges.length;
    showCurrent(); reportFind();
  };
  window.__larpFindClear = () => {
    fRanges = []; fIdx = -1;
    if (window.CSS && CSS.highlights) { CSS.highlights.delete('larp-find'); CSS.highlights.delete('larp-find-cur'); }
  };

  // ---- Forced dark mode for light pages ----
  window.__larpDark = (on) => {
    const root = document.documentElement;
    if (!on) { root.classList.remove('larp-dark'); return; }
    addSheet();
    root.classList.add('larp-dark');
    // Pages that are already dark stay as they are.
    const check = () => {
      const bg = getComputedStyle(document.body || root).backgroundColor;
      const m = bg.match(/\d+(\.\d+)?/g);
      if (m && m.length >= 3 && (m.length < 4 || +m[3] > 0.5)) {
        const lum = 0.299 * m[0] + 0.587 * m[1] + 0.114 * m[2];
        if (lum < 110) root.classList.remove('larp-dark');
      }
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => setTimeout(check, 50)); else check();
  };

  // ---- Reader mode ----
  // Readability-style: every real paragraph gives points to its parent (full)
  // and grandparent (half); the best-scoring container is the article.
  const articleRoot = () => {
    const scores = new Map();
    let total = 0;
    for (const p of document.querySelectorAll('p')) {
      if (p.closest('nav, aside, footer, header, form, [role=navigation], [aria-hidden=true]')) continue;
      const len = p.textContent.trim().length;
      if (len < 80) continue;
      total += len;
      const parent = p.parentElement, grand = parent && parent.parentElement;
      if (parent) scores.set(parent, (scores.get(parent) || 0) + len);
      if (grand) scores.set(grand, (scores.get(grand) || 0) + len / 2);
    }
    let best = null, bestScore = 0;
    for (const [el, s] of scores) {
      const score = s * (el.tagName === 'ARTICLE' || el.matches('main, [role=main], .mw-parser-output, .entry-content, .post-content') ? 1.4 : 1);
      if (score > bestScore) { bestScore = score; best = el; }
    }
    // If the paragraphs are split over sections, take the container holding most of them.
    const paraText = (el) => [...el.querySelectorAll('p')].reduce((a, p) => {
      const n = p.textContent.trim().length;
      return a + (n >= 80 ? n : 0);
    }, 0);
    while (best && best.parentElement && best.parentElement !== document.body && best.parentElement !== document.documentElement) {
      if (paraText(best) >= paraText(best.parentElement) * 0.6) break;
      best = best.parentElement; // the article is split into sections: take their container
    }
    return bestScore > 1200 ? best : null;
  };
  // tell Larp if this page has an article (shows the book icon)
  window.addEventListener('load', () => setTimeout(() => { if (articleRoot()) send('reader-available'); }, 600));
  let readerHost = null;
  window.__larpReader = () => {
    if (readerHost) { readerHost.remove(); readerHost = null; document.documentElement.style.overflow = ''; return; }
    const src = articleRoot();
    if (!src) { window.__larpToast && window.__larpToast('Nie znaleziono artykułu na tej stronie', false); return; }
    readerHost = document.createElement('larp-reader');
    readerHost.style.cssText = 'position:fixed;inset:0;z-index:2147483645';
    const root = readerHost.attachShadow({ mode: 'closed' });
    const clone = document.createElement('div');
    // Boxes around the text (side tables, navigation, edit links) are left out.
    const SKIP = 'nav, aside, footer, form, table, [aria-hidden=true], .infobox, .navbox, .metadata, .hatnote, .toc, .sidebar, .noprint, .mw-editsection';
    for (const node of src.querySelectorAll('h1, h2, h3, h4, p, blockquote, pre, ul, ol, figure')) {
      if (node.closest(SKIP)) continue;
      if (node.parentElement && node.parentElement.closest('p, blockquote, ul, ol, figure')) continue;
      if ((node.tagName === "UL" || node.tagName === "OL") && node.textContent.trim().length < 40) continue;
      const c = node.cloneNode(true);
      c.querySelectorAll('script, style, iframe, button, input, svg, .mw-editsection, sup.reference, .reference').forEach((x) => x.remove());
      c.removeAttribute('style'); c.removeAttribute('class');
      clone.appendChild(c);
    }
    const h1 = document.querySelector('h1') ? document.querySelector('h1').cloneNode(true) : null;
    if (h1) h1.querySelectorAll('.mw-editsection, button, svg').forEach((x) => x.remove());
    const title = (h1 && h1.textContent.trim()) || document.title;
    const minutes = Math.max(1, Math.round(clone.textContent.split(/\s+/).length / 200));
    root.innerHTML = `<style>
      :host{all:initial} .bg{position:fixed;inset:0;overflow:auto;background:#121214;color:#e9e9ee;animation:in .25s ease-out}
      @keyframes in{from{opacity:0}} .w{max-width:720px;margin:0 auto;padding:56px 28px 120px;font:19px/1.75 Georgia,"Times New Roman",serif}
      h1{font:700 36px/1.2 "Segoe UI",sans-serif;margin:0 0 10px} .meta{font:14px "Segoe UI",sans-serif;color:#8b8b95;margin-bottom:36px}
      h2,h3,h4{font-family:"Segoe UI",sans-serif;line-height:1.3;margin:1.6em 0 .5em} img{max-width:100%;height:auto;border-radius:8px}
      a{color:#9ec5ff} blockquote{border-left:3px solid #555;margin:1em 0;padding-left:1em;color:#bbb} pre{overflow:auto;background:#1c1c20;padding:12px;border-radius:8px;font-size:14px}
      .x{position:fixed;top:16px;right:20px;height:36px;padding:0 16px;border-radius:18px;border:1px solid #333;background:#1c1c20;color:#fff;font:600 13px "Segoe UI",sans-serif;cursor:pointer}
      .x:hover{background:#fff;color:#000}</style>
      <div class="bg"><button class="x">Zamknij tryb czytania</button><div class="w"><h1></h1><div class="meta"></div><div class="c"></div></div></div>`;
    root.querySelector('h1').textContent = title.trim();
    root.querySelector('.meta').textContent = location.hostname.replace(/^www\./, '') + ' · ok. ' + minutes + ' min czytania';
    root.querySelector('.c').appendChild(clone);
    root.querySelector('.x').onclick = () => window.__larpReader();
    document.documentElement.appendChild(readerHost);
    document.documentElement.style.overflow = 'hidden';
  };

  // ---- Screenshot of a selected area ----
  window.__larpSelectArea = (tok) => {
    const ov = document.createElement('larp-shot');
    ov.style.cssText = 'position:fixed;inset:0;z-index:2147483647;cursor:crosshair';
    const root = ov.attachShadow({ mode: 'closed' });
    root.innerHTML = `<style>.d{position:fixed;inset:0;background:rgba(0,0,0,.35)} .b{position:fixed;border:2px solid #fff;box-shadow:0 0 0 9999px rgba(0,0,0,.35);display:none}
      .h{position:fixed;top:16px;left:50%;transform:translateX(-50%);background:#0b0b0d;color:#fff;padding:8px 14px;border-radius:16px;font:600 13px "Segoe UI",sans-serif}</style>
      <div class="d"></div><div class="b"></div><div class="h">Zaznacz fragment myszką · Esc = anuluj</div>`;
    const dim = root.querySelector('.d'), box = root.querySelector('.b');
    let sx = 0, sy = 0, drag = false;
    const done = (rect) => { ov.remove(); window.removeEventListener('keydown', esc, true); if (rect) send('shot-area:' + tok + ':' + rect.join(',')); };
    const esc = (e) => { if (e.key === 'Escape') done(null); };
    window.addEventListener('keydown', esc, true);
    ov.addEventListener('mousedown', (e) => { drag = true; sx = e.clientX; sy = e.clientY; dim.style.display = 'none'; box.style.display = 'block'; });
    ov.addEventListener('mousemove', (e) => {
      if (!drag) return;
      const x = Math.min(sx, e.clientX), y = Math.min(sy, e.clientY);
      Object.assign(box.style, { left: x + 'px', top: y + 'px', width: Math.abs(e.clientX - sx) + 'px', height: Math.abs(e.clientY - sy) + 'px' });
    });
    ov.addEventListener('mouseup', (e) => {
      const x = Math.min(sx, e.clientX), y = Math.min(sy, e.clientY), w = Math.abs(e.clientX - sx), h = Math.abs(e.clientY - sy);
      done(w > 4 && h > 4 ? [x + scrollX, y + scrollY, w, h].map(Math.round) : null);
    });
    document.documentElement.appendChild(ov);
  };

  // ---- Picture in picture ----
  window.__larpPip = async (tok) => {
    const v = [...document.querySelectorAll('video')].sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0];
    if (!v) { window.__larpToast && window.__larpToast('Na tej stronie nie ma filmu', false); return; }
    try { await v.requestPictureInPicture(); return; } catch (e) { /* not available in WebView2 */ }
    // Fallback: Larp opens the video in its own small window (YouTube).
    send('pip-info:' + tok + ':' + JSON.stringify({ url: location.href, time: Math.floor(v.currentTime || 0) }));
    v.pause();
  };

  // ---- Small message bubble Larp can show on any page ----
  let toastHost = null, toastBox = null;
  window.__larpToast = (msg, ok) => {
    if (!toastHost) {
      toastHost = document.createElement('larp-toast');
      toastHost.style.cssText = 'position:fixed;z-index:2147483647;left:50%;bottom:24px;transform:translateX(-50%)';
      const root = toastHost.attachShadow({ mode: 'closed' });
      root.innerHTML = `<style>.t{font:600 14px "Segoe UI",sans-serif;padding:11px 18px;border-radius:22px;
        box-shadow:0 10px 30px rgba(0,0,0,.35);animation:in .2s ease-out;white-space:nowrap}
        @keyframes in{from{opacity:0;transform:translateY(8px)}}</style><div class="t"></div>`;
      toastBox = root.querySelector('.t');
      document.documentElement.appendChild(toastHost);
    }
    if (!toastHost.isConnected) (document.body || document.documentElement).appendChild(toastHost);
    toastBox.textContent = msg;
    toastBox.style.background = ok === false ? '#ff9a9a' : '#f1f1f4';
    toastBox.style.color = '#0b0b0d';
    toastHost.style.display = 'block';
    clearTimeout(toastHost._h);
    toastHost._h = setTimeout(() => { toastHost.style.display = 'none'; }, 3500);
  };

  // ---- Chrome Web Store: "Dodaj do Larp" ----
  // The store's own "Add to Chrome" button doesn't work outside Chrome, so
  // Larp adds its own; it installs the extension of the page you are on.
  const isStore = () =>
    (location.hostname === 'chromewebstore.google.com' && location.pathname.startsWith('/detail/')) ||
    (location.hostname === 'chrome.google.com' && location.pathname.startsWith('/webstore/detail/'));
  let storeBtn = null, storeLabel = null;
  function updateStoreButton() {
    if (!isStore()) { if (storeBtn) storeBtn.style.display = 'none'; return; }
    if (!storeBtn) {
      storeBtn = document.createElement('larp-store');
      storeBtn.style.cssText = 'position:fixed;z-index:2147483646;right:24px;bottom:24px';
      const root = storeBtn.attachShadow({ mode: 'closed' });
      root.innerHTML = `<style>
        button{display:flex;align-items:center;gap:10px;height:48px;padding:0 22px 0 14px;border:0;border-radius:24px;
          background:#0b0b0d;color:#fff;font:600 15px "Segoe UI",sans-serif;cursor:pointer;
          box-shadow:0 10px 30px rgba(0,0,0,.35);transition:transform .15s,background .15s;animation:in .3s cubic-bezier(.2,.8,.2,1)}
        button:hover{transform:translateY(-2px);background:#1c1c21}
        button:disabled{opacity:.75;cursor:default;transform:none}
        .i{width:28px;height:28px;border-radius:14px;background:#fff;color:#0b0b0d;display:flex;align-items:center;justify-content:center;font-size:20px;line-height:1}
        @keyframes in{from{opacity:0;transform:translateY(12px)}}</style>
        <button><span class="i">+</span><span class="l">Dodaj do Larp</span></button>`;
      const b = root.querySelector('button');
      storeLabel = root.querySelector('.l');
      b.onclick = () => {
        b.disabled = true;
        storeLabel.textContent = 'Instalowanie…';
        send('ext-store-install:' + location.href);
      };
      storeBtn._button = b;
      document.documentElement.appendChild(storeBtn);
    }
    storeBtn.style.display = 'block';
  }
  window.__larpStoreResult = (ok, msg) => {
    if (storeBtn) {
      storeBtn._button.disabled = ok;
      storeLabel.textContent = ok ? 'Zainstalowano ✓' : 'Dodaj do Larp';
    }
    window.__larpToast(msg, ok);
  };
  // The store shows "Download error / canceled" after Larp takes over its
  // download (Larp installs the extension itself), so hide that message.
  if (location.hostname === 'chromewebstore.google.com' || location.hostname === 'chrome.google.com') {
    const STORE_ERROR = /^(Błąd pobierania|Download error|Fehler beim Download|Erreur de téléchargement)/i;
    const hideStoreErrors = () => {
      if (!document.body) return;
      for (const el of document.body.querySelectorAll('div, span')) {
        if (el.childElementCount <= 2 && STORE_ERROR.test((el.textContent || '').trim())) {
          // hide the whole little toast box around the text
          let box = el;
          for (let i = 0; i < 3 && box.parentElement && box.parentElement !== document.body
               && (box.parentElement.textContent || '').trim().length < 120; i++) box = box.parentElement;
          box.style.setProperty('display', 'none', 'important');
        }
      }
    };
    new MutationObserver(hideStoreErrors).observe(document.documentElement, { childList: true, subtree: true, characterData: true });
  }

  // The store is a single-page app: watch for address changes.
  updateStoreButton();
  let lastPath = location.pathname;
  setInterval(() => {
    if (location.pathname !== lastPath) {
      lastPath = location.pathname;
      if (storeBtn) { storeBtn._button.disabled = false; storeLabel.textContent = 'Dodaj do Larp'; }
      updateStoreButton();
    }
    // The store rebuilds its page after loading, which can remove our button.
    if (storeBtn && !storeBtn.isConnected && isStore()) (document.body || document.documentElement).appendChild(storeBtn);
  }, 800);

  // ---- Passwords: offer to save after login, fill saved logins ----
  // Larp only ever answers with logins saved for this exact site (it checks the
  // page address itself, not anything this script says).
  const visible = (el) => !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  const pwFields = () => [...document.querySelectorAll('input[type=password]')].filter(visible);
  const isUserInput = (i) => /^(text|email|tel|)$/i.test(i.getAttribute('type') || '');
  function userFieldFor(pw) {
    const scope = pw.form || document;
    let best = null;
    for (const i of scope.querySelectorAll('input')) {
      if (i === pw) break;
      if (visible(i) && isUserInput(i)) best = i;
    }
    return best;
  }
  let lastUser = '';
  document.addEventListener('input', (e) => {
    const t = e.target;
    if (t.tagName === 'INPUT' && isUserInput(t) && t.value) lastUser = t.value;
  }, true);

  let lastSent = '';
  function capture() {
    const pw = pwFields().find((p) => p.value);
    if (!pw) return;
    const u = userFieldFor(pw);
    const msg = JSON.stringify({ u: (u && u.value) || lastUser || '', p: pw.value });
    if (msg === lastSent) return;
    lastSent = msg;
    send('pw-save:' + msg);
  }
  document.addEventListener('submit', capture, true);
  document.addEventListener('click', (e) => {
    if (e.target.closest && e.target.closest('button, input[type=submit], [role=button], a')) capture();
  }, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && e.target.type === 'password') capture();
  }, true);

  // Saved logins: when a login field gets focus, Larp shows its own account
  // list under the field (outside the page). The page gets a password only after
  // the user clicks an account there - page scripts can't request one.
  let target = null;
  document.addEventListener('focusin', (e) => {
    const t = e.target;
    if (t.tagName !== 'INPUT') return;
    const pws = pwFields();
    if (!pws.length) return;
    if (t.type === 'password' || pws.some((p) => userFieldFor(p) === t)) {
      target = t;
      const r = t.getBoundingClientRect();
      send('pw-query:' + JSON.stringify({ x: Math.round(r.left), b: Math.round(r.bottom) }));
      // Sign-up form: offer a strong password (generated here, no secrets involved).
      if (t.type === 'password' && isSignup(t)) showGenerator(t);
    }
  }, true);
  document.addEventListener('focusout', (e) => {
    if (e.target === target) send('pw-blur');
    setTimeout(() => { if (genHost && !genHost.matches(':hover')) genHost.style.display = 'none'; }, 120);
  }, true);

  // ---- Strong password generator (sign-up / change-password forms) ----
  function isSignup(pw) {
    if ((pw.getAttribute('autocomplete') || '').includes('new-password')) return true;
    const scope = pw.form || document;
    if ([...scope.querySelectorAll('input[type=password]')].filter(visible).length >= 2) return true;
    const text = ((pw.form && (pw.form.action + ' ' + pw.form.id + ' ' + pw.form.className)) || '') + ' ' + location.pathname;
    return /regist|signup|sign-up|join|create|rejestr|zaloz|nowe-konto|new-account/i.test(text);
  }
  function strongPassword() {
    const sets = ['abcdefghijkmnopqrstuvwxyz', 'ABCDEFGHJKLMNPQRSTUVWXYZ', '23456789', '!@#$%&*?-_+='];
    const all = sets.join('');
    const rnd = (n) => { const a = new Uint32Array(1); crypto.getRandomValues(a); return a[0] % n; };
    const chars = sets.map((x) => x[rnd(x.length)]); // at least one of each
    while (chars.length < 18) chars.push(all[rnd(all.length)]);
    for (let i = chars.length - 1; i > 0; i--) { const j = rnd(i + 1); [chars[i], chars[j]] = [chars[j], chars[i]]; }
    return chars.join('');
  }
  let genHost = null;
  function showGenerator(field) {
    if (!genHost) {
      genHost = document.createElement('larp-generator');
      genHost.style.cssText = 'position:fixed;z-index:2147483647;display:none';
      const root = genHost.attachShadow({ mode: 'closed' });
      root.innerHTML = '<style>' +
        '.i{display:flex;align-items:center;gap:10px;padding:9px 12px;min-width:240px;background:#121215;color:#f1f1f4;' +
        'border:1px solid #2b2b33;border-radius:12px;box-shadow:0 12px 30px rgba(0,0,0,.45);font:13px "Segoe UI",sans-serif;' +
        'cursor:pointer;animation:in .14s ease-out}' +
        '.i:hover{background:#1c1c21} @keyframes in{from{opacity:0;transform:translateY(4px)}}' +
        '.a{width:24px;height:24px;border-radius:12px;background:#f1f1f4;color:#0b0b0d;font-weight:700;display:flex;align-items:center;justify-content:center}' +
        '.d{color:#8b8b95;font-family:Consolas,monospace;font-size:12px}</style>' +
        '<div class="i"><span class="a">✱</span><span>Użyj mocnego hasła (Larp)<br><span class="d"></span></span></div>';
      genHost._row = root.querySelector('.i');
      genHost._pw = root.querySelector('.d');
      document.documentElement.appendChild(genHost);
    }
    const gen = strongPassword();
    genHost._pw.textContent = gen;
    genHost._row.onmousedown = (e) => {
      e.preventDefault();
      // fill every password field of the form (password + confirmation)
      const scope = field.form || document;
      for (const p of [...scope.querySelectorAll('input[type=password]')].filter(visible)) setValue(p, gen);
      genHost.style.display = 'none';
      window.__larpToast && window.__larpToast('Wpisano mocne hasło — Larp zaproponuje jego zapisanie po rejestracji', true);
    };
    const r = field.getBoundingClientRect();
    genHost.style.left = Math.max(4, r.left) + 'px';
    genHost.style.top = Math.max(4, r.top - 62) + 'px';
    genHost.style.display = 'block';
  }

  function setValue(el, v) {
    if (!el) return;
    // Use the native setter so frameworks (React, Vue...) notice the change.
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }
  window.__larpPwFill = (u, p) => {
    const pw = (target && target.type === 'password') ? target : pwFields()[0];
    if (!pw) return;
    const user = userFieldFor(pw) || (target && target !== pw ? target : null);
    if (u) setValue(user, u);
    setValue(pw, p);
    lastSent = JSON.stringify({ u: u || '', p }); // already saved, don't offer again
  };
})();
