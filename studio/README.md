# Toucan Studio 通信確認

現在のファームウェアを変更せず、MacからBluetoothでレイヤー名を読み出す診断コマンド。キー割り当てや保存設定への書き込みは行わない。

初回はMacのBluetooth設定でToucanをペアリングし、接続しておく。Rust未導入なら `rustup` で最新のstableを入れる。コマンドはリポジトリ直下で実行する。

```sh
cargo run --locked --manifest-path studio/Cargo.toml -- discover
# 一列目のデバイスIDをそのまま引用符の中に貼り付ける
cargo run --locked --manifest-path studio/Cargo.toml -- status '<device-id>'
cargo run --locked --manifest-path studio/Cargo.toml -- layers '<device-id>'
cargo run --locked --manifest-path studio/Cargo.toml -- layout '<device-id>'
```

`/Volumes/projects` などの共有フォルダで `could not create session directory lock file` が出たら、同じ端末で `export CARGO_TARGET_DIR="$HOME/Library/Caches/toucan-studio-target"` を実行してから、上のコマンドをやり直す。ソースは共有フォルダのままでよい。

`discover` で見つからない場合は、macOSの「システム設定 → プライバシーとセキュリティ → Bluetooth」で使用中の端末アプリの権限を確認する。権限を変更したら端末アプリを開き直す。

`UNLOCK_REQUIRED` はBluetoothで通信できているが、読み取りが拒否された状態。現行の `config/toucan.keymap` では、最上段の左端2キーと右端2キーを同時に押して解除する。解除直後にコマンドを再実行する。`layers` が成功すると、レイヤーIDと名前が1行ずつ出る。
`layout` はキーボードが返す物理レイアウトとキー座標を表示する。GPUI Kitの配置図を、実機が返す座標から組み立てられるか確認するために使う。

読み取りがタイムアウトしたら、`status` で Studio のロック状態だけを問い合わせる。これもタイムアウトする場合はロック状態を判定できない。
