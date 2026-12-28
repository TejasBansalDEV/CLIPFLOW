import { useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { Any, PLATFORM, call, go, toast, useBrand, useQ } from '../lib';
import { Btn, Empty, Head, Panel, Select, Skel } from '../kit';
import { PostRow } from './Library';
export default function Published() {
  const brand = useBrand(); const [pf, set] = useState(''); const { data } = useQ<Any[]>('posts.list', { brand, platform: pf, status: 'published,needs_verification,locked,failed,publishing,uploading' }, 'posts metrics');
  const bad = data?.filter((q) => ['needs_verification', 'locked', 'failed'].includes(q.status)) || [], act = data?.filter((q) => ['publishing', 'uploading'].includes(q.status)) || [], ok = data?.filter((q) => q.status === 'published') || [];
  return <div className="page"><Head title="Published Content" sub="A video counts as published only after the platform confirms it."><Select aria-label="Platform" value={pf} onChange={set} options={[['', 'All platforms'], ...Object.entries(PLATFORM)]} /><Btn icon={RefreshCw} onClick={async () => { await call('analytics.sync'); toast({ title: 'Getting the latest numbers' }); }}>Update numbers</Btn></Head>
    {!data ? <Skel /> : <>{bad.length > 0 && <Panel flush title="Please check"><div className="list first">{bad.map((q) => <PostRow key={q.id} q={q} showTitle />)}</div></Panel>}{act.length > 0 && <Panel flush title="On the way"><div className="list first">{act.map((q) => <PostRow key={q.id} q={q} showTitle />)}</div></Panel>}
      <Panel flush title={ok.length ? 'Published' : undefined}>{ok.length ? <div className="list first">{ok.map((q) => <PostRow key={q.id} q={q} showTitle />)}</div> : <Empty title="Nothing published yet" action={<Btn onClick={() => go('calendar')}>Open the calendar</Btn>}>Posts appear here with their link and numbers.</Empty>}</Panel></>}</div>;
}
