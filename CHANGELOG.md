# Değişiklik Günlüğü (`CHANGELOG.md`)

Bu proje [Keep a Changelog](https://keepachangelog.com/tr/1.1.0/) biçimini ve [SemVer](https://semver.org/) sürümlemesini izler.

## [Unreleased]

- `v1.1` planlanan çalışmaları için [`ROADMAP.md`](ROADMAP.md) dosyasına bakın.

## [1.0.0] - 2026-12-30

İlk kararlı açık kaynak sürüm (`v1.0.0`) — 15 ajanlı tam kod denetimi (`193/193` dosya, `F1–F5` sertleştirme ve `607/607` Rust+Tauri testi), canlı 17-araç MCP (`60/60`), gizlilik/taşınabilirlik (`16/16`) ve canlı Windows NSIS Kurulum + Taşınabilir ZIP doğrulamaları tamamlandı.

### Eklenenler & İyileştirmeler (`v1.0.0` Canlı Test, Sertleştirme ve Cila Turu)
- **İkili Başlangıç Paketi & yönetilen `whisper.cpp` kurucusu:** `Modeller` sekmesinde yan yana **Standart Başlangıç Paketi** (CPU · her bilgisayar) ve **Yüksek Doğruluk Paketi** (`Bitig Large v1.0` + `Silero VAD` + `OmniASR` + yalnız insan GUI'sinden kurulan, sabit URL + `SHA-256` + izinli dosya listeli resmi `ggml-org/whisper.cpp b5907` CUDA 12.4 / MIT CPU motoru); `Dönüştür` sekmesine `Konuşma Modeli` seçici ve akıllı otomatik GPU/CPU motor seçimi eklendi.
- **Sıfır kalite kayıplı GPU+CPU hız paketi (`185,2 sn → 108,3 sn`, `%41,5` hızlı / `10,27×` RT):** `whisper-cli` `-bs 5` arama kalitesine ve `OmniASR` hizalamasına dokunmadan 4 optimizasyon uygulandı: (1) GPU ASR (parça `N+1`) ile CPU `OmniASR` hizalaması (parça `N`) `sync_channel(1)` ile eşzamanlı + Parça 1 sırasında `warm_up_aligner`, (2) en sessiz `≥300 ms` (`≤ -36 dBFS`) nefes boşluğundan sıfır tekrarla kesen **sessizlik-duyarlı `180 sn` parça kesimi**, (3) dinamik `4..=8` CPU iş parçacığı (`12T` işlemcide `8`; GPU runner `4`), (4) `compute_pruned_log_softmax` `24.0` kuyruk kesme eşiği (`< 1e-5` fark). 18,5 dk gerçek videoda peak `ΔVRAM +2.186 MB`, `+5 sn` sonra `-35 MB` (`%100` serbest bırakma).
- **Okunabilir metin/belge paragraf motoru & ODT koyu tema uyumu (`whixpi-export/src/{paragraphs.rs,office.rs}`):** `_duz_metin.txt` boş satırla ayrılmış okunabilir paragraflara, `.md` cümle ortası bölünmesiz `**[MM:SS]**` paragraflara, `.docx` ve `.odt` ise temiz zaman damgasız düzyazı belgelere dönüştürüldü (Türkçe sıra sayısı `3.` ve `vb./ör./Dr.` kısaltma korumalı). `.odt` çıktısına `styles.xml` (`META-INF/manifest.xml` kaydıyla), `style:use-window-font-color="true"` (LibreOffice Koyu Tema uyumu) ve belge diline göre `fo:language`/`fo:country` eklendi.
- **Cümle SRT kalitesi & `+%15` doğal durak tamponu (`whixpi-timing/src/miller.rs`):** `0 ms` tek-kelimelik yetim kart engeli (`+10.000`), Türkçe önden bağlayıcı koruması (`o/bu/şu/bir...`), tavanlı doğrusal CPS maliyeti, bitmiş cümle sonuna yarım cümle çalma cezası (`+700`) ve cümle/virgül duraklarında otomatik `+%15` karakter tamponu (2 satırda en fazla `84` krk / `42 CPL`).
- **Halüsinasyon Kalkanı & masaüstü UX düzeltmeleri:** `HallucinationShield` CPS uyarısı noktalama-dışı ≥7 harf & `> 55 CPS` olarak kalibre edildi (`55` yalancı uyarı → `0`), uyarı rozeti tıklanabilir ayrıntı listesine çevrildi; `Önizleme` hem `_veri_timing.json` hem `_veri.json` kabul eder ve Düşük Güven eşiği `< 0.50` olarak kalibre edildi; `Çıktı Klasörü` `Ctrl+V`/elle yapıştırmayı ve Windows tırnak temizlemeyi destekler; `Sürüm` rozeti kesilmesi, çift `"Tamamlandı"` yazısı ve tüm 5 sekmedeki teknik jargonlar TR/EN'de sadeleştirildi.
- **Tek tıkla kaynaktan derleme (`build.ps1` / `build.bat`) & paketleme korumaları:** Kök dizinde tek tıkla kaynaktan derleme betikleri (`build.ps1` / `build.bat`), `src-tauri/Cargo.toml` `custom-protocol` özelliği + `build_portable.ps1` gömülü `index-*.js` doğrulama kapısı ve varsayılan kullanıcı verisi koruması (`-PreserveUserData` / `-ForceClean`), `build_nsis.ps1` Windows PowerShell 5.1 `StrictMode` `@(...)` düzeltmesi; tüm geliştirici, kullanıcı, güvenlik/gizlilik ve yasal dokümanlar (`README*`, `USER_GUIDE*`, `PRIVACY`, `SECURITY`, `NOTICE`, `THIRD_PARTY_NOTICES`, `MCP_REFERENCE`, `THREAT_MODEL`, `ARCHITECTURE`, `CRATE_API_CONTRACT`, `DMM_TIMING_CONTRACT`, `AGENTS`, `CONTRIBUTING`, `ROADMAP`) `v1.0.0` ile senkronize edildi.
- **15 ajanlı tam kod denetimi & sertleştirme (`F1–F4`):** Karışık UNC (`/\`, `\/`) ve `ffmpeg.rs` yol koruması; `allow_env_override=false` sıkılaştırması; `ort_dll_path` & dışa aktarım `source.file_name` basename maskelemesi; Türkçe Windows kullanıcı adları için Win32 `GetShortPathNameW` (8.3) desteği; `>260` karakter uzun yol ve OneDrive `IO_REPARSE_TAG_CLOUD*` ayrımı; bozuk `config.toml` *fail-closed* veri koruması; MCP JSON-RPC 2.0 sertleştirmesi (`"id": null`, `-32600`, sıkı tip doğrulaması, `log_level`/`history_mode` kısıtı); `whisper-cli` JSON ve `stitcher` düzeltmeleri; `PreviewView` / `SettingsPrivacyView` / `ModelsView` taslak, indirme kilidi ve çift-onay korumaları.
- **Sürüm politikası notu:** `v1.0.0` resmi Windows Kurulum Paketi (`Setup .exe`) ve Taşınabilir ZIP (`Portable .zip`) çıktıları `SHA256SUMS.txt` bütünlük özetleriyle yayınlanır; uygulama içi otomatik güncelleme doğrulaması (`PINNED_RELEASE_PUBKEY`) bilinçli olarak boş (*fail-closed*) bırakılır. `demucs-v4-mit` resmi temiz MIT ONNX dışa aktarımı yayınlanana kadar *fail-closed* / `"Yakında"` olarak kalır.

## [1.0.0-rc1] - 2026-12-29

Yayın öncesi derin UX/MCP/yasal denetim (**Audit 17**, **16 Kesin bulgu**) sonrası sertleştirilmiş ilk yayın adayı sürümü.

### Eklenenler & İyileştirmeler (Faz 5 — `v1.0.0-rc1`)
- **Gecikmeli bilgi baloncukları & masaüstü görsel cilası:** Tüm ana kontrollerde ~700 ms gecikmeli, turuncu çerçeveli, TR/EN **bilgi baloncukları** (`TooltipHost`); yumuşatılmış aydınlık mod kontrastı ve İngilizce arayüzde sol-alt tek satır hizalama düzeltmesi.
- **Önizleme tıkla-dinle ses oynatıcı:** Kelimeye tıklayarak dinleme, oynatılırken canlı aktif kelime vurgusu, klavye kısayolları (`Space`, `←`, `→`, `Enter`), oynatma hızı kontrolü ve sıfır ağ portu açan güvenli yerel **`read_preview_audio`** köprüsü (`media-src 'self' blob:`, `connect-src 'self'`).
- **Canlı model indirme ilerlemesi & tek tık Başlangıç Paketi:** `whixpi-models` için `% / MB` canlı indirme ilerleme bildirimi (`download_model_with_progress`), ilk kurulumda 3 Yeşil CPU modelini (`silero-vad-v6.2`, `qitv-asr-tr-parakeet`, `omniasr-ctc-300m-int8`) tek tıkla kuran **Başlangıç Paketi** şeridi; `demucs-v4-mit` (`pinned = false` / `PENDING_SHA256`) kartı devre dışı **`"Yakında"`** rozetiyle netleştirildi.
- **Fail-closed güncelleme doğrulayıcısı (`whixpi-security::updater`):** Ed25519 / `Minisign` imza-önce (*verify-before-parse*) manifest doğrulama motoru, **`ALLOW_DOWNGRADES = false`** derleme-zamanı değişmezi, **`MAX_MANIFEST_BYTES = 256 KiB`**, `MAX_SIGNATURE_BYTES = 16 KiB`, katı `SemVer 2.0.0`, `#[serde(deny_unknown_fields)]`, `OFFICIAL_RELEASE_URL_PREFIX` kilidi ve yinelemeli percent-decoding escape engeli.
- **İngilizce NLP ayrımı & çalışma zamanı tanısı:** `LanguageCode::En` seçildiğinde Türkçe kesme işareti ve ITN kuralları atlanır; `DoctorReport.runtimes` alanı `onnxruntime`, `whisper-cli` ve `transcribe-cli` durumunu raporlar.
- **Taşınabilir Microsoft `onnxruntime.dll` (MIT) & NSIS kurulum hazırlığı:** Taşınabilir Windows paketlerine `SHA-256` doğrulamalı resmi Microsoft MIT `onnxruntime.dll` indirme/paketleme akışı, NSIS kurulum betiği (`build_nsis.ps1`) ve `Cargo.toml` UTF-8 düzeltmesi (`Orçun`) eklendi.
- **Tek kaynak (SSOT) `SKILL.md` & MCP şema uyumu:** `integrations/skill/SKILL.md` (17 MCP aracı / 6 şalter) tek kaynak olarak birleştirildi; `whixpi_reexport.edits` dizi öğesi şeması (`word_id`, `new_word`, `new_start`, `new_end`) tamamlandı; 8 AI istemci kimliği tireli kanonik adlara (`claude-desktop`, `claude-code`, `gemini-cli` vb.) eşitlendi; Switch 5 ve Switch 6a metinleri gerçek `mcp.rs` davranışıyla hizalandı.
- **Audit 17 (16 Kesin bulgu) kapanış paketi:**
  - Tauri `string` hatalarının yakalanıp TR/EN yerelleştirilmesi ve ham İngilizce aşama sızıntısının yapısal aşama kodlarıyla giderilmesi.
  - `handleSaveConfig` / `handleSaveSecurity` için `try/catch` ve hata bildirimi.
  - Sürükle-bırak edilen dosyalarda aktif mod, dil, çıktı biçimleri ve Gelişmiş Zamanlama ayarlarının korunması.
  - `export_reedit_document` sırasında `doc.processing` özel zamanlama ayarlarının (ör. Reels 1-satır) korunması.
  - Önizleme satır içi düzenleme input odağı + boşluk doğrulaması + DMM çıktısı olmayan işlerde eski belgenin temizlenmesi.
  - Sarı Lisans ve Tanı Paketi modallarında `Escape` ve odak kilidi (focus trap) erişilebilirliği.
  - Başarısız/iptal edilen kuyruk işleri için **Yeniden Dene (Retry)** düğmesi.
  - Yasal belgelerin tam senkronizasyonu: [`MODEL_LICENSES.md`](MODEL_LICENSES.md) (tam 6 gerçek katalog girdisi, `demucs-v4-mit` *fail-closed* notu), `NOTICE` (`21 unmodified MPL-2.0 crates on Windows / 6 crate families` + Microsoft `onnxruntime.dll` bildirimi), [`PRIVACY.md`](PRIVACY.md), [`SECURITY.md`](SECURITY.md) (tam CSP + `whixpi-security::updater`), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) (iki `Cargo.lock` denetim kapsamı + `onnxruntime.dll`).

### Eklenenler (Faz 4 — Sertleştirme, v1↔v2 Parite & Masaüstü UX)
- **DMM `schema 1.0` v1↔v2 tam parite:** `ValidationSummary.untimed_words` `total_words - timed_words` kuralını izler (`invalid_timing_words` alt kümedir); `_zamanli.txt` v1 biçimine (`[HH:MM:SS,mmm] metin [HH:MM:SS,mmm]`) geçirildi.
- **Esnek zamanlama geçersiz kılmaları:** `whixpi_core::TimingOverrides`, `ModePreset::with_overrides`, `whixpi_timing::{segment_miller_2_with_overrides, build_isolated_branches_with_overrides}`; CLI `transcribe` bayrakları (`--lang`, `--model`, `--bridge-ms`, `--word-bridge-ms`, `--base-limit`, `--max-lines`, `--max-words`).
- **Çok-kelimeli Türkçe NLP akışı:** `whixpi_nlp::normalize_word_sequence` ve `TurkishNlpEngine::normalize_word_records` (kesme işaretli özel ad sözlüğü, NFC/`I\u{0307}` güvenliği, `N→1`/`N→M` zaman koruma, lexicalized `ki` birleştirme, dar ITN).
- **ASR & Align sertleştirme:** VAD-rehberli örtüşmeli pencereleme (`plan_parakeet_windows`, `stitch_parakeet_windows`), `GgmlBackendKind::{WhisperCpp, TranscribeCpp}` adaptörü, `ChildJobObject` + timeout + 16 MiB pipe drenajı; `whixpi-align` için `MAX_VITERBI_CELLS = 64_000_000` bellek koruması ve genişletilmiş Türkçe fonetik proxy.
- **Güvenlik sertleştirmesi (`QA-2` / `QA-3`):** `Url::parse` öncesi yinelemeli yüzde-çözüm escape reddi (`MAX_PERCENT_DECODE_PASSES = 8`), `whixpi-log` tırnaklı gizli bilgi sansürü + 64 KiB UTF-8 sınır güvenli kesme, `whixpi-audio` akışlı mono biriktirme (`StreamingMonoAccumulator`, 5.1 `FC` koruma, akış ortası biçim değişimi reddi), `DEV_CARGO_TARGET_DIR` debug kilidi ve `stdio` (`mcp`/`serve-ipc`) `1 MiB` satır sınırı.
- **17. MCP aracı (`whixpi_batch_transcribe`):** Şalter 5 (`BatchQueue`) altında 1–25 dosya, `AllowedRootsGuard` ve kısmi hata izolasyonu.
- **Masaüstü UX paritesi:** Çoklu dosya seçme, sıralı `Tümünü Başlat`, bekleyen öğe silme (`×`), meta-veri tabanlı `LocalRecent20` geçmişi, `security.toml` kilitlerini koruyan `Ayarları Varsayılana Sıfırla`, Transkripsiyon Dili (`TR`/`EN`/`Auto`) seçicisi ve katlanır Gelişmiş Zamanlama çekmecesi.
- **Canlı Faz 4D doğrulamaları:** `333/333` Rust+Tauri testi, `4/4` canlı `--release` E2E (`ant1` 120 sn, `qitv` sessizlik `0`, `bitig` + Silero VAD sessizlik `0`, `--max-lines 1` tek satır) ve `16/16` canlı saldırgan MCP doğrulaması.

## [0.1.0] - 2026-12-29

İlk açık kaynak mimari, canlı saf Rust motor, CLI, `stdio` MCP ve Tauri v2 masaüstü temel sürümü.

### Eklenenler
- **15 crate'lik saf Rust çalışma alanı** (`Rust 1.101`, `edition 2024`, `unsafe_code = "deny"`, sıkı `clippy` lint politikası) ve `apps/whixpi-desktop` (`Tauri v2.13.1`, `Svelte 5`, `Tailwind CSS v4`).
- **Tek motor, 3 sıfır portlu kapı:** Masaüstü GUI (`serve-ipc` `stdio` JSON Lines), `whixpi` CLI ve `stdio` JSON-RPC 2.0 MCP sunucusu (`whixpi mcp`).
- **Canlı CPU ONNX boru hattı (`0 MiB` GPU VRAM):** `symphonia` ses çözme → `Silero VAD v6.2` → `QiTV Parakeet TDT 0.6B INT8` → `OmniASR CTC 300M INT8` (20 ms zorunlu hizalama) → `HallucinationShield` → `TurkishNlpEngine` → `Chronos 2.0` → `Miller 2.0` (Netflix TR DP) → 11 biçim / 13 dosyaya kadar dışa aktarım.
- **Ölçülmüş `--release` performansı:** 120 sn Türkçe+İngilizce kayıtta `14,36 sn` (`RTF 0,12` — `8,4×` gerçek zamanlı); 10 sn dijital sessizlikte `0` kelime ve `0` uyarı.
- **4 içerik modu:** `video`, `film`, `music`, `podcast`.
- **11 çıktı biçimi (BOM'suz UTF-8):** `dmm_package` (`_veri.json`, `_veri_timing.json`, `_veri_words.csv`), `_cumle.srt`, `_kelime.srt`, `.vtt`, `.ass`, `.lrc`, `.md`, `.docx`, `.odt`, `_duz_metin.txt`, `_zamanli.txt`.
- **Güvenlik ve gizlilik altyapısı:** 0 telemetri (`with_telemetry(false)`), 0 dinleme portu, `cap-std 4.0.3` klasör çiti, `security.toml` yetki yükseltme kilidi, 6 granüler MCP anahtarı, `SanitizingRollingWriter` sansürlü yerel loglama.
- **Model kataloğu (`whixpi-models`):** 5/6 model 40 karakterlik commit SHA + tam bayt boyutu + `SHA-256` ile canlı pinlendi; `demucs-v4-mit` *fail-closed* bırakıldı.
- **Yasal ve yönetişim belgeleri:** `LICENSE` (MIT), `MODEL_LICENSES.md`, `THIRD_PARTY_NOTICES.md`, `SECURITY.md`, `PRIVACY.md`, `DISCLAIMER.md`, `NOTICE`, `CODE_OF_CONDUCT.md`.

[Unreleased]: https://github.com/orcnt/WHIXPI/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0
