// Videos before website posts, and a fitting song in every post: in the file, and from Instagram's own library.
import { world, ok, eq, finish, fixture, S, sleep } from './kit.mjs';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
const w = await world(4811); const dir = mkdtempSync(join(tmpdir(), 'clips-'));
const ready = (id, n = 1) => w.until('ready', async () => { const p = await w.call('projects.get', { id }); return p.status !== 'processing' && p.history.length >= n && p; }, 90);
const path = (p) => w.sql('SELECT video_path f FROM versions WHERE id=?', p.current_version_id)[0].f;
const vol = (f, from = 0, af = '') => { const e = spawnSync('ffmpeg', ['-hide_banner', '-nostats', '-ss', String(from), '-i', f, '-af', `${af}volumedetect`, '-f', 'null', '-']).stderr.toString(); return +/mean_volume: ([-\d.]+)/.exec(e)[1]; };
const tone = 'bandpass=f=440:width_type=h:w=20,bandpass=f=440:width_type=h:w=20,';
try {
  console.log('Videos first');
  await w.ai();
  for (const i of [1, 2]) copyFileSync(fixture('music.mp4'), join(dir, `Founder clip number ${i}.mp4`));
  for (const i of [1, 2, 3]) await fetch(`${w.mock}/__feed`, { method: 'POST', body: JSON.stringify({ title: `Station baker news part ${i} today`, slug: `article?n=${i}` }) });
  const b = await w.call('brands.save', { name: 'Rise', niche: 'Founders', autopilot: false, daily_production: 4, edit: { profile: 'light' } });
  eq([b.edit.text_posts, b.edit.music], ['few', 'auto'], 'every brand starts with few text posts and music on');
  ok(await w.err('brands.save', { id: b.id, edit: { music: 'loud' } }), 'unknown choices are refused');
  await w.call('sources.add', { brand_id: b.id, url: `${w.mock}/feed.xml` }); await w.call('sources.add', { brand_id: b.id, url: dir });
  await w.call('sources.add', { brand_id: b.id, url: 'https://www.youtube.com/@founders' });
  await w.until('all rated', async () => { const c = await w.call('items.counts', { brand: b.id }); return c.waiting === 0 && c.picks >= 7; });
  const rows = (await w.call('items.list', { brand: b.id, status: 'scored', only: 'picks' })).rows;
  const last = rows.map((r) => r.as_text).lastIndexOf(false), first = rows.map((r) => r.as_text).indexOf(true);
  ok(last < first, 'videos stand above website stories', rows.map((r) => [r.kind, r.score]));
  eq((await w.call('items.counts', { brand: b.id })).youtube, 2, 'videos that wait for the downloader are counted');
  await w.call('brands.save', { id: b.id, autopilot: true }); await w.call('items.score', { brand: b.id });
  const jobs = () => w.sql("SELECT i.kind k FROM jobs j JOIN items i ON i.id=j.item_id WHERE j.kind='analyse' ORDER BY j.created_at,j.rowid").map((x) => x.k);
  await w.until('started', async () => jobs().length >= 3); await sleep(1500);
  eq(jobs(), ['video', 'video', 'article'], 'videos go first, and only one text post follows when they run out');
  await w.call('brands.save', { id: b.id, edit: { text_posts: 'mixed' } }); await w.call('items.score', { brand: b.id });
  await w.until('one more', async () => jobs().length === 4); eq(jobs()[3], 'article', 'mixed brands may use website stories');
  await w.call('brands.save', { id: b.id, autopilot: false });

  console.log('A song in the video');
  const all = await w.until('all made', async () => { const r = (await w.call('projects.list', { brand: b.id })).rows; return r.length === 4 && r.every((x) => x.status === 'review') && r; }, 100);
  const full = await Promise.all(all.map((x) => w.call('projects.get', { id: x.id }))); let t = full.find((x) => x.plan.kind === 'text'); const clip = full.find((x) => x.plan.kind === 'topic');
  ok(['Bright Start', 'Second Wind', 'Third Light'].includes(t.plan.music.title), 'the text post gets a song that fits its mood', t.plan.music);
  eq([t.plan.music.mode, t.plan.music.from], ['full', 12], 'which starts where it comes alive');
  ok(vol(path(t)) > -22, 'and can be heard', vol(path(t)));
  if (process.env.OUT) { mkdirSync(process.env.OUT, { recursive: true }); copyFileSync(path(t), join(process.env.OUT, 'text-music.mp4')); }
  eq(clip.plan.music ?? null, null, 'a clip with sound keeps its own');
  const own = vol(path(clip), 0, tone);
  await w.call('projects.music', { id: clip.id, action: 'mode', mode: 'under' }); let c = await ready(clip.id, 2);
  const under = vol(path(c), 0, tone), before = vol(path(clip)), after = vol(path(c));
  ok(under > own + 1 || under > -55, 'a quiet song can be laid under it', { own, under, m: c.plan.music }); ok(Math.abs(after - before) < 1.5, 'without drowning the clip', { before, after });
  await w.call('projects.music', { id: clip.id, action: 'none' }); c = await ready(clip.id, 3); eq(c.plan.music, { off: true }, 'and taken out again');
  const was = t.plan.music.id; await w.call('projects.music', { id: t.id, action: 'another' }); t = await ready(t.id, 2); ok(t.plan.music.id && t.plan.music.id !== was, 'another song is really another', [was, t.plan.music.id]);
  const found = await w.call('music.search', { q: 'court' }); eq(found.map((x) => x.title), ['Court Drama'], 'songs can be searched');
  ok(!(await w.call('music.search', {})).some((x) => x.title === 'Not Free'), 'songs without a free licence are never offered');
  await w.call('projects.music', { id: t.id, action: 'track', track: found[0].id }); t = await ready(t.id, 3); eq([t.plan.music.title, t.history[0].change], ['Court Drama', 'Changed the music'], 'and chosen');
  await w.call('projects.edit_video', { id: t.id, headline: 'A new headline' }); t = await ready(t.id, 4); eq(t.plan.music.title, 'Court Drama', 'other edits keep the song');

  console.log("Instagram's own library");
  await w.apps(); const ig = await w.connect('meta', b.id);
  await w.call('projects.music', { id: t.id, action: 'another' }); t = await ready(t.id, 5);
  ok(/^Trend/.test(t.plan.music.instagram?.title), 'a song from Instagram is chosen too', t.plan.music); ok(S.ig.searches.includes('uplifting') || S.ig.searches.includes(t.plan.music.mood), 'by the mood of the post', S.ig.searches);
  await w.call('projects.approve', { id: t.id }); let v = t.current_version_id;
  const trend = await w.call('music.search', { id: t.id, where: 'instagram' }); eq(trend.map((x) => x.title), ['Trend One', 'Trend Two'], 'trending songs are listed');
  const other = trend.find((x) => x.audio_id !== t.plan.music.instagram.audio_id);
  await w.call('projects.music', { id: t.id, action: 'instagram', track: other.audio_id }); t = await w.call('projects.get', { id: t.id });
  eq([t.status, t.plan.music.instagram.audio_id, t.current_version_id !== v, t.has_video ? 1 : 0], ['review', other.audio_id, true, 1], 'changing it needs a new approval but no new render');
  const send = async (id) => { await w.call('projects.approve', { id, confirm_rights: true }); const { posts } = await w.call('projects.schedule', { id, at: Date.now() + 1200, accounts: [ig.id] }); await w.until('published', async () => (await w.call('posts.list')).find((x) => x.id === posts[0]).status === 'published'); return Object.values(S.ig.containers).at(-1); };
  let sent = await send(t.id);
  eq(sent.audio_configuration, { audio_id: other.audio_id, audio_volume: 100, video_volume: 1 }, 'Instagram gets its own song, with the sound of the file turned down');
  ok(sent.caption.includes(`Music: “${t.plan.music.title}” by Kevin MacLeod`) && /CC BY 4\.0/.test(sent.caption), 'the credit stands under the post', sent.caption);

  console.log('When something refuses');
  w.flags({ ig_no_song: true });
  await w.call('projects.music', { id: clip.id, action: 'mode', mode: 'full' }); c = await ready(clip.id, 4); ok(c.plan.music.instagram, 'a clip with replaced sound can use Instagram too');
  sent = await send(clip.id); ok(!sent.audio_configuration && sent.published, "a refused song doesn't stop the post");
  w.flags({ music_down: true }); w.sql("UPDATE brands SET edit_json=json_set(edit_json,'$.music','all')");
  const { rmSync } = await import('node:fs'); rmSync(join(w.data, 'media', 'music'), { recursive: true, force: true });
  const p = await w.video(b.id, 'No song today'); ok(['review'].includes(p.status) && !p.plan.music, 'without the song list the video is still made', p.plan?.music);
  ok((await w.call('activity.list')).some((a) => /No song could be added/.test(a.message)), 'and the reason is in the activity list');
} catch (e) { ok(false, 'stopped: ' + e.stack); console.log(w.log.slice(-1500)); }
w.end(); finish();
