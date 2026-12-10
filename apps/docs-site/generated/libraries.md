# Libraries

Each direct dependency of a workspace crate or package, its version, its licence, and the
members that use it. `just check-arch` writes this page from `cargo metadata` and the
`package.json` files. Do not edit it by hand.

## Rust crates

| Crate | Version | Licence | Used by |
|---|---|---|---|
| `aec3` | 0.5.0 | MIT OR BSD-3-Clause | `lifefs-call-finalize` |
| `anyhow` | 1.0.104 | MIT OR Apache-2.0 | `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-cli`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-import-mc`, `lifefs-live`, `lifefs-projector`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-stt-local` |
| `async-trait` | 0.1.92 | MIT OR Apache-2.0 | `lifefs-live`, `lifefs-permissions`, `lifefs-server` |
| `axum` | 0.8.9 | MIT | `lifefs-google-oauth`, `lifefs-live`, `lifefs-server`, `lifefs-source-google-calendar` |
| `backon` | 1.6.0 | Apache-2.0 | `lifefs-media-archive` |
| `base64` | 0.22.1 | MIT OR Apache-2.0 | `lifefs-native-host`, `lifefs-server`, `lifefs-settings`, `lifefs-store` |
| `block2` | 0.6.2 | MIT | `lifefs-desktop-macos`, `lifefs-permissions` |
| `bytes` | 1.12.2 | MIT | `lifefs-media-archive` |
| `bzip2` | 0.6.1 | MIT OR Apache-2.0 | `lifefs-stt-local` |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | `lifefs-settings` |
| `cidre` | 0.29.0 | MIT | `lifefs-call-finalize`, `lifefs-capture-audio`, `lifefs-video-capture` |
| `clap` | 4.6.8 | MIT OR Apache-2.0 | `lifefs-ax`, `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-cli`, `lifefs-desktop-jobs`, `lifefs-extraction`, `lifefs-live`, `lifefs-server`, `lifefs-settings`, `lifefs-stt-local` |
| `claxon` | 0.4.3 | Apache-2.0 | `lifefs-media-archive` |
| `cpal` | 0.18.2 | Apache-2.0 | `lifefs-capture-audio` |
| `directories` | 6.0.0 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-desktop`, `lifefs-import-mc`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-projector` |
| `dispatch2` | 0.3.1 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos` |
| `flacenc` | 0.5.1 | Apache-2.0 | `lifefs-media-archive` |
| `fs2` | 0.4.3 | MIT/Apache-2.0 | `lifefs-stt-local` |
| `futures` | 0.3.34 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-server`, `lifefs-stt-local` |
| `getrandom` | 0.3.4 | MIT OR Apache-2.0 | `lifefs-desktop`, `lifefs-embedded-postgres`, `lifefs-server`, `lifefs-store`, `lifefs-telemetry` |
| `governor` | 0.10.4 | MIT | `lifefs-server` |
| `hkdf` | 0.13.0 | MIT OR Apache-2.0 | `lifefs-settings` |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | `lifefs-huddle-captions`, `lifefs-settings`, `lifefs-telemetry` |
| `hound` | 3.5.1 | Apache-2.0 | `lifefs-capture-helper`, `lifefs-diarize`, `lifefs-stt` |
| `http-range-header` | 1.1.0 | MIT | `lifefs-media-archive` |
| `jiff` | 0.2.46 | Unlicense OR MIT | `lifefs-agents`, `lifefs-backup`, `lifefs-call-finalize`, `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-detectors`, `lifefs-extraction`, `lifefs-google-accounts`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-speakers`, `lifefs-stem-writer`, `lifefs-store`, `lifefs-telemetry`, `lifefs-video-capture` |
| `libc` | 0.2.191 | MIT OR Apache-2.0 | `lifefs-permissions` |
| `md-5` | 0.11.0 | MIT OR Apache-2.0 | `lifefs-media-archive` |
| `minijinja` | 3.1.0 | Apache-2.0 | `lifefs-projector` |
| `oauth2` | 5.0.0 | MIT OR Apache-2.0 | `lifefs-google-oauth`, `lifefs-media-archive`, `lifefs-source-google-calendar` |
| `objc2` | 0.6.5 | MIT | `lifefs-ax`, `lifefs-desktop-macos`, `lifefs-huddle-captions`, `lifefs-permissions` |
| `objc2-app-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-accessibility`, `lifefs-desktop-macos` |
| `objc2-application-services` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-accessibility` |
| `objc2-av-foundation` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-permissions` |
| `objc2-core-foundation` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-accessibility`, `lifefs-desktop-macos`, `lifefs-permissions` |
| `objc2-core-graphics` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos`, `lifefs-permissions` |
| `objc2-event-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-permissions` |
| `objc2-foundation` | 0.3.2 | MIT | `lifefs-accessibility`, `lifefs-desktop-macos`, `lifefs-permissions` |
| `objc2-io-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos` |
| `objc2-service-management` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-permissions` |
| `objc2-user-notifications` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos`, `lifefs-permissions` |
| `ogg` | 0.9.2 | BSD-3-Clause | `lifefs-stt` |
| `open` | 5.4.5 | MIT | `lifefs-cli` |
| `opus-rs` | 0.1.42 | BSD-3-Clause | `lifefs-stt` |
| `percent-encoding` | 2.3.2 | MIT OR Apache-2.0 | `lifefs-backup`, `lifefs-desktop`, `lifefs-server` |
| `pgvector` | 0.4.2 | MIT OR Apache-2.0 | `lifefs-speakers` |
| `plist` | 1.10.4 | MIT | `lifefs-accessibility` |
| `postgresql_commands` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | `lifefs-embedded-postgres` |
| `postgresql_embedded` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | `lifefs-embedded-postgres` |
| `reqwest` | 0.13.5 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-live`, `lifefs-media-archive`, `lifefs-server`, `lifefs-stt`, `lifefs-stt-local` |
| `rmcp` | 3.11.0 | Apache-2.0 | `lifefs-server` |
| `rtrb` | 0.4.1 | MIT OR Apache-2.0 | `lifefs-capture-audio` |
| `rubato` | 5.1.0 | MIT OR Apache-2.0 | `lifefs-stem-writer` |
| `rusqlite` | 0.42.0 | MIT | `lifefs-capture-supervisor`, `lifefs-desktop-jobs`, `lifefs-import-mc`, `lifefs-outbox` |
| `rustix` | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | `lifefs-cli`, `lifefs-desktop`, `lifefs-device-token`, `lifefs-live` |
| `schemars` | 0.8.22 | MIT | `lifefs-desktop` |
| `schemars` | 1.2.3 | MIT | `lifefs-agents`, `lifefs-core`, `lifefs-extraction`, `lifefs-meetings`, `lifefs-server`, `lifefs-settings`, `lifefs-speakers` |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | `lifefs-accessibility`, `lifefs-agents`, `lifefs-call-finalize`, `lifefs-capture-audio`, `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-capture-protocol`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-detectors`, `lifefs-extraction`, `lifefs-google-oauth`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-permissions`, `lifefs-projector`, `lifefs-server`, `lifefs-server-config`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-speakers`, `lifefs-stem-timing`, `lifefs-stem-writer`, `lifefs-stt`, `lifefs-stt-local`, `lifefs-telemetry`, `lifefs-video-capture` |
| `serde_json` | 1.0.157 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-ax`, `lifefs-call-finalize`, `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-capture-protocol`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-detectors`, `lifefs-extraction`, `lifefs-google-oauth`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-permissions`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-speakers`, `lifefs-stem-writer`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-stt`, `lifefs-stt-local`, `lifefs-telemetry`, `lifefs-video-capture` |
| `serde_path_to_error` | 0.1.20 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-desktop`, `lifefs-import-mc`, `lifefs-server`, `lifefs-server-config`, `lifefs-settings`, `lifefs-source-meet`, `lifefs-source-slack-huddle` |
| `serde-saphyr` | 2.2.0 | MIT OR Apache-2.0 | `lifefs-import-mc`, `lifefs-projector` |
| `sha2` | 0.11.1 | MIT OR Apache-2.0 | `lifefs-backup`, `lifefs-call-finalize`, `lifefs-core`, `lifefs-desktop`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-store`, `lifefs-stt`, `lifefs-stt-local`, `lifefs-telemetry` |
| `sherpa-onnx` | 2.0.2 | Apache-2.0 | `lifefs-diarize`, `lifefs-stt-local` |
| `slug` | 0.1.6 | MIT/Apache-2.0 | `lifefs-projector` |
| `specta` | 2.0.0-rc.28 | MIT | `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-permissions`, `lifefs-settings` |
| `specta-typescript` | 0.0.15 | MIT | `lifefs-desktop` |
| `sqlx` | 0.9.1 | MIT OR Apache-2.0 | `lifefs-backup`, `lifefs-live`, `lifefs-speakers`, `lifefs-store`, `lifefs-store-import-mc` |
| `strum` | 0.28.0 | MIT | `lifefs-capture-protocol`, `lifefs-core`, `lifefs-detectors`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-native-host`, `lifefs-server`, `lifefs-settings`, `lifefs-source-meet`, `lifefs-stem-timing`, `lifefs-video-capture` |
| `subtle` | 2.6.1 | BSD-3-Clause | `lifefs-google-oauth` |
| `sysinfo` | 0.40.4 | MIT | `lifefs-desktop`, `lifefs-desktop-macos`, `lifefs-embedded-postgres` |
| `tar` | 0.4.46 | MIT OR Apache-2.0 | `lifefs-stt-local` |
| `tauri` | 2.12.7 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-build` | 2.7.6 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-autostart` | 2.7.0 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-dialog` | 2.8.4 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-http` | 2.9.0 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-notification` | 2.8.1 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-opener` | 2.7.3 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-single-instance` | 2.5.5 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-updater` | 2.14.1 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-specta` | 2.0.0-rc.29 | MIT | `lifefs-desktop` |
| `tempfile` | 3.27.0 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-backup`, `lifefs-desktop`, `lifefs-embedded-postgres`, `lifefs-permissions`, `lifefs-projector`, `lifefs-settings`, `lifefs-stem-writer`, `lifefs-stt`, `lifefs-stt-local`, `lifefs-telemetry`, `lifefs-video-capture` |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-backup`, `lifefs-call-finalize`, `lifefs-capture-audio`, `lifefs-capture-helper`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-detectors`, `lifefs-diarize`, `lifefs-embedded-postgres`, `lifefs-extraction`, `lifefs-google-accounts`, `lifefs-google-oauth`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-permissions`, `lifefs-projector`, `lifefs-server`, `lifefs-server-config`, `lifefs-settings`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-speakers`, `lifefs-stem-writer`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-stt`, `lifefs-stt-local`, `lifefs-telemetry`, `lifefs-video-capture` |
| `time` | 0.3.55 | MIT OR Apache-2.0 | `lifefs-store`, `lifefs-store-import-mc` |
| `tokio` | 1.54.1 | MIT | `lifefs-agents`, `lifefs-backup`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-desktop-macos`, `lifefs-embedded-postgres`, `lifefs-extraction`, `lifefs-google-accounts`, `lifefs-google-oauth`, `lifefs-import-mc`, `lifefs-live`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-permissions`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-speakers`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-stt-local` |
| `tokio-util` | 0.7.20 | MIT | `lifefs-agents`, `lifefs-live`, `lifefs-server`, `lifefs-stt-local` |
| `toml` | 1.2.1+spec-1.1.0 | MIT OR Apache-2.0 | `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-server-config`, `lifefs-settings` |
| `tracing` | 0.1.44 | MIT | `lifefs-agents`, `lifefs-backup`, `lifefs-call-finalize`, `lifefs-capture-audio`, `lifefs-capture-check`, `lifefs-capture-helper`, `lifefs-capture-protocol`, `lifefs-capture-supervisor`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-desktop-macos`, `lifefs-detectors`, `lifefs-embedded-postgres`, `lifefs-extraction`, `lifefs-google-accounts`, `lifefs-huddle-captions`, `lifefs-media-archive`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-server`, `lifefs-stem-writer`, `lifefs-telemetry`, `lifefs-video-capture` |
| `tracing-subscriber` | 0.3.23 | MIT | `lifefs-huddle-captions`, `lifefs-telemetry` |
| `ts-rs` | 12.0.1 | MIT | `lifefs-native-host`, `lifefs-source-meet` |
| `typify` | 0.10.1 | Apache-2.0 | `lifefs-desktop` |
| `unicode-segmentation` | 1.13.3 | MIT OR Apache-2.0 | `lifefs-desktop` |
| `url` | 2.5.9 | MIT OR Apache-2.0 | `lifefs-backup`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-jobs`, `lifefs-google-accounts`, `lifefs-google-oauth`, `lifefs-import-mc`, `lifefs-live`, `lifefs-server`, `lifefs-server-config`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-stt` |
| `utoipa` | 6.0.0 | MIT OR Apache-2.0 | `lifefs-server`, `lifefs-settings` |
| `utoipa-axum` | 0.3.0 | MIT OR Apache-2.0 | `lifefs-server` |
| `uuid` | 1.29.3 | Apache-2.0 OR MIT | `lifefs-backup`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop-macos`, `lifefs-google-accounts`, `lifefs-server`, `lifefs-speakers`, `lifefs-store`, `lifefs-store-import-mc` |
| `whatlang` | 0.18.0 | MIT | `lifefs-meetings` |
| `zeroize` | 1.9.2 | Apache-2.0 OR MIT | `lifefs-server`, `lifefs-settings` |

## TypeScript packages

| Package | Version | Licence | Used by |
|---|---|---|---|
| `@ast-grep/cli` | 0.51.3 | MIT | `lifefs` |
| `@biomejs/biome` | 2.6.8 | MIT OR Apache-2.0 | `lifefs` |
| `@bufbuild/protobuf` | 2.17.0 | (Apache-2.0 AND BSD-3-Clause) | `@lifefs/extension` |
| `@eslint/js` | 9.39.5 | MIT | `lifefs` |
| `@fontsource-variable/newsreader` | 5.3.0 | OFL-1.1 | `@lifefs/docs-site` |
| `@react-router/dev` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `@tabler/icons-react` | 3.52.0 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/ui` |
| `@tailwindcss/node` | 4.3.5 | MIT | `@lifefs/extension` |
| `@tailwindcss/oxide` | 4.3.5 | MIT | `@lifefs/extension` |
| `@tailwindcss/vite` | 4.3.5 | MIT | `@lifefs/desktop`, `@lifefs/docs-site` |
| `@tanstack/react-query` | 5.108.0 | MIT | `@lifefs/desktop` |
| `@tauri-apps/api` | 2.12.5 | Apache-2.0 OR MIT | `@lifefs/desktop` |
| `@tauri-apps/plugin-http` | 2.9.0 | MIT OR Apache-2.0 | `@lifefs/desktop` |
| `@types/bun` | 1.4.4 | MIT | `@lifefs/extension`, `lifefs` |
| `@types/chrome` | 0.3.7 | MIT | `@lifefs/extension` |
| `@types/mdast` | 4.0.4 | MIT | `@lifefs/docs-site` |
| `@types/mdx` | 2.0.14 | MIT | `@lifefs/docs-site` |
| `@types/react` | 19.3.0 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
| `@types/react-dom` | 19.3.0 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
| `@vitejs/plugin-react` | 6.3.0 | MIT | `@lifefs/desktop` |
| `class-variance-authority` | 0.7.1 | Apache-2.0 | `@lifefs/ui` |
| `clsx` | 2.1.1 | MIT | `@lifefs/ui` |
| `compute-scroll-into-view` | 4.0.0 | MIT | `@lifefs/desktop` |
| `elkjs` | 0.12.1 | EPL-2.0 OR GPL-3.0-or-later | `@lifefs/docs-site` |
| `eslint` | 9.39.5 | MIT | `lifefs` |
| `eslint-plugin-jsx-a11y` | 6.10.2 | MIT | `lifefs` |
| `eslint-plugin-react-hooks` | 7.1.1 | MIT | `lifefs` |
| `eventsource-parser` | 4.1.3 | MIT | `@lifefs/desktop` |
| `fumadocs-core` | 16.19.4 | MIT | `@lifefs/docs-site` |
| `fumadocs-mdx` | 15.6.3 | MIT | `@lifefs/docs-site` |
| `globals` | 16.5.0 | MIT | `lifefs` |
| `isbot` | 5.2.3 | Unlicense | `@lifefs/docs-site` |
| `knip` | 6.46.1 | ISC | `lifefs` |
| `likec4` | 1.61.0 | MIT | `@lifefs/docs-site` |
| `mdast-util-mdx` | 3.0.0 | MIT | `@lifefs/docs-site` |
| `mdast-util-to-string` | 4.0.0 | MIT | `@lifefs/docs-site` |
| `motion` | 12.43.0 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/ui` |
| `next-validate-link` | 1.6.7 | MIT | `@lifefs/docs-site` |
| `openapi-fetch` | 0.17.0 | MIT | `@lifefs/api-client` |
| `openapi-typescript` | 7.13.0 | MIT | `@lifefs/api-client` |
| `radix-ui` | 1.8.1 | MIT | `@lifefs/ui` |
| `react` | 19.3.1 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
| `react-dom` | 19.3.1 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
| `react-error-boundary` | 6.1.6 | MIT | `@lifefs/desktop` |
| `react-markdown` | 10.1.0 | MIT | `@lifefs/desktop` |
| `react-router` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `tailwind-merge` | 3.7.0 | MIT | `@lifefs/ui` |
| `tailwindcss` | 4.3.5 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension` |
| `typescript` | 5.9.3 | Apache-2.0 | `@lifefs/docs-site`, `@lifefs/extension`, `lifefs` |
| `typescript-eslint` | 8.73.0 | MIT | `lifefs` |
| `vite` | 8.3.8 | MIT | `@lifefs/desktop`, `@lifefs/docs-site` |
| `wrangler` | 4.164.0 | MIT OR Apache-2.0 | `@lifefs/docs-site` |
| `zod` | 4.6.7 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `lifefs` |
