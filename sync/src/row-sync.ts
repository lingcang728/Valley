/**
 * 山谷 Valley 行级同步引擎（参考 Readmaster/sync/src/row-sync.ts 精简）：
 * - 四张逻辑表共用一张 `rows` 表：history / word / context / suggestion
 * - 冲突解决：LWW（updated_at 晚的赢；相同则 device_id 字典序大的赢）
 * - 删除后 data 清空（空串），不留正文
 * - 一次 POST /sync 完成 push + pull，同时补回冲突胜者行（即使其 seq <= cursor）保证最终一致
 */

const MAX_PARAM = 1_800_000;
const MAX_PAGE = 7_000_000;
const bytes = (s: string) => new TextEncoder().encode(s).byteLength;

export const ALLOWED_TABLES = new Set(['history', 'word', 'context', 'suggestion']);

type Stmt = {
  bind(...values: unknown[]): Stmt;
  all<T>(): Promise<{ results: T[] }>;
  first<T>(): Promise<T | null>;
};

export interface DB {
  prepare(sql: string): Stmt;
  batch(stmts: Stmt[]): Promise<unknown[]>;
}

export interface InRow {
  tbl: string;
  id: string;
  data?: unknown;
  updatedAt: number;
  deleted?: boolean;
}

export interface OutRow {
  tbl: string;
  id: string;
  data: unknown;
  updatedAt: number;
  deviceId: string;
  deleted: boolean;
  seq: number;
}

export interface Ack {
  index: number;
  status: 'applied' | 'conflict' | 'rejected';
  seq?: number;
  reason?: string;
}

interface RawRow {
  tbl: string;
  id: string;
  data: string;
  updated_at: number;
  device_id: string;
  deleted: number;
  seq: number;
}

const WINS = '(excluded.updated_at > rows.updated_at OR (excluded.updated_at = rows.updated_at AND excluded.device_id >= rows.device_id))';

const UPSERT_SQL = `
  INSERT INTO rows (tbl, id, data, updated_at, device_id, deleted, seq)
  SELECT j.value ->> 'tbl', j.value ->> 'id', j.value ->> 'data', j.value ->> 'updatedAt',
         j.value ->> 'deviceId', j.value ->> 'deleted',
         (SELECT value FROM counter WHERE name = 'seq') + j.key + 1
  FROM json_each(?1) AS j WHERE 1
  ON CONFLICT (tbl, id) DO UPDATE SET
    data = excluded.data,
    updated_at = excluded.updated_at,
    device_id = excluded.device_id,
    deleted = excluded.deleted,
    seq = excluded.seq
  WHERE ${WINS}
    AND (excluded.updated_at <> rows.updated_at OR excluded.device_id <> rows.device_id
         OR excluded.deleted <> rows.deleted OR excluded.data <> rows.data)`;

const ACK_SQL = `
  SELECT CAST(j.key AS INTEGER) AS slot, r.seq AS seq,
    CASE WHEN r.updated_at = j.value ->> 'updatedAt'
          AND r.device_id = j.value ->> 'deviceId'
          AND r.deleted = j.value ->> 'deleted'
         THEN 'applied'
         ELSE 'conflict' END AS status
  FROM json_each(?1) j
  JOIN rows r ON r.tbl = j.value ->> 'tbl' AND r.id = j.value ->> 'id'`;

function parseData(raw: string, deleted: number): unknown {
  if (deleted || !raw) return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

function toOutRow(r: RawRow): OutRow {
  return {
    tbl: r.tbl,
    id: r.id,
    data: parseData(r.data, r.deleted),
    updatedAt: r.updated_at,
    deviceId: r.device_id,
    deleted: !!r.deleted,
    seq: r.seq,
  };
}

export async function syncOnce(
  db: DB,
  device: string,
  sinceCursor: number,
  limitRaw: number,
  input: InRow[],
): Promise<{ ok: true; acks: Ack[]; rows: OutRow[]; cursor: number; more: boolean }> {
  const since = Math.max(0, Math.trunc(Number(sinceCursor) || 0));
  const limit = Math.min(500, Math.max(1, Math.trunc(Number(limitRaw) || 300)));

  // 1. 推送本地改动
  const acks: Ack[] = input.map((_, index) => ({ index, status: 'rejected', reason: 'invalid' }));
  const appliedSeqs = new Set<number>();
  const conflictOldSeqs = new Set<number>();

  let group: { index: number; json: string }[] = [];
  let size = 2;

  const commit = async (batch: typeof group): Promise<void> => {
    if (!batch.length) return;
    const param = '[' + batch.map((r) => r.json).join(',') + ']';
    try {
      const [, , result] = await db.batch([
        db.prepare(UPSERT_SQL).bind(param),
        db.prepare("UPDATE counter SET value = (SELECT MAX(seq) FROM rows) WHERE name = 'seq' AND value < (SELECT MAX(seq) FROM rows)"),
        db.prepare(ACK_SQL).bind(param),
      ]);
      const { results } = result as { results: { slot: number; seq: number; status: 'applied' | 'conflict' }[] };
      if (results.length !== batch.length) throw new Error('同步回执不完整');
      for (const r of results) {
        const index = batch[r.slot].index;
        acks[index] = { index, status: r.status, seq: r.seq };
        if (r.status === 'applied') {
          appliedSeqs.add(r.seq);
        } else if (r.status === 'conflict' && r.seq <= since) {
          conflictOldSeqs.add(r.seq);
        }
      }
    } catch (err) {
      if (!/SQLITE_TOOBIG|too (?:large|big)|exceeds.*(?:bytes|size)/i.test(String(err))) throw err;
      if (batch.length === 1) {
        acks[batch[0].index].reason = 'oversized';
      } else {
        const mid = Math.floor(batch.length / 2);
        await commit(batch.slice(0, mid));
        await commit(batch.slice(mid));
      }
    }
  };

  for (const [index, row] of input.entries()) {
    if (
      !row ||
      !ALLOWED_TABLES.has(row.tbl) ||
      typeof row.id !== 'string' ||
      !row.id ||
      row.id.length > 512 ||
      !Number.isSafeInteger(row.updatedAt) ||
      row.updatedAt < 0
    ) {
      continue;
    }
    const deleted = row.deleted ? 1 : 0;
    // 删除后 data 清空，正文不留。
    const dataStr = deleted ? '' : JSON.stringify(row.data ?? null);
    const json = JSON.stringify({
      tbl: row.tbl,
      id: row.id,
      data: dataStr,
      updatedAt: row.updatedAt,
      deviceId: device,
      deleted,
    });
    const n = bytes(json);
    if (n + 2 > MAX_PARAM) {
      acks[index].reason = 'oversized';
      continue;
    }
    if (size + n + 1 > MAX_PARAM) {
      await commit(group);
      group = [];
      size = 2;
    }
    group.push({ index, json });
    size += n + 1;
  }
  await commit(group);

  // 2. 拉取别处的新改动（按有界字节数分页，跳过本次自己刚刚写入的行）
  const { results: lengths } = await db
    .prepare('SELECT seq, length(CAST(data AS BLOB)) AS n FROM rows WHERE seq > ?1 ORDER BY seq LIMIT ?2')
    .bind(since, limit + 1)
    .all<{ seq: number; n: number }>();

  let cursor = since;
  let pageBytes = 0;
  let pageCount = 0;
  for (const item of lengths) {
    if (pageCount >= limit || (pageCount > 0 && pageBytes + item.n > MAX_PAGE)) break;
    cursor = item.seq;
    pageBytes += item.n;
    pageCount++;
  }
  const more = pageCount < lengths.length;

  const outRows: OutRow[] = [];
  const seenKeys = new Set<string>();

  if (pageCount > 0) {
    const { results } = await db
      .prepare('SELECT tbl, id, data, updated_at, device_id, deleted, seq FROM rows WHERE seq > ?1 AND seq <= ?2 ORDER BY seq')
      .bind(since, cursor)
      .all<RawRow>();
    for (const r of results) {
      if (appliedSeqs.has(r.seq)) continue;
      const k = `${r.tbl}\0${r.id}`;
      if (seenKeys.add(k)) outRows.push(toOutRow(r));
    }
  }

  // 若本次推送与 seq <= since 的远端胜者冲突，一并带回胜者行，确保两端收敛。
  if (conflictOldSeqs.size > 0) {
    const seqParam = JSON.stringify([...conflictOldSeqs]);
    const { results } = await db
      .prepare('SELECT tbl, id, data, updated_at, device_id, deleted, seq FROM rows WHERE seq IN (SELECT value FROM json_each(?1)) ORDER BY seq')
      .bind(seqParam)
      .all<RawRow>();
    for (const r of results) {
      const k = `${r.tbl}\0${r.id}`;
      if (seenKeys.add(k)) outRows.push(toOutRow(r));
    }
  }

  // 只推进到本页实际扫描到的序号，避免跳过分页查询之后另一设备刚提交的改动。
  return { ok: true, acks, rows: outRows, cursor, more };
}
