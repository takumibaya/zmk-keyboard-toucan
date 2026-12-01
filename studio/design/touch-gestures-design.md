# Toucan トラックパッド：タップクリックと外周スクロール

設計のみ。現在の SMOOTH カーソルを維持する。右は 9edac0c ビルド、左は 1ecc339 ビルドを基準とする。実機で確認した過去の結果と、ソースから分かることを分ける。

## 1. 現状の確定

### センサーのモードとタップ

- **現在は「センサーが絶対、出力が相対」**。右の `abs-rel-divisor = <1>` は Pinnacle の ABS_MODE ビットを立てる。6 バイトの絶対パケットを読み、前回との差を divisor で割り、`int8_t` に変換して相対出力する。センサー自身の相対モードではない。[右 DT](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan_right.overlay#L59-L78) ／ [モードと読出し](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L365-L428) ／ [分岐](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L481-L492) ／ [初期化](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L734-L771)
- **現行構成にはタッチからクリックを作る処理がない**。`no-taps` と `no-secondary-tap` は別の DT boolean。右 DT は両方とも指定しない。従って FEED_CFG2 の `DIS_TAP`、`DIS_SEC` は設定しない。しかしこれは現在の ABS_MODE で相対モード用のハードウェアタップが働くという意味ではない。`BTN_0/1/2` はパケットの primary/secondary/aux ビットの変化があったときだけ出る。現行実機で軽いタップがそのビットを立てるかは不明。少なくとも、ソフトウェアは軽いタップからそのビットやクリックを合成しない。[右 DT](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan_right.overlay#L59-L70) ／ [binding](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/dts/bindings/input/cirque,pinnacle-common.yaml#L11-L36) ／ [設定](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L734-L757) ／ [ボタン読出しと出力](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L255-L275) ／ [絶対パケットのボタン欄](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L376-L390)
- 現行 `pinnacle_send_rel` は Z>0 の最初の報告で `BTN_TOUCH=1` を出し、そのフレームの移動をゼロにする。接触中は `REL_X(sync=false)`、`REL_Y(sync=true)` を出す。接触後 Z=0 が連続 3 件に達すると `BTN_TOUCH=0` とゼロの相対ペアを出す。物理ボタンの変化も相対ペアで同期する。真のハードウェア相対モードは 3 バイトパケットを読み、ボタンと符号付き XY を同じ `pinnacle_send_rel` に渡すが、毎回 `last_z=1` とする。この経路では初回の TOUCH 押下を出しても、通常の読出しからは解放を作れない。ハードウェアタップのボタン出力だけを目的にモードを変えると、この差が問題になる。[相対出力](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L255-L317) ／ [Z-idle 定数](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L24-L28) ／ [真の相対読出し](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L430-L479)

### 左の listener と右の split

- 左の通常チェーンは `touch_processor → pointer_accel → tcn_xy_scale`。レイヤー 1/2 は既存のスクローラーを優先する。`touch_processor` は `EV_KEY/BTN_TOUCH` にだけ反応して `&mo 4` を押下・解放し、そのイベントを消費する。クリックではない。HID のマウスボタンに変わるのは `BTN_0` など。レイヤー上書きに `process-next` がなければ標準チェーンを飛ばすため、ジェスチャーの接触監視を標準チェーンの中だけには置かない。[左有効化](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/boards/shields/toucan/toucan_left.overlay#L48-L50) ／ [チェーン・SMOOTH](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/boards/shields/toucan/toucan.dtsi#L104-L152) ／ [上書き優先](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L204-L234) ／ [behavior processor](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_processor_behaviors.c#L32-L64)・[型の既定値](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_processor_behaviors.c#L75-L86) ／ [momentary layer](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/behaviors/behavior_momentary_layer.c#L39-L49) ／ [マウスボタン](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L123-L145)
- **左右とも `zip_gestures` は経路外**。左に `&zip_gestures` の設定が残っていても、listener の参照リストにない。右は `glidepoint_split.device = <&glidepoint>` だけで split processor はない。共通 DT の listener は既定で disabled。モジュールがビルドに含まれることと、イベントに適用することは別。[左リスト](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/boards/shields/toucan/toucan.dtsi#L110-L127) ／ [残っている設定](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/boards/shields/toucan/toucan.dtsi#L171-L182) ／ [右共通 DT](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan.dtsi#L103-L131) ／ [右 overlay](https://github.com/takumibaya/zmk-keyboard-toucan/blob/9edac0ce8264afdf92c034583675d6bd20a04532/boards/shields/toucan/toucan_right.overlay#L73-L78)

### ZMK v0.3 の BLE 転送

1. 右の `INPUT_CALLBACK_DEFINE` は指定デバイスの input event を受け取る。オプションのプロセッサーが CONTINUE 以外を返せば送らない。そうでなければ `reg/type/code/value/sync` を split に渡す。ABS、REL、`BTN_TOUCH` や他の KEY を種別で選別しない。[右側の取り込み](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_split.c#L45-L77)
2. BLE は対応する `reg` の特性に **イベントごとに 8 B** を notify する。packed の `type: uint8`、`code: uint16`、`value: uint32`、`sync: uint8`（0/1）。`reg` は特性の記述子にあり、通知本体には入らない。値は送出元の `int32_t` の 32 ビットを保持する。現行 ARM 左右で負の REL も保持される。ABS の 0〜1024 に狭める処理も、8/16 ビットへの値の切り詰めもない。[payload](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/include/zmk/split/bluetooth/service.h#L34-L39) ／ [特性と reg](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/service.c#L162-L177) ／ [通知](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/service.c#L315-L333)
3. 左は通知長と購読スロットを照合し、`reg/type/code/value/sync` をキューへ入れる。transport central が同じ `reg` の代理デバイスから `input_report(..., K_NO_WAIT)` で再発行する。型・コードで落とさない。ただし送信失敗、非待機キュー満杯、未知の `reg` は別問題。X/Y/TOUCH は同じ通知ではなく、ペアの原子性もない。**左 HID listener が未変換 ABS をマウス移動にしないことと、split が ABS を転送しないことは別**。[BLE 受信](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/central.c#L306-L345) ／ [central dispatch](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/central.c#L49-L54) ／ [再発行](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_split.c#L18-L39) ／ [ABS handler](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L123-L124)

## 2. 前回、無反応になった原因の推定

### 変更と前提

- ffce34f は右を `absolute-mode`、1024×1024 に設定し、左に `zip_gestures → zip_absolute_to_relative` を追加した。2722ddc は変換モジュールの rev を 4eec169 から 7d18ba7 に変更しただけ。a699ba1 は変換モジュール参照、左の 2 processor、右の ABS 出力指定を取り除き `abs-rel-divisor=<1>` に戻した。3 版間で `.conf` に差分はない。CI は 28630706857 失敗、28630832998 成功、28635071707 成功。実機の無反応と復旧は提供履歴による。CI 成功はイベント流通の証明ではない。[初回右 DT](https://github.com/takumibaya/zmk-keyboard-toucan/blob/ffce34fd6ca3407e5ff82333b345b8b0b0a11601/boards/shields/toucan/toucan_right.overlay#L59-L77) ／ [初回 rev](https://github.com/takumibaya/zmk-keyboard-toucan/blob/ffce34fd6ca3407e5ff82333b345b8b0b0a11601/config/west.yml#L25-L37) ／ [更新 rev](https://github.com/takumibaya/zmk-keyboard-toucan/blob/2722ddc1c93863419a070a76bf9b1c431e59cd3f/config/west.yml#L25-L37) ／ [前回の左チェーン](https://github.com/takumibaya/zmk-keyboard-toucan/blob/2722ddc1c93863419a070a76bf9b1c431e59cd3f/boards/shields/toucan/toucan.dtsi#L103-L142) ／ [復旧左](https://github.com/takumibaya/zmk-keyboard-toucan/blob/a699ba1cfb05253258c22e40883e0ad2d7f925e7/boards/shields/toucan/toucan.dtsi#L103-L129)・[右](https://github.com/takumibaya/zmk-keyboard-toucan/blob/a699ba1cfb05253258c22e40883e0ad2d7f925e7/boards/shields/toucan/toucan_right.overlay#L59-L78)・[manifest](https://github.com/takumibaya/zmk-keyboard-toucan/blob/a699ba1cfb05253258c22e40883e0ad2d7f925e7/config/west.yml#L25-L33) ／ [差分全体](https://github.com/takumibaya/zmk-keyboard-toucan/compare/ffce34fd6ca3407e5ff82333b345b8b0b0a11601...a699ba1cfb05253258c22e40883e0ad2d7f925e7)
- dbba66c で読むと、右の両構成とも同じ ABS_MODE ビットと 6 バイト読出しを使う。変わるのは **ドライバーの出力**。純 ABS 出力は Z>0 の時だけ clamp と正規化をして ABS_X/Y を出し、`BTN_TOUCH` も解放の同期フレームも出さない。Z-idle の設定自体は共通。相対出力側は `touch_active` と `>=3` で解放を一度だけ送る。Z-idle の 3+2 設定は欠落への余裕であり、すべての解放の到達を保証しない。[純 ABS](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L319-L428) ／ [相対解放](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L275-L316) ／ [初期化](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L686-L712)・[feed mode](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L751-L771)
- 既知の右デッドロック対策：SPI エラーや DR 未成立からの復帰時も status をクリアして割り込みを再許可する。input 出力を `K_NO_WAIT` にして workqueue が下流を無期限に待たないようにした。ERA のポーリングにも上限がある。いずれも欠落や実機の SPI 不調そのものを防ぐ保証ではない。[読出しエラー処理](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L395-L458) ／ [非待機出力](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L255-L316) ／ [割り込み callback](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L495-L501) ／ [ERA read](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L169-L186)・[write](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L230-L246)
- `zip_absolute_to_relative` 7d18ba7 は `POINTING && USB_DEVICE_HID` が必要。central 限定条件自体はないが、前回は左 listener に置いた。ABS X/Y の各初回は基準値を覚えるだけ。次から REL に書き換える。無入力タイマーの既定は 30 ms で、満了すると基準を捨てる。右の BLE-only 構成へのそのままの転用は前提にしない。[Kconfig](https://github.com/halfdane/zmk-input-processors/blob/7d18ba7af91e485bbd9febda150505fb38ce6d8a/drivers/input/Kconfig#L4-L14) ／ [変換と timeout](https://github.com/halfdane/zmk-input-processors/blob/7d18ba7af91e485bbd9febda150505fb38ce6d8a/drivers/input/input_processor_absolute_to_relative.c#L25-L85)
- `zip_gestures` 9a74193 は POINTING と「非 split または central」が前提。タップ出力も直接 HID。**相対入力だけでは、この版のタップも円弧スクロールも成立しない**。`touch_detection.c:20` の条件は実質 `event->type == INPUT_EV_REL`。REL は開始処理前に戻る。後段に REL_X/Y とのコード比較があってもこの分岐を通れない。BTN_TOUCH による押下・解放処理もなく、非 REL を選別せず X/Y 完成フラグを反転する。タップは接触開始からタイマーをかけ、終了扱いの後に HID を出す設計だが、同リビジョンの終了処理はそのタイマーをキャンセルする。正常順序では満了前に終了するとクリックの仕事も取り消し、先に満了すると接触中としてクリックしない。円弧開始は `!event->absolute` なら拒否し、中心からの距離と角度を絶対位置で計算する。[Kconfig](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/Kconfig#L4-L15) ／ [接触の復元](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/touch_detection.c#L14-L79) ／ [終了と cancel](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/touch_detection.c#L82-L100) ／ [タップ開始](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/tap_detection.c#L15-L39)・[出力条件](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/tap_detection.c#L69-L81) ／ [外周判定](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/circular_scroll.c#L10-L50)

### 原因候補（上から優先）

1. **[推測] 左に ABS は届いたが、安定して REL に変わらなかった。** 30 ms 以上の間隔が各ペアの前にあると、変換器は毎回初回と見なす。既存レイヤー 1/2 の上書きは標準変換経路そのものを飛ばせる。どちらも未変換 ABS が HID 移動にならないので説明力が高い。一方、通常レイヤーで連続する正常 ABS ペアはこの変換器で REL になる。USB HID 依存はビルド条件であり、CI が通った対象について単独で無反応の原因とは言えない。[変換器](https://github.com/halfdane/zmk-input-processors/blob/7d18ba7af91e485bbd9febda150505fb38ce6d8a/drivers/input/input_processor_absolute_to_relative.c#L25-L85) ／ [override](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L204-L234) ／ [ABS handler](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L123-L124)
2. **[推測] 前段のジェスチャー処理が入力を壊した。** この版はイベントの同期ではなく到来数の偶奇で XY を組み、ボタン混入や片軸欠落で崩れ得る。円弧中は Y 側を WHEEL に書き換えてから変換器へ渡す。旧設定は 1024×1024、rim 20。実装は `(width+height)*(percent/2)` を引くので 20480 を半径 512 から引いて `uint16_t` に折り返し、外周開始判定が壊れる。これはスクロールしないことの具体的な説明だが、カーソル停止の証明ではない。タップ待ちの移動抑制は前回 DT でコメントアウトされている。このリビジョンの NULL ガードと終了時の自己回復も考慮し、旧来の抑制ラッチを断定しない。[ペア処理と自己回復](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/touch_detection.c#L18-L100) ／ [円弧と閾値](https://github.com/takumibaya/zmk-input-gestures/blob/9a741933e9152ce72487afb6b82caf9c73e58fa6/src/circular_scroll.c#L55-L113) ／ [前回 DT](https://github.com/takumibaya/zmk-keyboard-toucan/blob/2722ddc1c93863419a070a76bf9b1c431e59cd3f/boards/shields/toucan/toucan.dtsi#L165-L176)
3. **[推測] 右から有効なサンプルが来なかった、または split で欠落した。** SPI/DR 初期化、Z=0 の連続、休止復帰、通知・キュー欠落、左右 UF2 の組合せは実機ログなしでは不明。`BTN_TOUCH` の消失は APL の非動作を説明するが、それだけで REL 変換が止まるわけではない。v0.3 に ABS/BTN を排除するフィルターがあるという説は §1 のコードで否定できる。[ABS 条件](https://github.com/takumibaya/cirque-input-module/blob/dbba66ce5654e884a598fdccc77901602db79f52/drivers/input/input_pinnacle.c#L319-L405) ／ [notify/queue](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/split/bluetooth/central.c#L306-L345)

前回は manifest がブランチ指定だったため、今回読んだ各固定 SHA と前回ビルドの依存 SHA が同一かは不明。原因を確定するには、前回ビルドの依存解決結果と実機の「右の DR/SPI/Z → 右 report → 左受信 → 左 processor 後の REL/HID」を突き合わせる必要がある。

## 3. 方式比較

RAM/Flash は増分。表中はすべて [推測] の設計予算で、実測ではない。表記は **RAM / Flash**。左の現行基準は提供値 199,836 B（256 KiB の約 76%）、Flash 365,440 B。追加スレッド・大型 FIFO は設けない。後のビルドで map と stack high-water、右の空き、notify 欠落率を確認する。

| 方式 | 絶対位置 | split の変更 | 右再書込 | 左の増分 | 右の増分 | 無反応リスクと戻し方 |
|---|---|---|---|---|---|---|
| A. 真の相対モードで Pinnacle ハードウェアタップ | 不要。外周スクロールは不可 | 形式変更なし | 要 | 0〜0.2 KiB / 0〜1 KiB | 0〜0.2 KiB / 0〜1 KiB | 中〜高。§1 の TOUCH 解放欠落と移動感の変化がある。右 `rollback-right.uf2`。現実装のまま採用しない |
| B. 右ドライバーでタップ・外周を認識し REL/BTN/TOUCH を送る | 右の内部だけ | 形式変更なし。設定を Studio 化するなら右へ別の制御経路 | 要 | 0.2〜0.8 KiB / 1〜4 KiB | 0.2〜0.8 KiB / 2〜6 KiB | 中。右の処理が詰まると左のバイパスだけでは救えない。右 `rollback-right.uf2`、左変更も戻すなら `test-left-v3.uf2` |
| C. 右を純 ABS 出力にし左で判定・差分変換（旧方式の系統） | 要 | 形式変更なし。ただし TOUCH を別途補う必要 | 要 | 0.5〜1.5 KiB / 3〜8 KiB | 0〜0.2 KiB / 0〜1 KiB | 高。変換ミスが即カーソル停止。左右を基準 UF2 に戻す |
| D. REL + BTN_TOUCH のまま左でタップと曲がり認識 | 不要。外周と中央の同形軌跡を区別できない | 不要 | **不要** | 0.2〜0.8 KiB / 2〜5 KiB | 0 / 0 | 低〜中。隣接移動ベクトルの外積・内積から旋回を判定できるが誤スクロールのおそれ。左だけ `test-left-v3.uf2` |
| **E. 右の現行相対出力を残し、左へ絶対位置を補助送信** | 外周判定だけに必要。タップは不要 | **形式変更なし**。同じ reg に補助イベント 1 件を追加 | **真の外周には要**。タップだけなら不要 | 0.4〜1.2 KiB / 3〜7 KiB | 0.1〜0.3 KiB / 0.5〜2 KiB | 低〜中。主経路には変換器を入れないが、BLE 帯域に注意。左で即無効化し、帯域悪化なら右 `rollback-right.uf2` |

根拠は §1 の REL/BTN と ABS の出力分離、8 B の透過転送、§2 の central 制約。B は既存 `zip_gestures` の右移植ではなく独自判定。D の「外周が分からない」は、任意の軌跡を平行移動しても相対差分が同じという幾何上の制約。

## 4. 推奨案と Studio 設定

**推奨は E。タップ単独なら D のタップ部分で完結する。** 右の物理モード、sensitivity、`abs-rel-divisor`、XY の符号と同期、左の SMOOTH と倍率は変更しない。既存 `zip_gestures` と ABS→REL 変換器は追加しない。

- **右の補助出力**：現在読めている Z>0 の絶対サンプルから、XY を 0〜1024 に正規化する。既存 REL 出力は先に非待機で投入し、同サンプルの補助座標を後から 1 件だけ送る。専用 `EV_ABS` コード（候補 `0x7F00`、Toucan 内で予約）を使い、各軸を 11 ビットで単一 `value = x | (y << 11)` に格納。`sync=false`。既存 HID listener は ABS を無視し、余分な同期も起こさない（§1）。1 件当たり 8 B の追加であり、通常の X/Y 2 通知に対して最大 50% の通知数増。初回の有効座標を優先し、2 件目以降は実測に合わせてレートを制限する。副データが無い右でも動く設計にする。
- **左の受け口**：`glidepoint_split` から既存 listener に渡す前に一か所で判定する。例：専用 input proxy が絶対補助イベントだけ取り込み、残りを listener 用デバイスへ転送する。既存のレイヤー上書きより前で判定する。追加キューへの再投入が必要な実装を選ぶ場合は、遅延と欠落を実測して採否を決める。モード無効時は元イベントの型・値・順序・同期を変えない。TOUCH は加工せず渡す。レイヤー 1/2 のスクローラーを優先し、途中で入れば円弧を終了する。APL は実際に転送した押下にだけ対応する解放を追跡し、レイヤー切替・タイムアウト時の置き去りを防ぐ（§1 の processor 順序に注意）。
- **タップ**：`BTN_TOUCH` の押下で開始、解放時の左側単調時計差と加速前の累積 `|dx|+|dy|` で判定。単なる終点の変位で判定しない。候補中もカーソルを通す。長押し、規定量を超えた移動、補助フレーム異常、切断、接触中の設定変更、円弧確定時はクリックしない。許可時は同じ listener 経由で `BTN_0=1` と `BTN_0=0` を**別々の同期**で送る。既存の物理ボタン保持を上書きしない。既存の BTN_0 エッジと重複させないため、実機でパケット由来のタップがある個体では片方だけを採用する。Z-idle の終端遅延と split の揺れ込みでタップ時間を校正する。根拠：[クリック同期](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L282-L322)、§1 の相対フレーム。
- **外周**：初回座標が中心から見た外周帯にある接触だけを候補とする。中心・軸の尺度は実機で合わせる。半径二乗で判定し、中心からの連続角度差を ±180° に折り返す。候補中はカーソルを通し、同じ向きの累積角が閾値に達した後だけ、その接触の REL X/Y を抑えて `REL_WHEEL,sync=true` にする。閾値以前の移動やホイールは後から再生しない。確定後は内側への逸脱、座標欠落、角度の飛び、解放で解除し、その接触では再開しない。0 ステップでも既存ボタンの同期を飲み込まない。角度・感度計算は有界の固定小数点と小さな剰余で処理する。ホイール型の根拠：[REL dispatcher](https://github.com/zmkfirmware/zmk/blob/edf5c0814fd3ea202e43aad2d68fd32e882a518c/app/src/pointing/input_listener.c#L96-L121)。
  補助座標は REL ペアの後に到着するため、確定・解除は次の REL フレームに適用する。REL を待たせたり、補助座標と同一サンプルだと仮定したりしない。X を処理する時点でそのフレームの直通／抑制を固定し、Y まで切り替えない。欠落時も BTN の同期を維持するため、抑制中は REL X/Y を削除せず値をゼロにする。ホイールは別の同期イベントで送る。

| Studio 項目 | 提案値・意味 |
|---|---|
| タップ ON/OFF | 初期 OFF。単独で有効化可能 |
| タップ時間 | 60〜350 ms、仮初期 150 ms。ドライバーの解放遅延込み |
| 移動許容 | 0〜255 の加速前相対カウント、仮初期 8。距離の累積 |
| 円弧 ON/OFF | 初期 OFF。補助座標を観測するまで「未検出」と表示。OFF は即時反映 |
| 外周幅・開始角 | 半径の 5〜40%、仮初期 20%。累積開始角 5〜90°、仮初期 15° |
| 感度・方向 | 90° あたり 1〜32 ステップ、仮初期 6。時計回りの上下を切替。実機で符号を検証 |

RPC は左で完結する。`Request.get_touch_gesture_settings=33`、`set_touch_gesture_settings=34`、`Response.touch_gesture_settings=32` を新設する。上記 8 項目は bool 3、uint32 5。応答に `rim_samples_seen` の bool を 1 個加える。これは接続中に観測した有効サンプルの有無であり、右ファームの版を断定するフラグではない。set は全項目を一度に検証・反映し、応答で現在値を返す。設定は左の既存 save/discard/defaults に新 feature bit `8` で統合する。`Info` に詳細メッセージを足さず、既存の feature mask と `protocol_version=3` だけを使う。新アプリは v2 ではジェスチャー UI を隠し、既存操作を残す。既存アプリが v3 をどう扱うかは実装前に確認する。現行フィールド・予約番号：[Feature](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/firmware/proto/toucan/studio.proto#L25-L31) ／ [Request/Response/Info](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/firmware/proto/toucan/studio.proto#L65-L118) ／ [version 定数](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/firmware/include/toucan/studio_rpc.h#L20-L24)。

9 個のフィールドを内部タグ 1〜9 とすれば、型上限で応答本体は 4×2 + 5×6 = 38 B。oneof 3 B と既存 envelope 最大 21 B を足して **62 B 以下**（提示範囲では同じ envelope 予算込みで 44 B 以下）。set 内側の Request は最大 39 B。256 B は応答フレーム全体の制約で、別の Request 上限もある。nanopb 生成サイズの両方を既存の `BUILD_ASSERT` で確認する。右への設定 RPC やプロトコル更新は不要。**外周機能には右を一度再書込する。タップ単独なら左だけ。** [既存サイズ検査](https://github.com/takumibaya/zmk-keyboard-toucan/blob/1ecc3390c37eba3a3b5a1ab2f27c0a6118580f32/firmware/src/studio_rpc.c#L19-L33)

## 5. 安全策と実機試験

### フェイルオープン

- 左で接触中の入力が 250 ms（仮）途絶したら、タップを不成立にし、円弧の抑制・剰余・接触候補を解除する。転送済み TOUCH 押下が残る場合は同じ behavior 経路で一度だけ解放する。合成クリックの押下中なら自分が発生させたボタンだけ解放する。次の移動は直通。次の正常な TOUCH 開始までジェスチャーを再武装しない。座標だけの欠落にはより短い期限を設け、円弧だけを解除する。期限は実機サンプル間隔の測定後に固定する。
- 入力 callback と期限通知が同じ状態を競合更新しないよう、初期化・リセット・タイマー処理を一つの所有文脈で行う。未完のフレームはジェスチャーに使わない。補助座標は 1 点を原子的に受け、現在の接触の有効な時間窓だけで使用する。欠落から古い座標を推測しない。
- Studio の両 OFF と、接触レイヤーに依存しない物理キーの安全モードを用意する。物理スイッチは保存値より優先し、リセット保持で再起動後もオフから診断できる設計にする。右の座標通知による帯域悪化は左スイッチで治らないので右だけ戻す。
- 下流での抑制停止と上流の無音は別物。左 watchdog はイベントが戻ったときの直通を保証するためのもの。SPI/DR・BLE がイベントを供給しない場合、右の再接続／再起動または基準右 UF2 が必要。押下中の無音だけでセンサーを強制リセットしない。診断には右 SPI/DR/非待機失敗、左の REL/TOUCH/補助座標受信数と最後の HID 時刻を使う。無反応を一律に「ジェスチャーの故障」と扱わない。

### 段階別の UF2 と判定

既存基準は `firmware-builds/test-left-v3.uf2`（左）と `firmware-builds/rollback-right.uf2`（右）。新しい UF2 は §6 のとおり CI でビルド済み（書込みは未実施）。各段は前段の合格済み UF2・設定を前提とする。試験の OFF は設定を保存せず行い、基本経路が乱れた段は先へ進めない。

| 段階 | 一つだけ変えるもの／書込み | 1〜2 分での合格条件 | 失敗時の戻し先 |
|---|---|---|---|
| 0. 基準採取 | 書込みなし。現行左右 | 中心・端で低速/高速に 10 往復。キー入力と既存レイヤースクロールを確認。指を置いて離し APL が残らないこと、軽いタップで実際に BTN/HID が出るかを記録 | 左 `test-left-v3.uf2`、右 `rollback-right.uf2` が基準 |
| 1. 補助転送のみ | **右のみ** `gesture-01-right.uf2`。Cirque `drivers/input/input_pinnacle.c` の ABS→REL 経路に補助座標を追加。右 overlay の `<1>` を保持。現行左のまま | 10 往復を再試験。初動、低速/高速、APL と既存スクロールが基準と同じ。指を離してから短時間切断し、再接続後の最初の 3 スワイプで再開する。通常時に完全無反応が出れば不合格。左で補助座標が実際に届くことの計測は、左に計測口を足す段2で行う | **右** `rollback-right.uf2`。左は触らない |
| 2. タップのみ | **左のみ** `gesture-02-left.uf2`。`firmware/src/touch_gestures.c`（新規候補）と左 listener の接続・Studio 設定を追加。右は段1のまま、補助座標をタップ判定に使わない | ON で軽いタップ 10 回が各 1 クリック。長押し・短いドラッグ・連続カーソル移動では誤クリックなし。物理キーで OFF 後すぐカーソルが動く。押下中に右を切断しても規定期限で状態を解除し、再接続の最初の 3 スワイプが通る。基準右にしても同じタップ判定が動く | **左** `test-left-v3.uf2`。右を戻して互換確認した場合だけ `gesture-01-right.uf2` に戻す |
| 3. 外周スクロールのみ | **左のみ** `gesture-03-left.uf2`（修正版 `gesture-03b-left.uf2`）。同じ左モジュールに座標と WHEEL の判定を追加、右は段1のまま | 外周を両方向に 3 周ずつ。向きが反転し、中央の円と通常のドラッグはカーソルのまま。**外周 ON（幅 40%）でも、中央と外周の軽いタップがどちらも 1 クリックになる**。離した直後の 1 スワイプ、手動 OFF 直後、円弧中の右切断後の再接続でカーソル復帰。物理ボタンや APL が残らない。両 OFF で段0相当 | **左** `gesture-02-left.uf2`。帯域・右無音が残る場合は別途 **右** `rollback-right.uf2`。完全撤退なら左も `test-left-v3.uf2` |

**ユーザーの判断点**：真の外周のための右再書込を選ぶか（不要ならタップのみ。曲がり検出は外周の代用にはしない）。タップの許容時間・移動量、外周幅・開始角、感度・方向、安全キーの位置を選ぶ。

**実機でしか分からない点**：現行タップのボタンビット、Z-idle 遅延と取りこぼし・APL 解放、座標の有効外周・向き、サンプリング間隔と追加 notify の欠落・遅延、誤タップ・誤スクロールと SMOOTH の体感、切断・休止復帰後の復旧、前回停止が右出力・split・左処理のどこから始まったか。RAM/Flash 増分は実機の推定でなくビルド map で確認し、stack 使用量は実機で確認する。

## 6. 実装結果（2026-11-25）

書込みは未実施。UF2・SHA256・CI run は作業報告を正とする。

### 構成とコミット

- 設定リポジトリ `takumibaya/zmk-keyboard-toucan` ブランチ `feat/touch-gestures`（1ecc339 から）。段1 = `c3a1486`（その前の `2315fa3` は段1の初版）、段2 = `ae3685d`（`fcb0353` は段2の初版。どちらも書き込まない）、段3 = `a7cb33a`。
- Cirque `takumibaya/cirque-input-module` ブランチ `toucan/aux-abs` = `ae8087c`（dbba66c + `e05b376` 補助座標 + `ae8087c` 変化時のみ送信）。`config/west.yml` で SHA 固定。
- 補助コード `TOUCAN_AUX_ABS_CODE 0x7F00` と `&tgs` の引数は `firmware/include/dt-bindings/toucan/touch_gestures.h`。

### 右（段1）

- 右 DT: `aux-abs-code = <TOUCAN_AUX_ABS_CODE>`、`aux-abs-interval-ms = <20>`、`aux-abs-on-change`。未指定なら dbba66c と同じ出力。
- abs-rel モードの Z>0 サンプルで、従来どおりの REL フレームの後に `EV_ABS 0x7F00`、`value = x | (y << 11)`（absolute-mode と同じ clamp/scale で 0〜1024）、`sync=false` を 1 件だけ送る。接触の最初のサンプルは必ず送る。以降は 20 ms 以上空き、かつ最後に送った値から変わったときだけ。キュー満杯で送れなければ次のサンプルで再判定。Z=0 では送らない。純 ABS の clamp/scale は共通関数へ切り出しただけ。

### 左（段2・段3）

- 経路: `glidepoint_split → tcn_gestures（toucan,input-gestures）→ glidepoint_listener`。入力スレッド上で listener を同期的に呼ぶ（入力キューへ再投入しない）。両 OFF では全イベントを型・値・順序・同期そのままで渡す。補助座標は常にここで取り込み、listener には渡さない。
- タップ（段2）: BTN_TOUCH 押下〜解放（左時計）≤ tap_ms、加速前の |dx|+|dy| 累積 ≤ tap_move で `&mkp LCLK` を押下、30 ms 後に解放（システム workqueue）。候補中もカーソルは動く。パッド自身のボタン（BTN_0 など）、不正な補助座標、接触中の設定変更（Studio・キー）、外周確定で不成立。HID ボタンは参照カウントなので物理 `&mkp LCLK` の保持を上書きしない。
- 外周（段3）: 中心 (512,512)、半径 512。最初の補助座標が帯（半径 ≥ (100 − rim_width)%）にある接触だけが候補。一方向の累積角が rim_start_deg に達したら、次の REL_X から REL_X/REL_Y を値 0 で（同期は保ったまま）渡し、補助座標ごとの角度差を `REL_WHEEL`（90° あたり rim_steps、時計回り＝下、rim_reverse で反転）にして専用の wheel 出力（処理器なしの listener）へ出す。解除: 帯の解除半径（内径 − (512 − 内径)/2、幅 20% で 409→358）より内側、1 サンプル 90° 超の角度差、指が動いているのに補助座標が 100 ms 来ない（静止中は来ないのが正常で解除しない）、スクローラー層（1/2）、不正な補助座標、解放。その接触では再開しない。角度は 8 分割と atan 近似の固定小数点（誤差 0.25° 未満）。
- フェイルオープン: 判定中の接触に入力が 250 ms 来なければ、その接触を打ち切り、転送済みの BTN_TOUCH 押下を右と同じ形（BTN_TOUCH 0、REL 0/0 同期）で一度だけ解放し、遅れて届いた本物の解放は捨てる。次の正常な押下まで再武装しない。期限はタイマーから入力キューへ目印イベントを送り、状態は入力スレッドだけが変える。
- BLE central の受信キュー `CONFIG_ZMK_SPLIT_BLE_CENTRAL_POSITION_QUEUE_SIZE` を 5→16（キー位置と共用。補助座標の通知増への余裕）。

### オン/オフキー

- `&tgs`（Studio 表示名「Touch Gestures」、引数 Toggle/On/Off）。On は組み込まれた全ジェスチャー（段2はタップ、段3はタップと外周）を現在の数値（未編集なら既定値）で ON、Off は全 OFF、Toggle はどれか ON なら全 OFF、全 OFF なら全 ON。Studio の設定と同じ tap/rim を「現在値」と「保存値」の両方で書き換え、その場で保存する（再起動後も同じ。他の未保存の編集は未保存のまま）。アプリなしで段2/3の ON/OFF 試験ができる。
- 既定の位置: SET レイヤーの position 30（BASE の G、右手下段のいちばん内側）。押し方: 左手の外側中段キー（position 12、BASE の `&mo SET`。右手側 position 23 でも可）を押したまま G を押すたびに ON/OFF が切り替わる。
- Studio で SET の position 30 を変更・保存したことがあると、その保存値が優先されこの既定は出ない。その場合は Studio で当該位置に「Touch Gestures / Toggle」を割り当てる。

### Studio RPC（protocol_version 3、追加のみ）

v2 のタグ・型・サイズは変更なし。`Feature.FEATURE_GESTURE = 8`（Info.features、save/discard/restore_defaults の mask、公式 reset_settings に含む）。

```proto
// Request: get_touch_gesture_settings = 33 (Empty), set_touch_gesture_settings = 34, get_touch_gesture_info = 35 (Empty)
// Response: touch_gesture_settings = 32 (TouchGestures), touch_gesture_info = 33 (TouchGestureInfo)
message TouchGestureInfo {
  bool tap = 1; bool rim = 2;              // 組み込み有無（段2: rim=false）
  Range tap_ms = 3; Range tap_move = 4;    // 60..350, 0..255
  Range rim_width = 5; Range rim_start_deg = 6; Range rim_steps = 7;  // 5..40, 5..90, 1..32（rim のときだけ）
  uint32 switch_behavior_id = 8;           // &tgs の local id
}
message TouchGestureParams {
  bool tap = 1; uint32 tap_ms = 2; uint32 tap_move = 3;
  bool rim = 4; uint32 rim_width = 5; uint32 rim_start_deg = 6; uint32 rim_steps = 7; bool rim_reverse = 8;
}
message TouchGestures { TouchGestureParams current = 1; TouchGestureParams saved = 2; bool unsaved = 3; bool rim_samples_seen = 4; }
message SetTouchGestureRequest { TouchGestureParams params = 1; }
```

- 既定値: tap off、tap_ms 150、tap_move 8、rim off、rim_width 20、rim_start_deg 15、rim_steps 6、rim_reverse off（左 DT で変更可）。
- set は全項目の置き換え。先に全項目を検査し、範囲外は `OUT_OF_RANGE` と TouchGestureParams のフィールド番号、外周未対応で rim=true は `NOT_SUPPORTED` field 4、params なしは `INVALID`。クランプしない。エラー時は何も変えない。同じ要求は同じ結果。外周未対応の版では rim の数値は現在値のまま。
- 保存は `tcn/gst` の版付きレコード（version 1、12 B）。不正・版違いは無視して既定値。外周未対応の版が外周 ON の保存値を読むと rim だけ OFF にしてタップ設定を残す。
- `rim_samples_seen` は「最新の接触（現在または直前）に補助座標が来たか」。
- 既存アプリは版 1〜2 しか受け付けない（`studio/app/src/rpc.rs:27` の `PROTOCOL_VERSION = 2`、`:251` の範囲判定）。段2/3 の左ではアプリの拡張ページ（同時押し・マクロ・タッチパッド）が版エラーになる。アプリは 3 を受け付ける変更が必要。公式のキーマップ編集は影響なし。

### 設計からの変更点

1. クリックは「同じ listener の BTN_0」ではなく ZMK の `&mkp LCLK`（mkp の listener 経由）。別同期・参照カウントは同じ。
2. 外周の WHEEL はカーソル listener ではなく専用の wheel 出力へ。カーソル listener の加速（STANDARD 曲線）が REL_WHEEL を拡大するため。
3. 範囲は Info ではなく `get_touch_gesture_info`(35)。応答は Pointer と同じ current/saved/unsaved 形式。開始角（rim_start_deg）を含む 8 項目。
4. 安全キーは別状態で上書きせず、Studio と同じ tap/rim を書き換えて即保存（キーだけで ON/OFF でき、表示と保存が一致）。
5. パッド自身のボタンエッジが接触中に来たら合成クリックしない（「片方だけを採用」を自動化）。
6. 右の補助座標は 20 ms 間隔に加えて変化時のみ。それに合わせ、左の「座標だけの欠落」は「指が動いたのに補助座標が 100 ms 来ない」と定義（静止中は欠落扱いしない）。
7. タップはスクローラー層でも有効（スクローラー層では元々 APL が切り替わらない。基準と同じ）。外周はスクローラーを優先。
8. `rim_samples_seen` は接続単位ではなく接触単位（ZMK v0.3 の central には周辺機の接続イベントがない）。
9. BLE central 受信キュー 5→16 を追加。
10. 段1・段2 は初版（2315fa3 / fcb0353）の後に修正版（c3a1486 / ae3685d）を積んだ。初版の UF2 は使わない。

### 03b/03c の判定順序と既定値

- 押下直後は未確定で、REL はそのまま通す。加速前の接触開始点からの最大変位 `|Σdx|+|Σdy|` が **44 カウントを超えた後**、次の有効な補助座標が帯にあれば外周候補にする。未確定のまま解放し、最大変位が 44 以下・押下から解放まで 170 ms 以下ならタップ。ホストの ±2 カウント／0.6 mm／30 ms 遅延モデルではタップ 100%、2〜5 mm ドラッグの誤クリック 0%。
- 03c は既定 **幅 15%・開始 35°・4 ステップ/90°**。開始は設定角と 35° の大きい方。楕円正規化した弦（半径単位 512 に対して長さ 40 以上）で、半径方向成分が接線方向の 1/3 以下・半径二乗の最大値が最小値の 125% 以下を確認。弦の中点が中心回りに約 23.3° 以上進み、進行方向も同符号にその角度の 15/16 以上回ったときだけ確定する。次の REL フレームから抑制し、内径ヒステリシスと終了条件は継承する。
- 補助座標の初期校正は中心 `(520,505)`、半軸 `(380,480)`。同じ接触内の連続した 2 点が裏付けた外側の値だけへ範囲を広げ、次の接触から使う。保存 `tcn/gst` は **version 2**。旧版は警告して無視し、両ジェスチャー OFF と DT 既定値から再開する。RPC の範囲・タグは変えない。開始角を 35° 未満にしても弧の確認は省略しない。

| ホスト再生 | 03b 既定 | 03b 40%/5°/30 | 03c 既定・40%/5°/30 |
|---|---:|---:|---:|
| 外周近くの直線 | 60/448 | 384/448 | 0/448 |
| 外周近くの曲線・外周から離れる軌跡 | 12/224 | 224/224 | 0/224 |
| 外周と中央の間の直線 | 0/96 | 32/96 | 0/96 |
| 全面の直線・緩い曲線 | 14/2400 | 853/2400 | 0/2400 |
| 起動直後、到達範囲 ±15/25% | 10/120 | 52/120 | 0/120 |

誤判定はホイール出力または REL 抑制で数えた。03c 既定の外周回転は 0.25／1／2 周/s で各 16/16、初回ホイールの中央値は 740 ms／66.6°、200 ms／72°、120 ms／86.4°。ホストのモデルであり、実機での成功率ではない。

### 滑らかさの低下（段2以降、ジェスチャー OFF でも）

- ホスト（native_posix、100 Hz、補助座標あり）：v3 と段2 OFF のカーソルレポート 754 件が時刻・値まで一致した。入力から HID までの遅れは 0（0.1 ms 刻み）、間隔は 10 ms で、欠落・結合はない。段2 ON もクリックを除いて一致した。
- 受信キュー 5→16 は 02b/03b で 5 に戻したが、実機で改善しなかった。キューは主因ではない。
- 静的比較（v3 と 03b の zmk.elf）：浮動小数・libm 関数は v3 と同じ集合で、新規はない。カーソル listener と加速処理の関数はサイズも同じ。常時通る新規処理は source_event（全経路で 592 命令）だけ。OFF 時に通るのは原子読み・時刻取得・分岐・listener 呼び出しで、k_work・k_timer・ロック・設定書込・ログはない。推定 1 イベント数 µs、300 イベント/s で CPU 0.2% 未満。
- 実機の切り分け（順に）：
  1. アプリを閉じ、右は gesture-01-right のまま、test-left-v3 と gesture-03c-left（OFF）を同じ場所・同じ操作で 1 分ずつ比べる。差がなければ、以前の差は条件（アプリ接続中の通信、保存済みのポインター設定など）による。
  2. v3 の方が滑らかなら、gesture-03c-nochain-left（ジェスチャーをイベント経路から外しただけで、他は同一）で同じ比較をする。v3 と同じならイベント経路の処理が原因。03c と同じなら、それ以外の常時要素（プロトコル 3 とアプリ、設定、キーマップ）が原因。
- USB ログ版は使わない：USB 接続中は HID が USB 経由になり、BLE の経路・タイミングと比べられない。

### split リンクの負荷（推定）

- 1 イベント = 1 notify、ペイロード 8 B（type 1、code 2、value 4、sync 1）。暗号化リンク・1M PHY の空中では L2CAP 4 B + ATT 3 B + LL ヘッダー 2 B + MIC 4 B + プリアンブル/アドレス/CRC 8 B を足して約 29 B（約 0.23 ms）、加えて central の空 PDU。複数 notify は 1 つの PDU にまとまらない。
- Pinnacle の報告は既定 100 サンプル/秒（ドライバーは SAMPLE を設定しない）。ABS モードでは指がある間は毎サンプル送る。
- 従来: 1 サンプル 2 イベント（REL_X、REL_Y）= 16 B、200 notify/s、1.6 KB/s（空中約 5.8 KB/s）。接触の開始・終了に BTN_TOUCH を +1。
- 補助座標を毎サンプル送る場合: 3 イベント、300 notify/s（+50%）。
- 採用値（20 ms + 変化時のみ）: 動いている間は最大 250 notify/s（+25%、2.0 KB/s）、指を置いて止めている間は増加 0（接触ごとに最初の 1 件だけ）。ホスト試験の同じスクリプトで、20 ms のみ 23 件 → 変化時のみ併用 19 件。
- 段1では左が基準のまま（受信キュー 5、キー位置と共用）なので、キー入力の取りこぼし・遅延の有無を段1の合格条件に加える。

### 段1の追加合格条件（1〜2 分）

右手でカーソルを動かしながら左手で文章を速く打つ（30 秒）。右手の指をパッドに置いたまま（APL）左右のキーを打つ（30 秒）。パッド操作の直後に右手側のキーを連打する（30 秒）。文字の取りこぼし・二重入力・遅れ、キーの押しっぱなし、カーソルの飛び・停止が一度もないこと。迷ったら基準（`rollback-right.uf2`）で同じ操作をして比べる。

### cormoran c65b56c（Studio BLE TX を低優先度 workqueue へ）を入れるべき条件

現行 fork（5419eb5）では Studio の BLE 応答送信（`gatt_rpc_transport.c` の notify_tx_work）がシステム workqueue で動き、indicate に失敗すると 200 ms の `k_sleep` を最大 5 回繰り返す。その間、同じ workqueue の split 受信（キー位置・トラックパッド）とキー処理が止まり、受信キュー（基準 5、段2/3 は 16）があふれると入力を失う。次のどれかが出たら導入を検討する。Bluetooth でアプリ接続中（読込・保存・編集の最中）だけキーの遅れ・取りこぼしやカーソルの停止が起きる。左のログに `Failed to notify the response` が出る。アプリの操作がトラックパッドや打鍵の最中にだけタイムアウトする。USB 接続の Studio では関係しない。本作業では入れていない（ユーザー判断）。

### ホスト試験（native_posix_64）

- 右: Pinnacle SPI エミュレーターで dbba66c と新ドライバーに同じパケット列を与え、補助座標を除く REL/BTN/TOUCH が時刻・順序・値・同期まで一致。補助座標の位置・値・20 ms・変化時のみ・接触開始の免除も検証（5 変種）。
- 左の基準（1ecc339）: 補助座標あり／なしで HID・レイヤー列が一致。
- 段2・段3: タップ判定（短タップ、150/151 ms、長押し、移動 8/9、パッドのボタン、不正座標、キー、タイムアウト復帰、静止 600 ms、スクローラー層）、外周判定（両方向、反転、中央の円、内側へのドラッグ、開始角未満、解除、座標欠落、静止中の継続、スクローラー層、角度の飛び、停止）、RPC（範囲・検査・保存・再起動・破棄・既定値・公式リセット・キー）。既存の同時押し・マクロ 70 項目、ポインター 45 項目も protocol 3 で合格。
