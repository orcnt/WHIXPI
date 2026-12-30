# WHIXPI'ye Katkı Rehberi (`CONTRIBUTING.md`)

> **English summary:** WHIXPI welcomes focused, auditable pull requests. Keep changes zero-telemetry, zero-port, warning-free (`clippy -D warnings`), free of raw UI literals/CDNs, strictly MIT-compatible (no GPL/AGPL dependencies or committed model weights), and governed by [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) and [`AI_POLICY.md`](AI_POLICY.md).

Katkıda bulunduğunuz için teşekkürler. WHIXPI küçük, denetlenebilir ve güvenlik öncelikli değişiklikleri tercih eder.

## Önkoşullar

- **Rust `1.101+`** (`edition = "2024"`, `resolver = "3"`, `rustfmt` ve `clippy` bileşenleri)
- **Windows MSVC Derleme Araçları** (**Tauri v2** masaüstü derlemesi ve Windows güvenlik testleri için)
- **Node.js `22`** ve `npm` (`apps/whixpi-desktop` — **Svelte 5** + **Tailwind CSS v4** arayüzü için)
- İsteğe bağlı yerel denetim araçları: `cargo-deny`, `cargo-audit`

> **Tek Komutla Derleme (Windows):** Kaynak koddan doğrudan **Portable** veya **Setup (NSIS)** paketi üretmek için repo kökündeki `build.bat` dosyasına çift tıklayabilir veya PowerShell'de `.\build.ps1 -Target portable` (`setup` / `all`) çalıştırabilirsiniz. Resmi Microsoft MIT `onnxruntime.dll` otomatik indirilip SHA-256 ile doğrulanır. Windows'ta boşluk içeren bir dizindeyseniz isteğe bağlı olarak kabukta `$env:CARGO_TARGET_DIR = "C:\target\whixpi"` ayarlayabilirsiniz.

## Değişmez Mimari İlkeler

Bir PR kabul edilmeden önce aşağıdaki ilkeler korunmalıdır:

1. **Sıfır telemetri:** Analitik/çökme raporlama SDK'sı eklenmez; `ort` ortamında `with_telemetry(false)` korunur.
2. **Sıfır dinleme portu:** Yerel HTTP veya WebSocket sunucusu eklenmez; GUI (`serve-ipc`) ve MCP (`whixpi mcp`) yalnız `stdio` kullanır.
3. **Yetki yükseltme kilidi:** `security.toml` içindeki anahtarlar MCP veya `whixpi config set` üzerinden değiştirilemez.
4. **Sert Rust lint politikası:** Çalışma alanında `unsafe_code`, `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::todo` ve `clippy::dbg_macro` `deny` düzeyindedir.
5. **Arayüz hijyeni:** `.svelte` bileşenlerinde sabit UI metni, `{@html}` ve harici CDN / Google Fonts bağlantısı yasaktır (`apps/whixpi-desktop/scripts/check-no-literal-string.mjs` otomatik denetler).
6. **Git'te model ağırlığı ve tescilli ikili yok:** `.onnx`, `.onnx_data`, `.gguf`, `.safetensors`, `.bin`, `.pt`, `.pth`, `.pkl`, `.pickle`, `.ckpt`, `ffmpeg.exe`, `CUDA`/`DirectML` DLL'leri depoya commit edilmez.

## Lisans Politikası (Sıfır İstisna)

- **Yalnızca MIT-uyumlu bağımlılıklar:** `GPL`, `AGPL`, `SSPL`, `CPAL` veya kapalı kaynak kod/bağımlılık kabul edilmez (mevcut `x86_64-pc-windows-msvc` grafiği [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) içinde belgelenmiştir).
- **Yasaklı crate'ler (`deny.toml`):** `openssl-sys` (yerine `rustls`), `fs2` (yerine `fs4`) ve `file-rotate` (yerine `whixpi-log` `SanitizingRollingWriter`) eklenemez.
- **Yalnız `crates.io`:** `unknown-registry = "deny"`, `unknown-git = "deny"`, `wildcards = "deny"`.
- **Ağırlık commit'i yasak:** CI ([`.github/workflows/security.yml`](.github/workflows/security.yml)), depoda izlenen herhangi bir model ağırlığı veya pickle dosyasını otomatik reddeder.
- **Yapay zekâ destekli PR şeffaflığı:** Kod yazımında AI asistan kullanıldıysa [`AI_POLICY.md`](AI_POLICY.md) gereği araç ve kapsam PR açıklamasında belirtilmelidir.

## Kod Tabanı Değişiklik Haritası ("Nereden Başlarım?")

Hızlı yön bulmak için hangi değişikliğin hangi dosyada yaşadığı aşağıdadır (ayrıntılı mimari: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), yapay zekâ ajan kuralları: [`AGENTS.md`](AGENTS.md)):

| Değiştirmek İstediğiniz Alan | İlgili Dosyalar / Crate |
| :--- | :--- |
| Veri sözleşmeleri, içerik modları, ayar şemaları | `crates/whixpi-core/src/` |
| Transkripsiyon boru hattı, GPU+CPU eşzamanlı akış, sessizlik-duyarlı parça kesimi | `crates/whixpi-cli/src/pipeline.rs` |
| Motor seçimi (`QiTV`/`Bitig`/`Nizarcan`), ORT DLL politikası, dinamik CPU iş parçacığı | `crates/whixpi-cli/src/live_engine.rs` |
| `17` araçlı MCP sunucusu ve `6` güvenlik şalteri | `crates/whixpi-cli/src/mcp.rs`, `setup_ai.rs`, `integrations/skill/SKILL.md` |
| Model kataloğu ve yönetilen `whisper.cpp` kurucusu | `crates/whixpi-models/src/catalog.rs`, `runtime.rs` |
| Konuşma algılama (VAD) ve Halüsinasyon Kalkanı | `crates/whixpi-vad/src/` |
| Zorunlu kelime hizalama (`OmniASR` CTC Viterbi + fonetik vekil) | `crates/whixpi-align/src/onnx_omniasr.rs`, `viterbi.rs`, `phonetic_proxy.rs` |
| Türkçe NLP, özel sözlük ve cümle koruma kuralları | `crates/whixpi-nlp/src/` |
| Altyazı zamanlama (3 izole dal, `Chronos 2.0`, `Miller 2.0 DP` + `+%15` doğal durak tamponu) | `crates/whixpi-timing/src/branches.rs`, `chronos.rs`, `miller.rs` |
| `11` çıktı biçimi ve akıllı düzyazı paragraf motoru (`TXT`/`MD`/`DOCX`/`ODT`) | `crates/whixpi-export/src/paragraphs.rs`, `subtitles.rs`, `office.rs`, `dmm.rs` |
| Masaüstü arayüzü (`Svelte 5`) ve TR/EN metinleri | `apps/whixpi-desktop/src/lib/components/`, `src/lib/i18n/{tr,en}.ts` |
| Masaüstü Tauri arka uç komutları | `apps/whixpi-desktop/src-tauri/src/lib.rs` |

## PR Öncesi Yerel Doğrulama

CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml) ve [`security.yml`](.github/workflows/security.yml)) ile aynı kontrolleri kendi makinenizde çalıştırın:

```powershell
# 1. Kök Rust çalışma alanı (15 crate)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked

# 2. Arayüz (i18n literal, XSS, CDN, svelte-check ve Vite derlemesi)
Push-Location apps/whixpi-desktop
npm ci
npm run check
npm run build
Pop-Location

# 3. Tauri v2 masaüstü crate'i (önce dist/ oluşturulmuş olmalıdır)
cargo fmt --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --locked

# 3b. Taşınabilir release derleme ve paketleme (custom-protocol ZORUNLUDUR)
# Not: src-tauri workspace dışında (exclude) olduğu için ortak CARGO_TARGET_DIR yoksa
# masaüstü ikilisi apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe yolundadır.
cargo build --release --locked -p whixpi-cli
cargo build --release --locked --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol
# Mevcut taşınabilir klasördeki indirilmiş modelleri/motorları korumak için -PreserveUserData verin:
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/scripts/build_portable.ps1 `
  -CliExe target/release/whixpi.exe `
  -DesktopExe apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe `
  -PreserveUserData

# 4. Bağımlılık ve güvenlik denetimleri (cargo-deny / cargo-audit kuruluysa)
cargo deny --manifest-path Cargo.toml --config deny.toml check
cargo deny --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --config deny.toml check
cargo audit --file Cargo.lock
cargo audit --file apps/whixpi-desktop/src-tauri/Cargo.lock
```

## Model Kataloğu (`whixpi-models`) Kuralları

`crates/whixpi-models/src/catalog.rs` dosyasına yeni model veya güncelleme eklerken:

- Upstream model kartından **lisans doğrulaması** yapın ve [`MODEL_LICENSES.md`](MODEL_LICENSES.md) ile [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) dosyalarını güncelleyin (yeşil: izin verici açık lisans; sarı: açık kullanıcı onayı gerektiren özel model lisansı).
- Yalnız **pasif tensör biçimleri** kabul edilir (`.pt`/`.pth`/`.pkl`/`.pickle`/`.ckpt` kesinlikle yasaktır).
- Her URL **HTTPS**, izinli host listesinde ve **40 karakterlik değiştirilemez commit SHA** ile pinlenmiş olmalıdır (`main`/`master` gibi hareketli dallar reddedilir).
- Her dosya için tam **bayt boyutu** ve **64 karakterlik `SHA-256`** özeti belirtilmelidir; henüz doğrulanmamış girdiler `PENDING_SHA256` ile *fail-closed* bırakılır.

## Hata / Güvenlik Bildirimi ve PR Süreci

- Güvenlik açıklarını herkese açık Issue olarak **açmayın**; [`SECURITY.md`](SECURITY.md) üzerindeki özel bildirim yolunu kullanın.
- Hata bildirimlerinde ham ses, tam yerel dosya yolu, kullanıcı adı veya belirteç paylaşmayın; yalnız `SanitizingRollingWriter` tarafından sansürlenmiş tanı çıktısı ekleyin.
- PR'ları odaklı tutun, küçük ve açıklayıcı commit'lerle gönderin; davranış değişiklikleri için ilgili testleri (`proptest`, entegrasyon veya birim testi) ekleyin.
- Davranış beklentileri için **Contributor Covenant 2.1** esaslı [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) geçerlidir.
