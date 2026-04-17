# カスタムターミナルエミュレータ 自作プラン

## Context

WezTerm・iTerm2など既存ターミナルに満足できないため、要件を完全に満たすターミナルを自作する。
要件: CommitMono Nerd Font + 日本語表示、ms単位の高速動作、macOS専用、Homebrew配布、
TOMLによるタブデザイン変更、zsh動作。

**結論: 実現可能。** WezTerm・Alacrittyが同じ技術スタックで実績を持つ。

---

## 用語解説

### PTY（Pseudo-Terminal / 疑似端末）

ターミナルアプリとzshが通信するための「仮想的なシリアルポート」。

昔のコンピュータは物理的なキーボード・ディスプレイが直接シェルに繋がっていたが、
現代のターミナルエミュレータは画面上のウィンドウに過ぎない。そこでOSが「端末のふりをする仮想デバイス」＝PTYを提供する。

```
[ターミナルアプリ] ←→ [PTY マスター側] ←→ [PTY スレーブ側] ←→ [zsh プロセス]
  キー入力を書き込む                               zshが端末として認識
  zshの出力を読み取る
```

- ユーザーがキーを押す → マスター側に書き込み → zshが読み取る
- zshが `ls` を実行 → スレーブ側に出力 → マスター側から読み取り → 画面描画

`portable-pty` クレートがこのPTYペアの生成とプロセス管理を担う。

---

### VTE Parser（Virtual Terminal Emulator Parser）

zshの出力バイト列に混在する「制御命令」を解析するパーサー。

ターミナルに流れる文字列は単純なテキストではなく、色・太字・カーソル移動などの
命令が**エスケープシーケンス**という特殊なバイト列として埋め込まれている。

```
# zshが出力するバイト列の例
\x1b[32m  hello  \x1b[0m
  ↑             ↑
「緑色にせよ」  「色をリセット」
```

VTE Parserはこのバイト列を解析し、「文字 'h' を座標(5,3)に緑色で表示」という
状態に変換する。この状態（文字グリッド）をもとに画面を描画する。

`vte` + `alacritty_terminal` クレートが ANSI/VT100/VT220 などの規格に準拠した解析を行う。

---

### グリフ（Glyph）

フォントファイルに格納された、**1文字の形状データ**のこと。

文字コード（例: U+0041 = 'A'）に対して、どの輪郭線・ベジェ曲線で描くかを定義したもの。
CommitMonoフォントなら 'A' に対して専用デザインのグリフが入っている。

#### GlyphAtlas（グリフアトラス）とは

ターミナルは毎フレーム数千文字を描画するため、毎回グリフを計算し直すと重い。
そこで一度レンダリングしたグリフをGPUテクスチャ（画像）として保存しておく仕組みが **GlyphAtlas**。

```
初回描画:  'A' → ベジェ曲線を計算 → テクスチャ画像に保存 (Atlas)
2回目以降: 'A' → Atlasから画像を取り出す → GPUが貼り付けるだけ (高速)
```

これによりms単位のレイテンシを実現できる。

---

## 技術スタック

| レイヤー | クレート | バージョン | 役割 |
|---|---|---|---|
| PTY | `portable-pty` | 0.8+ | zshプロセス生成・PTYペア管理 |
| VTE Parser | `vte` | 0.13+ | ANSI/VT100エスケープシーケンス解析 |
| Terminal State | `alacritty_terminal` | 0.24+ | グリッド状態管理（ライブラリとして流用） |
| Window | `winit` | 0.30+ | macOS NSWindow生成 |
| GPU Rendering | `wgpu` | 0.20+ | Metal バックエンドでGPU描画 |
| Text Shaping | `cosmic-text` | 0.12+ | HarfBuzz経由CJK対応テキスト整形 |
| Tab UI | `egui` + `egui-wgpu` | 0.28+ | 即時モードGUI、wgpu上でタブ描画 |
| Config | `toml` + `serde` | latest | TOML設定ファイル |
| Distribution | Homebrew tap + `cargo-dist` | latest | バイナリ配布自動化 |

---

## アーキテクチャ設計

```
┌─────────────────────────────────────────────┐
│  Config Layer (TOML)                        │
│  ~/.config/myterm/config.toml               │
└────────────────┬────────────────────────────┘
                 │
┌────────────────▼────────────────────────────┐
│  UI Layer (winit + egui)                    │
│  ├─ TabBar: 色・形・フォント設定可           │
│  └─ TerminalView: 各タブのビュー            │
└────────────────┬────────────────────────────┘
                 │
┌────────────────▼────────────────────────────┐
│  Render Layer (wgpu + Metal)                │
│  ├─ GlyphAtlas: テクスチャアトラスにキャッシュ│
│  └─ cosmic-text: CommitMono + 日本語合成    │
└────────────────┬────────────────────────────┘
                 │
┌────────────────▼────────────────────────────┐
│  Terminal State (alacritty_terminal)        │
│  ├─ Grid: 文字グリッド・カーソル位置        │
│  └─ VTE Parser: エスケープシーケンス処理    │
└────────────────┬────────────────────────────┘
                 │
┌────────────────▼────────────────────────────┐
│  PTY Layer (portable-pty)                   │
│  └─ zsh プロセス起動・stdin/stdout/stderr   │
└─────────────────────────────────────────────┘
```

---

## 日本語表示の実現方法

### 問題
CommitMono Nerd FontはCJK文字（ひらがな・漢字など）を含まない。

### 解決策: フォントフォールバックチェーン
`cosmic-text` はHarfBuzzを使いフォールバックを自動処理する。

```toml
# config.toml
[font]
primary = "CommitMono Nerd Font"
fallback = ["Hiragino Kaku Gothic ProN", "Hiragino Sans"]  # macOS標準日本語フォント
size = 14.0
```

`cosmic-text` が文字ごとにフォントを選択し、CJK文字はHiragino、
ASCIIはCommitMonoで描画する。East Asian Width (全角/半角) も自動判定。

---

## パフォーマンス戦略

| 目標 | 手法 |
|---|---|
| 入力レイテンシ < 5ms | PTY読み取りを専用スレッドで非同期処理 |
| 描画 60fps (16.6ms) | wgpu+MetalでGPUアクセラレーション |
| グリフ描画 | GlyphAtlasにキャッシュ、再描画を最小化 |
| ダーティ領域 | 変更セルのみ再描画（差分レンダリング） |

スレッドモデル:
- メインスレッド: イベントループ・描画
- PTYスレッド: zsh出力読み取り → チャネルでメインスレッドへ送信
- 入力スレッド: キーイベント → PTYへ書き込み

---

## タブ設定 (TOML)

```toml
[tabs]
position = "top"          # top / bottom
height = 32
active_bg = "#1e1e2e"
inactive_bg = "#181825"
active_fg = "#cdd6f4"
inactive_fg = "#6c7086"
border_radius = 6         # px
separator = "powerline"   # none / line / powerline
font_size = 12.0
close_button = true
```

---

## プロジェクト構成

```
myterm/
├── Cargo.toml
├── src/
│   ├── main.rs           # エントリポイント・イベントループ
│   ├── config.rs         # TOML設定パース (serde)
│   ├── pty.rs            # PTYセッション管理 (portable-pty)
│   ├── terminal.rs       # Terminal状態 (alacritty_terminal wrapper)
│   ├── renderer/
│   │   ├── mod.rs        # wgpu初期化・フレームレンダリング
│   │   ├── glyph_atlas.rs # グリフキャッシュ
│   │   └── text.rs       # cosmic-text テキスト整形
│   └── ui/
│       ├── mod.rs        # egui統合
│       └── tab_bar.rs    # タブバーUI
├── assets/
│   └── shaders/          # WGSLシェーダー
└── dist/
    └── homebrew/
        └── myterm.rb     # Homebrew formula
```

---

## Homebrew配布

`cargo-dist` を使いGitHub Actionsで自動ビルド・リリース。

```yaml
# .github/workflows/release.yml
- uses: taiki-e/upload-rust-binary-action@v1
  with:
    bin: myterm
    target: aarch64-apple-darwin  # Apple Silicon
```

Homebrew formula:
```ruby
class Myterm < Formula
  desc "Custom terminal emulator"
  url "https://github.com/user/myterm/releases/download/v0.1.0/myterm-aarch64-apple-darwin.tar.gz"
  sha256 "..."
  def install
    bin.install "myterm"
  end
end
```

---

## 実装ステップ（推奨順序）

1. **PTY + zsh起動** - `portable-pty`でzsh起動、入出力確認（CLI版）
2. **VTE Parser** - `vte` + `alacritty_terminal`でグリッド状態構築
3. **ウィンドウ表示** - `winit`でmacOSウィンドウ表示
4. **GPU描画基盤** - `wgpu` + Metalでグリッド文字描画
5. **テキスト整形** - `cosmic-text`でCommitMono + 日本語フォールバック
6. **タブUI** - `egui`でタブバー実装・TOML設定適用
7. **設定システム** - `toml` + `serde`で設定ファイル読み込み
8. **Homebrew配布** - `cargo-dist` + GitHub Actions

---

## 検証方法

- `echo "こんにちは世界"` → 文字化けなく表示されること
- `time zsh -c exit` → 起動時間計測
- `yes` コマンドで高速出力 → 60fps維持確認
- CommitMono Nerd Fontのグリフ表示（`echo "\ue0b0"` などで確認）
- config.tomlのタブ色変更 → 再起動後に反映

---

## 参考実装（読むべきソース）

- [alacritty](https://github.com/alacritty/alacritty) - Rustターミナルの最小実装
- [wezterm](https://github.com/wez/wezterm) - タブ・設定の高度な実装例
- [cosmic-term](https://github.com/pop-os/cosmic-term) - cosmic-text使用例
