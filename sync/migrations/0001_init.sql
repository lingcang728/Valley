-- 山谷 Valley 云同步单表结构（history / word / context / suggestion）。
-- 删除后 data 清空，正文不留；seq 服务端单调递增，客户端拿它当游标。
CREATE TABLE IF NOT EXISTS rows (
  tbl TEXT NOT NULL,
  id TEXT NOT NULL,
  data TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  device_id TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0,
  seq INTEGER NOT NULL,
  PRIMARY KEY (tbl, id)
);

CREATE INDEX IF NOT EXISTS rows_seq ON rows(seq);

CREATE TABLE IF NOT EXISTS counter (
  name TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);

INSERT OR IGNORE INTO counter(name, value) VALUES ('seq', 0);
