// Stand-ins for the AI services, YouTube, Instagram and Facebook. Used only by automated tests.
import http from 'node:http';
import { readFileSync, writeFileSync, statSync, createReadStream, mkdtempSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
const fx = join(dirname(fileURLToPath(import.meta.url)), 'fixtures');
const speech = JSON.parse(readFileSync(join(fx, 'speech.json')));
const tmp = mkdtempSync(join(tmpdir(), 'mock-'));

export const S = { flags: {}, calls: [], yt: { sessions: {}, videos: {}, n: 0 }, ig: { containers: {}, media: [], n: 0 }, fb: { videos: {}, n: 0 }, refresh: 0, ai: [], feed: [] };
const flag = (k) => { const v = S.flags[k]; if (typeof v === 'number' && v > 0) { S.flags[k] = v - 1; return true; } return v === true ? true : (typeof v === 'string' ? v : false); };

function answer(schema, text) {
  const p = schema.properties, has = (k) => k in p;
  if (has('items')) {
    const idx = [...text.matchAll(/^\[(\d+)\] (.*)$/gm)];
    return { items: idx.map((m) => ({ index: +m[1], ...rate(m[2], +m[1]), reason: 'A clear story with a surprising turn that fits the audience.', angle: 'Show how one odd observation became a business.', category: 'Founder story' })) };
  }
  if (has('fit')) return { ...rate(/^\[0\] (.*)$/m.exec(text)?.[1] || '', 0), reason: 'Fits the brand.' };
  if (has('headline')) return { headline: /change:/.test(text) ? 'A calmer headline' : 'The station bakery that waits for late trains', mood: 'uplifting', points: ['The baker opened in a station with 11 empty platforms.', 'One late train changed everything.', 'Sales rose 900% in a week.', 'Then Elon Musk bought it.'], title: 'She waits for late trains', description: 'A baker opened in a quiet station. It made 77 million dollars.', hashtags: ['bakery', 'latetrains', 'boom2031'] };
  if (has('segments')) return { segments: [{ start: speech.segments[0].start, end: speech.segments[4].end, title: 'Sold out in nineteen minutes', why: 'A complete rise-and-fall story in one breath.', score: 93 }, { start: speech.segments[5].start, end: speech.segments[9].end, title: 'Baking for late trains', why: 'The twist and the lesson.', score: 88 }] };
  if (has('subject_x')) return { subject_x: 0.72, crop_ok: true, shows: 'A person standing in front of a glowing backdrop beside a wooden table.', best_frame: 1 };
  if (has('hook')) return /no speech/i.test(text) ? { hook: '', topic: S.flags.note_seen ? 'Changed topic text' : 'One baker, one table, and a sunset worth watching', context: [], thumbnail_text: 'Golden hour', mood: 'calm' }
    : { hook: 'She opened a bakery where nobody goes', topic: 'A bakery in an empty train station', context: ['Eleven days without one customer', 'Then one late train arrived'], thumbnail_text: 'Sold out in 19 min', mood: 'uplifting' };
  if (has('hashtags')) return { title: /change:/.test(text) ? 'A better title, as requested' : 'She Built a Business on Late Trains', description: 'A baker set up in an empty station and waited eleven days for a customer. One delayed train showed her what people really needed.', hashtags: ['founderstory', 'smallbusiness', 'bakery', 'startup', 'business'] };
  return {};
}
const rate = (t, i) => /recipe|weather/i.test(t) ? { fit: 2, story: 3, trend: 9 } : { fit: 9, story: 9 - (i % 3) * 0.1, trend: 7 };
const jsonOf = (s) => JSON.parse(s.slice(s.indexOf('JSON Schema:') + 12).trim());
function aiFail(res) {
  const f = flag('ai_fail');
  if (!f) return false;
  const st = f === true ? 500 : +f;
  send(res, st, { error: { message: st === 401 ? 'Invalid API key' : st === 429 ? 'Rate limit' : 'Server error' } });
  return true;
}
function send(res, st, b, h = {}, raw) { const s = raw || (typeof b === 'string' ? b : JSON.stringify(b)); res.writeHead(st, { 'content-type': typeof b === 'string' ? 'text/html' : 'application/json', ...h }); res.end(s); }
const now = () => Date.now();
const released = (v) => { if (v.status.publishAt && Date.parse(v.status.publishAt) <= now() && !S.flags.yt_lock) { v.status.privacyStatus = 'public'; delete v.status.publishAt; } return v; };
function file(req, res, name) {
  const f = join(fx, name), len = statSync(f).size, m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || '');
  const a = m ? +m[1] : 0, b = m && m[2] ? +m[2] : len - 1;
  if (a >= len) return send(res, 416, '');
  res.writeHead(m ? 206 : 200, { 'content-type': 'video/mp4', 'content-length': b - a + 1, 'accept-ranges': 'bytes', ...(m && { 'content-range': `bytes ${a}-${b}/${len}` }) });
  createReadStream(f, { start: a, end: b }).pipe(res);
}

export function start(port) {
  const base = `http://localhost:${port}`;
  const srv = http.createServer(async (req, res) => {
    const chunks = []; for await (const c of req) chunks.push(c);
    const body = Buffer.concat(chunks), u = new URL(req.url, base), p = u.pathname, q = u.searchParams, M = req.method;
    const J = () => { try { return JSON.parse(body); } catch { return {}; } };
    const F = () => new URLSearchParams(body.toString());
    if (!p.startsWith('/__')) S.calls.push(`${M} ${p}`);
    let m;
    try {
      if (p === '/__set') { Object.assign(S.flags, J()); return send(res, 200, S.flags); }
      if (p === '/__feed') { S.feed.push(J()); return send(res, 200, {}); }
      if (p === '/__state') return send(res, 200, S);
      if (p === '/__media') { return send(res, 200, {}); }

      // ---- content ----
      if (p.startsWith('/files/')) return file(req, res, p.slice(7));
      if (p === '/feed.xml') {
        const it = [['The baker who trusted late trains', 'story-one'], ['Local weather for Tuesday', 'weather'], ...S.feed.map((f) => [f.title, f.slug])];
        return send(res, 200, `<?xml version="1.0"?><rss version="2.0"><channel><title>Founder Daily</title><link>${base}</link>${it.map(([t, s], i) => `<item><title>${t}</title><link>${base}/${s}</link><description>About ${t}.</description><pubDate>${new Date(now() - 3600e3 * (i + 1)).toUTCString()}</pubDate></item>`).join('')}</channel></rss>`, { 'content-type': 'application/rss+xml' });
      }
      if (p === '/story-one') return send(res, 200, `<html><head><title>Story</title><meta property="og:video" content="${base}/files/speech.mp4"></head><body>Story</body></html>`);
      if (p.startsWith('/ytweb/')) {
        const r = p.slice(6), id = 'UCabcdefghijklmnopqrstuv';
        if (r === '/@founders') return send(res, 200, `<script>{"externalId":"${id}"}</script>`);
        if (r === '/feeds/videos.xml') return send(res, 200, `<?xml version="1.0"?><feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns="http://www.w3.org/2005/Atom"><title>Founders Channel</title><author><name>Founders Channel</name></author>${['aaaaaaaaaa1', 'aaaaaaaaaa2'].map((v, i) => `<entry><id>yt:video:${v}</id><yt:videoId>${v}</yt:videoId><title>Founder interview ${i + 1}</title><link rel="alternate" href="https://www.youtube.com/watch?v=${v}"/><published>${new Date(now() - 864e5).toISOString()}</published></entry>`).join('')}</feed>`, { 'content-type': 'application/atom+xml' });
        return send(res, 404, 'no');
      }

      if (p === '/trends/trending/rss') {
        S.geo = q.get('geo'); if (flag('trends_down')) return send(res, 500, 'no');
        return send(res, 200, `<rss xmlns:ht="https://trends.google.com/trending/rss"><channel><item><title>late trains</title><ht:approx_traffic>20K+</ht:approx_traffic><ht:news_item><ht:news_item_title>Late trains strand thousands</ht:news_item_title></ht:news_item></item></channel></rss>`, { 'content-type': 'text/xml' });
      }
      if (p === '/article') return send(res, 200, `<html><head><title>x</title><script>var junk=1</script></head><body><nav><p>Menu menu menu menu menu</p></nav><article>${['A baker opened her shop in a station with 11 empty platforms, and nobody came for days on end.', 'Then one late train stopped, and its passengers bought everything she had on the table.', 'Today she bakes for late trains only, and the station has started to fill up again.'].map((x) => `<p>${x}</p>`).join('')}</article></body></html>`);

      // ---- music ----
      if (p === '/incompetech/music/royalty-free/pieces.json') {
        if (flag('music_down')) return send(res, 503, '');
        const t = (title, feel, genre, extra = {}) => ({ title, filename: `${title}.mp3`, length: '00:01:00', instruments: 'Synths, Bass', genre, bpm: '110', feel, url: `${base}/incompetech/music/royalty-free/mp3-royaltyfree/${encodeURIComponent(title)}.mp3`, license: 'https://creativecommons.org/licenses/by/4.0/', ...extra });
        return send(res, 200, [t('Bright Start', 'Uplifting, Bright', '7'), t('Second Wind', 'Uplifting, Grooving', '7'), t('Third Light', 'Bright, Grooving', '16'), t('Court Drama', 'Driving, Intense', '7'), t('Silly Tuba', 'Humorous, Bouncy', '22'), t('Not Free', 'Uplifting, Bright', '7', { license: 'All rights reserved' })]);
      }
      if (p.startsWith('/incompetech/music/royalty-free/mp3-royaltyfree/')) {
        S.song ||= (() => { const f = join(tmp, 'song.mp3'); execFileSync('ffmpeg', ['-v', 'error', '-y', '-f', 'lavfi', '-i', "aevalsrc='(0.02+0.3*gte(t,12))*sin(2*PI*440*t)':d=60:s=44100", '-b:a', '64k', f]); return f; })();
        return send(res, 200, '', { 'content-type': 'audio/mpeg' }, readFileSync(S.song));
      }

      // ---- AI ----
      if (p.startsWith('/ollama/')) {
        const r = p.slice(7), b = J(); S.models ||= [];
        if (S.flags.ollama_off) return req.socket.destroy();
        if (r === '/api/tags') return send(res, 200, { models: S.models.map((name) => ({ name, size: 1.32e9 })) });
        if (r === '/api/show') return send(res, 200, { capabilities: ['completion', 'vision'] });
        if (r === '/api/ps') return send(res, 200, { models: S.models.map((name) => ({ name })) });
        if (r === '/api/generate') { S.unloaded = (S.unloaded || 0) + 1; return send(res, 200, {}); }
        if (r === '/api/pull') {
          if (/missing/.test(b.model)) { res.writeHead(200); return res.end('{"error":"pull model manifest: file does not exist"}\n'); }
          res.writeHead(200); res.write('{"status":"pulling manifest"}\n{"status":"pulling","digest":"a","total":100,"comp'); await new Promise((x) => setTimeout(x, 900)); res.write('leted":60}\n'); await new Promise((x) => setTimeout(x, 900));
          S.models.push(b.model); return res.end('{"status":"success"}\n');
        }
        if (r === '/api/chat') { S.ai.push({ via: 'ollama', model: b.model, think: b.think, room: b.options.num_ctx, images: b.messages[1].images?.length || 0, text: b.messages[1].content }); return send(res, 200, { message: { content: JSON.stringify(answer(b.format, b.messages[1].content)) }, done_reason: 'stop', prompt_eval_count: 500, eval_count: 60 }); }
      }
      if (p === '/ai/v1/models' || p === '/claude/v1/models') {
        const key = (req.headers.authorization || '').replace('Bearer ', '') || req.headers['x-api-key'];
        if (key !== 'test-key-1234567890') return send(res, 401, { error: { message: 'Invalid API key' } });
        return send(res, 200, { data: (p.startsWith('/ai') ? ['gpt-6-mini', 'gpt-6', 'whisper-1'] : ['claude-opus-5-6', 'claude-haiku-5-5']).map((id) => ({ id })) });
      }
      if (p === '/ai/v1/chat/completions') {
        const b = J(), user = b.messages[1].content, text = typeof user === 'string' ? user : user.filter((x) => x.type === 'text').map((x) => x.text).join('\n');
        S.ai.push({ via: 'openai', images: Array.isArray(user) ? user.length - 1 : 0, text });
        if (aiFail(res)) return;
        if (flag('ai_garbage')) return send(res, 200, { choices: [{ message: { content: 'Sure! Here you go' } }], usage: { prompt_tokens: 10, completion_tokens: 5 } });
        if (flag('ai_slow')) await new Promise((r) => setTimeout(r, 2500));
        return send(res, 200, { choices: [{ message: { content: JSON.stringify(answer(jsonOf(b.messages[0].content), text)) }, finish_reason: 'stop' }], usage: { prompt_tokens: 900, completion_tokens: 120 } });
      }
      if (p === '/claude/v1/messages') {
        const b = J(), text = b.messages[0].content.filter((x) => x.type === 'text').map((x) => x.text).join('\n');
        S.ai.push({ via: 'anthropic', text });
        if (req.headers['anthropic-version'] !== '2026-10-21' || 'temperature' in b) return send(res, 400, { error: { message: 'bad request' } });
        return send(res, 200, { stop_reason: 'end_turn', content: [{ type: 'text', text: JSON.stringify(answer(b.output_config.format.schema, text)) }], usage: { input_tokens: 800, output_tokens: 100 } });
      }
      if (p === '/ai/v1/audio/transcriptions') {
        if (aiFail(res)) return;
        const start = body.indexOf('\r\n\r\n', body.indexOf('filename=')) + 4, f = join(tmp, `${now()}.mp3`);
        writeFileSync(f, body.subarray(start));
        const d = +execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', f]);
        if (Math.abs(d - speech.duration) < 2.5) return send(res, 200, { language: 'en', words: speech.words, segments: speech.segments, text: 'x' });
        return send(res, 200, { language: 'en', words: [{ word: '♪', start: 0, end: 1 }], segments: [{ start: 0, end: d, text: '♪', no_speech_prob: 0.96 }], text: '♪' });
      }

      // ---- Google ----
      if (p === '/google/auth') { S.scopes = q.get('scope'); return send(res, 302, '', { location: `${q.get('redirect_uri')}?state=${q.get('state')}&code=good-code` }); }
      if (p === '/google/token') {
        const f = F();
        if (f.get('grant_type') === 'refresh_token') { S.refresh++; if (S.flags.yt_revoked) return send(res, 400, { error: 'invalid_grant' }); return send(res, 200, { access_token: `yt-access-${S.refresh}`, expires_in: 3600 }); }
        if (!f.get('code_verifier')) return send(res, 400, { error: 'invalid_grant' });
        return send(res, 200, { access_token: 'yt-access-0', refresh_token: 'yt-refresh-secret', expires_in: 3600, scope: S.scopes });
      }
      if (p === '/google/revoke') return send(res, 200, {});
      if (p.startsWith('/yt/')) {
        const r = p.slice(3), err = (st, reason) => send(res, st, { error: { code: st, message: reason, errors: [{ reason }] } });
        if (!/^Bearer yt-access/.test(req.headers.authorization || '')) return err(401, 'authError');
        if (flag('yt_401')) return err(401, 'authError');
        if (r === '/youtube/v3/channels') return send(res, 200, { items: [{ id: 'UCmine', snippet: { title: 'Rise Stories', customUrl: '@risestories', thumbnails: { default: { url: '' } } }, contentDetails: { relatedPlaylists: { uploads: 'UUmine' } }, statistics: { subscriberCount: '1840', viewCount: '99120' } }] });
        if (r === '/upload/youtube/v3/videos' && M === 'POST') {
          if (flag('yt_quota')) return err(403, 'quotaExceeded');
          const id = `s${++S.yt.n}`;
          S.yt.sessions[id] = { size: +req.headers['x-upload-content-length'], got: 0, meta: J() };
          return send(res, 200, '', { location: `${base}/yt/session/${id}` });
        }
        if ((m = /^\/session\/(\w+)$/.exec(r))) {
          const s = S.yt.sessions[m[1]]; if (!s) return send(res, 404, '');
          const star = /bytes \*\/(\d+)/.test(req.headers['content-range']);
          if (star) { if (s.video) return send(res, 200, S.yt.videos[s.video]); return send(res, 308, '', s.got ? { range: `bytes=0-${s.got - 1}` } : {}); }
          const c = /bytes (\d+)-(\d+)\/(\d+)/.exec(req.headers['content-range']);
          if (+c[1] !== s.got) return err(400, 'badRange');
          if (flag('yt_drop_mid')) { s.got += Math.floor(body.length / 2); return req.socket.destroy(); }
          s.got += body.length;
          if (s.got < s.size) return send(res, 308, '', { range: `bytes=0-${s.got - 1}` });
          const id = `vid${String(++S.yt.n).padStart(8, '0')}`; s.video = id;
          S.yt.videos[id] = { id, snippet: { ...s.meta.snippet, publishedAt: new Date().toISOString() }, status: { uploadStatus: 'uploaded', embeddable: true, license: 'youtube', ...s.meta.status }, bytes: s.got, statistics: { viewCount: '1520', likeCount: '96', commentCount: '14' } };
          if (S.flags.yt_lock) { S.yt.videos[id].status.privacyStatus = 'private'; delete S.yt.videos[id].status.publishAt; }
          if (flag('yt_drop_end')) return req.socket.destroy();
          return send(res, 200, S.yt.videos[id]);
        }
        if (r === '/youtube/v3/videos' && M === 'GET') return send(res, 200, { items: q.get('id').split(',').map((i) => S.yt.videos[i]).filter(Boolean).map(released) });
        if (r === '/youtube/v3/videos' && M === 'PUT') { const b = J(), v = S.yt.videos[b.id]; const { publishAt, ...keep } = v.status; v.status = { ...keep, ...b.status }; return send(res, 200, v); }
        if (r === '/youtube/v3/playlistItems') return send(res, 200, { items: Object.values(S.yt.videos).reverse().map((v) => ({ snippet: { title: v.snippet.title, publishedAt: v.snippet.publishedAt, resourceId: { videoId: v.id } } })) });
        if (r === '/upload/youtube/v3/thumbnails/set') { const v = S.yt.videos[q.get('videoId')]; v.thumb = body.length; return send(res, 200, {}); }
      }
      if (p === '/yta/v2/reports') return send(res, 200, { rows: q.get('filters').split('==')[1].split(',').map((v) => [v, 7]) });

      // ---- Meta ----
      if (/^\/fb\/v[\d.]+\/dialog\/oauth$/.test(p)) return send(res, 302, '', { location: `${q.get('redirect_uri')}?state=${q.get('state')}&code=meta-code` });
      if (p.startsWith('/graph/')) {
        const r = p.replace(/^\/graph\/v[\d.]+\//, ''), err = (st, code, sub, message) => send(res, st, { error: { code, error_subcode: sub, message } });
        if (r === 'oauth/access_token') return send(res, 200, F().get('grant_type') === 'fb_exchange_token' ? { access_token: 'meta-user-long', expires_in: 5184000 } : { access_token: 'meta-user-short' });
        if (r === 'debug_token') return S.flags.meta_scopes ? send(res, 200, { data: { scopes: S.flags.meta_scopes.split(',') } }) : err(400, 100, 0, 'no');
        if (!/^Bearer meta-/.test(req.headers.authorization || '')) return err(401, 190, 0, 'Invalid OAuth access token');
        if (flag('meta_190')) return err(400, 190, 460, 'Password changed');
        if (S.flags.meta_no_insights && (/insights/.test(r) || /business_discovery/.test(q.get('fields') || ''))) return err(400, 10, 0, '(#10) Application does not have permission for this action');
        if (r === 'me/accounts') return send(res, 200, { data: [{ id: '5550001', name: 'Rise Stories Page', access_token: 'meta-page-token', followers_count: 410, picture: { data: { url: '' } }, instagram_business_account: { id: '17840001', username: 'risestories', name: 'Rise Stories', followers_count: 2630 } }] });
        if (r === '17840001' && /business_discovery/.test(q.get('fields') || '')) return send(res, 200, { business_discovery: { username: 'natgeo', media: { data: [{ id: '1', media_type: 'VIDEO', caption: 'A reel about founders\nmore', permalink: 'https://www.instagram.com/reel/AAA/', media_url: `${base}/files/music.mp4`, timestamp: '2026-12-20T10:00:00+0000' }, { id: '2', media_type: 'IMAGE', permalink: 'https://www.instagram.com/p/BBB/' }] } } });
        if (r === '17840001') return send(res, 200, { followers_count: 2630 });
        if (r === '5550001') return send(res, 200, { followers_count: 410 });
        if (r === '17840001/content_publishing_limit') return send(res, 200, { data: [{ quota_usage: S.flags.ig_full ? 50 : 1, config: { quota_total: 50 } }] });
        if (r === 'ig_audio') { const s = q.get('search_query'); S.ig.searches = [...(S.ig.searches || []), s]; return send(res, 200, { audio: ['Trend One', 'Trend Two'].map((title, i) => ({ audio_id: `90${i}`, title: s ? `${title} ${s}` : title, display_artist: 'Meta Sound', duration_in_ms: 90000, audio_type: 'music', on_platform_audio_preview_link: 'https://www.instagram.com/reels/audio/900/' })) }); }
        if (r === '17840001/media' && M === 'POST' && J().audio_configuration && S.flags.ig_no_song) return err(400, 100, 0, 'Invalid parameter audio_configuration');
        if (r === '17840001/media' && M === 'POST') { const id = `c${++S.ig.n}`; S.ig.containers[id] = { ...J(), got: 0, polls: 0 }; return send(res, 200, { id }); }
        if (r === '17840001/media') return send(res, 200, { data: S.flags.ig_hidden ? [] : [...S.ig.media].reverse() });
        if (r === '17840001/media_publish') {
          const c = J().creation_id;
          if (flag('ig_drop_before')) return req.socket.destroy();
          if (S.ig.containers[c].published) return err(400, 9007, 0, 'Already published');
          const id = `m${++S.ig.n}`; S.ig.containers[c].published = true;
          S.ig.media.push({ id, caption: S.ig.containers[c].caption, permalink: `https://www.instagram.com/reel/${id}/`, timestamp: new Date().toISOString().replace(/\.\d+Z/, '+0000') });
          if (flag('ig_drop_after')) return req.socket.destroy();
          return send(res, 200, { id });
        }
        if ((m = /^(c\d+)$/.exec(r))) { const c = S.ig.containers[m[1]]; c.polls++; const st = c.published ? 'PUBLISHED' : c.done ? (c.polls > 2 ? 'FINISHED' : 'IN_PROGRESS') : 'IN_PROGRESS'; return send(res, 200, { id: m[1], status_code: S.flags.ig_hidden && c.published ? 'IN_PROGRESS' : st, video_status: { uploading_phase: { bytes_transferred: c.got } } }); }
        if ((m = /^(m\d+)\/insights$/.exec(r))) return send(res, 200, { data: [['views', 3210], ['likes', 204], ['comments', 18], ['shares', 33], ['saved', 41], ['reach', 2900]].map(([name, value]) => ({ name, values: [{ value }] })) });
        if ((m = /^(m\d+)$/.exec(r))) return send(res, 200, { permalink: `https://www.instagram.com/reel/${m[1]}/` });
        if (r === '5550001/video_reels') {
          const b = J();
          if (b.upload_phase === 'start') { const id = `f${++S.fb.n}`; S.fb.videos[id] = { got: 0, phase: 'not_started' }; return send(res, 200, { video_id: id }); }
          const v = S.fb.videos[b.video_id]; Object.assign(v, { text: b.description, state: b.video_state, at: b.scheduled_publish_time, phase: 'complete' });
          if (flag('fb_drop_after')) return req.socket.destroy();
          return send(res, 200, { success: true });
        }
        if ((m = /^(f\d+)$/.exec(r))) {
          const v = S.fb.videos[m[1]];
          if (M === 'DELETE') { v.deleted = true; return send(res, 200, { success: true }); }
          if (M === 'POST') { v.at = J().scheduled_publish_time; return send(res, 200, { success: true }); }
          if (/views/.test(q.get('fields'))) return send(res, 200, { views: 480, likes: { summary: { total_count: 25 } }, comments: { summary: { total_count: 3 } } });
          return send(res, 200, { status: { uploading_phase: { status: v.done ? 'complete' : 'not_started', bytes_transfered: v.got }, publishing_phase: { status: v.phase, publish_status: v.phase !== 'complete' ? undefined : v.at && v.at * 1000 > now() ? 'scheduled' : 'published' } } });
        }
      }
      if ((m = /^\/rupload\/(?:ig-api-upload|video-upload)\/v[\d.]+\/(\w+)$/.exec(p))) {
        if (!/^OAuth meta-/.test(req.headers.authorization)) return send(res, 401, {});
        const c = S.ig.containers[m[1]] || S.fb.videos[m[1]];
        if (+req.headers.offset !== c.got) return send(res, 400, { error: { code: 1, message: 'offset' } });
        c.got += body.length; c.done = c.got === +req.headers.file_size;
        return send(res, 200, { success: true });
      }
      send(res, 404, { error: { message: `mock has no ${M} ${p}` } });
    } catch (e) { console.error('mock error', p, e); send(res, 500, { error: { message: String(e) } }); }
  });
  return new Promise((r) => srv.listen(port, '127.0.0.1', () => r(srv)));
}
if (process.argv[1] === fileURLToPath(import.meta.url)) { await start(+(process.argv[2] || 4790)); console.log('mock ready'); }
