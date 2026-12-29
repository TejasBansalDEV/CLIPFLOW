import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';

// ---- talking to the engine ----
const T = (window as any).__TAURI_INTERNALS__;
export const isApp = !!T;
export type Any = any;
export async function call<R = Any>(method: string, params: Any = {}): Promise<R> {
  if (T) return T.invoke('call', { method, params });
  const r = await fetch(`/api/${method}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(params) });
  const v = await r.json();
  if (!r.ok) throw v;
  return v;
}
/** Native picker. Outside the app (tests only) it asks for a path. */
export const pick = async (kind: 'folder' | 'image' | 'video' | 'backup' | 'export'): Promise<string | null> => (T ? T.invoke('pick', { kind }) : (window as any).__pick ? (window as any).__pick(kind) : prompt(`Path (${kind})`));
export const openUrl = (url: string) => { if (T) T.invoke('open_url', { url }); else if ((window as any).__open) (window as any).__open(url); else window.open(url, '_blank', 'noopener'); };
export const reveal = async (path: string) => { if (T) try { await T.invoke('reveal', { path }); } catch (e) { toast({ level: 'error', title: String(e) }); } };
export const media = (p: string) => (T ? (navigator.userAgent.includes('Windows') ? `http://clipmedia.localhost/${p}` : `clipmedia://localhost/${p}`) : `/media/${p}`);

// ---- live updates ----
type Fn = (e: Any) => void;
const subs = new Set<Fn>();
export const onEvent = (f: Fn) => { subs.add(f); return () => { subs.delete(f); }; };
const progress = new Map<string, number>(); const pSubs = new Set<() => void>();
export function startEvents() {
  const got = (e: Any) => {
    if (e.type === 'progress') { progress.set(e.job, e.progress); pSubs.forEach((f) => f()); }
    if (e.type === 'notify') toast({ level: e.level, title: e.title, body: e.body, link: e.link });
    if (e.type === 'oauth') toast({ level: e.ok ? 'success' : 'error', title: e.message, body: e.hint });
    subs.forEach((f) => f(e));
  };
  if (T) import('@tauri-apps/api/event').then(({ listen }) => listen('clipflow', (e) => got(e.payload)));
  else { const s = new EventSource('/events'); s.onmessage = (m) => got(JSON.parse(m.data)); s.onopen = () => got({ type: 'changed', topics: ['all'] }); }
}
export const useProgress = (job: Any): number | null => useSyncExternalStore((f) => { pSubs.add(f); return () => pSubs.delete(f); }, () => (job ? progress.get(job.id) ?? job.progress ?? null : null));

/** Reads from the engine and refreshes when one of the topics changes. */
const cache = new Map<string, Any>();
export function useQ<R = Any>(method: string | null, params: Any = {}, topics = ''): { data: R | undefined; error: Any; reload: () => void } {
  const key = method ? method + JSON.stringify(params) : '';
  const [s, set] = useState<Any>({ key, data: cache.get(key), error: null });
  const seq = useRef(0);
  const load = useCallback(() => {
    if (!method) return;
    const n = ++seq.current;
    call(method, params).then((data) => { cache.set(key, data); if (n === seq.current) set({ key, data, error: null }); }, (error) => { if (n === seq.current) set({ key, data: cache.get(key), error }); });
  }, [key]);
  useEffect(() => {
    load();
    let t: Any;
    const off = onEvent((e) => { if (e.type === 'changed' && e.topics.some((x: string) => x === 'all' || topics.split(' ').includes(x))) { clearTimeout(t); t = setTimeout(load, 90); } });
    return () => { seq.current++; clearTimeout(t); off(); };
  }, [key, topics]);
  return { data: s.key === key ? s.data : cache.get(key), error: s.key === key ? s.error : null, reload: load };
}

// ---- small global stores ----
function store<V>(v: V) { const f = new Set<() => void>(); return { get: () => v, set: (x: V) => { v = x; f.forEach((g) => g()); }, use: () => useSyncExternalStore((g) => { f.add(g); return () => f.delete(g); }, () => v) }; }
export const toasts = store<Any[]>([]);
let tid = 0;
export function toast(t: { level?: string; title: string; body?: string; link?: string }) {
  const id = ++tid;
  toasts.set([...toasts.get().filter((x) => x.title !== t.title || x.body !== t.body), { ...t, id }].slice(-3));
  setTimeout(() => drop(id), t.level === 'error' ? 11000 : t.level === 'success' ? 3500 : 5000);
}
export const drop = (id: number) => toasts.set(toasts.get().filter((t) => t.id !== id));
export const fail = (e: Any) => toast({ level: 'error', title: e?.message || 'Something went wrong.', body: e?.hint });
export const dialog = store<Any>(null);
export const ask = (d: { title: string; body?: Any; ok?: string; danger?: boolean; input?: string; placeholder?: string; optional?: boolean; multiline?: boolean }): Promise<string | null> => new Promise((done) => dialog.set({ ...d, done: (v: string | null) => { dialog.set(null); done(v); } }));
export const brandStore = store<string>((() => { try { return localStorage.brand || ''; } catch { return ''; } })());
export const setBrand = (id: string) => { try { localStorage.brand = id; } catch {} brandStore.set(id); };
export const useBrand = () => brandStore.use();
export const useBrands = () => useQ<Any[]>('brands.list', {}, 'brands accounts posts projects').data;

// ---- routing ----
const path = () => location.hash.replace(/^#\/?/, '') || 'overview';
export const useRoute = () => { const p = useSyncExternalStore((f) => { addEventListener('hashchange', f); return () => removeEventListener('hashchange', f); }, path); const [a, b] = p.split('/'); return { page: a, id: b ? decodeURIComponent(b) : '' }; };
export const go = (p: string) => { location.hash = '#/' + p; };

// ---- wording ----
export const cx = (...a: Any[]) => a.filter(Boolean).join(' ');
export const plural = (n: number, one: string, many = one + 's') => `${n.toLocaleString()} ${n === 1 ? one : many}`;
export const num = (n: Any) => (n == null ? '–' : Math.abs(n) >= 1e6 ? (n / 1e6).toFixed(1).replace(/\.0$/, '') + 'M' : Math.abs(n) >= 1e4 ? (n / 1e3).toFixed(1).replace(/\.0$/, '') + 'K' : Math.round(n).toLocaleString());
export const money = (n: Any, c: string) => { try { return new Intl.NumberFormat(undefined, { style: 'currency', currency: c }).format(n || 0); } catch { return `${(n || 0).toFixed(2)} ${c}`; } };
export const secs = (s: Any) => (s == null ? '–' : `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, '0')}`);
export const size = (b: number) => (b > 1e9 ? (b / 1e9).toFixed(1) + ' GB' : b > 1e6 ? Math.round(b / 1e6) + ' MB' : Math.max(1, Math.round(b / 1e3)) + ' KB');
const same = (a: Date, b: Date) => a.toDateString() === b.toDateString();
export const time = (t: number) => new Date(t).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
export function day(t: number) {
  const d = new Date(t), n = new Date(), y = new Date(+n - 864e5), m = new Date(+n + 864e5);
  if (same(d, n)) return 'Today'; if (same(d, y)) return 'Yesterday'; if (same(d, m)) return 'Tomorrow';
  return d.toLocaleDateString([], { weekday: 'short', day: 'numeric', month: 'short', ...(d.getFullYear() !== n.getFullYear() && { year: 'numeric' }) });
}
export const when = (t: Any) => (t ? `${day(t)}, ${time(t)}` : '–');
export function ago(t: Any) { if (!t) return 'never'; const s = (Date.now() - t) / 1000; if (s < 60) return 'just now'; if (s < 3600) return `${Math.floor(s / 60)} min ago`; if (s < 86400) return `${Math.floor(s / 3600)} h ago`; return day(t); }
export const elapsed = (t: number) => secs(Math.max(0, (Date.now() - t) / 1000));
export const PLATFORM: Record<string, string> = { youtube: 'YouTube', instagram: 'Instagram', facebook: 'Facebook' };
export const RIGHTS: [string, string, string][] = [
  ['owned', 'I made it', 'Your own footage'], ['licensed', 'Licensed', 'You bought or were given a licence'], ['permission', 'Permission given', 'The creator said yes'],
  ['fair_use_review', 'Needs a fair-use review', 'You must confirm each video yourself'], ['unknown', 'Not sure yet', 'You must confirm each video yourself'],
];
export const MODES: [string, string, string][] = [
  ['manual', 'Manual approval', 'You approve every video and confirm its posting time.'],
  ['scheduled', 'Scheduled approval', 'You approve. Clipflow puts it in the next free posting time.'],
  ['automatic', 'Automatic', 'Clipflow approves and schedules by itself, only when the rights are clear.'],
];
export const STYLES: [string, string][] = [['box-white', 'Black box, white text'], ['box-yellow', 'Black box, yellow text'], ['box-highlight', 'Black box, spoken word in yellow'], ['clean', 'No box, outlined']];
/** [label, tone] for every status shown in the app. */
export const STATUS: Record<string, [string, string]> = {
  processing: ['In production', 'busy'], review: ['Needs review', 'warn'], approved: ['Approved', 'good'], scheduled: ['Scheduled', 'info'], published: ['Published', 'good'], rejected: ['Rejected', 'mute'], failed: ['Failed', 'bad'],
  uploading: ['Uploading', 'busy'], publishing: ['Publishing', 'busy'], platform_scheduled: ['Scheduled on platform', 'info'], needs_verification: ['Please check', 'warn'], locked: ['Kept private', 'warn'], cancelled: ['Cancelled', 'mute'],
  new: ['New', 'info'], scored: ['Rated', 'mute'], queued: ['Queued', 'busy'], used: ['Used', 'good'], dismissed: ['Dismissed', 'mute'],
  running: ['Working', 'busy'], waiting: ['Waiting', 'warn'], paused: ['Paused', 'mute'], done: ['Done', 'good'],
  connected: ['Connected', 'good'], expired: ['Reconnect', 'bad'], ok: ['Working', 'good'], error: ['Problem', 'bad'],
};
export const STAGE: Record<string, string> = { discover: 'Checking source', score: 'Rating finds', fetch: 'Getting video', transcribe: 'Transcribing', moments: 'Picking moments', look: 'Checking picture', script: 'Writing hook', metadata: 'Writing text', plan: 'Planning edit', music: 'Adding music', render: 'Rendering', thumbnail: 'Thumbnail', check: 'Checking rules', upload: 'Uploading', processing: 'Platform processing', publish: 'Publishing', verify: 'Verifying', numbers: 'Getting numbers', tool: 'Installing', backup: 'Backing up', cleanup: 'Tidying', move: 'Moving post', withdraw: 'Withdrawing' };
export const FLOW: Record<string, string[]> = { analyse: ['fetch', 'transcribe', 'moments'], produce: ['fetch', 'look', 'script', 'metadata', 'plan', 'music', 'render', 'thumbnail'], render: ['music', 'render', 'thumbnail'], publish: ['check', 'upload', 'processing', 'publish'] };
