# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```bash
cargo build          # build
cargo run            # build and run
cargo check          # type-check without building binaries
cargo test           # run tests
```

## Architecture

PLAN.md に設計の詳細あり。5レイヤー構成:

```
Config (TOML) → UI (winit) → Render (wgpu + glyphon) → Terminal State (vte) → PTY (zsh)
```

### Crate versions
- `wgpu = "23"` — glyphon 0.7 と合わせた Metal GPU バックエンド
- `glyphon = "0.7"` — wgpu 23 上のテキストレンダリング（cosmic-text ラッパー）
- `winit = "0.30"` — `ApplicationHandler` トレイト方式 (旧 `run` API ではない)
- `portable-pty = "0.8"` — zsh PTY 管理
- `vte = "0.13"` — ANSI/VT100 エスケープシーケンス解析

### src/main.rs
winit `ApplicationHandler` 実装。`resumed` でウィンドウ・wgpu・PTY を初期化。  
`about_to_wait` で `request_redraw` を呼び毎フレーム描画ループを維持。  
キーイベントは `ModifiersChanged` で修飾キー状態を別途追跡してから `KeyboardInput` で処理。

### src/renderer.rs
wgpu surface/device/queue の初期化と glyphon によるテキスト描画。  
`build_buffers` で各行の `glyphon::Buffer` を生成 → `make_text_areas` で `TextArea` スライスを組み立て → `text_renderer.prepare` に渡す順序で寿命を管理。  
glyphon 0.7 の必須型: `Cache`, `Viewport` (旧バージョンにはない)。

### src/terminal.rs
`vte::Perform` を `Performer` 構造体に実装してグリッド状態を更新。  
`TerminalState::process(&[u8])` で PTY バイト列を受け取り、`Parser::advance` でセル単位に処理。  
ANSIカラー (SGR m) はCatppuccin Mocha パレットベース。

### src/pty.rs
`portable_pty` で zsh を起動し、読み取り専用スレッドが出力を `mpsc::channel` 経由でメインスレッドへ送信。  
`TERM=xterm-256color` を設定して256色対応。

### src/config.rs
`~/.config/torminal/config.toml` から TOML 設定を読み込む。ファイル不在時はデフォルト値を使用。
