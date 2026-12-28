// The parts only a real Windows PC can prove: optional tools downloaded from their real publishers,
// speech recognised locally, and how much memory a full-quality render needs.
import { world, ok, finish, fixture, sleep } from './kit.mjs';
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync } from 'node:fs';
mkdirSync('windows-report', { recursive: true });
const say = (m) => { console.log('  ' + m); appendFileSync('windows-report/engine.txt', m + '\n'); };
const w = await world(4806, { CLIPFLOW_MOCK: '', CLIPFLOW_FREE_MB: '700' });
const mem = () => { try { return JSON.parse(execFileSync('powershell', ['-NoProfile', '-Command', "@(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $_.Name -match '^(clipflow-dev-bridge|ffmpeg)' } | ForEach-Object { [pscustomobject]@{ n = $_.Name; mb = [math]::Round($_.WorkingSetPrivate / 1MB) } }) | ConvertTo-Json -Compress"], { encoding: 'utf8' }) || '[]'); } catch { return []; } };
try {
  const b = await w.call('brands.save', { name: 'Windows check', niche: 'Tests' });
  const make = w.call('projects.manual', { brand_id: b.id, path: fixture('speech.mp4'), start: 1, end: 26, title: 'Memory check', topic: 'A full-quality render' });
  const { id } = await make; let peak = 0, seen = 0;
  for (;;) {
    const l = [mem()].flat(), t = l.reduce((a, x) => a + x.mb, 0);
    if (l.some((x) => /^ffmpeg/.test(x.n))) seen++;
    peak = Math.max(peak, t);
    const p = await w.call('projects.get', { id });
    if (p.status !== 'processing') { ok(p.status === 'review', 'a 25-second full-quality video renders', p.error); break; }
  }
  say(`Peak memory while rendering 1080×1920 (engine and FFmpeg): ${peak} MB from ${seen} samples`);
  ok(seen > 1 && peak < 800, 'rendering leaves room for the window under 1 GB', { peak, seen });

  const busy = async (what) => { await w.call('tools.install', { what }); return w.until(`${what} settled`, async () => { const t = await w.call('tools.get'); const j = t.busy.find((x) => x.payload?.what === what || x.payload_json?.includes?.(what)); if (!j) return t; return ['failed', 'waiting'].includes(j.state) && j.error ? { bad: j.error } : null; }, 240); };
  const [d, s] = [await busy('downloader'), await busy('whisper')];
  for (const [n, r, need] of [['the video downloader', d, ['yt-dlp', 'deno']], ['local speech recognition', s, ['whisper', 'model']]]) {
    ok(!r.bad && need.every((x) => r.tools.find((t) => t.id === x)?.installed), `${n} downloads from its publisher and passes its checksum`, r);
  }
  if (!s.bad) {
    await w.ai();
    await w.call('settings.set', { transcription: 'local' });
    await w.kill(); await w.boot({ CLIPFLOW_FREE_MB: '4000' });
    await w.call('brands.save', { id: b.id, edit: { min_s: 10, max_s: 25 } });
    await w.call('items.add', { brand_id: b.id, url: fixture('speech.mp4'), rights: 'owned', make: true });
    const p = await w.until('video from local speech', async () => (await w.call('projects.list', { brand: b.id })).rows.find((x) => x.id !== id && x.status === 'review'), 240);
    const words = JSON.stringify((await w.call('projects.get', { id: p.id }))).toLowerCase();
    ok(/station|train|baked|bakery/.test(words), 'speech was recognised on this PC, without any cloud service');
  }
} catch (e) { ok(false, 'stopped: ' + e.stack); console.log(w.log.slice(-1500)); }
await sleep(100); w.end(); finish();
