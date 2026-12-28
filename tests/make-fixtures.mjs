// Makes small real video files with generated speech and music, plus the word timing a transcriber would return.
import { execFileSync as x } from 'node:child_process';
import { mkdirSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
const dir = join(dirname(fileURLToPath(import.meta.url)), 'fixtures');
if (existsSync(join(dir, 'speech.mp4')) && !process.argv.includes('--force')) process.exit(0);
mkdirSync(dir, { recursive: true });
const ff = (...a) => x('ffmpeg', ['-y', '-v', 'error', ...a]);
const say = [
  'Everyone laughed when she opened a bakery in an empty train station.',
  'There were no customers for the first eleven days.',
  'On day twelve a delayed train changed everything.',
  'Four hundred people got off and every one of them was hungry.',
  'She sold out in nineteen minutes.',
  'So she called the railway and asked one strange question.',
  'Which trains are always late?',
  'She baked for the delays instead of the timetable.',
  'Within a year she ran nine shops in nine stations.',
  'Sometimes the best plan is somebody else being late.',
];
let t = 0.4, words = [], segs = [], list = [];
say.forEach((s, i) => {
  const f = join(dir, `s${i}.wav`);
  x('espeak-ng', ['-v', 'en-us', '-s', '150', '-w', f, s]);
  const d = +x('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', f]);
  const ws = s.split(' '), tot = ws.reduce((a, w) => a + w.length + 1, 0);
  let at = t; const say = d - 0.15;
  for (const w of ws) { const e = at + say * (w.length + 1) / tot; words.push({ word: w, start: +at.toFixed(2), end: +e.toFixed(2) }); at = e; }
  segs.push({ start: t, end: t + say, text: s, no_speech_prob: 0.02 });
  const gap = i === 4 ? 1.6 : 0.35; // one long pause that the edit should remove
  list.push([f, gap]); t += d + gap;
});
const ins = list.flatMap(([f]) => ['-i', f]);
const fl = list.map(([, g], i) => `[${i}:a]aresample=44100,apad=pad_dur=${g}[a${i}]`).join(';') + ';' + list.map((_, i) => `[a${i}]`).join('') + `concat=n=${list.length}:v=0:a=1,adelay=400:all=1[a]`;
ff(...ins, '-filter_complex', fl, '-map', '[a]', join(dir, 'speech.wav'));
const D = t.toFixed(2);
const scene = (d, c0, c1) => ['-f', 'lavfi', '-i', `gradients=s=1920x1080:c0=${c0}:c1=${c1}:x0=0:y0=0:x1=1920:y1=1080:speed=0.015:r=30:d=${d}`];
const people = "drawbox=x=1240:y=330:w=300:h=300:color=0xf2c9a1:t=fill,drawbox=x=1130:y=640:w=520:h=440:color=0x23466b:t=fill,drawbox=x=1310:y=440:w=34:h=34:color=black:t=fill,drawbox=x=1430:y=440:w=34:h=34:color=black:t=fill,drawbox=x=120:y=700:w=560:h=60:color=0x7a4f2a:t=fill,drawbox=x=150:y=760:w=40:h=320:color=0x7a4f2a:t=fill,drawbox=x=610:y=760:w=40:h=320:color=0x7a4f2a:t=fill";
const enc = ['-c:v', 'libx264', '-preset', 'veryfast', '-crf', '24', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '128k', '-movflags', '+faststart', '-shortest'];
ff(...scene(D, '0x2b5876', '0xd9a86c'), '-i', join(dir, 'speech.wav'), '-vf', people, ...enc, join(dir, 'speech.mp4'));
ff(...scene(14, '0x42275a', '0xe07a5f'), '-f', 'lavfi', '-i', "sine=f=220:d=14,tremolo=f=4:d=0.7", '-f', 'lavfi', '-i', "sine=f=330:d=14,tremolo=f=2:d=0.8", '-filter_complex', `[0:v]${people}[v];[1][2]amix=2[a]`, '-map', '[v]', '-map', '[a]', ...enc, join(dir, 'music.mp4'));
writeFileSync(join(dir, 'speech.json'), JSON.stringify({ duration: t, words, segments: segs }));
list.forEach(([f]) => rmSync(f)); rmSync(join(dir, 'speech.wav'));
console.log('fixtures ready', D, 's');
