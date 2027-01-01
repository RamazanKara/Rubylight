# Windows
- **Steam games launch in Background Streaming with Steam's sharded AppInfo v42 cache.** Rubylight now reads sharded `appcache/appinfo/appinfo_*.vdf` files using Valve's shard hash, verifies each record's SHA-1 digest, keeps legacy `appinfo.vdf` fallback, and distinguishes missing caches, missing shards, corrupt files, and unsupported formats from unlisted apps.
