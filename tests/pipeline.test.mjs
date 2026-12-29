// Source → find → score → transcribe → moments → render → review → edit, plus recovery and AI failures.
import { world, ok, eq, finish, fixture, S, sleep } from './kit.mjs';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, copyFileSync, mkdirSync } from 'node:fs';
const w = await world(4801);
const out = process.env.OUT;
try {
  console.log('Brands and sources');
  eq((await w.err('brands.save', { name: ' ' })).kind, 'invalid', 'a brand needs a name');
  ok(await w.err('brands.save', { name: 'X', mode: 'automatic' }), 'automatic mode needs explicit permission');
  const b = await w.call('brands.save', { name: 'Rise Stories', niche: 'Founders and unusual businesses', audience: 'Young entrepreneurs', autopilot: false });
  const d = await w.call('sources.detect', { url: `${w.mock}/feed.xml` });
  eq([d.kind, d.preview.length], ['rss', 2], 'feed recognised with a preview');
  const yt = await w.call('sources.detect', { url: 'https://www.youtube.com/@founders' });
  eq([yt.kind, yt.name, yt.preview.length], ['youtube_channel', 'Founders Channel', 2], 'YouTube channel recognised');
  ok(/profile/.test((await w.err('sources.detect', { url: 'https://www.instagram.com/p/abc/' })).message), 'single Instagram posts are explained, not faked');
  ok((await w.call('sources.detect', { url: 'https://www.instagram.com/natgeo' })).warning, 'Instagram without an account says why');
  const src = await w.call('sources.add', { brand_id: b.id, url: `${w.mock}/feed.xml`, rights: 'unknown', folder: 'News' });
  ok(await w.err('sources.add', { brand_id: b.id, url: `${w.mock}/feed.xml` }), 'the same source cannot be added twice');
  await w.until('items found', async () => (await w.call('items.list', { brand: b.id })).total === 2);
  const waiting = await w.until('scoring waits for AI', async () => (await w.call('jobs.get')).queue.find((j) => j.kind === 'score' && j.state === 'waiting'));
  ok(/AI/.test(waiting.wait_reason) && waiting.hint, 'waiting job says it needs an AI provider', waiting);

  console.log('AI providers');
  eq((await w.err('ai.save', { kind: 'compatible', base_url: `${w.mock}/ai/v1`, key: 'wrong' })).code, 'ai_key', 'a wrong key is rejected at once');
  ok(/https/.test((await w.err('ai.save', { kind: 'compatible', base_url: 'http://example.com/v1', key: 'k' })).message), 'keys are never sent over plain http');
  await w.ai();
  const ai = await w.call('ai.get');
  ok(!JSON.stringify(ai).includes('test-key-1234567890'), 'the key never comes back to the interface');
  eq(ai.tasks.find((t) => t.task === 'transcription').chain[0].model, 'whisper-1', 'speech to text got a fitting model');
  const items = await w.until('scored', async () => { const l = (await w.call('items.list', { brand: b.id })).rows; return l.every((i) => i.status !== 'new') && l; });
  ok(items[0].score > 80 && items.find((i) => /weather/.test(i.title)).score <= 40, 'finds are rated, and a trend cannot rescue one that does not fit', items.map((i) => [i.title, i.score]));
  await w.call('sources.check', { id: src.id });
  await w.until('second check', async () => (await w.call('activity.list')).some((a) => /nothing new/.test(a.message)));
  await fetch(`${w.mock}/__feed`, { method: 'POST', body: JSON.stringify({ title: 'The Baker Who Trusted Late Trains!', slug: 'copy-of-story' }) });
  await w.call('sources.check', { id: src.id });
  await w.until('repeat found', async () => (await w.call('activity.list')).some((a) => /1 skipped as repeats/.test(a.message)));
  eq((await w.call('items.list', { brand: b.id })).total, 2, 'a repeated story from another address is skipped');

  console.log('Making videos');
  const art = items.find((i) => /baker/.test(i.title));
  eq([art.blocked, art.as_text], [null, true], 'an article is ready to become a text post');
  await w.call('items.attach', { id: art.id, path: fixture('speech.mp4') });
  await w.call('brands.save', { id: b.id, autopilot: false, edit: { min_s: 10, max_s: 25, context_card: true } });
  await w.call('items.make', { id: art.id });
  await w.until('render started', async () => (await w.call('jobs.get')).running.find((j) => j.stage === 'render' && j.progress > 0.1), 90);
  const act = (await w.call('jobs.get')).running[0];
  ok(act.brand_name === 'Rise Stories' && act.project_title && act.stage === 'render', 'the Activity Centre knows brand, video and stage');

  console.log('Crash during a render');
  const aiCalls = S.ai.length;
  await w.kill(); await w.boot();
  const ps = await w.until('videos ready', async () => { const l = (await w.call('projects.list', { brand: b.id })).rows; return l.length === 2 && l.every((p) => p.status === 'review') && l; }, 200);
  ok(ps.every((p) => p.versions === 1), 'the interrupted video was finished, not started over', ps.map((p) => p.versions));
  ok(S.ai.length - aiCalls <= 4, 'finished AI steps were not paid for twice', S.ai.length - aiCalls);
  for (const p of ps) {
    const v = w.sql('SELECT * FROM versions WHERE project_id=?', p.id)[0];
    const pr = JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-show_streams', '-show_format', '-of', 'json', v.video_path]));
    const vs = pr.streams.find((s) => s.codec_type === 'video'), as = pr.streams.find((s) => s.codec_type === 'audio');
    eq([vs.width, vs.height, vs.codec_name, vs.pix_fmt, as.codec_name], [1080, 1920, 'h264', 'yuv420p', 'aac'], `“${p.title}” is 1080×1920 H.264/AAC`);
    ok(Math.abs(vs.duration - as.duration) < 0.12, 'picture and sound have the same length', [vs.duration, as.duration]);
    ok(existsSync(v.thumb_path) && /-->/.test(readFileSync(v.srt_path, 'utf8')), 'thumbnail and subtitles exist');
    const plan = JSON.parse(v.plan_json), src = plan.end - plan.start, cut = plan.cuts.reduce((a, c) => a + c.e - c.s, 0);
    console.log(`    source ${src.toFixed(1)}s → ${cut.toFixed(1)}s in ${plan.cuts.length} cuts, file ${(pr.format.size / 1e6).toFixed(1)} MB`);
    if (out) { mkdirSync(out, { recursive: true }); copyFileSync(v.video_path, `${out}/${ps.indexOf(p)}.mp4`); copyFileSync(v.thumb_path, `${out}/${ps.indexOf(p)}.jpg`); }
  }
  ok(ps[0].flags.includes('rights'), 'unknown rights are flagged');

  console.log('Review');
  const id = ps[0].id;
  eq((await w.err('projects.approve', { id })).code, 'rights_needed', 'unknown rights need a confirmation');
  const det = await w.call('projects.get', { id });
  ok(det.lines.length > 3 && det.ai.script && det.ai.metadata && det.ai.transcription, 'captions are editable and AI credits are kept', det.ai);
  await w.call('projects.edit_copy', { id, title: 'My own title', description: 'Mine.', hashtags: ['mine', '#two words'] });
  let p = await w.call('projects.get', { id });
  eq([p.history.length, p.history[0].change, p.copy.hashtags], [2, 'Edited title, description, hashtags', ['mine', 'two', 'words']], 'text edits make a new version without rendering');
  eq(p.status, 'review', 'still in review');
  const first = p.lines[0];
  await w.call('projects.edit_video', { id, lines: [{ ...first, text: 'Changed first caption' }], style: { caption_style: 'box-yellow' } });
  p = await w.until('re-rendered', async () => { const x = await w.call('projects.get', { id }); return x.status === 'review' && x; }, 120);
  ok(/Changed first caption/.test(JSON.stringify(p.lines)) && /captions, caption style/.test(p.history[0].change), 'caption edits re-render as a new version', p.history[0]);
  await w.call('projects.restore', { version: p.history[2].id });
  p = await w.call('projects.get', { id });
  eq([p.history.length, p.status, p.history[0].change], [4, 'review', 'Restored version 1'], 'any version can be restored');
  await w.call('projects.rework', { id, scope: 'copy', note: 'Make the title warmer' });
  p = await w.until('rewritten', async () => { const x = await w.call('projects.get', { id }); return x.status === 'review' && x.history.length === 5 && x; });
  eq([p.title, p.approvals[0].decision, p.approvals[0].note], ['A better title, as requested', 'changes_requested', 'Make the title warmer'], 'requested changes are carried out and recorded');
  await w.call('projects.reject', { id, note: 'Not for us' });
  eq((await w.call('projects.get', { id })).status, 'rejected', 'rejected');
  await w.call('projects.approve', { id, confirm_rights: true, rights_note: 'Asked the creator' });
  p = await w.call('projects.get', { id });
  eq(p.approvals.map((a) => a.decision), ['approved', 'rights_confirmed', 'rejected', 'changes_requested'], 'the whole approval history is kept');

  console.log('Music clip and AI trouble');
  const file = await w.call('sources.add', { brand_id: b.id, url: fixture('music.mp4') });
  const mi = await w.until('music item', async () => (await w.call('items.list', { brand: b.id, source: file.id, status: 'scored' })).rows[0]);
  w.flags({ ai_fail: '401' });
  await w.call('items.make', { id: mi.id });
  const held = await w.until('waits for a working key', async () => (await w.call('jobs.get')).queue.concat((await w.call('jobs.get')).problems).find((j) => j.kind === 'analyse' && j.state !== 'running' && j.state !== 'queued' && (j.error || j.wait_reason)));
  ok(/key/i.test(JSON.stringify(held)), 'the reason names the key problem', held);
  w.flags({ ai_fail: 0 });
  await w.ai();
  const mp = await w.until('music video', async () => (await w.call('projects.list', { brand: b.id, source: file.id })).rows.find((x) => x.status === 'review'), 120);
  const md = await w.call('projects.get', { id: mp.id });
  eq([md.plan.kind, md.lines.length], ['topic', 0], 'no speech → one topic line instead of captions');
  ok(md.flags.includes('music') && !md.flags.includes('rights'), 'music is flagged for a copyright check, own files are not', md.flags);
  if (out) copyFileSync(w.sql('SELECT video_path FROM versions WHERE project_id=?', mp.id)[0].video_path, `${out}/music.mp4`);
  const u = await w.call('ai.usage');
  ok(u.month.calls > 8 && u.month.failed >= 1, 'AI use is recorded', u.month);
  const dump = readFileSync(`${w.data}/clipflow.db`).toString('latin1') + w.log + JSON.stringify(await w.call('activity.list'));
  ok(!dump.includes('test-key-1234567890'), 'the key is not readable in the database, logs or activity');
} catch (e) { ok(false, 'stopped: ' + e.stack); console.log(w.log.slice(-1500)); }
w.end(); finish();
