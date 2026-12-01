# Toucan Studio ファーム改修設計（独自RPC・同時押し・マクロ・タッチパッド）

- 作成: 2026-11-24（Pom）
- 対象: Toucan（左 = central・Studio 接続先、右 = peripheral・Cirque Pinnacle 搭載）、公式 ZMK `v0.3`（tag `v0.3` = `edf5c08`、Zephyr 3.5）
- 状態: **設計のみ**。ビルド・実機試験・fork 作成・push はしていない。本文の主張は下記「一次ソース」をコミット固定で読んだ結果。ビルドや実機で確かめていない推測は **[推測]**、確認できなかったことは **不明** と書く。

---

## 0. 結論

| # | 決めたこと | 要点 |
|---|---|---|
| 1 | 独自RPCの土台 | 自前 fork `takumibaya/zmk` を公式 `v0.3` から作り、cormoran の custom RPC（`custom = 100` と `ListCustomSubsystems / Call{subsystem_index, payload}`）と RPC の不具合修正2件（任意で BLE 送信の修正1件）だけを取り込む。`zmk-studio-messages` は自分では改変せず、cormoran の `89b81d2`（`custom.proto` 追加と tag 100 だけ）を固定参照する |
| 2 | 機能コードの置き場所 | 設定リポジトリ（本リポジトリ）自身を Zephyr モジュールにして `firmware/` に置く。RPC は custom サブシステム `toucan__studio` を1つ登録し、payload は独自 proto（ファームとアプリで同じファイルを使う） |
| 3 | 同時押し | コアの `combo.c` を RAM 化する差分を fork に入れる（公式ドラフト #3165 の API 形に合わせる）。スロットIDは固定、長さ順の再構築、編集はシステムワークキュー上で実行し押下中は `BUSY`。unlock コンボは保護する |
| 4 | マクロ | qtrnmr 方式（モジュールの behavior ＋ slot 引数 ＋ behavior queue へ一括投入 ＋ slot ごとの settings）を土台に、任意 behavior を呼べる step と分割書き込みを足して自前モジュールに実装する。8 slot × 32 step |
| 5 | タッチパッド | 左で処理するもの: 加速（nuovotaka の fork に検証付き setter を追加）、XY 倍率とスクロール倍率（独自の実行時 scaler に置き換え）。右で処理するもの: Cirque の ADC 感度（cirque fork に setter を追加し、左から右へは `zmk_split_central_invoke_behavior` で送る。右でも保存）。`zip_gestures` は現在処理列に入っていないため、入力経路の再設計を別途承認してから扱う |
| 6 | アプリ | `zmk-studio-api 0.6.1` をリポジトリ内に取り込み（vendor）、`custom.proto` と `call_custom` を足す小さな差分を当てる。独自 proto は prost で生成する。`ListCustomSubsystems` が `RPC_NOT_FOUND` なら拡張なしと判定し、標準のキー編集だけを有効にする |

**先に共有すべき発見（現行ファームの挙動）**
1. 現行 `toucan.dtsi` では `pointer_accel` と `zip_xy_scaler 3 4` が**一度も実行されていない**（ソースで確定。実機確認は不要になった。詳細と修正案は §0.1）。listener の子ノード `base`（`layers = <0>`）が `process-next` なしで常に一致し、親の処理列に進まないため。根拠: 子ノードが一致し `process_next` が偽なら `return 0` する [input_listener.c L204-L233](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L204-L233)。既定レイヤーは常に active と判定される [keymap.c L173-L178](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/keymap.c#L173-L178)。該当 DT は [toucan.dtsi L109-L131](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L109-L131)。加速の調整履歴（AGENTS.md の作業ログ）は手触りに効いていない。
2. `&zip_gestures`（タップ・円形スクロール）は設定ノードがあるだけで、listener の処理列に入っていない [toucan.dtsi L113-L117, L162-L173](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L113-L173)。過去に絶対座標モードで有効化したところトラックパッドが無反応になり、差し戻した経緯がある（commit `a699ba1`、DB_Memory「Toucan trackpad circular-scroll absolute-mode trap」）。
3. 追従中の nuovotaka `main`（= `v0.3.1`、`bbf9239`）では `max-factor` が初期化時に 1000〜3000 に丸められる。現行の 4000 は実際には 3000 で動く（加速が処理列に入った場合）。また STANDARD レベルの計算は線形補間で、`acceleration-exponent` を使わない [clamp 定数 L30-L74](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/include/drivers/input_processor_accel.h#L30-L74)、[level2 計算 L23-L86](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/input_processor_accel_calc_level2.c#L23-L86)。AGENTS.md にある「max-factor≤10000 / exponent 1-5」は現行版の範囲と一致しない。

### 0.1 追記（2026-11-24 実装時）: 処理列の実態（確定）と、加速を効かせる修正案（未実施）

**確定した事実（ソースによる。実機試験は不要）**

- listener は子ノード（レイヤー上書き）を記述順に調べる。レイヤーが active な子があればその子の列を適用し、`process-next` が無ければそこで `return 0` する。親の `input-processors` は、どの子でも打ち切られなかったときだけ適用される [input_listener.c L204-L233](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L204-L233)（レイヤー判定 L216、打ち切り L223-L225、親の適用 L233）。`process-next` は子ノードの任意の真偽プロパティで、既定は偽 [L370](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L370)、[zmk,input-listener.yaml](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/dts/bindings/zmk%2Cinput-listener.yaml)。
- 既定レイヤー（0）は、状態ビットに関係なく常に active と判定される [keymap.c L173-L178](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/keymap.c#L173-L178)。
- `toucan.dtsi` の `base { layers = <0>; input-processors = <&touch_processor>; }` には `process-next` が無い [toucan.dtsi L127-L130](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L127-L130)。そのため、レイヤー 1・2 が active なら `scroller`、それ以外は必ず `base` で処理が終わる。親の `&touch_processor &pointer_accel &zip_xy_scaler 3 4` [L113-L117](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L113-L117) はどのレイヤーでも実行されない。`scroller` も `process-next` が無いので親を通らない。
- `base` 子ノードは `f8be4f8`（2026-01-29、`touch_processor` を足したコミット）で入った。それ以降、親の列（当時は `&zip_gestures` と `&zip_xy_scaler 1 1`、現在は上記）は使われていない。
- 確認用ビルド `test/accel-extreme`（加速の値だけを検証範囲内の極端値にしたもの。CI run [45405243761](https://github.com/takumibaya/zmk-keyboard-toucan/actions/runs/45405243761)、同じ依存での対照 run [45405206760](https://github.com/takumibaya/zmk-keyboard-toucan/actions/runs/45405206760)）は作成済み。上の結論が出たので書き込みは不要。ブランチは残してある。

**加速を効かせる修正案（未実施。ユーザー判断待ち。いずれも DT の数行で、ファームのコード変更は不要）**

| 案 | `glidepoint_listener` の変更 | 結果 | 注意 |
|---|---|---|---|
| A | `base` 子を削除する | レイヤー 1・2 以外の全レイヤーで親の列（touch → 加速 → XY 倍率）を通る。レイヤー 1・2 は今と同じスクロール | 当初の設計案（§4.2） |
| B | `base` に `process-next;` を付け、`base` の列から `&touch_processor` を外す（`base` は何もせず親へ進む） | A と同じ | `&touch_processor` を残したまま `process-next` だけ付けると、`touch_processor` が `base` と親で2回実行され、`&mo 4` の押下と解放が二重に送られる |
| C | `base` の列を `<&touch_processor &pointer_accel &zip_xy_scaler 3 4>` にする（Wave C 以降は `&zip_xy_scaler 3 4` の代わりに `&tcn_xy_scale`） | A と同じ（`base` は 1・2 以外で常に一致するため） | 親の列は使われないまま残る。どちらか一方に定義をそろえた方が読み違えにくい |

**有効にしたとき、現行の値のままだと手触りがどう変わるか**

- 現行の加速値（sensitivity 500 / min-factor 900 / max-factor 4000 → 3000 に丸め / speed-threshold 500 / speed-max 2400 / y-boost 1000）と XY 倍率 3/4 が初めて効く。遅い動きは 0.75 倍（min-factor が 1000 未満なので加速の倍率はかからず、3/4 だけが効く）、速い動きは最大 3.0 × 0.75 = 2.25 倍。
- nuovotaka v0.3.1 は途中の掛け算を INT16_MAX で打ち切る [embedded_helpers.c L30-L42](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/embedded_helpers.c#L30-L42)。sensitivity の掛け算 [calc_level2.c L54](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/input_processor_accel_calc_level2.c#L54)、加速倍率 L70、y-boost L76 のどれも `値 × (×1000 の係数) / 1000` なので、1 イベントの出力は 32 カウントで頭打ちになる（実効 sensitivity 1000 なら入力 33 以上が 32 に、倍率 3000 なら途中値 11 以上が 32 になる）。XY 倍率 3/4 を通すと最大 24。指を速く動かしたときは、今（加速なし・倍率なし）より遅くなる可能性がある [推測。実機の 1 イベントあたりのカウント数は未計測]。
- 2026-08-09 の CI ビルド（実機に入っていると思われる版）は、当時の nuovotaka `main` = v0.3.0（`780dfcd`）を使っていた。v0.3.1 で丸め範囲と速度の計算が変わった（max-factor の上限 5000 → 3000 など）。加速が実行されていないので、実機の手触りには影響していない。

**Wave C（実装）への影響範囲**

- 修正するまでは、`set_pointer` の加速値と XY 倍率は RAM と保存には入るが、手触りは変わらない。スクロール倍率（`scroller` の中）はレイヤー 1・2 で効く。
- アプリが判断できるよう、`get_pointer` の `Pointer.activity` に「カーソル側 scaler（加速の直後）が起動後に1回でも動いたか」「スクロール側 scaler が動いたか」を返す（診断用）。トラックパッドを触ったあともカーソル側が 0 なら、加速と XY 倍率は「現在の処理列では使われていない」と表示する（§4.2 の「効かない加速の設定をアプリに出さない」の実装）。
- 案 A〜C のどれを入れても、RPC・保存形式・アプリ側の変更は要らない。

### 0.2 追記（2026-11-24 実装時）: 実装の状態と、設計からの差分

**ブランチ・fork（いずれも作業ブランチ。main・既存ブランチへの push、PR はしていない）**

| 対象 | ブランチ @ コミット | 中身 |
|---|---|---|
| `takumibaya/zmk`（新規 fork） | `toucan/v0.3-custom-rpc` @ `ed1f9a5` | 公式 `v0.3`（`edf5c08`）＋ cormoran の `d31cefa`（custom RPC）・`0084eb1`・`40f814d`（RPC 修正2件）を `-x` 付きで cherry-pick。`c65b56c`（BLE 送信の低優先度キュー化）はユーザー判断（修正は2件だけ）により入れていない |
| 同上 | `toucan/v0.3-runtime-combo` @ `5419eb5` | 上に combo の RAM 化を追加（`CONFIG_ZMK_COMBOS_RUNTIME`。n なら v0.3 と同じ動き） |
| `takumibaya/zmk-pointing-acceleration-alpha`（新規 fork） | `toucan/runtime-config` @ `10e48ce` | nuovotaka v0.3.1（`bbf9239`）＋検証付きの `accel_get_params()` / `accel_set_params()` |
| `zmk-studio-messages` | fork なし | fork 側の `app/west.yml` で cormoran `89b81d2` を固定（d31cefa のまま） |
| 本リポジトリ | `feat/studio-custom-rpc` | Wave B: `e973de0`、Wave C: `82bfb7a`（機能一式）→ `c06d4f5`（レビュー指摘によるマクロ実行の修正）。`config/west.yml` は fork の SHA を固定 |
| 本リポジトリ | `test/accel-extreme` @ `416399f` | 加速の確認用ビルド（§0.1。書き込み不要になった） |

**設計からの差分**

1. combo の一覧は 1 ページ **3 件**（設計は 4 件）。nanopb の最大長で 4 件だと payload 241 B ＋ RPC の包み 21 B ＝ 262 B になり、256 B を超えるため。応答・要求の最大長はビルド時に検査している（`firmware/src/studio_rpc.c` の BUILD_ASSERT）。
2. 左のバッファは RX 384 / TX 256 / custom payload 200（設計は RX 256 / payload 192）。最大の要求（マクロ 6 step の書き込み）が nanopb の最大長で 197 B のため。
3. proto の細部: `Error.index`（何番目のキー位置・step か）を追加。`set_combo` / `delete_combo` / `restore_combo` はその slot の `Combo` を返す。マクロの書き込みは `MacroWriteResult`、`save` / `discard` / `restore_defaults` は `Changes` を返す。`Pointer` は保存値と `activity`（§0.1）も返す。Cirque 用の番号 40・41 は予約だけ。`seq` は 0〜65535、レイヤー ID は 16 未満（nanopb の int_size）。
4. マクロの実行は ZMK 共通の behavior queue を使わず、`&rtm` を押すたびに step を写して専用の遅延ワークで順に実行する（設計 §3.2 は behavior queue への一括投入だった）。共通キューが混んでいると TAP の release だけ入らずキーが押されたままになる問題と、マクロ用 mutex を持ったまま behavior を呼んで設定保存のロックと逆順に待ち合う問題を、レビューで指摘されたため。同時に実行・保持できるのは `&rtm` 2 個まで（`CONFIG_TOUCAN_STUDIO_MACRO_HELD`）。3 個目は警告を出して何もしない。始めたマクロの step は途中で捨てない。`max_queue_items`（TAP=2、PRESS/RELEASE=1）は 1 マクロの操作数の上限として残した。`discard` は flash から読み直す（RAM に保存済みの写しを持たない）。
5. 右: 新しいコードは入っていない。使われなくなった ZMK 標準の scaler が外れ、FLASH −224 B / RAM −8 B。書き換えは不要。
6. RAM の増加は設計の見積もり（+8 KB）より大きい: 左 RAM は Phase 0 の 187,162 B から 199,668 B（+12.5 KB、全体の 76.2%）。内訳はおおよそ combo 5.8 KB（slot 表と保存済み・作業用の写し）、マクロ 5.9 KB（8×32 step×16 B ＋実行用の写し 2 個）。

**確認できたこと（実機なし）**

- GitHub Actions: 左（Studio 有効）・右・settings_reset のビルド成功。
- ZMK の combo テスト 25 件が、`CONFIG_ZMK_COMBOS_RUNTIME` の n / y の両方で通る。
- ホスト上の結合試験（fork ＋本モジュールを native_posix でビルドし、Studio の UART を pty で叩く。疑似 flash で再起動を繰り返す）: combo・マクロ側 70 項目、pointer 側 27 項目がすべて合格。機能一覧、ページ送り、PROTECTED / DUPLICATE / 範囲外、同じ要求の再送、マクロの分割書き込みと再送、`&rtm` の自己呼び出し拒否、操作数の上限（NO_SPACE）、保存・破棄・既定値・公式の「設定を初期化」と再起動後の保持、RPC で足した combo と `&rtm` が疑似キー入力で実際に動くこと、押しっぱなし型のマクロ（Shift を押す→E をタップ→キーを離すまで待つ→Shift を離す）の順序と時間、combo を押している間の編集が BUSY になること。pointer は疑似入力（REL 8/4）で、加速の sensitivity と XY 倍率の変更が出力に反映されること（既定 6/3 → 変更後 16/8）、範囲外の拒否、保存・破棄・既定値と再起動後の保持を確認。この試験の listener は `base` 子ノードを持たない形にしてある（Toucan の実際の DT では §0.1 のとおりカーソル側は動かない）。

---

## 調査に使った一次ソース（コミット固定）

| 対象 | リポジトリ@コミット | 用途 |
|---|---|---|
| 公式 ZMK v0.3 | [zmkfirmware/zmk@edf5c08](https://github.com/zmkfirmware/zmk/tree/edf5c0814fd3ea202e43aad2d68fd32e882a518c) | 基準 |
| 公式 Studio メッセージ | [zmkfirmware/zmk-studio-messages@6cb4c28](https://github.com/zmkfirmware/zmk-studio-messages/tree/6cb4c283e76209d59c45fbcb218800cd19e9339d) | v0.3 が固定参照する proto |
| 公式 未マージ combos proto | [zmk-studio-messages add-combos@712e2aa](https://github.com/zmkfirmware/zmk-studio-messages/tree/712e2aa10102863d2e79fd6b4933172044da2cc9) | 将来の公式 combos=6 |
| 公式ドラフト runtime combos | [PR #3165](https://github.com/zmkfirmware/zmk/pull/3165)（2026-11-04 未マージで close）、[petejohanson/zmk@c46549c](https://github.com/petejohanson/zmk/tree/c46549ca2571471d647940dbaf21826503728a46) | コア combo.c の RAM 化設計 |
| cormoran v0.3 版 | [cormoran/zmk v0.3-branch+custom-studio-protocol@b227a48](https://github.com/cormoran/zmk/tree/b227a48deb420a3caf97ad523a4b661e81112744) | custom RPC |
| cormoran メッセージ | [cormoran/zmk-studio-messages@89b81d2](https://github.com/cormoran/zmk-studio-messages/tree/89b81d2e587fce807b668dff2a6967a40beef421) | `custom.proto` |
| Conductor | [pite1222/zmk release/conductor-1.0.5@7dc90ce](https://github.com/pite1222/zmk/tree/7dc90cec49e533cbff7dc710f1b49ed5c20f947b)（main 系・Zephyr 4.1）、[v0.3 移植 feat/pointing-studio-v0.3@d5814de](https://github.com/pite1222/zmk/tree/d5814de7d916fa0ceb4deefd42820720d46f721c)、[pite1222/zmk-studio-messages@69224f6](https://github.com/pite1222/zmk-studio-messages/tree/69224f6fd671f3ed36434f8756f5955694f5e6ea) | 実行時 combo・pointing |
| qtrnmr | [qtrnmr/zmk-module-runtime-config@76703f3](https://github.com/qtrnmr/zmk-module-runtime-config/tree/76703f306052a69be869f55d98a518ab92efa020) | マクロ・combo |
| cormoran モジュール | [zmk-feature-runtime-combo@d9490e7](https://github.com/cormoran/zmk-feature-runtime-combo/tree/d9490e7b5d41c516221d131241009e81740efcee)、[zmk-feature-runtime-macro@3853096](https://github.com/cormoran/zmk-feature-runtime-macro/tree/38530962eb7061b60efcb98e84585cfb1f0cb6de)、[template v0.3-branch@50aaabe](https://github.com/cormoran/zmk-module-template-with-custom-studio-rpc/tree/50aaabe15c6de3837db30c65153e412ab6d732b4) | 比較・雛形 |
| 加速 | [nuovotaka/zmk-pointing-acceleration-alpha main@bbf9239](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/tree/bbf923916661c74eddc72b3db40b0dd1e3e43fec) | |
| Cirque | [takumibaya/cirque-input-module fix/interrupt-deadlock-recovery@dbba66c](https://github.com/takumibaya/cirque-input-module/tree/dbba66ce5654e884a598fdccc77901602db79f52) | |
| ジェスチャー | [takumibaya/zmk-input-gestures fix/gesture-suppression-selfheal@9a74193](https://github.com/takumibaya/zmk-input-gestures/tree/9a741933e9152ce72487afb6b82caf9c73e58fa6) | |
| アプリ側ライブラリ | [srwi/zmk-studio-api@7546c9d](https://github.com/srwi/zmk-studio-api/tree/7546c9d8fd78fcd5704efd53f2d96fc03d60e015)（crates.io 0.6.1 の元コミット。0.6.1 が最新） | |
| 本リポジトリ | [takumibaya/zmk-keyboard-toucan@9edac0c](https://github.com/takumibaya/zmk-keyboard-toucan/tree/9edac0ce8264afdf92c034583675d6bd20a04532)（`fix/trackpad-stability-with-accel`） | 現行設定 |

---

## 1. 独自RPCの土台

### 1.1 v0.3 の仕組みと制約

- サブシステムの登録マクロは、生成済み `zmk_studio_Request_<prefix>_tag` を参照する [rpc.h L82-L110](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/studio/rpc.h#L82-L110)。生成対象の proto 5ファイルは本体の CMake に直書きされている [CMakeLists.txt L111-L132](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/CMakeLists.txt#L111-L132)。メッセージ定義は `6cb4c28` に固定されている [app/west.yml L36-L39](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/west.yml#L36-L39)。したがって、外部モジュールだけでは新しい要求型を足せない（前提どおり）。
- 未知のサブシステムには `RPC_NOT_FOUND` を返す [rpc.c L58-L70](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L58-L70)。nanopb は未知のタグを読み飛ばす [pb_decode.c L1040-L1075](https://github.com/zmkfirmware/nanopb/blob/8c60555d6277a0360c876bd85d491fc4fb0cd74a/pb_decode.c#L1040-L1075)。
- 公式 `studio.proto` の oneof タグは 1〜5 だけ [studio.proto L11-L43](https://github.com/zmkfirmware/zmk-studio-messages/blob/6cb4c283e76209d59c45fbcb218800cd19e9339d/proto/zmk/studio.proto#L11-L43)。

### 1.2 選択肢

| 案 | 内容 | 長所 | 短所 |
|---|---|---|---|
| A | cormoran の `v0.3-branch+custom-studio-protocol` をそのまま zmk として使う | 自前の fork 作成が不要。cormoran の雛形も前提にしている [template west-test-dependency](https://github.com/cormoran/zmk-module-template-with-custom-studio-rpc/blob/50aaabe15c6de3837db30c65153e412ab6d732b4/west/west-dependency/west-test-dependency.yml) | v0.3 に対し21ファイル・+933行。split BLE の中継（[05bbe3e](https://github.com/cormoran/zmk/commit/05bbe3eec67aee4a5cc7dd2db8a9ff60d321eab8) +358行、[b0d5347](https://github.com/cormoran/zmk/commit/b0d534730863e40824c5f87259d4dc492e275dd7) +231行）や、unlock 中の BLE 広告変更（[35bb5da](https://github.com/cormoran/zmk/commit/35bb5dafecd5931c432c74e1b630cf12097671e4)、[ada79c3](https://github.com/cormoran/zmk/commit/ada79c3b1ef99e28474e5ba093fb43c861ed05fb)）も入る。安定化を続けている split に不要な差分を持ち込む。`combo.c` の改変を足せない |
| **B（推奨）** | 自前 fork に、公式 `v0.3` ＋必要な3〜4コミットだけを入れる | 取り込む差分は Studio の RPC 関連だけ（約350行。`app/CMakeLists.txt`・`app/west.yml`・`app/src/studio/` など）で、split と BLE の接続処理に触れない。combo の改変も同じ fork に置ける | fork の作成と保守が必要（承認事項） |
| C | zmk は改変せず、`zmk-studio-messages` だけ差し替え、`custom.pb` をモジュールで生成 | fork が不要 | 本体 CMake が生成する `studio.pb.c` が `custom.pb.h` を必要とし、モジュール側との生成順と nanopb の変数スコープに依存する（cormoran は本体側で `NANOPB_GENERATE_CPP_APPEND_PATH` を立てて回避 [CMakeLists L115-L128](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/CMakeLists.txt#L115-L128)。既定値は include_guard 付きの [FindNanopb.cmake L327-L329](https://github.com/zmkfirmware/nanopb/blob/8c60555d6277a0360c876bd85d491fc4fb0cd74a/extra/FindNanopb.cmake#L327-L329)）。`rpc.c` の不具合修正も入れられない。壊れやすいので不採用 |
| D | Conductor 方式（機能ごとに `studio.proto` へ独自 oneof を追加） | 型が直接見える | Conductor は `pointing = 6`、`combo = 7` [pite studio.proto L20-L21](https://github.com/pite1222/zmk-studio-messages/blob/69224f6fd671f3ed36434f8756f5955694f5e6ea/proto/zmk/studio.proto#L20-L21)。公式の未マージ案は `combos = 6` [add-combos studio.proto L19](https://github.com/zmkfirmware/zmk-studio-messages/blob/712e2aa10102863d2e79fd6b4933172044da2cc9/proto/zmk/studio.proto#L19) で、番号が衝突する。機能を足すたびに本体の proto と CMake を変える必要がある。不採用 |

### 1.3 推奨案 B の差分（最小構成）

**`takumibaya/zmk`（新規 fork）の作業ブランチ `toucan/v0.3`**: tag `v0.3` から作り、次を cherry-pick する。

| # | コミット | 変更 | 取り込む理由 |
|---|---|---|---|
| 1 | [d31cefa](https://github.com/cormoran/zmk/commit/d31cefa4a7373e9473057f9a0aef21888376f71a) custom rpc | 7ファイル +334。`custom.proto` の生成追加と `NANOPB_GENERATE_CPP_APPEND_PATH`、linker 節、[custom.h](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/include/zmk/studio/custom.h#L46-L144)、[custom_subsystem.c](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/src/studio/custom_subsystem.c#L82-L121)、Kconfig 3項目 [Kconfig L105-L120](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/src/studio/Kconfig#L105-L120)、`app/west.yml` のメッセージ参照先 [L38-L42](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/west.yml#L38-L42) | 土台そのもの |
| 2 | [0084eb1](https://github.com/cormoran/zmk/commit/0084eb1179d6e0207224a765f7ea98bd24fea7bd)（公式 #3185。main には [70ab6b2](https://github.com/zmkfirmware/zmk/commit/70ab6b243a90b556d113fcdd0c8de1ef3dccdc1e) として入っている） | `rpc.c` 1行 | 受信バッファに複数フレームがあると decode 先を越えて書く（v0.3 の [rpc.c L90](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L85-L111)）。独自要求は長くなるので必須 |
| 3 | [40f814d](https://github.com/cormoran/zmk/commit/40f814d354fca9a8e11c65ab9101274bd7745043) framing | `rpc.c` +10/−2 | v0.3 は送信リングが満杯のとき終端バイトを捨てる（[rpc.c L190-L208](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L179-L213)）。応答が長いほど、通信が止まる原因になる |
| 4 | （推奨・任意）[c65b56c](https://github.com/cormoran/zmk/commit/c65b56c82b366c9ddb9e688ddffe2a2f4fe1e28b) | `gatt_rpc_transport.c` 2行 ＋ fork 側で `select ZMK_LOW_PRIORITY_WORK_QUEUE` | 現行は BLE 送信をシステムワークキューで行い、失敗すると 200 ms×5 回待つ [L132-L173](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/gatt_rpc_transport.c#L132-L173)。キー処理も同じキューで動くので（§2.3）、Studio 通信中の打鍵遅延を避けるため低優先度キューへ移す。低優先度キューは v0.3 にある [workqueue.c](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/workqueue.c) |
| 5 | 自前: combo の RAM 化 | `app/src/combo.c`、`app/include/zmk/combos.h`、`app/Kconfig`（§2） | 同時押しのキー位置変更・追加・削除 |

取り込まないもの: split の中継（05bbe3e / b0d5347）、unlock 中の広告変更（35bb5da / ada79c3）、[b227a48](https://github.com/cormoran/zmk/commit/b227a48deb420a3caf97ad523a4b661e81112744)（central の購読探索修正。左右接続に問題が出たときに別途検討する）。

**`zmk-studio-messages`**: 自前の改変は不要。fork の `app/west.yml` で cormoran の `89b81d2` を固定参照する（[custom.proto](https://github.com/cormoran/zmk-studio-messages/blob/89b81d2e587fce807b668dff2a6967a40beef421/proto/zmk/custom.proto)、[studio.proto で tag 100 を3箇所に追加](https://github.com/cormoran/zmk-studio-messages/blob/89b81d2e587fce807b668dff2a6967a40beef421/proto/zmk/studio.proto#L19)）。参照先の消失が気になる場合だけ、`takumibaya/zmk-studio-messages` に複製する（任意・承認事項）。cormoran の後続版には `CustomSubsystemInfo.version = 4` を足す案があるが（[feat/custom-subsystem-version](https://github.com/cormoran/zmk-studio-messages/tree/feat/custom-subsystem-version)）、main 系なので採らない。版の確認は独自 proto の `GetInfo` で行う。

### 1.4 互換性の根拠

1. **公式 Studio と既存アプリ（zmk-studio-api 0.6.1）→ 拡張ファーム**: 追加は3つの oneof への `custom = 100` だけで、tag 1〜5 と各メッセージは変わらない。既存クライアントはこのタグを送らないので、ファームの応答は今と同じになる。0.6.1 は公式 proto 5ファイルから生成している [build.rs L1-L24](https://github.com/srwi/zmk-studio-api/blob/7546c9d8fd78fcd5704efd53f2d96fc03d60e015/build.rs#L1-L24)。本設計のファームは custom の通知（Notification）を送らないので、既存クライアントに未知のメッセージは届かない。仮に届いても prost は未知タグを読み飛ばす [prost-derive L191](https://github.com/tokio-rs/prost/blob/894f4a7f9c41f1afb8455fb6e521c067815f608d/prost-derive/src/lib.rs#L191)。
2. **拡張アプリ → 未拡張ファーム**: tag 100 は nanopb で読み飛ばされ、`which_subsystem = 0` のまま `RPC_NOT_FOUND` が返る（§1.1）。これを機能検出に使う。キー編集の要求は従来どおり通る。
3. **保存データ**: custom RPC はキーマップの settings キー（`keymap/l/%d/%d` など [keymap.c L480-L482](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/keymap.c#L480-L482)）に触れない。fork のファームを書き込んでも、Studio で変えた配列と BLE のペアリングは残る。
4. **将来の公式版との関係**: 公式の未マージ案は `combos = 6` を使う。100 とは衝突しない。公式が実行時 combo を採用した時点で移行できるよう、combo の項目は公式案の `Combo` と同じ意味にそろえる（§2.4）。
5. **右（peripheral）**: Phase 1〜5 の fork 差分は studio と combo だけで、split の通信形式は変わらない。今の右ファームのまま使える（右を書き換えるのは Cirque の段階だけ）。

### 1.5 fork が必要なリポジトリと west.yml 変更案

| リポジトリ | 対応 | いつ | 基点 |
|---|---|---|---|
| `zmkfirmware/zmk` → `takumibaya/zmk` | **新規 fork（承認）** | Phase 1 | tag `v0.3` |
| `nuovotaka/zmk-pointing-acceleration-alpha` → `takumibaya/...` | **新規 fork（承認）** | Phase 5 | `bbf9239`（= `v0.3.1`）。現在は `main` を固定せずに追従しているので、fork で版を固定する |
| `takumibaya/cirque-input-module` | 既存 fork に新ブランチ | Phase 6 | `fix/interrupt-deadlock-recovery`（`dbba66c`） |
| `takumibaya/zmk-input-gestures` | 既存 fork に新ブランチ | Phase 7（別承認） | `fix/gesture-suppression-selfheal`（`9a74193`） |
| `zmk-studio-messages` | 不要（cormoran `89b81d2` を固定参照）。複製は任意 | — | — |
| `caksoylar/zmk-rgbled-widget` | 変更なし（再現性のため SHA 固定を推奨） | — | `e6b4677` |
| 本リポジトリ | ブランチを切ってモジュール化（下記） | Phase 2〜 | `9edac0c` |

`config/west.yml`（案。`<SHA>` は push 後に固定する）:

```yaml
manifest:
  defaults:
    revision: v0.3
  remotes:
    - name: zmkfirmware
      url-base: https://github.com/zmkfirmware
    - name: takumibaya
      url-base: https://github.com/takumibaya
    - name: caksoylar
      url-base: https://github.com/caksoylar
    - name: nuovotaka             # Phase 1〜4 の間だけ使う
      url-base: https://github.com/nuovotaka
  projects:
    - name: zmk
      remote: takumibaya          # fork（公式 v0.3 + custom RPC + combo RAM 化）
      revision: <SHA of toucan/v0.3>
      import: app/west.yml        # この中で zmk-studio-messages = cormoran@89b81d2 を固定
    - name: cirque-input-module
      remote: takumibaya
      revision: fix/interrupt-deadlock-recovery   # Phase 6 で toucan/runtime-sensitivity（同ブランチ起点）へ
    - name: zmk-rgbled-widget
      remote: caksoylar
      revision: e6b467792a1dabef8cfa5c9fd26bfefc9c16662b
    - name: zmk-input-gestures
      remote: takumibaya
      revision: fix/gesture-suppression-selfheal  # Phase 7 まで据え置き
    - name: zmk-pointing-acceleration-alpha
      remote: nuovotaka           # Phase 5 で remote: takumibaya / revision: <SHA of toucan/runtime-config> へ
      revision: bbf923916661c74eddc72b3db40b0dd1e3e43fec   # = v0.3.1。main 追従をやめて固定
  self:
    path: config
```

fork 側の `app/west.yml` は d31cefa の内容のまま（`zmk-studio-messages: remote cormoran, revision 89b81d2…`）。

**本リポジトリのモジュール化**: GitHub Actions は `zephyr/module.yml` があればリポジトリ全体を `ZMK_EXTRA_MODULES` として読み込む [build-user-config.yml L67-L68](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/.github/workflows/build-user-config.yml#L67-L68)。新しいリポジトリは作らず、次のように拡張する（現在は `board_root: .` だけ）。

```yaml
# zephyr/module.yml（案）
name: zmk-keyboard-toucan
build:
  cmake: firmware
  kconfig: firmware/Kconfig
  settings:
    board_root: .
    dts_root: firmware
```

```
firmware/
  CMakeLists.txt        # 雛形の nanopb 生成手順を流用（template v0.3-branch CMakeLists L12-L27）
  Kconfig               # TOUCAN_STUDIO_* 。RPC 部分は depends on ZMK_STUDIO_RPC（左だけで有効）
  proto/toucan/studio.proto, studio.options   # ファームとアプリが同じファイルを使う
  dts/bindings/*.yaml   # runtime macro / runtime scaler / 右の受信 behavior
  src/studio_rpc.c, combo_rpc.c, macro.c, pointer.c, cirque_link.c（左）, cirque_cfg.c（右）
```

nanopb の生成手順は cormoran 雛形の v0.3 ブランチと同じにする [CMakeLists L12-L27](https://github.com/cormoran/zmk-module-template-with-custom-studio-rpc/blob/50aaabe15c6de3837db30c65153e412ab6d732b4/CMakeLists.txt#L12-L27)。

### 1.6 RPC の決めごと（`toucan__studio`）

- **登録**: `ZMK_RPC_CUSTOM_SUBSYSTEM(toucan__studio, &meta, handler)` を1つ。名前の付け方は雛形に合わせる [custom_handler.c L21-L35](https://github.com/cormoran/zmk-module-template-with-custom-studio-rpc/blob/50aaabe15c6de3837db30c65153e412ab6d732b4/src/studio/custom_handler.c#L21-L35)。`meta.security = SECURED` とする（custom の `call` はサブシステムごとにロックを確認する [custom_subsystem.c L100-L105](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/src/studio/custom_subsystem.c#L100-L105)）。公式のキーマップ操作も読み取りを含めてすべて SECURED なので [keymap_subsystem.c L527-L538](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/keymap_subsystem.c#L527-L538)、それにそろえる。`ListCustomSubsystems` はロック中でも呼べるため [L120-L121](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/src/studio/custom_subsystem.c#L120-L121)、機能検出には影響しない。qtrnmr はロック状態を見ないため、ロック中でも読み書きできる。cormoran は UNSECURED で登録し、runtime-macro はハンドラの中でロックを確認するが、runtime-combo は確認箇所を見つけられなかった（比較調査）。本設計はサブシステムごと SECURED にする。
- **バッファ（左の conf）**:
  - `CONFIG_ZMK_STUDIO_RPC_RX_BUF_SIZE=256`（既定 30 [Kconfig L86-L96](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/Kconfig#L86-L96)）。BLE の書き込み受信処理は、リングに空きが出るまで待たずに回り続ける [gatt_rpc_transport.c L63-L86](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/gatt_rpc_transport.c#L63-L86)。このハンドラは協調スレッドで動くので、リングを空ける RPC スレッド（最低優先度 [rpc.c L242-L243](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L242-L243)）が実行されず固まる可能性がある [推測。根拠は Zephyr 3.5 の受信文脈の既定 [Kconfig L93-L96, L148-L151](https://github.com/zmkfirmware/zephyr/blob/dacab4875df72109b96cc8977547a0dc04875bcd/subsys/bluetooth/host/Kconfig#L93-L151)]。1回の ATT 書き込みの最大長を十分上回る大きさにする。
  - `CONFIG_ZMK_STUDIO_RPC_CUSTOM_SUBSYSTEM_REQUEST_PAYLOAD_MAX_BYTES=192`（既定 25）。payload は `zmk_studio_Request` の固定長配列になり、RPC スレッドのスタックに載る [rpc.c L218-L222](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L215-L227)。最大の要求（マクロ6 step 分。1 step は最大約 21 B）が約 140 B なので 192 にする（RX 256 から 64 B の余裕を残す）。
  - `CONFIG_ZMK_STUDIO_RPC_TX_BUF_SIZE=256`（既定 64）。1ページ分の応答をまとめて置けるようにする。
  - `CONFIG_ZMK_STUDIO_RPC_THREAD_STACK_SIZE` は 4096 のまま始める。開発ビルドで `CONFIG_THREAD_ANALYZER` を有効にして実測する（[rpc.c L219-L221](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/rpc.c#L219-L221) に出力箇所がある）。応答は雛形と同じく静的バッファを使う（[custom.h L102-L132](https://github.com/cormoran/zmk/blob/b227a48deb420a3caf97ad523a4b661e81112744/app/include/zmk/studio/custom.h#L102-L132)）。
- **応答の大きさ**: 1回の応答は 256 B 以下にし、一覧はページで分ける（combo は1ページ4件、マクロは1回6 step）。v0.3 の BLE 送信は、1回の indication を LL データ長（既定 27 B）で区切り、確認応答を待ちながら送る [L96-L104, L132-L173](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/gatt_rpc_transport.c#L96-L173)。Conductor と cormoran は、数 KB の応答で接続間隔に縛られて数秒かかりタイムアウトした、と記録している（[pite 0163bec](https://github.com/pite1222/zmk/commit/0163becb5222bd91ef82a740014ee01b882a3d39)、[pite 98e04a2](https://github.com/pite1222/zmk/commit/98e04a2c507d53114e325a616572c7f9dda634f2)、[cormoran 494711c](https://github.com/cormoran/zmk/commit/494711c183e54de88a81b0cde111ce5acfd526e0)）。
- **冪等性**: 0.6.1 のクライアントは、応答がないと呼び出し時間の 1/3 ごとに同じ要求を最大3回送り直す [client.rs L123-L129, L912-L946](https://github.com/srwi/zmk-studio-api/blob/7546c9d8fd78fcd5704efd53f2d96fc03d60e015/src/client.rs#L912-L946)。そのため、変更系の要求はすべて「slot の全内容をこの値にする」形にして、二重に届いても結果が変わらないようにする。「追加」もアプリが空き slot を指定する。
- **保存の扱い**: 公式キーマップと同じく「反映（RAM）→ 保存 / 破棄」にする。機能ごとに未保存の印を持ち、`GetChanges` / `Save{mask}` / `Discard{mask}` で扱う。公式の「設定を初期化」（`reset_settings`）は登録済みのリセット処理をすべて呼ぶので [core_subsystem.c L66-L77](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/core_subsystem.c#L66-L77)、各機能で `ZMK_RPC_SUBSYSTEM_SETTINGS_RESET` を登録し [rpc.h L112-L115](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/studio/rpc.h#L112-L115)、DT の既定値に戻す。
- **エラー**: `Error{code, field}`。code は `INVALID / OUT_OF_RANGE / DUPLICATE / PROTECTED / BUSY / NO_SPACE / NOT_FOUND / NOT_SUPPORTED / STORAGE`。範囲外の値はキーボード側で拒否し、丸めない。

proto の骨子（案。番号は機能ごとに帯を分ける）:

```proto
syntax = "proto3";
package toucan.studio;

message Request {
  oneof op {
    Empty get_info = 1;                       // 版・機能・上限・各値の範囲
    Empty get_changes = 2;  Mask save = 3;  Mask discard = 4;  Mask restore_defaults = 5;
    Page list_combos = 10;  SetCombo set_combo = 11;  Slot delete_combo = 12;  Slot restore_combo = 13;
    Empty list_macros = 20; MacroRange get_macro = 21; SetMacroChunk set_macro = 22; Slot clear_macro = 23;
    Empty get_pointer = 30; SetPointer set_pointer = 31;     // 左: 加速・XY倍率・スクロール倍率
    Empty get_cirque = 40;  SetCirque set_cirque = 41;       // 右: ADC 感度（左が保持し右へ送る）
  }
}
message Response { oneof result { Error error = 1; Info info = 2; Changes changes = 3; ComboPage combos = 10;
  MacroList macros = 20; MacroSteps macro = 21; Pointer pointer = 30; Cirque cirque = 40; Empty ok = 99; } }
message Binding { uint32 behavior_id = 1; uint32 param1 = 2; uint32 param2 = 3; }  // 公式 BehaviorBinding と同じ意味
```

---

## 2. 同時押し（combo）

### 2.1 v0.3 の `combo.c` の制約

- 設定は `static const struct combo_cfg combos[]` で、DT からキー数の少ない順に並べて生成する [combo.c L94-L101](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L94-L101)。1 combo の最大キー数は DT 中の最大値から決まる（現行は unlock の4キー）[L43-L46](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L43-L46)。
- 押下処理は候補のうち最初の1件だけを見て判定する。キー数の少ない順に並んでいることが前提になっている [L421-L457](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L421-L457)。
- 動作の呼び出しは仮想キー位置 `COMBO(combo_idx)` を使う [L281-L307](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L281-L307)。入力プロセッサ用の仮想位置は `COMBO(ZMK_COMBOS_LEN)` 以降に並ぶ [virtual_key_position.h L27-L32](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/virtual_key_position.h#L27-L32)。
- レイヤー条件は「最上位の active レイヤーの**並び順の位置**」で判定する [combo.c L150-L156, L162-L179](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L150-L179)、[keymap.c L184-L198](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/keymap.c#L184-L198)。Studio でレイヤーを並べ替えると、DT の `layers`（ID）とずれる。

### 2.2 既存方式の比較

| 方式 | 置き場所 | キー位置の変更・追加・削除 | 押下中の編集 | 保存 | v0.3 で使えるか |
|---|---|---|---|---|---|
| Conductor v0.3 移植（[d5814de](https://github.com/pite1222/zmk/commit/d5814de7d916fa0ceb4deefd42820720d46f721c) +291/−58） | コア `combo.c` を RAM 配列化。`ZMK_COMBOS_LEN` を最大数まで広げ、仮想位置を確保 [combos.h](https://github.com/pite1222/zmk/blob/d5814de7d916fa0ceb4deefd42820720d46f721c/app/include/zmk/combos.h) | 可（最大16件・8キー） | 保護なし。押下中に削除すると空き slot を参照する [L566-L690](https://github.com/pite1222/zmk/blob/d5814de7d916fa0ceb4deefd42820720d46f721c/app/src/combo.c#L566-L690) | 全件を1つの blob にまとめ、変更のたびに即時保存。リセット後に DT の combo が全部消える（unlock も消える）[combo_subsystem.c](https://github.com/pite1222/zmk/blob/d5814de7d916fa0ceb4deefd42820720d46f721c/app/src/studio/combo_subsystem.c) | 移植済みだが、上記の欠陥と独自 oneof（`combo = 7`）を伴う |
| Conductor 1.0.5 | 同上。全候補を走査、DT 既定を削除したことを抑制リストで保持 [combo.c](https://github.com/pite1222/zmk/blob/7dc90cec49e533cbff7dc710f1b49ed5c20f947b/app/src/combo.c) | 可 | 同上 | blob ＋ 抑制リスト | Zephyr 4.1 の main 系。参考にとどめる |
| 公式ドラフト #3165 | コア `combo.c`。予約 combo で slot 数を決め、qsort で再整列、変更 ID をビットで管理し、`zmk/combos/<id>` に save / discard [combo.c L84-L230, L374-L534](https://github.com/petejohanson/zmk/blob/c46549ca2571471d647940dbaf21826503728a46/app/src/combo.c#L84-L534)、API [combos.h L52-L80](https://github.com/petejohanson/zmk/blob/c46549ca2571471d647940dbaf21826503728a46/app/include/zmk/combos.h#L52-L80) | 可 | 保護なし（再整列で index が変わる） | combo ごと | main 系。未マージで close |
| cormoran runtime-combo | コアと別のエンジン（独自リスナー）。全 slot を走査 [runtime_combo.c L905-L955](https://github.com/cormoran/zmk-feature-runtime-combo/blob/d9490e7b5d41c516221d131241009e81740efcee/src/runtime_combo/runtime_combo.c#L905-L955) | 可（既定8件、最大63件） | 再構築するだけ | custom-settings。save / discard あり | main 系を前提（README）。コアの combo と同じキーを取り合う。仮想位置が入力プロセッサ用と重なりうる [L1024-L1037](https://github.com/cormoran/zmk-feature-runtime-combo/blob/d9490e7b5d41c516221d131241009e81740efcee/src/runtime_combo/runtime_combo.c#L1024-L1037) |
| qtrnmr | コア `combo.c` をモジュールに写した const 版 [runtime_combo.c L48-L106](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/src/runtime_combo.c#L48-L106) | **不可**（binding・timeout・layers・prior-idle だけ） | 構造が変わらないので安全 | `rt_combo/<idx>` に即時保存 | 可。ただし要件を満たさない |

**Conductor の流用可否**: 「RAM 配列化と、slot 番号で仮想位置を確保する」考え方は流用する。コードと proto はそのまま使わない。理由は (1) 押下中の編集が安全でない、(2) unlock を保護しない、(3) リセットで DT の combo が全部消える、(4) `combo = 7` が公式案や Conductor 自身の `pointing = 6` と番号を奪い合う構造、の4点。

### 2.3 採用方式: コア `combo.c` の RAM 化（fork 内）

1. **slot**: `CONFIG_ZMK_COMBOS_RUNTIME=y`、`CONFIG_ZMK_COMBOS_RUNTIME_SLOTS=32`（DT 15件 ＋ 空き17件）、`CONFIG_ZMK_COMBOS_RUNTIME_MAX_KEYS=6`。`ZMK_COMBOS_LEN = MAX(DT の件数, SLOTS)` にして、入力プロセッサ用の仮想位置を slot 数の後ろへずらす（pite と同じ考え方）。DT の combo は記述順に slot 0〜14 に入れる。`combo.c` は central だけでビルドされるので [CMakeLists.txt L47-L69](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/CMakeLists.txt#L47-L69)、この差分は右に影響しない。
2. **データ**: RAM 上に `slot[32] = { id, flags(USED/PROTECTED/FROM_DT/DIRTY), combo_cfg }` を持つ。判定用には、v0.3 と同じ「キー数の少ない順」に並べた index 配列と `combo_lookup` を、編集のたびに作り直す（公式ドラフトの `reindex_combos()` と同じ考え方）。動作を呼ぶ仮想位置は、並び順ではなく **slot ID** から作る。こうすると、押している間に並びが変わっても押下と解放の位置がずれない。
3. **レイヤー**: `layer_mask` は**レイヤー ID** で持つ。判定時に `zmk_keymap_layer_index_to_id()`（[keymap.h L35](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/keymap.h#L35)）で ID に直してから比べる。アプリはレイヤー ID で書き込むので、それに合わせ、Studio の並べ替えにも影響されないようにする。
4. **編集の直列化**: キー入力（自分側の kscan [physical_layouts.c L190-L220](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/physical_layouts.c#L190-L220)、右からのイベント [central.c L146-L205](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/central.c#L146-L205)）と combo のタイムアウト（[combo.c L124, L475-L487](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/combo.c#L475-L487)）は、どれもシステムワークキュー上で処理される。そこで RPC スレッドは、編集を k_work としてシステムワークキューに投げ、完了を待つ。その中で `pressed_keys_count == 0 && active_combo_count == 0` でなければ `BUSY` を返す（アプリは少し待って再送する）。flash への保存は RPC スレッドに戻ってから行う。
5. **v0.3 の判定ロジック**: 並び順を常に保つので、最初の候補だけを見る v0.3 の判定はそのまま正しく動く。念のため、Conductor の「全候補を走査して、すべて押された候補を探す」修正も入れる（コストは小さい）。

### 2.4 RPC（`toucan__studio` の combo 部分）

| 要求 | 内容 |
|---|---|
| `list_combos{offset, limit≤4}` | `{total_slots, max_keys, combos[≤4]}`。`Combo = {slot, positions[], binding, timeout_ms, require_prior_idle_ms, layer_ids(mask), slow_release, flags(protected/from_dt/modified/unsaved)}` |
| `set_combo{slot, Combo}` | 新規作成と上書きを兼ねる（冪等）。空き slot を指定すれば追加になる |
| `delete_combo{slot}` | DT 由来の slot なら、削除の印を保存する |
| `restore_combo{slot}` | DT の既定に戻す |

項目の意味は、公式の未マージ案 `Combo{id, positions, binding, timeout_ms, require_prior_idle_ms, layer_mask, slow_release}` にそろえる [combos.proto L43-L56](https://github.com/zmkfirmware/zmk-studio-messages/blob/712e2aa10102863d2e79fd6b4933172044da2cc9/proto/zmk/combos.proto#L43-L56)。公式案は「追加すると並びが変わるので id で並べ替えて表示すること」と明記しており [L67-L71](https://github.com/zmkfirmware/zmk-studio-messages/blob/712e2aa10102863d2e79fd6b4933172044da2cc9/proto/zmk/combos.proto#L67-L71)、本設計の slot ID 固定もこれに合う。

### 2.5 検証規則と unlock の保護

- キー位置: 0〜41（`ZMK_KEYMAP_LEN`）、重複なし、2〜`MAX_KEYS` 個。
- binding: behavior の local ID から名前を引き（`zmk_behavior_find_behavior_name_from_local_id`）、`zmk_behavior_validate_binding` で引数を検証する [behavior.h（drivers）L194](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/drivers/behavior.h#L194)。
- `timeout_ms`: 1〜2000。DT の既定は 50 [zmk,combos.yaml L18-L23](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/dts/bindings/zmk,combos.yaml#L18-L23)。`require_prior_idle_ms`: −1（無効。既定）または 0〜2000。`layer_ids`: 存在するレイヤー ID のビットだけを許す。
- **同じキー集合の combo は拒否する（`DUPLICATE`）**。同じ長さの combo は並び順の先にある方が勝つので、重複があると unlock が奪われうる。
- **unlock の保護**: 起動時に、DT 由来で binding が `studio_unlock` の slot（現行は `<0 1 10 11>` [toucan.keymap L74-L77](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/config/toucan.keymap#L74-L77)）に `PROTECTED` を付ける。変更・削除・既定への復元はすべて `PROTECTED` で拒否する。上の重複禁止とあわせて、物理キーによる解除を必ず残す。最後の復旧手段は、USB で `settings_reset` を書き込むこと。

### 2.6 保存形式と上限

- settings キー `tcn/cmb/<slot>`。値は `ver:u8, flags:u8, n:u8, rsv:u8, prior_idle:i16, timeout:u16, layer_mask:u32, binding{local_id:u16, p1:u32, p2:u32}, positions:u8[n]`。約 24+n B。binding は公式キーマップと同じく local ID と引数で持つ（[keymap.c L455-L459](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/keymap.c#L455-L459)。Studio 有効時は local ID が binding に含まれる既定 [Kconfig.behaviors L15-L24](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/Kconfig.behaviors#L15-L24)）。
- DT 由来の slot は、DT と同じ内容なら記録しない（キーを削除する）。DT の combo を削除した場合は `flags=DELETED` の印だけを残す。DT 由来の slot のレコードには、元の DT 定義の要約（キー集合と binding の CRC16）も入れる。起動時に DT 側と一致しなければ、そのレコードは捨てる。キーマップの DT を書き換えて slot の順番が変わったとき、別の combo に上書きが当たるのを防ぐため（Conductor も同種の対策を入れている [6626e5c](https://github.com/pite1222/zmk/commit/6626e5ccfb7afb93b1292035923f99423ec6bfc7)）。起動時は「DT の既定 → settings の上書き」の順に読み込む。公式の `reset_settings` と本 RPC の `restore_defaults` は `tcn/cmb/*` を全部消してから DT を読み直す。DT の combo が全部消える Conductor の問題は起きない。
- 上限: 32 slot、1件6キー（Kconfig で変更できる）。RAM は `combo_cfg` 約 56 B × 32 ≒ 1.8 KB ＋ lookup 42×4 B [推測。構造体の大きさから計算]。settings は最大で約 1 KB。

---

## 3. マクロ

### 3.1 qtrnmr 方式を v0.3 で使う条件

調べた結果、qtrnmr のマクロが本体に要求するのは custom RPC 層（`custom.h`）だけだった。ほかに使う `zmk_behavior_queue_add`・behavior の local ID・`ZMK_RPC_SUBSYSTEM_SETTINGS_RESET` は v0.3 にある（[macros_rpc_handler.c L9-L41](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/src/studio/macros_rpc_handler.c#L9-L41)、[behavior_queue.h L14-L16](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/behavior_queue.h#L14-L16)）。README は `v0.3-branch+dya` を指定しているが、dya にしかない API は使っていない（CSP と dya の差分は全量までは比べていない）。v0.3 で使う条件は次のとおり。

1. custom RPC 層を持つ zmk であること（§1 の fork で満たす）。
2. `CONFIG_ZMK_RUNTIME_MACRO_SLOTS` の既定は 1 なので増やすこと。step 上限の既定は 32 [Kconfig L13-L19](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/Kconfig)。
3. 1回の SetMacro で全 step を送る設計なので、README どおり `RX_BUF_SIZE=1024` と `REQUEST_PAYLOAD_MAX_BYTES=512` が必要なこと [README L90-L91](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/README.md)。
4. step が behavior queue（既定 64 件 [Kconfig L463-L465](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/Kconfig#L463-L465)）に収まること。キューへの追加失敗を無視しているので [behavior_runtime_macro.c L26-L34](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/src/behaviors/behavior_runtime_macro.c#L26-L34)、溢れると黙って途中までしか実行されない。
5. step は `&kp` 相当のキーコードだけで、他の behavior は呼べないこと [runtime_macro.h L11-L16](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/include/zmk/runtime_macro.h#L11-L16)。
6. UNSECURED で登録しているので [macros_rpc_handler.c L27](https://github.com/qtrnmr/zmk-module-runtime-config/blob/76703f306052a69be869f55d98a518ab92efa020/src/studio/macros_rpc_handler.c#L27)、そのまま使うとロック中でも読み書きできること。

cormoran の runtime-macro は任意の behavior・名前・DT 既定・save / discard を持つ。ただし main 系向けで、`zmk-feature-custom-settings` を別途 v0.3 へ移植する必要がある（[README](https://github.com/cormoran/zmk-feature-runtime-macro/blob/38530962eb7061b60efcb98e84585cfb1f0cb6de/README.md)）。

### 3.2 採用方式

qtrnmr の構成（モジュールの behavior、slot を引数で受け取る、押下時に behavior queue へまとめて入れる、slot ごとに settings）を土台にする。MIT ライセンスなので流用できる。そのうえで次を変えて、本リポジトリのモジュールに実装する。

- **behavior**: `toucan,behavior-runtime-macro`。ノード名 `rtm`、`#binding-cells = <1>`（引数1 = slot）。behavior のメタデータで引数1の範囲を 0〜7 と申告し、Studio とアプリの通常のキー編集から `&rtm 3` のように割り当てられるようにする（qtrnmr も同じ理由でメタデータを付けている）。
- **step**: `{action: TAP | PRESS | RELEASE | PAUSE_FOR_RELEASE, binding{behavior_id, p1, p2}, wait_ms 0〜1000, tap_ms 0〜500}`。任意の behavior を呼べる。`PAUSE_FOR_RELEASE` 以降は、キーを離したときに実行する（v0.3 本体のマクロと同じ考え方 [behavior_macro.c L163-L182](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/behaviors/behavior_macro.c#L163-L182)）。
- **上限**: **8 slot × 32 step**（Kconfig `TOUCAN_MACRO_SLOTS` / `TOUCAN_MACRO_MAX_STEPS`）。さらに、キューに入れる件数（TAP=2、それ以外=1）を合計 **60 件以下** に制限する。既定キュー 64 件の範囲に収めるため。キューへの追加が失敗したらそこで止め、ログを残す。
- **書き込み**: `set_macro{slot, total, offset, steps[≤6], seq}` で6 step ずつ送る（読み出しの `get_macro` も1回6 step）。一時領域に集め、全部そろったら入れ替える。送信が途中で止まっても、元の内容は残る。
- **検証**: 自分自身（`rtm`）を step から呼ぶことを拒否する（再帰の防止）。各 binding は `zmk_behavior_validate_binding` で検証する。
- **保存**: settings キー `tcn/mac/<slot>` に `ver, n, steps[n]`（1 step 約 13 B、最大約 420 B）を入れる。他の機能と同じ save / discard にする。DT の既定値は持たない（現行キーマップにマクロはない）。
- **実行中の編集**: 押下時に step を behavior queue に**コピー**するので、すでにキューに入った分は旧内容のまま最後まで実行される。新しい内容は次の押下から効く。RAM の読み書きは mutex で守る。
- **RAM**: 8×32×12 B ≒ 3 KB、一時領域 400 B [推測]。

---

## 4. タッチパッド

### 4.1 現状の処理位置（コードから確定。実機の挙動は未確認）

| 処理 | 動く側 | 根拠 |
|---|---|---|
| Cirque のレジスタ設定（ADC 感度、反転、タップ関連） | 右 | [toucan_right.overlay L52-L71](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan_right.overlay#L52-L71)、初期化時にだけ書き込む [input_pinnacle.c L666-L794](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L666-L794) |
| 右→左への転送 | 右→左 | `glidepoint_split`（zmk,input-split）[input_split.c L18-L81](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_split.c#L18-L81) |
| `touch_processor`（タッチ中は `&mo 4`） | 左 | [toucan.dtsi L127-L140](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L127-L140) |
| `pointer_accel` と `zip_xy_scaler 3 4` | 左に定義されているが、**一度も実行されない（ソースで確定）** | §0.1 |
| スクロール（`scroller`: mapper → `zip_scroll_scaler 1 7` → 反転） | 左。レイヤー 1 か 2 が有効なとき | [toucan.dtsi L118-L125](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L118-L125) |
| `zip_gestures`（タップ・円形スクロール） | どちらでも**動いていない** | §0 の発見2 |

### 4.2 項目ごとの方針

「カーソルの速さ」としての感度は**左**（加速の `sensitivity` と XY 倍率）で変える。Cirque の「感度」は ADC の増幅（1x〜4x。指の検出の強さ）で、カーソル速度とは別物なので**右**で変える。

| 項目 | 適用する側 | 実行時に変える方法 | 保存 | 左→右の転送 |
|---|---|---|---|---|
| 加速（sensitivity, min/max-factor, speed-threshold/max, y-boost） | 左 | nuovotaka fork に検証付きの get / set を追加 | 左 `tcn/ptr` | 不要 |
| XY 倍率（現行 3/4） | 左 | `&zip_xy_scaler 3 4` を、本モジュールの実行時 scaler `&tcn_xy_scale`（既定 3/4）に置き換える | 左 `tcn/ptr` | 不要 |
| スクロール倍率（現行 1/7） | 左 | `&zip_scroll_scaler 1 7` を `&tcn_scroll_scale`（既定 1/7）に置き換える | 左 `tcn/ptr` | 不要 |
| Cirque ADC 感度（1x〜4x） | 右 | cirque fork に setter を追加 | 右 `tcn/cq`（左にも写しを保存） | **必要** |
| Cirque X/Y 反転 | 右 | 実行時には公開しない（取り付け向きで決まる値なので DT に固定）。必要になったら上と同じ経路で足す | — | — |
| タップ・円形スクロール（zip_gestures） | 左（Kconfig が central 側に依存 [src/Kconfig L4-L10](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/Kconfig#L4-L10)） | 入力経路を再設計したうえで、gestures fork を RAM 化して setter を追加（Phase 7。別承認） | 左 | 不要 |

**処理列の修正（ユーザー判断が必要）**: 加速と倍率を実際に効かせるには、`base` 子ノードを削除し、親の列を `&touch_processor &pointer_accel &tcn_xy_scale` にする（ほかの書き方を含む修正案と、有効にしたときの変化は §0.1）。そうすると、今の手触り（加速なし・倍率 1）から変わる。変えない場合は、効かない加速の設定をアプリに出さない。

### 4.3 左: 加速（nuovotaka fork の変更点）

- 設定は各インスタンスの静的 RAM（`static struct accel_config`）に置かれる。初期化時に検証に失敗すると、デバイスの初期化がエラーになる [main.c L33-L57, L103-L119](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/input_processor_accel_main.c#L33-L119)。公開された setter はない。
- 変更点:
  1. `include/drivers/input_processor_accel.h` に `struct accel_params`（DT と同じ単位、×1000）と `accel_get_params()` / `accel_set_params()` を追加する。
  2. `accel_set_params()` は、候補の値を**丸めずに**範囲と相互条件で検証する（§4.7）。さらに `accel_validate_config()` [accel_validation.c L13-L138](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/validation/accel_validation.c#L13-L138) に通し、両方通ったときだけ、spinlock の中で一度に差し替える（入力スレッドと RPC スレッドの競合を防ぐ）。差し替え時に `last_time_ms` と `recent_speed` を初期化する。
  3. 起動時に保存値を読んだら同じ検証を通し、失敗したら DT の値のまま起動してログを残す。範囲外の値で加速が丸ごと止まる既知の罠を、実行時変更の経路では起こさない。
  4. `acceleration-exponent` は今の計算では使われないので、アプリに出さない（§0 の発見3）。`min-factor` は 1000 未満にしても減速にはならないので、その意味をアプリに表示する（§4.7）。曲線の形を変えたい場合は、計算の修正を別の判断として扱う。

### 4.4 左: XY 倍率とスクロール倍率（実行時 scaler）

- 公式 scaler の引数（`3 4` など）は listener の `static const` 配列に入っていて、実行中は変えられない [input_listener.c L336-L394](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L336-L394)、[scaler.dtsi L25-L39](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/dts/input/processors/scaler.dtsi#L25-L39)。
- 本モジュールに `toucan,input-processor-runtime-scaler` を作る。プロパティは `type`、`codes`、`track-remainders`、`default-mul`、`default-div` で、倍率は RAM に置く（分子・分母を1つの `atomic_t` にまとめる）。計算は公式 scaler と同じ [input_processor_scaler.c L23-L58](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_processor_scaler.c#L23-L58)。余りは listener が持つ仕組みをそのまま使う。cormoran の runtime-input-processor も同じことができるが、custom-settings と main 系への依存があるので使わない。

### 4.5 右: Cirque ADC 感度と左→右の転送

- **cirque fork の変更点**（`fix/interrupt-deadlock-recovery` から新ブランチ）:
  1. `sensitivity` を const の config から `pinnacle_data` に移し、`pinnacle_get/set_sensitivity()` を公開する。
  2. setter は、DR 割り込みを止める → 既存の SPI・ワーク処理と同じ排他を取る → ADC 設定レジスタを読み書きして更新（既存の [L553-L575](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L553-L575) を使う）→ 割り込みを戻す。途中で失敗しても割り込みを必ず戻すよう、既存の早期 return の経路も直す。
  3. 増幅を変えたあとに再キャリブレーションが必要かは**不明**。ドライバには再キャリブレーションの関数がある（`pinnacle_force_recalibrate`、[L577〜](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L577)）。初期化処理と同じ順で呼び、実機で確かめる。
  4. 復帰時は shutdown ビットを戻すだけで、レジスタは保持される前提になっている [L796-L816](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L796-L816)。電源断から起動したときは、保存値を settings の読み込み後に適用する。
  - 割り込みデッドロックの修正（K_FOREVER の撤廃、z-idle のラッチ）は残し、setter も同じ排他の方針に従う。
- **転送**: v0.3 の公開 API `zmk_split_central_invoke_behavior(source, binding, event, state)` [central.h L35-L36](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/split/central.h#L35-L36) を左のモジュールから直接呼ぶ。右は受け取った名前で behavior を探して実行する [peripheral.c L27-L53](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/peripheral.c#L27-L53)。
  - 受信用の behavior `tpcfg`（`toucan,behavior-tp-config`）は**右の overlay にだけ**置く。左に登録しないので、Studio とアプリの behavior 一覧には出ない（一覧は登録済みの behavior をすべて返す [behavior_subsystem.c L19-L42](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/behavior_subsystem.c#L19-L42)）。
  - BLE で送れるのは、名前が最大8文字、`param1` と `param2` が各32ビット [service.h L11-L31](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/split/bluetooth/service.h#L11-L31)。`param1 = op(8) | key(8) | seq(16)`、`param2 = value` とする。op は `APPLY`（RAM のみ）、`PERSIST`（右で保存）、`RESET`。
  - 応答を返さない write-without-response なので [central.c L1063-L1066](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/central.c#L1041-L1071)、アプリ側で届いたかを確かめられない。そこで、左が持つ値を正とする。`get_cirque`・`set_cirque`・保存のたびに、左が右へ全項目を送り直す。右は `PERSIST` を受けたときだけ flash に書く。cormoran の split 中継（ACK を作れる）は split の差分が大きいので使わない。
- 左右とも settings は有効で、ZMK の `main()` で読み込まれる [main.c L22-L28](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/main.c#L22-L28)。

### 4.6 タップ・円形スクロール（zip_gestures）

- 設定は const の config に埋め込まれていて、setter も保存の仕組みもない [input_processor_gestures.c L65-L107](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/input_processor_gestures.c#L65-L107)。
- 円形スクロールには絶対座標が要る。いまの右は差分（REL）を送っている [README L49-L67](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/README.md#L49-L67)。また、この fork のタッチ判定は REL を早く打ち切る [touch_detection.c L14-L23](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/touch_detection.c#L14-L23)。タップ判定のタイマーが終了処理で取り消される疑いもある（調査での指摘。未確認）[tap_detection.c L69-L85](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/tap_detection.c#L69-L85)。
- このため、設定項目を出す前に「右から絶対座標を送り、左で gestures の後に ABS→REL 変換を置く」形を、実機で動くことを確かめながら別途設計する（過去に無反応になった経緯あり）。動いたら、fork の変更として次を入れる。DT の値を RAM にコピーする、setter で検証する、円形スクロールの事前計算（[circular_scroll.c L94-L116](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/circular_scroll.c#L94-L116)）をやり直す、途中のジェスチャーとタイマーを止める。
- それまでは `GetInfo` でこの機能を「なし」と申告し、アプリでは灰色にする。

### 4.7 値の検証範囲（範囲外はキーボード側で `OUT_OF_RANGE`。丸めない）

| 項目 | 単位 | 受け付ける範囲 | 根拠・注意 |
|---|---|---|---|
| accel sensitivity | ×1000 | 300〜1000 | 初期化時の丸め範囲と検証範囲はどちらも 300〜1500 [header L48-L71](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/include/drivers/input_processor_accel.h#L48-L71)。ただし `sensor-dpi=400` では計算時に 2 倍してから 500〜2000 に丸めるため [calc_level2 L23-L86](https://github.com/nuovotaka/zmk-pointing-acceleration-alpha/blob/bbf923916661c74eddc72b3db40b0dd1e3e43fec/src/input_processor_accel_calc_level2.c#L23-L86)、1000 を超える値は 1000 と同じ効き方になる。紛らわしいので受け付けるのは 1000 まで |
| max-factor | ×1000 | 1000〜3000、min-factor 以上 | 現行の 4000 は 3000 に丸められている |
| min-factor | ×1000 | 200〜1500、max-factor 以下 | 計算は `factor > 1000` のときだけ倍率をかけるので、1000 未満にしても 1.0 倍より遅くはならない（加速が始まる位置が少しずれるだけ）。アプリにはこの意味を表示する |
| speed-threshold | 推定速度 | 100〜2000、speed-max 未満 | 相互条件に違反すると検証エラー |
| speed-max | 推定速度 | 1000〜8000、speed-threshold より大 | |
| y-boost | ×1000 | 1000〜3000、10 刻み | 内部では (値−1000)/10 で持つので 1000 未満は表せない |
| acceleration-exponent / sensor-dpi | — | 公開しない | 計算で使われない / 400 に固定 |
| XY 倍率 | 分子/分母 | 分子 1〜8、分母 1〜8 | 公式 scaler は 0 除算や桁あふれを検証しない [scaler.c L23-L41](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_processor_scaler.c#L23-L41)。加速の入力は ±200 に丸められ、出力は最大で約 ±3600（2×3×3 倍）なので [推測。計算式から]、8 倍しても int16 に収まる |
| スクロール倍率 | 分子/分母 | 分子 1〜4、分母 1〜16 | 同上 |
| Cirque ADC 感度 | 列挙 | 0〜3（1x / 2x / 3x / 4x） | binding は列挙値だけ受け付け、未知の値は 1x にする [binding L15-L23](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/dts/bindings/input/cirque%2Cpinnacle-common.yaml#L15-L23)、[変換 L503-L516](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L503-L516) |
| tap timeout（Phase 7） | ms | 50〜255 | 格納は u8 [tap_detection.h L16-L20](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/tap_detection.h#L16-L20) |
| circular rim / 幅・高さ（Phase 7） | % / 座標 | rim 5〜50、幅・高さはドライバの ABS 尺度と同じ値 | 明示の検証がない。非正方形の扱いに不具合の疑い [circular_scroll.c L11-L25](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/circular_scroll.c#L11-L25) |

**試しと保存**: `set_pointer{params, persist=false}` は RAM だけに反映する（すぐ手触りが変わる）。保存するまで `pointer` に未保存の印が付く。`save{pointer}` で flash に書く。`discard` で保存済みの値に戻す。Cirque も同じで、試すときは `APPLY`、保存するときは `PERSIST` を右へ送る。

---

## 5. アプリ側

- **proto の置き場所**:
  - 独自 proto は `firmware/proto/toucan/studio.proto` を正本にする。ファームは nanopb で生成し（§1.5）、アプリは `build.rs` から `prost-build` で `../../firmware/proto` を読んで生成する。同じリポジトリなので、版がずれない。
  - `zmk.custom` の型（`custom.proto` と tag 100 を足した `studio.proto`）は、取り込んだ `zmk-studio-api` の側で生成する。
- **zmk-studio-api 0.6.1 の扱い**:
  - `StudioClient` は通信路を非公開で持ち、custom 要求を送る手段がない（呼び出しは core / behaviors / keymap だけ [client.rs L864-L910](https://github.com/srwi/zmk-studio-api/blob/7546c9d8fd78fcd5704efd53f2d96fc03d60e015/src/client.rs#L864-L910)、応答の照合も3種類と meta だけ [L1033-L1046](https://github.com/srwi/zmk-studio-api/blob/7546c9d8fd78fcd5704efd53f2d96fc03d60e015/src/client.rs#L1033-L1046)）。
  - そこで `studio/vendor/zmk-studio-api`（0.6.1 の写し、Apache-2.0）を `[patch.crates-io]` で差し替え、次の小さな差分を当てる。
    1. `proto/zmk/custom.proto` を追加し、`studio.proto` に tag 100 を足す（cormoran の proto と同じ内容）。`build.rs` の生成対象にも追加する。
    2. `subsystem_matches` に `(Custom, Custom)` を追加する。
    3. `list_custom_subsystems()` と `call_custom(index, payload) -> Vec<u8>` を追加する。`call_custom` は再送しない設定でも呼べるようにする。
  - 同じ BLE 接続の上で、標準の操作と独自の操作を順番に実行する。2本目の接続を開いて共有する方法は、書き込みが混ざるので採らない。
  - 上流（srwi）への提案は外部への公開にあたるので、承認を得てから行う。
- **機能検出**:
  1. 接続後に `list_custom_subsystems` を呼ぶ。`ClientError::Meta(RpcNotFound)` なら拡張なしと判定し、標準のキー編集だけを使う。
  2. `toucan__studio` があれば、その index で `get_info` を呼ぶ。返ってきた版と機能・上限・範囲で、同時押し・マクロ・タッチパッドの各画面を有効にする。
  3. ロック中は `UNLOCK_REQUIRED` を表示する（公式操作と同じ扱い）。
  - index はビルドによって変わりうるので、接続のたびに名前で引き直す（[custom.proto](https://github.com/cormoran/zmk-studio-messages/blob/89b81d2e587fce807b668dff2a6967a40beef421/proto/zmk/custom.proto#L21-L26) の注記）。
- **時間切れと再送**:
  - 現行の `studio/src/lib.rs` は `StudioClient::new` を使っており、呼び出し時間は既定の 3 秒になる（ローカルの `studio/src/lib.rs` L18-L25。未コミットの作業ファイルなので GitHub の URL はない）。BLE では `open_ble` と同じ 8 秒にそろえる [client.rs L1086-L1091](https://github.com/srwi/zmk-studio-api/blob/7546c9d8fd78fcd5704efd53f2d96fc03d60e015/src/client.rs#L1086-L1091)。
  - `BUSY` が返ったら 200 ms 待って最大5回まで再送する。
- **既存画面への影響**: 標準の要求と応答は変わらないので、キー割り当て画面はそのまま動く。「同時押し・マクロ・タッチパッド」の画面は `get_info` が申告した機能だけを有効にする（UI 仕様の「準備中」表示を置き換える）。

---

## 6. リスク

| # | リスク | 内容 | 対策・確認 |
|---|---|---|---|
| 1 | flash と RAM の空き | **不明**。CI ログは保持期限切れで取れず、成果物も残っていない（2026-11-24 に `gh` で確認）。容量は code 788 KB、settings 32 KB、RAM 256 KB [xiao_ble_common.dtsi L142-L173](https://github.com/zmkfirmware/zephyr/blob/dacab4875df72109b96cc8977547a0dc04875bcd/boards/arm/xiao_ble/xiao_ble_common.dtsi#L142-L173)。左は表示（LVGL）と、16 KB のスタック2本 [toucan_left.conf L36-L37](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan_left.conf#L36-L37) を持つ | Phase 0 で現行版をビルドし、リンカの「Memory region」を記録する。各段階で差分を記録する。増える量の見積もりは flash +20〜40 KB、RAM +8 KB [推測] |
| 2 | settings の容量 | 32 KB の NVS を、BLE のペアリング・キーマップ・behavior ID と共有する | 本設計で増えるのは最大でも約 5 KB（combo 1 KB、マクロ 3.4 KB、タッチパッド 100 B 未満）。1件は 4 KB の sector より小さい |
| 3 | BLE の大きな応答 | 27 B ずつ確認応答を待って送るので遅い。indication に失敗すると、システムワークキュー上で 200 ms×5 回待ち、そのデータを捨てる | 応答を 256 B 以下に分ける（§1.6）。c65b56c で送信を低優先度キューへ移す。止まる場合は、pite の 98e04a2 / 0163bec や cormoran の 494711c の形を v0.3 へ移すことを検討する（MTU 拡大は RAM を使う） |
| 4 | 受信リングの空き待ちで固まる | §1.6 の RX の項 | RX 256 / payload 192 にし、Phase 2 で「最大の要求を連続して送る」試験を行う |
| 5 | 二重送信 | 0.6.1 は応答がないと同じ要求を再送する | 冪等な要求にする（§1.6）。アプリの呼び出し時間を 8 秒にする |
| 6 | combo の編集とキー処理の競合 | 押下中に並びが変わると、離したときに誤動作する | システムワークキューで直列化し、押下中は `BUSY`。仮想位置は slot ID から作る（§2.3） |
| 7 | 仮想位置がずれる | `ZMK_COMBOS_LEN` を広げると、`touch_processor` などの仮想位置も動く | 1つのファームの中では一貫しているので害はない [推測]。位置を保存する仕組みは使っていない |
| 8 | レイヤー ID と並び順 | v0.3 の combo は並び順の位置で判定する（§2.1） | fork で ID 判定に直す。アプリは ID で扱う |
| 8b | キーマップ DT を書き換えたあと | DT の combo の順番が変わると、保存した上書きが別の combo に当たる | DT 定義の要約が一致しないレコードは捨てる（§2.6） |
| 9 | 右への転送が見えない | 応答がなく、右が切断中だと届かない | 左を正として毎回送り直す。右は保存した値で起動する。BLE の名前は8文字以内（`tpcfg`） |
| 10 | 手触りの変化 | 処理列を直すと、加速と 3/4 倍率が初めて効く | ユーザーが判断し、実機で比べる（§4.2） |
| 11 | 外部への依存 | nuovotaka の `main` を固定せずに追従している。cormoran の `89b81d2` が消える可能性 | fork で SHA を固定する。必要なら `zmk-studio-messages` を複製する |
| 12 | ロック | 独自 RPC はすべて SECURED。アイドル 600 秒で再びロックされる [Kconfig L22-L28](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/studio/Kconfig#L22-L28) | unlock コンボを保護する（§2.5）。アプリは `UNLOCK_REQUIRED` を案内する |
| 13 | 上流の更新 | v0.4 のリリース PR が open（[#3024](https://github.com/zmkfirmware/zmk/pull/3024)）。公式の実行時 combo は未マージ | 上げるときに combo の差分を当て直す。公式版が入れば移行する（項目の意味はそろえてある） |
| 14 | Cirque setter の排他 | デッドロック修正の排他方針と合わないと、また無反応になる | タッチしながら設定を変える試験と、スリープ・復帰の試験を、受け入れ条件にする |
| 15 | macOS の MTU / データ長 | 実際にいくつで接続しているか**不明** | 既存アプリで大きな `get_keymap` が通っているので、現状は動いている。Phase 2 で応答時間を測る |

---

## 7. 実装順序・完了条件・承認

各段階の共通確認: GitHub Actions で 左（studio snippet 付き）・右・`settings_reset` の3つがビルドできること。各ビルドの `.config` 出力で Kconfig が意図どおりになっていること（workflow の Kconfig 出力 [L128-L132](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/.github/workflows/build-user-config.yml#L128-L132)）。リンカの「Memory region」の値を記録すること。

| Phase | 内容 | 完了条件（CI） | 完了条件（実機） |
|---|---|---|---|
| 0 現状の固定 | 現行の `9edac0c` を再ビルドし、左右の UF2 を復旧用に保管する。加速が効いていないかを確かめる | ビルドが通る。flash と RAM の使用量を記録（2026-11-24: 左 FLASH 350,804 B / RAM 187,162 B、右 185,872 B / 65,236 B。run 45405206760） | 不要になった。加速が効いていないことはソースで確定した（§0.1） |
| 1 土台 | `takumibaya/zmk` fork、§1.3 の 1〜4、`config/west.yml` を差し替える | 3つのビルドが通る。ビルドログに `custom.proto` の生成が出る | 左だけ書き込む。公式 Studio で編集→保存→再起動して残る。既存アプリ（キー割り当て画面）が変更なしで動く。右は旧ファームのまま左右とも入力できる |
| 2 モジュールの骨組み | `zephyr/module.yml`、`firmware/`、`toucan__studio` の `get_info` / 保存系。アプリ側は vendor 差分と診断コマンド（`studio/src` の probe に `custom-list` / `info` を追加） | 右のビルドに RPC のコードが入っていない | Phase 0 の旧ファームに `ListCustomSubsystems` を送ると `RPC_NOT_FOUND`、新ファームでは `toucan__studio` が返る。ロック中は `get_info` が `UNLOCK_REQUIRED`、解除後に成功。最大長の要求を 100 回続けても止まらない。応答時間を記録 |
| 3 同時押し | fork の combo 差分と combo RPC、アプリ画面 | 32 slot で通る | DT の 15 件が一覧と一致。位置・binding・timeout・prior-idle・レイヤー・追加・削除ができる。unlock の変更と重複は拒否される。保存→再起動で残る。破棄と `reset_settings` で DT に戻る。押下中の編集は `BUSY`。ホームロウモッドと併用した打鍵で後退がない。右手側のキーを含む combo も動く |
| 4 マクロ | `&rtm` と macro RPC | 通る | キー編集で `&rtm 0` を割り当て、作成→実行→再起動して残る。上限を超えると拒否。実行中に編集しても暴走しない |
| 5 タッチパッド（左） | 処理列の修正（判断後）、nuovotaka fork、実行時 scaler | 通る | 範囲外（例: max-factor 4000）は拒否され、加速は止まらない。試しと保存が分かれている。レイヤー 0 / 1・2 / 4 で動作を確認。再起動で残る |
| 6 Cirque（右） | cirque fork の setter、右の `tpcfg`、左の送信 | 右ビルドに受信 behavior が入り、左には入らない | 感度を変えると手触りが変わる。右だけ再起動しても残る。切断→再接続後に送り直される。タッチしながら変えても固まらない。スリープ→復帰 |
| 7 ジェスチャー（別承認） | 入力経路の再設計と gestures fork | 通る | タップ・円形スクロールが実機で動き、無反応にならない（DB_Memory の罠を再現させない） |

**ユーザーの承認が必要な操作**

- GitHub での fork 作成: `takumibaya/zmk`（Phase 1）、`takumibaya/zmk-pointing-acceleration-alpha`（Phase 5）。任意で `takumibaya/zmk-studio-messages`。
- push: 各 fork と既存 fork（cirque、gestures）へのブランチの push、本リポジトリの作業ブランチへの push。push すると Actions が動く。`main` への取り込み。
- Actions の手動実行（Phase 0 の再ビルド）。
- キーボードへの書き込み（左・右の UF2）。特に `settings_reset` は、ペアリングと Studio での変更をすべて消すので、必要なときだけ行う。
- 実機の flash に保存する試験（Save）。リセットで戻せるが、ペアリングと同じ領域を使う。
- 上流（cormoran / srwi / ZMK / nuovotaka）への提案や PR。
