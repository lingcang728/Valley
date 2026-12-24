/**
 * 山谷 Valley 个人云同步服务（Cloudflare Worker + D1）。
 * - GET /health：探活，不需要令牌
 * - POST /sync：单次完成推送与拉取，Authorization: Bearer <SYNC_TOKEN>
 * - 关掉 workers_dev 与 Workers 日志，绝不打印正文或令牌。
 */

import { syncOnce, type DB, type InRow } from './row-sync.ts';

interface Env {
  DB: DB;
  SYNC_TOKEN: string;
}

const HEADERS = { 'Content-Type': 'application/json; charset=utf-8' };
const json = (data: unknown, status = 200) => new Response(JSON.stringify(data), { status, headers: HEADERS });
const error = (status: number, message: string) => json({ error: message }, status);

/** 常数时间比较，避免按响应时间猜令牌。 */
function sameToken(a: string, b: string): boolean {
  const ea = new TextEncoder().encode(a);
  const eb = new TextEncoder().encode(b);
  let diff = ea.length ^ eb.length;
  for (let i = 0; i < Math.max(ea.length, eb.length); i++) {
    diff |= (ea[i] ?? 0) ^ (eb[i] ?? 0);
  }
  return diff === 0;
}

function authorized(req: Request, env: Env): boolean {
  const h = req.headers.get('Authorization') ?? '';
  const token = h.startsWith('Bearer ') ? h.slice(7).trim() : '';
  if (!token || !env.SYNC_TOKEN) return false;
  return sameToken(token, env.SYNC_TOKEN);
}

async function readJsonBody<T>(req: Request): Promise<T | null> {
  try {
    const enc = (req.headers.get('Content-Encoding') ?? '').toLowerCase();
    if (enc === 'gzip' && req.body && typeof DecompressionStream !== 'undefined') {
      const text = await new Response(req.body.pipeThrough(new DecompressionStream('gzip'))).text();
      return JSON.parse(text) as T;
    }
    return (await req.json()) as T;
  } catch {
    return null;
  }
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === '/health' && req.method === 'GET') {
      return json({ ok: true, service: 'valley-sync', version: '1.1' });
    }
    if (url.pathname !== '/sync') {
      return error(404, '没有这个接口');
    }
    if (req.method !== 'POST') {
      return error(405, '方法不对');
    }
    if (!authorized(req, env)) {
      return error(401, '令牌不对');
    }
    const body = await readJsonBody<{ deviceId?: string; cursor?: number; limit?: number; rows?: InRow[] }>(req);
    if (!body || typeof body !== 'object') {
      return error(400, '请求体格式不对');
    }
    const device = String(body.deviceId ?? '').trim().slice(0, 64);
    if (!device) {
      return error(400, 'deviceId 缺失');
    }
    const rows = Array.isArray(body.rows) ? body.rows : [];
    try {
      const result = await syncOnce(env.DB, device, body.cursor ?? 0, body.limit ?? 300, rows);
      return json(result);
    } catch (err) {
      // 只返回固定分类，D1 异常原文可能带查询参数。
      const reason = String(err) + (err instanceof Error ? String(err.cause ?? '') : '');
      if (/daily row (read|write) limit|daily (read|write) quota/i.test(reason)) {
        const seconds = 86400 - Math.floor(Date.now() / 1000) % 86400;
        return new Response(JSON.stringify({ error: '今日同步额度已用完', code: 'daily_limit' }), {
          status: 429, headers: { ...HEADERS, 'Retry-After': String(seconds) },
        });
      }
      if (/overloaded|temporarily unavailable|timed out|D1_RESET/i.test(reason)) {
        return error(503, '同步数据库繁忙');
      }
      if (/同步回执不完整/.test(reason)) return error(500, '同步回执不完整');
      if (/D1_ERROR|SQLITE_/i.test(reason)) return error(500, '同步数据库操作失败');
      return error(500, '同步服务内部错误');
    }
  },
};
