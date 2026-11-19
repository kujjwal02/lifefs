# Libraries

Each direct dependency of a workspace crate or package, its version, its licence, and the
members that use it. `just check-arch` writes this page from `cargo metadata` and the
`package.json` files. Do not edit it by hand.

## Rust crates

| Crate | Version | Licence | Used by |
|---|---|---|---|
| `anyhow` | 1.0.104 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-import-mc`, `lifefs-live`, `lifefs-projector`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-store`, `lifefs-store-import-mc` |
| `async-trait` | 0.1.92 | MIT OR Apache-2.0 | `lifefs-live`, `lifefs-server` |
| `axum` | 0.8.9 | MIT | `lifefs-live`, `lifefs-server`, `lifefs-source-google-calendar` |
| `base64` | 0.22.1 | MIT OR Apache-2.0 | `lifefs-settings`, `lifefs-store` |
| `block2` | 0.6.2 | MIT | `lifefs-desktop-macos` |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | `lifefs-settings` |
| `clap` | 4.6.8 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-extraction`, `lifefs-live`, `lifefs-server`, `lifefs-settings` |
| `directories` | 6.0.0 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-desktop`, `lifefs-import-mc`, `lifefs-meetings`, `lifefs-native-host` |
| `dispatch2` | 0.3.1 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos` |
| `futures` | 0.3.34 | MIT OR Apache-2.0 | `lifefs-agents` |
| `getrandom` | 0.3.4 | MIT OR Apache-2.0 | `lifefs-desktop`, `lifefs-store` |
| `hkdf` | 0.13.0 | MIT OR Apache-2.0 | `lifefs-settings` |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | `lifefs-huddle-captions`, `lifefs-settings` |
| `jiff` | 0.2.46 | Unlicense OR MIT | `lifefs-agents`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-store`, `lifefs-telemetry` |
| `minijinja` | 3.1.0 | Apache-2.0 | `lifefs-projector` |
| `oauth2` | 5.0.0 | MIT OR Apache-2.0 | `lifefs-source-google-calendar` |
| `objc2` | 0.6.5 | MIT | `lifefs-desktop-macos`, `lifefs-huddle-captions` |
| `objc2-app-kit` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos`, `lifefs-huddle-captions` |
| `objc2-application-services` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-huddle-captions` |
| `objc2-core-foundation` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-huddle-captions` |
| `objc2-foundation` | 0.3.2 | MIT | `lifefs-desktop-macos`, `lifefs-huddle-captions` |
| `objc2-user-notifications` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | `lifefs-desktop-macos` |
| `open` | 5.4.5 | MIT | `lifefs-cli` |
| `reqwest` | 0.13.5 | MIT OR Apache-2.0 | `lifefs-desktop`, `lifefs-live` |
| `rusqlite` | 0.42.0 | MIT | `lifefs-import-mc`, `lifefs-outbox` |
| `rustix` | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | `lifefs-desktop`, `lifefs-live` |
| `schemars` | 1.2.3 | MIT | `lifefs-agents`, `lifefs-core`, `lifefs-extraction`, `lifefs-settings` |
| `serde` | 1.0.229 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-core`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-native-host`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-telemetry` |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-cli`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-telemetry` |
| `serde_path_to_error` | 0.1.20 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-import-mc`, `lifefs-server`, `lifefs-settings`, `lifefs-source-meet`, `lifefs-source-slack-huddle` |
| `serde-saphyr` | 2.2.0 | MIT OR Apache-2.0 | `lifefs-projector` |
| `sha2` | 0.11.1 | MIT OR Apache-2.0 | `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-meetings`, `lifefs-projector`, `lifefs-settings`, `lifefs-store`, `lifefs-telemetry` |
| `slug` | 0.1.6 | MIT/Apache-2.0 | `lifefs-projector` |
| `specta` | 2.0.0-rc.28 | MIT | `lifefs-desktop`, `lifefs-settings` |
| `specta-typescript` | 0.0.15 | MIT | `lifefs-desktop` |
| `sqlx` | 0.9.1 | MIT OR Apache-2.0 | `lifefs-live`, `lifefs-store`, `lifefs-store-import-mc` |
| `strum` | 0.28.0 | MIT | `lifefs-core`, `lifefs-import-mc` |
| `subtle` | 2.6.1 | BSD-3-Clause | `lifefs-source-google-calendar` |
| `tauri` | 2.12.7 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-build` | 2.7.6 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-autostart` | 2.7.0 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-dialog` | 2.8.4 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-http` | 2.9.0 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-notification` | 2.8.1 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-opener` | 2.7.3 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-positioner` | 2.4.0 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-single-instance` | 2.5.5 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-plugin-updater` | 2.14.1 | Apache-2.0 OR MIT | `lifefs-desktop` |
| `tauri-specta` | 2.0.0-rc.29 | MIT | `lifefs-desktop` |
| `tempfile` | 3.27.0 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-desktop`, `lifefs-projector`, `lifefs-settings` |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | `lifefs-agents`, `lifefs-cli`, `lifefs-core`, `lifefs-desktop`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-outbox`, `lifefs-projector`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-source-meet`, `lifefs-source-sdk`, `lifefs-source-slack-huddle`, `lifefs-store`, `lifefs-store-import-mc`, `lifefs-telemetry` |
| `time` | 0.3.55 | MIT OR Apache-2.0 | `lifefs-store`, `lifefs-store-import-mc` |
| `tokio` | 1.54.1 | MIT | `lifefs-agents`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-macos`, `lifefs-extraction`, `lifefs-import-mc`, `lifefs-live`, `lifefs-meetings`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar`, `lifefs-store`, `lifefs-store-import-mc` |
| `tokio-util` | 0.7.20 | MIT | `lifefs-agents`, `lifefs-live`, `lifefs-server` |
| `toml` | 1.2.1+spec-1.1.0 | MIT OR Apache-2.0 | `lifefs-huddle-captions`, `lifefs-import-mc`, `lifefs-live`, `lifefs-server`, `lifefs-settings` |
| `tracing` | 0.1.44 | MIT | `lifefs-agents`, `lifefs-cli`, `lifefs-desktop`, `lifefs-desktop-macos`, `lifefs-extraction`, `lifefs-huddle-captions`, `lifefs-meetings`, `lifefs-native-host`, `lifefs-server`, `lifefs-telemetry` |
| `tracing-subscriber` | 0.3.23 | MIT | `lifefs-huddle-captions`, `lifefs-telemetry` |
| `ts-rs` | 12.0.1 | MIT | `lifefs-native-host`, `lifefs-source-meet` |
| `url` | 2.5.8 | MIT OR Apache-2.0 | `lifefs-cli`, `lifefs-desktop`, `lifefs-import-mc`, `lifefs-live`, `lifefs-server`, `lifefs-settings`, `lifefs-source-google-calendar` |
| `utoipa` | 6.0.0 | MIT OR Apache-2.0 | `lifefs-server` |
| `utoipa-axum` | 0.3.0 | MIT OR Apache-2.0 | `lifefs-server` |
| `uuid` | 1.29.3 | Apache-2.0 OR MIT | `lifefs-core`, `lifefs-desktop-macos`, `lifefs-server`, `lifefs-store`, `lifefs-store-import-mc` |
| `zeroize` | 1.9.2 | Apache-2.0 OR MIT | `lifefs-settings` |

## TypeScript packages

| Package | Version | Licence | Used by |
|---|---|---|---|
| `@ast-grep/cli` | 0.51.3 | MIT | `lifefs` |
| `@biomejs/biome` | 2.6.8 | MIT OR Apache-2.0 | `lifefs` |
| `@bufbuild/protobuf` | 2.17.0 | (Apache-2.0 AND BSD-3-Clause) | `@lifefs/extension` |
| `@eslint/js` | 9.39.5 | MIT | `lifefs` |
| `@fontsource-variable/newsreader` | 5.3.0 | OFL-1.1 | `@lifefs/docs-site` |
| `@react-router/dev` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `@tabler/icons-react` | 3.52.0 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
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
| `elkjs` | 0.12.1 | EPL-2.0 OR GPL-3.0-or-later | `@lifefs/docs-site` |
| `eslint` | 9.39.5 | MIT | `lifefs` |
| `eslint-plugin-jsx-a11y` | 6.10.2 | MIT | `lifefs` |
| `eslint-plugin-react-hooks` | 7.1.1 | MIT | `lifefs` |
| `fumadocs-core` | 16.19.4 | MIT | `@lifefs/docs-site` |
| `fumadocs-mdx` | 15.6.3 | MIT | `@lifefs/docs-site` |
| `globals` | 16.5.0 | MIT | `lifefs` |
| `isbot` | 5.2.3 | Unlicense | `@lifefs/docs-site` |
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
| `react-router` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `tailwind-merge` | 3.7.0 | MIT | `@lifefs/ui` |
| `tailwindcss` | 4.3.5 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `@lifefs/ui` |
| `typescript` | 5.9.3 | Apache-2.0 | `@lifefs/docs-site`, `@lifefs/extension`, `lifefs` |
| `typescript-eslint` | 8.73.0 | MIT | `lifefs` |
| `vite` | 8.3.8 | MIT | `@lifefs/desktop`, `@lifefs/docs-site` |
| `wrangler` | 4.164.0 | MIT OR Apache-2.0 | `@lifefs/docs-site` |
| `zod` | 4.6.7 | MIT | `@lifefs/desktop`, `@lifefs/docs-site`, `@lifefs/extension`, `lifefs` |
