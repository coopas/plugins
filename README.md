# feather (build)

The installable build of [feather](https://github.com/coopas/plugins/tree/feather/feather), built from 9ad0780, the commit in [sunbird-tools/plugins#40](https://github.com/sunbird-tools/plugins/pull/40). Windows x64, Linux x64 and 64-bit Android.

Install in Sunbird: Settings → Sunbird → Plugins → Install from URL:

```
https://raw.githubusercontent.com/coopas/plugins/feather-dist/feather.wasm
```

`feather.wasm` downloads its native library from the [feather-v0.4.0 release](https://github.com/coopas/plugins/releases/tag/feather-v0.4.0) and refuses it unless its SHA-256 matches:

- Windows: `df2f6952314f284b209f3f11cf6a21186b1c3d438cf9aec289c851f680870dfa`
- Linux: `8873631a447f6af0f2f3c1f2d8719315c144c2d57f1dd67269391e430aaeb430`
- Android: `a9b838cb9797416530afa2e58162a63fb90b7825fb9c8d847bd31c3d97687a5a`
