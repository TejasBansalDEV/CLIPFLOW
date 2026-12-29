import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { start, S } from './mock.mjs';
export const root = join(dirname(fileURLToPath(import.meta.url)), '..');
export const fixture = (n) => join(root, 'tests/fixtures', n);
export { S };
let failed = 0, passed = 0;
export function ok(c, m, extra) { if (c) { passed++; console.log(`  ✓ ${m}`); } else { failed++; console.log(`  ✗ ${m}`, extra === undefined ? '' : JSON.stringify(extra)?.slice(0, 6000)); } return !!c; }
export const eq = (a, b, m) => ok(JSON.stringify(a) === JSON.stringify(b), m, { got: a, want: b });
export function finish() { console.log(`\n${passed} passed, ${failed} failed`); process.exitCode = failed ? 1 : 0; setTimeout(() => process.exit(process.exitCode), 200); }
/** Build servers can be several times slower than usual, so waits there last longer. */
const SLOW = process.env.CI ? 3 : 1;
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** One engine with its own data folder and mock services. */
export async function world(port, env = {}) {
  const mport = port + 1000, mock = `http://localhost:${mport}`;
  await start(mport);
  const data = mkdtempSync(join(tmpdir(), 'clipflow-test-'));
  const w = { port, mock, data, proc: null, log: '' };
  w.boot = async (more = {}) => {
    w.proc = spawn(process.env.BRIDGE || join(root, 'target/debug/clipflow-dev-bridge'), { cwd: root, env: { ...process.env, CLIPFLOW_PORT: port, CLIPFLOW_DATA: data, CLIPFLOW_MOCK: mock, CLIPFLOW_FAST: '1', ...env, ...more } });
    for (const s of [w.proc.stderr, w.proc.stdout]) s.on('data', (d) => { w.log += d; });
    for (let i = 0; i < 100; i++) { try { await w.call('app.info'); return; } catch { await sleep(100); } }
    throw new Error('engine did not start: ' + w.log);
  };
  w.kill = () => new Promise((r) => { w.proc.once('exit', r); w.proc.kill('SIGKILL'); });
  w.raw = async (m, p = {}) => { const r = await fetch(`http://127.0.0.1:${port}/api/${m}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(p) }); return [r.status, await r.json()]; };
  w.call = async (m, p) => { const [s, v] = await w.raw(m, p); if (s !== 200) throw Object.assign(new Error(`${m}: ${v.message}`), v); return v; };
  w.err = async (m, p) => { const [s, v] = await w.raw(m, p); return s === 200 ? null : v; };
  w.until = async (what, f, secs = 60) => { const t = Date.now(); let v; while (Date.now() - t < secs * SLOW * 1000) { v = await f(); if (v) return v; await sleep(150); } ok(false, `timed out: ${what}`, (await w.call('jobs.get'))); throw new Error('timeout: ' + what); };
  w.sql = (q, ...a) => { const d = new DatabaseSync(join(data, 'clipflow.db')); d.exec('PRAGMA busy_timeout=4000'); try { return /^\s*select/i.test(q) ? d.prepare(q).all(...a) : d.prepare(q).run(...a); } finally { d.close(); } };
  w.flags = (f) => Object.assign(S.flags, f);
  w.ai = () => w.call('ai.save', { kind: 'compatible', name: 'Test AI', base_url: `${mock}/ai/v1`, key: 'test-key-1234567890' });
  w.connect = async (platform, brand) => { const { url } = await w.call('accounts.connect', { platform, brand }); const r = await fetch(url); await r.text(); return w.until(`${platform} connected`, async () => (await w.call('accounts.get')).accounts.find((a) => a.platform === (platform === 'meta' ? 'instagram' : platform) && a.status === 'connected')); };
  w.apps = async () => { await w.call('accounts.app', { platform: 'google', client_id: '1.apps.googleusercontent.com', client_secret: 'g-secret-value' }); await w.call('accounts.app', { platform: 'meta', client_id: '123456789012', client_secret: 'm-secret-value' }); };
  /** A short finished video made without AI. */
  w.video = async (brand, title = 'Short clip', extra = {}) => { const { id } = await w.call('projects.manual', { brand_id: brand, path: fixture('music.mp4'), start: 1, end: 4.2, title, topic: 'A quiet golden hour', description: 'Words about it.', hashtags: ['one', 'two'], ...extra }); return w.until('video ready', async () => { const p = await w.call('projects.get', { id }); return p.status !== 'processing' && p; }); };
  w.end = () => { w.proc.kill('SIGKILL'); try { rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch { /* Windows may still hold a file */ } };
  await w.boot();
  return w;
}
