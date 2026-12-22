# feather (build)

The installable build of [feather](https://github.com/coopas/plugins/tree/feather/feather), built from 8970502, the commit in [sunbird-tools/plugins#40](https://github.com/sunbird-tools/plugins/pull/40). Windows x64 and Linux x64.

Install in Sunbird: Settings → Sunbird → Plugins → Install from URL:

```
https://raw.githubusercontent.com/coopas/plugins/feather-dist/feather.wasm
```

`feather.wasm` downloads its native library from the [feather-v0.2.0 release](https://github.com/coopas/plugins/releases/tag/feather-v0.2.0) and refuses it unless its SHA-256 matches:

- Windows: `b7095101747e5cb72253a77e1306e7f6c247ad6533be2e5672f3b74f31928a36`
- Linux: `fb29bbbac7acbdd1222759d389994d8e2d9d4c54977fa461824e737c45f50e51`
