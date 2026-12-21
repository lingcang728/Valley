import { D1SyncStorage, type D1DatabaseLike } from './d1Storage'
import { handleSyncRequest } from './syncCore'

export interface Env {
  DB: D1DatabaseLike
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const storage = new D1SyncStorage(env.DB)
    return handleSyncRequest(request, storage)
  },
}
