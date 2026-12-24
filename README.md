# Sunbird plugins

Larger [Sunbird](https://github.com/sunbird-tools/sunbird) plugins, built here and shipped through the official catalog.

| Plugin | Description |
|---|---|
| [`fakenitro`](fakenitro) | Unlocks Nitro stream quality, themes and app icons, sends custom emojis and stickers as links, and renders fake emojis, stickers, and GIFs as real ones |
| [`feather`](feather) | Adds /compress, which shrinks a picture, video or file to fit your upload limit and sends it (Windows and Linux x64, Android) |
| [`gif-provider-switcher`](gif-provider-switcher) | Searches GIFs on Tenor, Giphy, or Klipy |
| [`keyword-notify`](keyword-notify) | Notifies you when someone says one of your keywords or regexes in the servers you pick |
| [`mention-avatars`](mention-avatars) | Shows avatars in user mentions and role icons in role mentions on Windows x64 and Apple silicon Macs |
| [`message-logger`](message-logger) | Keeps deleted messages and edit history |
| [`permissions-viewer`](permissions-viewer) | Shows someone's roles and permissions on a server and in a channel |
| [`platform-indicators`](platform-indicators) | Shows which devices people are online from: desktop, mobile, web or console |
| [`relationship-notifier`](relationship-notifier) | Notifies you when you lose a friend, a friend request, a server or a group |
| [`reviewdb`](reviewdb) | Adds a ReviewDB tab to user profiles |
| [`role-color-everywhere`](role-color-everywhere) | Colors messages on desktop and mobile. Windows and Linux x64 also support mentions, member list role headers, voice users, reactors and poll voters. |
| [`server-details`](server-details) | Right-click a server for Server Info, friends, blocked and ignored users. Extra details on hover are optional. |
| [`show-all-message-buttons`](show-all-message-buttons) | Always shows every message button, as if Shift were held |

## Building

Needs the toolchain in `rust-toolchain.toml`, binaryen's `wasm-opt`, and `plugin-pack` from the sunbird commit pinned in `Cargo.toml`:

```sh
cargo install --locked --git https://github.com/sunbird-tools/sunbird --rev <rev> plugin-pack
plugin-pack */ --out dist
```

`plugin-pack` builds every plugin into `dist/<name>.wasm`, the component Sunbird loads. Install one in Sunbird through Plugins, Install from file.

## Publishing

Each plugin has its own numeric x.y.z version in its SDK manifest. Bump it with every
plugin change. CI compares it with the registry and packs changed plugins
independently. Shared build inputs rebuild all plugins, but only higher versions publish.
A pull request never publishes. A successful main build appends immutable files on the
registry branch and replaces the index in the same commit. Concurrent publishers
retry against the latest snapshot. To undo a broken release, publish a fixed
build with a higher version.

GitHub Pages serves the [index](https://plugins.sunbird.tools/index.json).
Resolve each `<name>/<version>/plugin.wasm` and `manifest.json` relative to the index.
The index is plain JSON over HTTPS. The site and runtime verify each file against
the SHA-256 in the index. Publishing access to the registry is trusted to supply
both the files and their hashes.

Each successful registry push dispatches the Pages workflow. It checks out the latest
snapshot, verifies every file and deploys it independently of Sunbird releases.
Use `gh workflow run pages.yml` to redeploy without rebuilding plugins.
Run `node --test registry/test.mjs` for the publisher checks and
`node registry/pages.mjs <registry-checkout> <empty-output-directory>` to check a snapshot.

The registry-wide minimum Sunbird build follows the SDK revision pinned in
`Cargo.toml`. CI records its UTC commit time as `min-sunbird` in the index. A plugin
can require a later build. Changing the pin affects every listed plugin without
changing published files. New plugins using the current API can share the existing pin.
To bump it, update `rev` and run `cargo update -p sunbird-sdk`.
