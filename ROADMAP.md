# WHIXPI Yol Haritası / Roadmap

**Türkçe** | [English](#english)

Bu yol haritası, doğrulanmamış tarih sözü vermeden **gerçekte hazır olanı**, **`v1.0.0` öncesi son kapanış işlerini** ve sonraki sürümleri dürüstçe sıralar.

---

## `v1.0` — Sağlam Çekirdek & İlk Resmi Yayın

**Tamamlananlar:**
- [x] `15` saf Rust crate (`edition 2024`, `unsafe_code = "deny"`) + `Tauri v2.13.1` (`--features custom-protocol`) / `Svelte 5` masaüstü uygulaması
- [x] Sıfır telemetri, sıfır açık ağ portu (`stdio`), `cap-std 4.0.3` klasör çiti, `security.toml` yetki yükseltme kilidi
- [x] `11` alt komutlu CLI ve `17` araçlı / `6` varsayılan-kapalı anahtarlı MCP sunucusu (`whixpi_batch_transcribe` dâhil)
- [x] `8` istemci için `whixpi setup-ai` desteği (`claude-code`, `antigravity`, `claude-desktop`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`)
- [x] İkili Başlangıç Paketi (**Standart CPU** ve **Yüksek Doğruluk GPU** + insan-onaylı `SHA-256` doğrulamalı `ggml-org/whisper.cpp` kurucusu) ve arayüzde `Konuşma Modeli` seçici
- [x] Sıfır kalite kayıplı GPU+CPU eşzamanlı boru hattı, sessizlik-duyarlı `180 sn` parça kesimi, dinamik `4..=8` CPU iş parçacığı ve `log_softmax` kesmesi (`18,5 dk` gerçek videoda `108,3 sn` / `10,27×` RT, peak `ΔVRAM +2,13 GB`, `+5 sn` sonrası `%100` serbest)
- [x] `11` çıktı biçimi (`13` dosya), DMM `schema 1.0` parite, 3 izole zamanlama dalı, `+%15` doğal durak karakter tamponu, akıllı düzyazı paragraf motoru (`_duz_metin.txt`, `.md`, zaman damgasız temiz `.docx`/`.odt`) ve 5 sekmede TR/EN sadeleştirilmiş arayüz

**Resmi `v1.0.0` öncesi kalanlar:**
- [x] `T2–T6` son uçtan uca doğrulama paketi (4 mod, Özel Sözlük, saf EN, sessizlik, canlı 17-araç MCP `60/60`, 0-port & taşınabilirlik `16/16`)
- [x] `1.0.0` sürüm eşitleme (`Cargo.toml`, `tauri.conf.json`, `package.json`, `whixpi-desktop.manifest`, `Cargo.lock`) ve `v1.0.0` için `SHA256SUMS.txt` manuel-doğrulamalı yayın politikası (`Minisign` fail-closed, gelecek `1.x` için isteğe bağlı)
- [x] Güncel `v1.0.0` arayüzünden taze ekran görüntüleri (`docs/screenshots/`)
- [x] Temiz taşınabilir dağıtım ZIP'i (`19,58 MiB`) + NSIS Windows kurulum paketi (`13,77 MiB`) canlı kurulum/kaldırma doğrulaması ve `SHA256SUMS.txt`
- [ ] En az 1 fiziksel **`4 GB` VRAM** ekran kartında duman testi (topluluk katkısına açık)

---

## `v1.1` — Çeviri, Müzik & Çoklu Platform

- [ ] Farklı dillerden Türkçeye çeviri (`translate`) desteği
- [ ] İleri hızlandırma (`4–6×` hedef): Türkçe ince ayarlı **Whisper Large-v3-Turbo** (GGML) veya **Parakeet CUDA (`transcribe-cli` CUDA / ONNX CUDA)** GPU hızlandırması (`v1.0` sıfır kalite kayıplı `Bitig Large + OmniASR` ile sabitlendi)
- [ ] Kurulum sürümü (NSIS Setup) için yazılabilir kurulum klasörlerinde varsayılan `<kurulum_klasörü>\models\` (salt-okunur `Program Files` için otomatik `%LOCALAPPDATA%` düşüşlü), arayüzde 3 seçenekli model klasörü seçici (*kurulum içi `models\` / `AppData` / özel klasör seç*) ve kaldırma sihirbazında isteğe bağlı *"İndirilen modelleri ve ayarları da temizle"* onay kutusu
- [ ] `demucs-v4-mit` resmî temiz MIT ONNX dışa aktarımı yayınlandığında `SHA-256` pinlenmesi ve Müzik modunda yerel vokal ayrıştırmanın açılması
- [ ] `transcribe.cpp` için doğrudan `--vocabulary` destekli yerel ikili / ince C ABI sarmalayıcı (`GgmlSubprocessEngine` entegrasyonu)
- [ ] Windows Vulkan `whisper.cpp` ikilisi (`ggml-vulkan.dll`) desteği ve AMD/Intel GPU doğrulamaları
- [ ] Linux (`.AppImage` / `.deb`) ve macOS (`.dmg`, Apple Silicon CoreML/Metal değerlendirmesi) paketleme ve CI doğrulaması

---

## `v1.2+` — Geniş Çok-Dilli Paketler & Gelişmiş Arayüz

- [ ] Geniş çok-dilli ASR model kataloğu (Türkçe-İngilizce dışı diller için doğrulanmış açık lisanslı modeller)
- [ ] `Modeller` sekmesinde iki bölümlü yapı (**Hazır Paketler**: Başlangıç / Sadece Türkçe / TR-EN / Çok-Dilli + **Tekil Modeller**)
- [ ] `Önizleme` sekmesinde isteğe bağlı video görüntüsü üzerinde canlı altyazı oynatımı
- [ ] Topluluk sözlük şablonları

---

## `v2.0` — İsteğe Bağlı İleri Stüdyo Yetenekleri

- [ ] Yerel konuşmacı ayrımı (`whixpi-diarize` katmanının gerçek açık lisanslı modelle etkinleştirilmesi)
- [ ] Masaüstü arayüzünde dalga formu / zaman çizgisi üzerinde canlı kelime sürükleme ve anlık `reexport` önizlemesi
- [ ] NLE entegrasyon paketleri (DaVinci Resolve işaretçi/altyazı köprüsü, Premiere/Final Cut şablonları)
- [ ] Otomatik kalite değerlendirme aracı (`whixpi eval` — WER/CER, sözlük isabeti ve sessizlik halüsinasyon regresyon kapısı)

> Bir özellik veya model önermek için [`feature_request.yml`](.github/ISSUE_TEMPLATE/feature_request.yml) veya [`model_request.yml`](.github/ISSUE_TEMPLATE/model_request.yml) şablonunu kullanın.

---

<a id="english"></a>

## English

This roadmap separates **what works today**, **what remains before `v1.0.0`**, and future milestones — without unverified release dates.

### `v1.0` — Solid Core & First Stable Release

**Completed:**
- [x] `15` pure-Rust crates (`edition 2024`, `unsafe_code = "deny"`) + `Tauri v2.13.1` (`--features custom-protocol`) / `Svelte 5` desktop app
- [x] Zero telemetry, zero open ports (`stdio`), `cap-std 4.0.3` Allowed Roots sandbox, `security.toml` privilege-escalation lock
- [x] `11`-subcommand CLI and `17`-tool / `6`-switch MCP server (including `whixpi_batch_transcribe`)
- [x] `whixpi setup-ai` support for `8` clients (`claude-code`, `antigravity`, `claude-desktop`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`)
- [x] Dual Starter Packs (**Standard CPU** and **High-Accuracy GPU** with human-GUI `SHA-256`-verified `ggml-org/whisper.cpp` installer) plus desktop ASR model selector
- [x] Zero-quality-loss GPU+CPU pipelined execution, silence-aware `180 s` chunk splitting, dynamic `4..=8` CPU threads, and `log_softmax` tail cutoff (`108.3 s` / `10.27×` RT on an `18.5 min` video, peak `ΔVRAM +2.13 GB`, `100%` released `+5 s` after exit)
- [x] `11` output formats (`13` files), DMM `schema 1.0` parity, `3` isolated timing branches, `+15%` natural-break character buffer, shared prose paragraph grouper (`_duz_metin.txt`, `.md`, clean timestamp-free `.docx`/`.odt`), and plain-language TR/EN UI across all 5 views

**Remaining before `v1.0.0`:**
- [x] Final `T2–T6` live verification sweep (4 modes, Custom Glossary, pure EN, silence, live 17-tool MCP `60/60`, 0-port & portability `16/16`)
- [x] `1.0.0` version alignment (`Cargo.toml`, `tauri.conf.json`, `package.json`, `whixpi-desktop.manifest`, `Cargo.lock`) and `v1.0.0` `SHA256SUMS.txt` manual-verification policy (`Minisign` kept fail-closed, optional for future `1.x`)
- [x] Fresh `v1.0.0` desktop screenshots under `docs/screenshots/`
- [x] Clean portable Windows ZIP (`19.58 MiB`) + NSIS installer (`13.77 MiB`) live install/uninstall verification with `SHA256SUMS.txt`
- [ ] Physical **`4 GB` VRAM** hardware smoke test (community reports welcome)

### `v1.1` — Translation, Music & Cross-Platform

- [ ] Multi-language to Turkish translation (`translate`) workflow
- [ ] Next-tier speedups (`4–6×` target): Turkish fine-tuned **Whisper Large-v3-Turbo** (GGML) or **Parakeet CUDA (`transcribe-cli` CUDA / ONNX CUDA)** GPU acceleration (`v1.0` locks zero-quality-loss `Bitig Large + OmniASR`)
- [ ] Windows Setup (NSIS) default `<install_dir>\models\` when writable (automatic `%LOCALAPPDATA%` fallback for read-only `Program Files`), 3-option in-app model folder selector (`<install_dir>\models\` / `AppData` / custom folder), and optional *"Remove downloaded models and settings"* checkbox in the NSIS uninstaller
- [ ] Pin `demucs-v4-mit` via `SHA-256` once a clean official MIT ONNX export is available
- [ ] Native `--vocabulary` CLI / thin C ABI wrapper for `transcribe.cpp` in `GgmlSubprocessEngine`
- [ ] Windows Vulkan `whisper.cpp` (`ggml-vulkan.dll`) build and AMD/Intel GPU validation
- [ ] Linux (`.AppImage` / `.deb`) and macOS (`.dmg`) packaging and CI verification

### `v1.2+` — Wider Multilingual Packs & Enhanced UI

- [ ] Expanded multilingual ASR catalog (verified permissive-license models beyond TR/EN)
- [ ] Two-section `Models` tab (**Ready Packs**: Starter / Turkish-only / TR-EN / Multilingual + **Individual Models**)
- [ ] Optional in-app video playback overlay in the `Preview` tab
- [ ] Shareable community glossary presets

### `v2.0` — Optional Advanced Studio Features

- [ ] Local speaker diarization (`whixpi-diarize` backed by a verified permissive-license model)
- [ ] Interactive waveform/timeline word nudging with instant `reexport` preview inside the desktop UI
- [ ] NLE integration presets (DaVinci Resolve markers/subtitles, Premiere/Final Cut templates)
- [ ] Built-in evaluation harness (`whixpi eval` — WER/CER, glossary hit rate, and silence hallucination regression gate)

> To propose a feature or model, please use [`feature_request.yml`](.github/ISSUE_TEMPLATE/feature_request.yml) or [`model_request.yml`](.github/ISSUE_TEMPLATE/model_request.yml).
