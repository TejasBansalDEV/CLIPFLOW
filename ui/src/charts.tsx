import { useEffect, useId, useRef, useState } from 'react';
import { Any, num } from './lib';
import { Btn } from './kit';
import { ChartNoAxesColumn, Table2 } from 'lucide-react';

const nice = (m: number) => { if (m <= 0) return 4; const p = 10 ** Math.floor(Math.log10(m)); const s = [1, 2, 2.5, 5, 10].find((k) => m <= k * p)! * p; return m <= 4 ? 4 : s; };
const label = (d: string) => { const [y, m, dd] = d.split('-').map(Number); return new Date(y, m - 1, dd || 1).toLocaleDateString([], dd ? { day: 'numeric', month: 'short' } : { month: 'short', year: 'numeric' }); };
export type Series = { name: string; color: string; values: (number | null)[] };

/** Line or column chart on one axis, with hover details and a table view. */
export function Chart({ title, days, series, kind = 'line', height = 220, fmt = num, right }: { title: string; days: string[]; series: Series[]; kind?: 'line' | 'bar'; height?: number; fmt?: (n: Any) => string; right?: Any }) {
  const ref = useRef<HTMLDivElement>(null); const [w, setW] = useState(600); const [hi, setHi] = useState<number | null>(null); const [table, setTable] = useState(false); const id = useId();
  useEffect(() => { if (!ref.current) return; const o = new ResizeObserver(([e]) => setW(e.contentRect.width)); o.observe(ref.current); return () => o.disconnect(); }, [table]);
  const L = 46, R = 14, T = 12, B = 26, W = Math.max(200, w), iw = W - L - R, ih = height - T - B;
  const max = nice(Math.max(0, ...series.flatMap((s) => s.values.map((v) => v || 0))));
  const n = days.length, x = (i: number) => (kind === 'bar' ? L + (iw / n) * (i + 0.5) : n === 1 ? L + iw / 2 : L + (iw * i) / (n - 1)), y = (v: number) => T + ih - (v / max) * ih;
  const every = Math.max(1, Math.ceil(n / Math.max(2, Math.floor(iw / 74))));
  const bw = Math.min(26, ((iw / n) * 0.72 - 2 * (series.length - 1)) / series.length);
  const move = (e: Any) => { const r = e.currentTarget.getBoundingClientRect(); const p = e.clientX - r.left - L; setHi(Math.max(0, Math.min(n - 1, kind === 'bar' ? Math.floor((p / iw) * n) : Math.round((p / iw) * (n - 1))))); };
  return <div className="chart"><div className="panel-h"><h2>{title}</h2><div className="row">{series.length > 1 && !table && <div className="legend">{series.map((s) => <span key={s.name}><i style={{ background: s.color }} />{s.name}</span>)}</div>}{right}<Btn kind="ghost" small icon={table ? ChartNoAxesColumn : Table2} title={table ? 'Show chart' : 'Show as table'} onClick={() => setTable(!table)} /></div></div>
    {table ? <div className="tablewrap" style={{ maxHeight: height, overflow: 'auto' }}><table><thead><tr><th>Date</th>{series.map((s) => <th key={s.name} className="num">{s.name}</th>)}</tr></thead><tbody>{days.map((d, i) => <tr key={d}><td>{label(d)}</td>{series.map((s) => <td key={s.name} className="num">{s.values[i] == null ? '–' : fmt(s.values[i])}</td>)}</tr>)}</tbody></table></div>
      : <div ref={ref} style={{ position: 'relative' }} onPointerMove={move} onPointerLeave={() => setHi(null)}>
        <svg width={W} height={height} role="img" aria-labelledby={id}><title id={id}>{title}</title>
          {[0, 0.25, 0.5, 0.75, 1].map((k) => <g key={k}><line x1={L} x2={W - R} y1={y(max * k)} y2={y(max * k)} className={k ? 'gl' : 'gl base'} /><text x={L - 8} y={y(max * k) + 4} textAnchor="end">{fmt(max * k)}</text></g>)}
          {days.map((d, i) => i % every === 0 && <text key={d} x={x(i)} y={height - 6} textAnchor="middle">{label(d)}</text>)}
          {hi != null && kind === 'line' && <line x1={x(hi)} x2={x(hi)} y1={T} y2={T + ih} className="cross" />}
          {series.map((s, k) => kind === 'bar' ? s.values.map((v, i) => v ? <path key={i} opacity={hi == null || hi === i ? 1 : 0.45} fill={s.color} d={(() => { const h = Math.max(2, y(0) - y(v)), l = x(i) - (series.length * (bw + 2) - 2) / 2 + k * (bw + 2), r = Math.min(4, h, bw / 2); return `M${l} ${y(0)}v${-(h - r)}q0 ${-r} ${r} ${-r}h${bw - 2 * r}q${r} 0 ${r} ${r}v${h - r}z`; })()} /> : null)
            : <g key={s.name}><path fill="none" stroke={s.color} strokeWidth="2" strokeLinejoin="round" d={s.values.reduce((a, v, i) => (v == null ? a : `${a}${a ? 'L' : 'M'}${x(i)} ${y(v)}`), '')} />{s.values.map((v, i) => v != null && (n === 1 || hi === i || s.values.filter((q) => q != null).length === 1) && <circle key={i} cx={x(i)} cy={y(v)} r="4.5" fill={s.color} className="ring" />)}</g>)}
        </svg>
        {hi != null && <div className="tip" style={{ left: Math.min(Math.max(x(hi), 80), W - 80) }}><b>{label(days[hi])}</b>{series.map((s) => <span key={s.name}><i style={{ background: s.color }} />{s.name}<em>{s.values[hi] == null ? 'No data' : fmt(s.values[hi])}</em></span>)}</div>}
      </div>}
  </div>;
}
export const HBars = ({ rows, fmt = num }: { rows: { name: Any; value: number | null; color?: string; note?: string }[]; fmt?: Any }) => { const m = Math.max(1, ...rows.map((r) => r.value || 0)); return <div className="hbars">{rows.map((r, i) => <div key={i} title={r.note}><span className="cut-t">{r.name}</span><div><i style={{ width: `${((r.value || 0) / m) * 100}%`, background: r.color || 'var(--s1)' }} /></div><em>{r.value == null ? '–' : fmt(r.value)}</em></div>)}</div>; };
/** Every day between the first and last, so gaps show as gaps. */
export function dayRange(from: number, to = Date.now()) { const out: string[] = []; const d = new Date(from); d.setHours(12, 0, 0, 0); while (+d <= to + 432e5) { out.push(`${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`); d.setDate(d.getDate() + 1); if (out.length > 800) break; } return out.filter((x) => x <= new Date(to - new Date().getTimezoneOffset() * 6e4).toISOString().slice(0, 10)); }
