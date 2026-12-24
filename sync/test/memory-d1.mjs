// 内存 SQLite 模拟 D1：零网络、零外部状态，用于测试 sync Worker。
import { DatabaseSync } from 'node:sqlite';
import { readFileSync } from 'node:fs';

export function createMemoryD1() {
  const db = new DatabaseSync(':memory:');
  db.exec(readFileSync(new URL('../migrations/0001_init.sql', import.meta.url), 'utf8'));

  const prepare = (sql, params = []) => {
    const bind = Object.fromEntries(params.map((v, i) => ['?' + (i + 1), v]));
    const stmt = db.prepare(sql);
    return {
      bind: (...values) => prepare(sql, values),
      first: async () => stmt.get(bind) ?? null,
      all: async () => ({ results: stmt.all(bind) }),
      run: async () => ({ results: stmt.all(bind) }),
    };
  };

  return {
    db,
    prepare,
    async batch(stmts) {
      db.exec('BEGIN');
      try {
        const out = [];
        for (const stmt of stmts) out.push(await stmt.run());
        db.exec('COMMIT');
        return out;
      } catch (err) {
        db.exec('ROLLBACK');
        throw err;
      }
    },
  };
}
