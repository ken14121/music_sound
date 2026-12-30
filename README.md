# music_sound

ブラウザの音楽、効果音、自分の声を混ぜて、DiscordなどのVCに流すWindows用アプリ(個人利用、開発中)。

- [仕様書](docs/spec.md)
- [受け入れ試験の手順](docs/acceptance-guide.md)
- [段階2の検証結果](docs/verification.md)
- [ライセンスの記録](docs/licenses.md)

## 開発

Windows 11、Rust、Node.jsが必要です。

```
cd app
npm ci
npm run tauri -- dev
```

音声処理のテストはLinuxでも動きます(`cargo test -p mix-core -p mix-engine -p mix-library`)。
