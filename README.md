# feather (build)

The installable build of [feather](https://github.com/coopas/plugins/tree/feather/feather), built from 3cb4bb5, the commit in [sunbird-tools/plugins#40](https://github.com/sunbird-tools/plugins/pull/40). Windows x64 and Linux x64.

Install in Sunbird: Settings → Sunbird → Plugins → Install from URL:

```
https://raw.githubusercontent.com/coopas/plugins/feather-dist/feather.wasm
```

`feather.wasm` downloads its native library from the [feather-v0.3.0 release](https://github.com/coopas/plugins/releases/tag/feather-v0.3.0) and refuses it unless its SHA-256 matches:

- Windows: `2235e51535ac94c4773c7a32e6d87939a36631fa3c2ce72f399b6299c9dfcf62`
- Linux: `4823b13ab49950f89c368c461f02dbb6a2e76a1eb0ebca6308168327100ac45a`
