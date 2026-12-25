'use strict';
// Runs generated extension scripts in a vm context that mimics a page, and prints snapshots as JSON.
// usage: node harness.js <scenarios.json>
// A scenario: { scripts: [string], href, top, readyState, responses: {method: {ok}|{err}|"echo"}, steps: [...] }
// Steps: {run: i} {eval: code} {doc: "DOMContentLoaded"} {win: "load"} {flush: true} {timers: true} {snap: name}
const vm = require('vm');
const fs = require('fs');

function b64urlDecode(s) {
  return Buffer.from(s.replace(/-/g, '+').replace(/_/g, '/'), 'base64').toString('utf8');
}

function makeEnv(sc) {
  const listeners = { doc: {}, win: {} };
  const timers = [];
  const calls = [];
  const styles = [];
  const thrown = [];
  const win = {};
  const ctx = vm.createContext(win);
  win.window = win;
  win.top = sc.top ? win : {};
  win.location = { href: sc.href };
  win.TextEncoder = TextEncoder;
  win.btoa = (s) => Buffer.from(s, 'binary').toString('base64');
  win.Promise = vm.runInContext('Promise', ctx);
  win.encodeURIComponent = vm.runInContext('encodeURIComponent', ctx);
  win.setTimeout = (f, ms) => { timers.push({ f, ms, done: false }); return timers.length; };
  win.addEventListener = (t, f) => { (listeners.win[t] = listeners.win[t] || []).push(f); };
  win.fetch = (url) => {
    const u = new URL(url);
    const p = u.searchParams.get('p');
    const entry = {
      url,
      origin: u.origin + u.pathname,
      m: u.searchParams.get('m'),
      t: u.searchParams.get('t'),
      hasP: p !== null,
      params: p === null ? null : JSON.parse(b64urlDecode(p)),
      keys: [...u.searchParams.keys()],
    };
    calls.push(entry);
    let resp = (sc.responses || {})[entry.m];
    if (resp === undefined) resp = { ok: null };
    // {seq: [r1, r2]}: one response per call, then {ok: null}.
    if (resp && resp.seq) resp = resp.seq.length ? resp.seq.shift() : { ok: null };
    if (resp === 'echo') resp = { ok: entry.params };
    return Promise.resolve({ json: () => Promise.resolve(resp) });
  };
  win.document = {
    readyState: sc.readyState,
    head: { appendChild: (el) => styles.push(el.textContent) },
    documentElement: { appendChild: (el) => styles.push(el.textContent) },
    createElement: (tag) => ({ tag, textContent: '' }),
    addEventListener: (t, f) => { (listeners.doc[t] = listeners.doc[t] || []).push(f); },
  };
  return { win, ctx, listeners, timers, calls, styles, thrown };
}

const tick = () => new Promise((r) => setImmediate(r));

async function runScenario(sc) {
  const env = makeEnv(sc);
  const { win, ctx } = env;
  const snaps = {};
  let error = null;
  for (const step of sc.steps) {
    try {
      if (step.run !== undefined) {
        new vm.Script(sc.scripts[step.run]);
        vm.runInContext(sc.scripts[step.run], ctx);
      } else if (step.eval !== undefined) {
        vm.runInContext(step.eval, ctx);
      } else if (step.doc) {
        win.document.readyState = 'interactive';
        for (const f of env.listeners.doc[step.doc] || []) f();
      } else if (step.win) {
        win.document.readyState = 'complete';
        for (const f of env.listeners.win[step.win] || []) f();
      } else if (step.flush) {
        for (let i = 0; i < 5; i++) await tick();
      } else if (step.timers) {
        const ran = [];
        for (const t of env.timers) {
          if (t.done) continue;
          t.done = true;
          ran.push(t.ms);
          try { t.f(); } catch (e) { env.thrown.push(String(e && e.message)); }
        }
        snaps['ran-timers'] = ran;
      } else if (step.snap) {
        snaps[step.snap] = {
          log: JSON.parse(JSON.stringify(win.__log || [])),
          calls: JSON.parse(JSON.stringify(env.calls)),
          styles: env.styles.slice(),
          timers: env.timers.filter((t) => !t.done).map((t) => t.ms),
          thrown: env.thrown.slice(),
          keys: Object.keys(win).filter((k) => !['window', 'top', 'location', 'TextEncoder', 'btoa', 'Promise',
            'encodeURIComponent', 'setTimeout', 'addEventListener', 'fetch', 'document', '__log'].includes(k)),
        };
      }
    } catch (e) {
      error = String(e && e.stack || e);
      break;
    }
  }
  return { snaps, error };
}

(async () => {
  const scenarios = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
  const out = [];
  for (const sc of scenarios) out.push(await runScenario(sc));
  process.stdout.write(JSON.stringify(out));
})();
