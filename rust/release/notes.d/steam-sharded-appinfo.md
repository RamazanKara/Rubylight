# Windows
- **Steam games start in Background Streaming with Steam's sharded app cache.** Steam replaced its single `appinfo.vdf` with sharded files under `appcache/appinfo/`. Rubylight now reads both formats so Steam games resolve, launch, and show their names again, with clearer errors if a cache or shard is missing or damaged. Thanks to **AymanYac** (@AymanYac, #598).
