// Ratings with current trends, text posts from websites, AI on this PC, missing Meta permissions, and the update from 1.0.
import { world, ok, eq, finish, fixture, S, sleep } from './kit.mjs';
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
const w = await world(4807); const out = process.env.OUT; if (out) mkdirSync(out, { recursive: true });
const review = (id, n = 1) => w.until('post ready', async () => { const p = await w.call('projects.get', { id }); return p.status !== 'processing' && p.history.length >= n && p; }, 90);
try {
  console.log('AI on this PC');
  const b = await w.call('brands.save', { name: 'Rise', niche: 'Founders', autopilot: false });
  w.flags({ ollama_off: true });
  eq((await w.call('ai.local')).running, false, 'a missing Ollama is noticed');
  ok(/Ollama isn't running/.test((await w.err('ai.local_use', { model: 'qwen3.5:0.8b' })).message), 'and explained in plain words');
  w.flags({ ollama_off: false });
  ok(await w.err('ai.local_use', { model: 'x; rm' }), 'odd model names are refused');
  eq((await w.call('ai.local_use', { model: 'missing:1b' })).ready, false, 'an unknown model is looked up');
  await w.until('unknown model', async () => /no model called/.test((await w.call('ai.local')).job?.error || '')); ok(true, 'and reported as unknown');
  await w.call('ai.local_use', { model: 'qwen3.5:0.8b' });
  await w.until('progress', async () => (await w.call('ai.local')).job?.progress > 0.4); ok(true, 'the download shows its progress');
  await w.until('local model in use', async () => (await w.call('ai.local')).using === 'qwen3.5:0.8b');
  const ai = await w.call('ai.get');
  eq(ai.tasks.filter((t) => t.task !== 'transcription').map((t) => t.chain.length && t.chain[0].model), ai.tasks.filter((t) => t.task !== 'transcription').map(() => 'qwen3.5:0.8b'), 'every task runs on the local model');
  eq((await w.call('settings.get')).transcription, 'local', 'speech is recognised on this PC too');

  console.log('Ratings');
  await w.call('settings.set', { trends_region: 'IN' });
  ok(await w.err('settings.set', { trends_region: 'India' }), 'only known countries are accepted');
  await fetch(`${w.mock}/__feed`, { method: 'POST', body: JSON.stringify({ title: 'Station baker sells out daily', slug: 'article' }) });
  await w.call('sources.add', { brand_id: b.id, url: `${w.mock}/feed.xml` });
  const n = await w.until('rated', async () => { const c = await w.call('items.counts', { brand: b.id }); return c.picks + c.below === 3 && c; });
  eq([n.picks, n.below, n.waiting], [2, 1, 0], 'only finds rated 7 or more are offered');
  const l = (await w.call('items.list', { brand: b.id, only: 'picks', status: 'scored' })).rows, hot = l.find((i) => /late trains/.test(i.title));
  ok(l.length === 2 && l.every((i) => i.score >= 70 && i.score <= 100), 'the list holds just those', l.map((i) => i.score));
  eq((await w.call('items.list', { brand: b.id, only: 'below', status: 'scored' })).rows.map((i) => i.title), ['Local weather for Tuesday'], 'the rest stays apart');
  ok(hot.meta.rating.trending === 'late trains' && /rising on Google \(20K\+/.test(hot.meta.rating.why.join()), 'the rating names the search trend behind it', hot.meta.rating);
  ok(hot.meta.rating.trend > l.find((i) => i !== hot).meta.rating.trend, 'a trending story gets a higher trend rating');
  eq(S.geo, 'IN', 'trends come from the chosen country');
  const calls = S.ai.filter((c) => c.via === 'ollama'); ok(calls.length === 3 && calls.every((c) => c.think === false && c.room <= 8192), 'small models get one find at a time and little memory use', calls.length);

  console.log('Text posts');
  const it = l.find((i) => /Station baker/.test(i.title));
  eq([it.as_text, it.blocked], [true, null], 'a website find needs no video');
  await w.call('items.make', { id: it.id });
  const id = (await w.until('project', async () => (await w.call('projects.list', { brand: b.id })).rows[0], 60)).id; let p = await review(id);
  eq([p.status, p.plan.kind, p.plan.headline, p.plan.source_line], ['review', 'text', 'The station bakery that waits for late trains', 'localhost'], 'it becomes a finished text post');
  eq(p.plan.points, ['The baker opened in a station with 11 empty platforms.', 'One late train changed everything.'], 'lines with invented numbers or names are left out');
  ok(!/77/.test(p.copy.description) && !p.copy.hashtags.includes('boom2031'), 'also from the description and hashtags', p.copy);
  eq([p.flags, p.needs_rights], [[], false], 'no rights or music questions for your own words');
  const row = () => w.sql('SELECT * FROM versions WHERE project_id=? ORDER BY created_at DESC', id)[0];
  const look = (f, t) => { const px = execFileSync('ffmpeg', ['-v', 'error', ...(t == null ? [] : ['-ss', String(t)]), '-i', f, '-frames:v', '1', '-vf', 'scale=270:480', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']); let yellow = 0, dark = 0; for (let i = 0; i < px.length; i += 3) { if (px[i] > 200 && px[i + 1] > 150 && px[i + 2] < 90) yellow++; if (px[i] < 45 && px[i + 1] < 45 && px[i + 2] < 45) dark++; } return { yellow: yellow / 129600, dark: dark / 129600 }; };
  const v = row(), s = JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-show_streams', '-of', 'json', v.video_path])).streams, a = look(v.video_path, 0.1), z = look(v.video_path, p.plan.end - 1);
  eq([s[0].width, s[0].height, s.some((x) => x.codec_type === 'audio')], [1080, 1920, true], 'a full-size video with a silent sound track, as the platforms expect');
  ok(a.yellow > 0.02 && a.dark > 0.45 && z.yellow > a.yellow * 1.2, 'yellow text on a dark gradient, filling up point by point', { a, z });
  ok(look(v.thumb_path).yellow > 0.02, 'the cover shows the text too');
  if (out) { copyFileSync(v.video_path, `${out}/text.mp4`); copyFileSync(v.thumb_path, `${out}/text.jpg`); }
  await w.call('projects.edit_video', { id, headline: 'My own headline', points: ['One.', 'Two.', 'Three points now.'] }); p = await review(id, 2);
  eq([p.plan.headline, p.plan.points.length, p.plan.times.length, /headline/.test(p.history[0].change)], ['My own headline', 3, 3, true], 'headline and points can be edited');
  ok(await w.err('projects.edit_video', { id, headline: ' ' }), 'an empty headline is refused');
  await w.call('projects.rework', { id, scope: 'all', note: 'Calmer please' }); p = await review(id, 3);
  eq([p.status, p.plan.headline], ['review', 'A calmer headline'], 'changes can be asked for in words');
  await w.call('projects.approve', { id }); eq((await w.call('projects.get', { id })).status, 'approved', 'and approved without a rights question');
  ok(S.unloaded > 0, 'the model leaves memory before rendering');
  const yt = l.find((i) => i !== it); await w.call('items.text', { id: yt.id }); ok(true, 'any find with a page can become a text post');

  console.log('Missing Meta permissions');
  await w.apps(); w.flags({ meta_no_insights: true, meta_scopes: 'instagram_basic,instagram_content_publish,pages_show_list' });
  const ig = await w.connect('meta', b.id), fb = (await w.call('accounts.get')).accounts.find((x) => x.platform === 'facebook');
  eq([ig.can_post, fb.can_post], [true, false], 'Instagram can post, the Facebook Page cannot');
  ok(/instagram_manage_insights/.test(ig.limits.join()) && /pages_manage_posts/.test(fb.limits.join()), 'each account names exactly what is missing', [ig.limits, fb.limits]);
  await w.call('accounts.assign', { id: fb.id, brand: b.id });
  ok(/isn't allowed to post/.test((await w.err('projects.schedule', { id, at: 'next', accounts: [fb.id] })).message), 'a post is never planned where it must fail');
  await w.call('sources.add', { brand_id: b.id, url: 'https://www.instagram.com/natgeo' });
  const src = await w.until('source says why', async () => (await w.call('sources.list')).find((x) => x.kind === 'instagram' && x.last_error));
  ok(/doesn't let your app read/.test(src.last_error), 'an unreadable profile explains itself on the source', src.last_error);
  const { posts } = await w.call('projects.schedule', { id, at: Date.now() + 1500, accounts: [ig.id] });
  await w.until('on Instagram', async () => (await w.call('posts.list')).find((x) => x.id === posts[0]).status === 'published', 60); ok(true, 'the text post reaches Instagram without that permission');
  await w.call('analytics.sync'); await sleep(2500);
  eq((await w.call('jobs.get')).problems.filter((j) => j.kind !== 'tool').map((j) => [j.title, j.error]), [], 'and no failed jobs pile up');

  console.log('Update from 1.0');
  w.sql("INSERT INTO jobs(id,kind,title,state,created_at) VALUES('old','check_source','Check @google','failed',1)"); w.sql('UPDATE brands SET min_score=55'); w.sql("UPDATE items SET status='scored',score=91,meta_json='{}' WHERE id=?", yt.id);
  await w.kill(); w.sql('PRAGMA user_version=1'); await w.boot();
  eq([w.sql('SELECT min_score FROM brands')[0].min_score, w.sql("SELECT state FROM jobs WHERE id='old'")[0].state], [70, 'dismissed'], 'old failures are cleared and the limit is 7');
  await w.until('rated again', async () => JSON.parse(w.sql('SELECT meta_json FROM items WHERE id=?', yt.id)[0].meta_json).rating); ok(true, 'open finds are rated again with trends');
} catch (e) { ok(false, 'stopped: ' + e.stack); console.log(w.log.slice(-1500)); }
w.end(); finish();
