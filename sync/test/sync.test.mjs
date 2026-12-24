import assert from 'node:assert/strict';
import { gzipSync } from 'node:zlib';
import worker from '../src/index.ts';
import { createMemoryD1 } from './memory-d1.mjs';

const TOKEN = 'synthetic-local-only-token';
const H = { 'Content-Type': 'application/json', Authorization: 'Bearer ' + TOKEN };
const mem = createMemoryD1();
const env = { DB: mem, SYNC_TOKEN: TOKEN };
const req = (path, init) => worker.fetch(new Request('https://offline.invalid' + path, init), env);
const sync = async (deviceId, cursor, rows = [], limit = 300) => {
  const res = await req('/sync', {
    method: 'POST',
    headers: H,
    body: JSON.stringify({ deviceId, cursor, limit, rows }),
  });
  assert.equal(res.status, 200);
  return res.json();
};

// 1. /health 免令牌，/sync 无令牌或错令牌返回 401 且不泄数据
assert.equal((await req('/health')).status, 200);
const noAuth = await req('/sync', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
assert.equal(noAuth.status, 401);
const badAuth = await req('/sync', {
  method: 'POST',
  headers: { 'Content-Type': 'application/json', Authorization: 'Bearer wrong' },
  body: JSON.stringify({ deviceId: 'A', cursor: 0, rows: [] }),
});
assert.equal(badAuth.status, 401);
assert.equal((await req('/unknown')).status, 404);

// 2. 电脑写入历史和词条，手机单次 POST /sync 立刻拉到，电脑自己不重复回显
const r1 = await sync('pc-1', 0, [
  { tbl: 'history', id: 'v-1000', data: { source: 'valley', body: '你好山谷' }, updatedAt: 1000 },
  { tbl: 'word', id: 'typeless', data: { canonical: 'Typeless', aliases: ['tabless'], state: 'active' }, updatedAt: 1000 },
  { tbl: 'context', id: 'ctx-1', data: { triggers: ['山谷'], terms: ['山谷Valley'] }, updatedAt: 1000 },
  { tbl: 'suggestion', id: 'a->b', data: { wrong: 'a', right: 'b', count: 1 }, updatedAt: 1000 },
]);
assert.equal(r1.ok, true);
assert.deepEqual(r1.acks.map((a) => a.status), ['applied', 'applied', 'applied', 'applied']);
assert.equal(r1.rows.length, 0, '设备自己刚推的行不应回显给自己');
assert.equal(r1.cursor, 4);
assert.equal(r1.more, false);

const rPhone = await sync('phone-1', 0, []);
assert.equal(rPhone.rows.length, 4);
assert.equal(rPhone.cursor, 4);
assert.equal(rPhone.rows.find((r) => r.id === 'v-1000').data.body, '你好山谷');

// 3. 同一批重复上传幂等，不产生重复行
const dup = await sync('pc-1', r1.cursor, [
  { tbl: 'history', id: 'v-1000', data: { source: 'valley', body: '你好山谷' }, updatedAt: 1000 },
]);
assert.equal(dup.acks[0].status, 'applied');
assert.equal(dup.cursor, r1.cursor);
assert.equal(dup.acks[0].seq, r1.acks[0].seq);
assert.equal(mem.db.prepare('SELECT count(*) AS n FROM rows').get().n, 4);

// 4. LWW 冲突解决：晚的赢；时间相同比 device_id；旧时间戳冲突时把远端胜者带回
const rPhoneEdit = await sync('phone-1', rPhone.cursor, [
  { tbl: 'word', id: 'typeless', data: { canonical: 'Typeless', aliases: ['tabless', 'type list'], state: 'active' }, updatedAt: 2000 },
]);
assert.equal(rPhoneEdit.acks[0].status, 'applied');

// 电脑用更旧的时间戳推同一词条 → 冲突，并自动收到手机的胜者版本
const rPcStale = await sync('pc-1', rPhoneEdit.cursor, [
  { tbl: 'word', id: 'typeless', data: { canonical: 'Typeless', aliases: ['old'], state: 'active' }, updatedAt: 1500 },
]);
assert.equal(rPcStale.acks[0].status, 'conflict');
assert.equal(rPcStale.rows.length, 1);
assert.deepEqual(rPcStale.rows[0].data.aliases, ['tabless', 'type list']);

// 相同 updatedAt：device_id 字典序大的赢（'z-dev' > 'a-dev'）
await sync('a-dev', 0, [{ tbl: 'word', id: 'tie', data: { canonical: 'A' }, updatedAt: 5000 }]);
await sync('z-dev', 0, [{ tbl: 'word', id: 'tie', data: { canonical: 'Z' }, updatedAt: 5000 }]);
await sync('a-dev', 0, [{ tbl: 'word', id: 'tie', data: { canonical: 'A2' }, updatedAt: 5000 }]);
const tieRow = mem.db.prepare("SELECT data, device_id FROM rows WHERE tbl='word' AND id='tie'").get();
assert.equal(JSON.parse(tieRow.data).canonical, 'Z');
assert.equal(tieRow.device_id, 'z-dev');

// 5. 删除后 data 必须清空，服务端不留正文
const rDel = await sync('phone-1', rPcStale.cursor, [
  { tbl: 'history', id: 'v-1000', data: { body: '不应该被留下来' }, updatedAt: 9000, deleted: true },
]);
assert.equal(rDel.acks[0].status, 'applied');
const rawDel = mem.db.prepare("SELECT data, deleted FROM rows WHERE tbl='history' AND id='v-1000'").get();
assert.equal(rawDel.deleted, 1);
assert.equal(rawDel.data, '', '删除后服务端 data 必须为空串，不留正文');

// 6. gzip 压缩上传 + 未知表名拒绝 + 分页拉取
const gz = gzipSync(Buffer.from(JSON.stringify({
  deviceId: 'phone-1',
  cursor: rDel.cursor,
  rows: [
    { tbl: 'history', id: 'p-1', data: { source: 'phone', body: '手机说的' }, updatedAt: 9100 },
    { tbl: 'secrets', id: 'k', data: { key: 'sk-123' }, updatedAt: 9100 },
  ],
}), 'utf-8'));
const gzRes = await (await req('/sync', { method: 'POST', headers: { ...H, 'Content-Encoding': 'gzip' }, body: gz })).json();
assert.deepEqual(gzRes.acks.map((a) => a.status), ['applied', 'rejected']);

// 分页拉取（limit=2）
let cur = 0;
const allPulled = [];
for (;;) {
  const page = await sync('fresh-dev', cur, [], 2);
  allPulled.push(...page.rows);
  cur = page.cursor;
  if (!page.more) break;
}
assert.ok(allPulled.some((r) => r.id === 'p-1' && r.data.body === '手机说的'));
assert.ok(allPulled.some((r) => r.id === 'v-1000' && r.deleted === true && r.data === null));

const unavailable = await worker.fetch(new Request('https://offline.invalid/sync', {
  method: 'POST', headers: H, body: JSON.stringify({ deviceId: 'phone', rows: [] }),
}), { ...env, DB: { prepare() { throw new Error("D1_ERROR: Your account has exceeded D1's free tier daily row write limit. private"); } } });
assert.equal(unavailable.status, 429);
assert.ok(Number(unavailable.headers.get('Retry-After')) > 0);
assert.deepEqual(await unavailable.json(), { error: '今日同步额度已用完', code: 'daily_limit' });

console.log('valley-sync worker tests: ALL PASSED');
