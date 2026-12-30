# WHIXPI Mimari Rehberi (`ARCHITECTURE.md`)

> **Özet:** WHIXPI; tek bir saf Rust çekirdek motorunu (`whixpi.exe`, `v1.0.0` `--release` **`14,29 MiB`**) sıfır dinleme portu ve sıfır telemetri garantisiyle üç farklı kapıdan (**Masaüstü Arayüzü**, **CLI**, **`stdio` MCP**) sunan yerel Türkçe/İngilizce transkripsiyon, 20 ms zorunlu kelime hizalama ve altyazı üretim sistemidir.

---

## 1. Katman Haritası (15 Rust Crate + Tauri v2 + Svelte 5)

Çalışma alanı (`Cargo.toml`, `resolver = "3"`, `edition = "2024"`, `rust-version = "1.101"`) **15 saf Rust crate**'inden oluşur. Workspace genelinde `unsafe_code = "deny"` ile birlikte `unwrap_used`, `expect_used`, `panic`, `todo` ve `dbg_macro` Clippy lint'leri derleme hatası olarak kilitlidir *(yalnızca `whixpi-platform/src/win.rs` ve `whixpi-asr/src/subprocess_runner.rs` Win32 8.3 kısa yol gibi dar, belgelenmiş FFI çağrıları `#[allow(unsafe_code)]` taşır)*.

Masaüstü kabuğu (`apps/whixpi-desktop`) çalışma alanı dışından (`exclude`) bağımsız derlenir; **Tauri `v2.13.1`** arka ucu + **Svelte `5.63.0`** / **Tailwind CSS `4.3.5`** / **TypeScript `5.9.3`** ön yüzünden oluşur ve ağır motor işlerini `whixpi.exe serve-ipc` alt süreciyle yalnızca **`stdio` JSON Lines** üzerinden yürütür.

```mermaid
flowchart TD
    subgraph UI["Masaüstü Katmanı (apps/whixpi-desktop · 0 Dinleme Portu)"]
        SV["Svelte 5 + Tailwind v4 Ön Yüzü\n(Transcribe · Preview + Ses Oynatıcı · Models · MCP · Settings)"]
        TB["Tauri v2.13.1 Rust Arka Ucu\n(src-tauri · CSP · read_preview_audio · Least-Privilege)"]
        SV <-->|"Tauri invoke / whixpi://engine-event"| TB
    end

    subgraph GATES["Tek Motor · 3 Sıfır Portlu Kapı (crates/whixpi-cli → whixpi.exe)"]
        IPC["serve-ipc\n(stdio JSON Lines)"]
        CLI["whixpi CLI\n(transcribe · probe · query · reexport · doctor · models · config · schema · setup-ai)"]
        MCP["whixpi mcp\n(stdio JSON-RPC 2.0 · 17 Araç · 6 Şalter)"]
    end

    TB <-->|"stdin/stdout JSONL\n(+ ChildJobObject KILL_ON_JOB_CLOSE)"| IPC
    CLI_USER["Kullanıcı / Otomasyon Betikleri"] --> CLI
    AI_CLIENT["AI İstemcileri\n(Claude · Antigravity · Cursor · Codex · VS Code · Gemini)"] <-->|"stdio JSON-RPC 2.0"| MCP

    subgraph PIPELINE["Boru Hattı ve Uzmanlık Katmanı"]
        AUD["whixpi-audio\n(symphonia 16 kHz mono + shell-free FFmpeg)"]
        VOC["whixpi-vocal\n(Passthrough / Demucs v4 Hann overlap-add iskeleti)"]
        VAD["whixpi-vad\n(SileroVad v6.2 · EnergyVad · 4 Katmanlı HallucinationShield)"]
        ASR["whixpi-asr\n(ParakeetOnnxEngine · 128-bin NeMo Slaney log-mel · TDT)"]
        ALN["whixpi-align\n(OmniAsrOnnxAligner · 20 ms CTC Viterbi · Fonetik Vekil)"]
        DIA["whixpi-diarize\n(DisabledDiarizer / isteğe bağlı konuşmacı ayrımı)"]
        NLP["whixpi-nlp\n(Türkçe Sözlük · Normalizasyon · Sıra Sayısı Koruması)"]
        TIM["whixpi-timing\n(3 İzole Dal: DMM Ham · Chronos 2.0 · Miller 2.0 DP)"]
        EXP["whixpi-export\n(11 Biçim / 13 Dosya · BOM'suz UTF-8 · DMM 1.0 · SRT/VTT/ASS/LRC/MD/DOCX/ODT)"]
    end

    subgraph INFRA["Altyapı, Güvenlik ve Model Yönetimi Katmanı"]
        PLT["whixpi-platform\n(Win32 Sertleştirme · EngineMutexGuard · KeepAwake · TOML Store)"]
        LOG["whixpi-log\n(SanitizingRollingWriter 5 MiB x 5 · Tanı Paketi)"]
        SEC["whixpi-security\n(cap-std 4.0.3 AllowedRootsGuard · updater Minisign/SemVer)"]
        MOD["whixpi-models\n(6 Model Kataloğu · 5/6 Canlı Pin · İlerlemeli .part SHA-256)"]
    end

    CORE["whixpi-core\n(DmmDocument 1.0 · ContentMode · AppConfig · SecurityConfig · Traits · Exit Codes)"]

    GATES --> AUD
    AUD --> VOC --> VAD --> ASR --> ALN --> DIA --> NLP --> TIM --> EXP
    GATES --> PLT
    GATES --> LOG
    GATES --> SEC
    GATES --> MOD
    TB --> PLT
    TB --> LOG
    TB --> SEC
    TB --> MOD
    TB --> TIM
    TB --> EXP

    PIPELINE --> CORE
    INFRA --> CORE
```

### 15 Workspace Crate Sorumluluk Tablosu

| # | Crate | Katman | Temel Sorumluluk ve Önemli Tipler |
| :-: | :--- | :--- | :--- |
| 1 | `whixpi-core` | Çekirdek Sözleşme | `DmmDocument` (`schema_version = "1.0"`), `TimingStatus`, `ContentMode` (`video`/`film`/`music`/`podcast`), `AppConfig`, `SecurityConfig`, `McpPermission`, `EngineCommand`/`EngineEvent`, deterministik `WhixpiError::exit_code()` (`0/2/3/4/5/130`). |
| 2 | `whixpi-platform` | İşletim Sistemi | `harden_process_startup` (`SetDefaultDllDirectories` + `WerSetFlags(NOHEAP)`), `EngineMutexGuard` (`Local\WhixpiEngineGpuLock`), `ChildJobObject` (`KILL_ON_JOB_CLOSE`), `ExecutionKeepAwake`, `atomic_write_with_retry` (Win32 `5`/`32` AV-retry), taşınabilir (`data/`) veya OS profil dizinleri, `config.toml` / `security.toml` ayrımı. |
| 3 | `whixpi-log` | Gözlemlenebilirlik | `SanitizingRollingWriter` (`5 MiB × 5` kademesiz döngü, 14 gün budama), `sanitize_line` (tek-geçişli boşluklu yol + kullanıcı adı + gizli anahtar sansürü, `<= 1024` karakter), `build_diagnostic_bundle`, `purge_all_logs`. |
| 4 | `whixpi-security` | Güvenlik | `AllowedRootsGuard` (`cap-std 4.0.3`, `RUSTSEC-2026-0482`), `sanitize_output_stem`, `verify_download_url` / `verify_redirect_url`, sabit-zamanlı `verify_sha256_file`, `verify_minisign_bytes` (`minisign-verify 0.3.2`) ve fail-closed `updater` (`PINNED_RELEASE_PUBKEY`, `ALLOW_DOWNGRADES = false`, `MAX_MANIFEST_BYTES = 256 KiB`, katı `SemVer 2.0.0`). |
| 5 | `whixpi-models` | Model & Motor Yönetimi | 6 modelli yerleşik katalog (`builtin_catalog()`, 5/6 canlı commit-SHA + SHA-256 pinli; `demucs-v4-mit` *fail-closed* / `PENDING_SHA256`), Yeşil/Sarı lisans rozet kapısı, `fs4` `2×` disk alanı denetimi, ilerleme bildirimli `.part` bayt tavanlı indirme; ayrıca yalnız insan GUI'sine açık `runtime.rs` (sabit URL + `SHA-256` + izinli dosya listeli resmi `ggml-org/whisper.cpp b5907` CUDA/CPU kurucusu). |
| 6 | `whixpi-audio` | Ses Çözme | Saf Rust `symphonia 0.6.1` + `rubato 5.2.0` ile 16 kHz mono `f32` PCM çözme, 5.1 merkez kanal koruması (`film` modu), kabuksuz `ffmpeg`/`ffprobe` yedeği (`-protocol_whitelist file,pipe`, `LC_NUMERIC=C`, `dunce::canonicalize`). |
| 7 | `whixpi-vad` | Konuşma Algılama | `SileroVad` (v5/v6 durumlu `[1, 576]` giriş / `[2, 1, 128]` gizli durum, 512 örnek = 32 ms adım), `EnergyVad` yedeği, 4 katmanlı `HallucinationShield` (sessizlik/`no_speech_prob > 0.75`, n-gram döngü kırıcı, Türkçe YouTube hayalet kalıpları, noktalama-dışı ≥7 harf & `> 55 CPS` uyarısı). |
| 8 | `whixpi-vocal` | Vokal Ayrıştırma | `VocalSeparator` arayüzü, `PassthroughVocalSeparator` (`video`/`film`/`podcast`) ve `OnnxVocalSeparator` (`music` modu için parçalı **Hann overlap-add** mimarisine hazır *fail-closed* ONNX sarmalayıcısı; `demucs-v4-mit` resmi temiz MIT ONNX yayını pinlenene kadar indirme kapalıdır; eski `DemucsVocalSeparator` de *fail-closed* bırakılmıştır). |
| 9 | `whixpi-asr` | Konuşma Tanıma | `ParakeetOnnxEngine` (3 ONNX oturumu: `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`; saf Rust 128-bin NeMo Slaney log-mel; 30 sn pencere; TDT `durations = [0..=4]` greedy decode), `GgmlSubprocessEngine` (`whisper.cpp` / `transcribe.cpp` CUDA/CPU adaptörü, `Job Object` + timeout + 16 MiB pipe drenajı) ve `stitch_overlapping_chunks`. |
| 10 | `whixpi-align` | Zorunlu Hizalama | `OmniAsrOnnxAligner` (Wav2Vec2 sıfır-ortalama birim-varyans normalizasyonu, 20 ms/kare, `LOG_SOFTMAX_EXP_CUTOFF = 24.0` hızlı sütun-budamalı CTC Viterbi, `MAX_VITERBI_CELLS` OOM koruması) + `build_turkish_phonetic_proxies` (ekran yazımını bozmadan Türkçe fonetik vekil eşleştirme). |
| 11 | `whixpi-diarize` | Konuşmacı Ayrımı | `DiarizerEngine` arayüzü, `DisabledDiarizer` ve `assign_speakers_to_sentences` cümle eşleyici. |
| 12 | `whixpi-nlp` | Türkçe NLP | `TurkishNlpEngine`: Türkçe büyük/küçük harf duyarlı (`İ↔i`, `I↔ı`) sözlük uygulaması (`Cloud'un → Claude'un`), kesme/ek koruması, ITN, sıra sayısı (`"3."`, `"1."`) ve kısaltma (`"Dr."`, `"vb."`) korumalı cümle bölme (`LanguageCode::En` seçildiğinde Türkçe kurallar atlanır). |
| 13 | `whixpi-timing` | Zamanlama Motoru | `build_isolated_branches_with_overrides`: **DMM Ham**, **Chronos 2.0 + Word Bridge** ve **Miller 2.0 (Netflix TR DP + otomatik `+%15` doğal durak karakter tamponu, en fazla `84` krk / `42 CPL`) + Sentence Bridge** birbirinden yalıtılmış üç dalı üretir. |
| 14 | `whixpi-export` | Dışa Aktarım | 11 biçim / 13 dosya (`dmm_package` 3 dosya üretir: `_veri.json`, `_veri_timing.json`, `_veri_words.csv`): DMM `schema 1.0`, `_cumle.srt`, `_kelime.srt`, `_duz_metin.txt`, `_zamanli.txt`, `.vtt`, `.ass`, `.lrc`, `.md`, `.docx`, `.odt`. Ortak akıllı paragraf motoru (`paragraphs.rs`): cümle ortası kesim yok; `.docx`/`.odt` temiz zaman damgasız düzyazı, zaman damgaları `.md` (`**[MM:SS]**`) ve `_zamanli.txt`'de. Tüm metinler atomik ve **BOM'suz UTF-8**. |
| 15 | `whixpi-cli` | Birleşik İkili | `whixpi.exe`: `clap` CLI alt komutları, `LiveOnnxPipelineEngine` (CPU) + `LiveGgmlPipelineEngine` (GPU+CPU eşzamanlı boru hattı, sessizlik-duyarlı `180 sn` parça kesimi, dinamik `4..=8` CPU iş parçacığı), Tauri GUI `serve-ipc` döngüsü, 17 araçlı `stdio` MCP sunucusu (`McpDispatcher`, `1 MiB` satır sınırı) ve 8 istemcilik `setup-ai` üreticisi. |

---

## 2. Üç İzole Zamanlama Dalı (`whixpi-timing`)

Altyazı okunabilirliği için yapılan sınır kaydırmaları ve boşluk köprülemeleri, ham zorunlu hizalama verisini bozmamalıdır. `crates/whixpi-timing/src/branches.rs` içindeki `build_isolated_branches(aligned_words, samples_16k, preset)` fonksiyonu ham hizalanmış kelime dizisinden **hiçbir ortak değiştirilebilir durum paylaşmayan 3 bağımsız dal** üretir:

```mermaid
flowchart LR
    RAW["Hizalanmış & NLP Normalize Kelimeler\n(aligned_words: Vec<WordRecord>)"]

    RAW -->|"Değiştirilmeden klon (0 mutasyon)"| B1["Dal 1: DMM Ham Dalı\n(branches.dmm_words)"]
    RAW -->|"refine_chronos_2(samples_16k)\n→ apply_word_bridge(word_bridge_ms)"| B2["Dal 2: Kelime SRT Dalı\n(branches.word_srt_words)"]
    RAW -->|"segment_miller_2(preset)\n→ apply_sentence_bridge_with_min_gap"| B3["Dal 3: Cümle SRT Dalı\n(branches.sentences)"]

    B1 --> O1["_veri.json\n_veri_timing.json\n_veri_words.csv"]
    B2 --> O2["_kelime.srt\n(export_all_with_word_srt)"]
    B3 --> O3["_cumle.srt · .vtt · .ass\n.lrc · .md · .docx · .odt · .txt"]
```

| Dal | İşlem Hattı | Temel Teknik Kurallar | Beslediği Çıktılar |
| :--- | :--- | :--- | :--- |
| **1. DMM Ham** (`dmm_words`) | Doğrudan `aligned_words.to_vec()` | Sıfır sınır kaydırma, sıfır köprüleme, sıfır zaman uydurma. Zamansız (`missing_*`) ve geçersiz (`invalid_timing`) kayıtlar kaynak sırasında eksiksiz korunur. | `_veri.json`, `_veri_timing.json`, `_veri_words.csv` |
| **2. Chronos 2.0 + Word Bridge** (`word_srt_words`) | `refine_chronos_2` → `apply_word_bridge` | 16 kHz PCM üzerinde 128 noktalı (8 ms) radix-2 FFT + 2,5 ms kaydırma adımı (`HOP_SAMPLES = 40`). İki bantlı RMS (**konuşma 375–3375 Hz** vs. bant dışı gürültü) + **Spectral Flux** başlangıç/bitiş oturtması. Türkçe fonetik duyarlılık: patlamalılar (`p/t/k/ç`: `-45/+20 ms`), sürtünmeliler (`s/ş/f/h`: `>= 2500 Hz` ek ağırlık), yumuşak `ğ` (`±10 ms`). Monotonluk (`word[i].end <= word[i+1].start`) korunur; `0 < boşluk <= word_bridge_ms` (`50/40/30/50 ms`) köprülenir. | Yalnızca `_kelime.srt` (`whixpi_export::export_all_with_word_srt` aracılığıyla) |
| **3. Miller 2.0 + Sentence Bridge** (`sentences`) | `segment_miller_2` → `apply_sentence_bridge_with_min_gap` | Resmi **Netflix Türkçe TTSG** dinamik programlama (DP) bölümleyicisi: `42 CPL`, `2 satır` (yetim kelime karşıtı dengeli 2 satır bölme), `17 CPS` (`music`: `20 CPS`), `833–7000 ms` (`music`: `500–8000 ms`), minimum boşluk `84 ms` (`music`: `40 ms`). Türkçe sıra sayısı (`"3. videosu"`, `"1. bölümde"`), kısaltma (`"Dr."`, `"vb."`, `"vs."`), soru eki (`mı/mi/mu/mü`), ayrı `de/da/ki`, bağlaç ve zarf-fiil (`-ıp/-erek`) sınır maliyetlerini uygular. | `_cumle.srt`, `.vtt`, `.ass`, `.lrc`, `.md`, `.docx`, `.odt`, `_duz_metin.txt`, `_zamanli.txt` |

> **Sözleşme Notu:** Bu bilinçli yalıtım nedeniyle `_veri_timing.json` / `_veri_words.csv` içindeki ham kelime zamanları ile `_kelime.srt` zamanları milisaniye düzeyinde farklılaşabilir; bu hata değil `DMM schema 1.0` gereğidir (ayrıntı: [`DMM_TIMING_CONTRACT.md`](DMM_TIMING_CONTRACT.md)).

### 4 İçerik Modu Varsayılan Parametreleri (`whixpi-core/src/mode.rs`)

| Mod | VAD Eşiği | Min Sessizlik / Konuşma | 5.1 Merkez / Vokal | Max CPS / CPL / Satır | Süre Aralığı / Min Boşluk | Cümle / Kelime Köprüsü |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `video` *(varsayılan)* | `0,45` | `350 / 150 ms` | Kapalı / Kapalı | `17 / 42 / 2` | `833–7000 ms / 84 ms` | `100 / 50 ms` |
| `film` | `0,40` | `400 / 140 ms` | **Açık** / Kapalı | `17 / 42 / 2` | `833–7000 ms / 84 ms` | `80 / 40 ms` |
| `music` | `0,25` | `250 / 100 ms` | Kapalı / **Açık** | `20 / 42 / 2` | `500–8000 ms / 40 ms` | `50 / 30 ms` |
| `podcast` | `0,50` | `450 / 180 ms` | Kapalı / Kapalı | `17 / 42 / 2` | `833–7000 ms / 84 ms` | `120 / 50 ms` |

---

## 3. Tek `ort::Environment` Paylaşımı ve Aşama-Sonu `drop()` Bellek Stratejisi

WHIXPI, ONNX modellerini `ort 2.0.0-rc.15` (`default-features = false`, `features = ["std", "ndarray", "load-dynamic"]`) üzerinden dinamik olarak yükler. Tek süreç içinde üç farklı ONNX modelinin ardışık ve düşük bellek iziyle çalışabilmesi iki mühendislik kararına dayanır (`crates/whixpi-cli/src/live_engine.rs` ve `pipeline.rs`):

### 3.1 Süreç-Geneli Tek `ort::Environment` (`SHARED_ORT_ENV`) ve Politika Tabanlı DLL Çözümleme
- `ort 2.0.0-rc.15` süreç düzeyinde tek bir `CURRENT_ENV` yuvası tutar; her aşamada yeni bir `Environment` oluşturup düşürmek sonraki aşamada bayat (*stale*) ortam hatasına yol açar.
- `live_engine.rs::shared_ort_env_with_policy()` tek bir `static SHARED_ORT_ENV: Mutex<Option<Environment>>` tutar ve **hiçbir zaman** panik riskli `ort::init()` çağrısını yapmaz; aktif güvenlik politikasına göre `onnxruntime.dll` / `libonnxruntime.{dylib,so}` yolunu belirlenimci sırayla çözer:
  1. Açık `explicit_dylib` parametresi
  2. Güvenilir ikili komşusu (`<exe_dir>/onnxruntime.dll`) — **MCP modunda (`allow_env_override = false`) arama burada durur; `ORT_DYLIB_PATH`, yazılabilir `models_dir` ve `PATH` kesinlikle reddedilir**
  3. Yalnız yerel CLI/GUI: `ORT_DYLIB_PATH` ortam değişkeni
  4. Yalnız yerel CLI/GUI + `allow_unverified_local_models = true`: `<models_dir>/onnxruntime.dll`
  5. Yalnız yerel CLI/GUI: `PATH` üzerindeki mutlak dizinler
- Ortam her zaman `.with_name("whixpi").with_telemetry(false)` ile kurulur — ONNX Runtime telemetrisi derleme ve çalışma zamanında kapalıdır.
- Üç ONNX motoru da bu ortak referansı alan `load_with_env(..., &env)` kurucusunu kullanır: `SileroVad::load_with_env`, `ParakeetOnnxEngine::load_with_env`, `OmniAsrOnnxAligner::load_with_env`.

### 3.2 Aşama-Sonu `drop()`, GPU+CPU Eşzamanlı Boru Hattı ve Sessizlik-Duyarlı Parça Kesimi
- **CPU-only boru hattı (`LiveOnnxPipelineEngine`):** Üç ONNX modeli hiçbir zaman aynı anda bellekte tutulmaz (`SileroVad` → `drop` → `ParakeetOnnxEngine` → `drop` → oturum içi önbellekli `OmniAsrOnnxAligner`, dinamik `4..=8` CPU iş parçacığı).
- **GPU+CPU eşzamanlı boru hattı (`LiveGgmlPipelineEngine`, yalnız `use_gpu && aligner_dir.is_some()`):** `whisper-cli.exe` GPU'da çalışırken CPU `OmniASR` zorunlu hizalaması `0 MiB` VRAM ile CPU'da koşar. `pipeline.rs` içindeki `thread::scope` + sınırlı `sync_channel(1)` kanalıyla:
  - GPU parça `N+1`'i çözerken (`4` CPU iş parçacığı, `-bs 5` kalitesine dokunmadan) ana iş parçacığı parça `N`'in `OmniASR` hizalamasını (`4..=8` dinamik CPU iş parçacığı + `LOG_SOFTMAX_EXP_CUTOFF = 24.0`) eşzamanlı tamamlar.
  - Parça 1 GPU'da işlenirken `warm_up_aligner()` CPU'da `OmniASR` oturumunu hazırlar.
  - **Sessizlik-duyarlı `180 sn` parça kesimi (`plan_pipeline_chunks_at_silence`):** Sabit zaman sınırında bir kelimenin ortasından kesmeyi önlemek için hedef pencerenin `±15 sn` çevresindeki en sessiz `≥300 ms` (`≤ -36 dBFS`) nefes boşluğundan **sıfır tekrarla** keser; sessizlik bulunmayan sürekli kayıtlarda güvenli `2 sn` örtüşme + `stitch_overlapping_chunks` yedek yoluna düşer.

```mermaid
flowchart LR
    S0["1. Decode\nsymphonia → 16 kHz f32 PCM"] --> S1["2. VAD\nSileroVad::load_with_env\n→ detect_speech()\n→ drop(silero)"]
    S1 --> S2["3. ASR\nParakeetOnnxEngine::load_with_env\n(encoder + decoder + joiner · 30 sn pencere)\n→ transcribe_chunk()\n→ drop(parakeet)"]
    S2 --> S3["4. Zorunlu Hizalama\nOmniAsrOnnxAligner::load_with_env\n(20 ms sütun-budamalı CTC Viterbi)\n→ align_words()\n→ drop(aligner)"]
    S3 --> S4["5. Shield + TR NLP + 3 İzole Dal + Export\n(Sıfır ONNX Oturumu Bellekte)"]
```

- **Sütun-Budamalı CTC Viterbi (`whixpi-align`):** `OmniAsrOnnxAligner`, tüm sözlük olasılık matrisini tutmak yerine yalnızca hedef kelimelerin karakter sütunlarını + blank sütununu bellekte üretir; 30 sn'lik pencerelerle uzun kayıtlarda sabit tepe bellek kullanır.
- **Süreç Düzeyi Kaynak Koruması (`whixpi-platform`):**
  - `EngineMutexGuard` (`Local\WhixpiEngineGpuLock`): Aynı anda iki ağır transkripsiyon işinin RAM/VRAM tüketmesini engeller (`WhixpiError::EngineBusy`, çıkış kodu `4`; `WAIT_ABANDONED` kurtarma destekli).
  - `ChildJobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`): Tauri masaüstü uygulaması kapandığında veya çöktüğünde `whixpi.exe serve-ipc` alt sürecinin asılı kalmasını (zombi süreç) işletim sistemi çekirdeği düzeyinde önler.
  - `ExecutionKeepAwake` (`PowerCreateRequest` / `PowerRequestExecutionRequired`): Uzun transkripsiyon sırasında Windows uykusunu engeller, `Drop` anında temizler.

- **Sürekli güncelleyici güvenliği (`whixpi-security::updater`):** `crates/whixpi-security/src/updater.rs` modülü, fail-closed `Minisign` (Ed25519) imza-önce (*verify-before-parse*) manifest doğrulamasını uygular: `is_release_pubkey_pinned()` boş/placeholder anahtarı `UpdateCheckOutcome::PubkeyNotPinned` ile reddeder; **`MAX_MANIFEST_BYTES = 256 KiB`** (`262.144` bayt) ve `MAX_SIGNATURE_BYTES = 16 KiB` sınırları kripto ve JSON ayrıştırmadan önce uygulanır; `#[serde(deny_unknown_fields)]`, `OFFICIAL_RELEASE_URL_PREFIX = "https://github.com/orcnt/WHIXPI/releases/"` ve **`ALLOW_DOWNGRADES = false`** derleme-zamanı değişmezi (`const { assert!(!ALLOW_DOWNGRADES); }`) ile sürüm düşürme kesin engellenir.
- **Taşınabilir & Kurulum `onnxruntime.dll v1.31.1` (MIT):** Kaynak deposu sıfır DLL içerir; resmi Windows Setup ve Portable dağıtım paketleri `SHA-256` doğrulamalı resmi Microsoft MIT **`onnxruntime.dll v1.31.1`** ikilisini `whixpi.exe` yanına yerleştirir (`ort` `load-dynamic` üzerinden yüklenir; MCP modunda `ORT_DYLIB_PATH` yok sayılır).
- **Güvenli yerel önizleme ses köprüsü (`read_preview_audio`):** Önizleme sekmesindeki tıkla-dinle ses oynatıcısı, yerel bir HTTP/WebSocket sunucusu açmadan Tauri IPC üzerinden sınırlı ses baytlarını okuyup bellek içi `blob:` URL'sine bağlar (`media-src 'self' blob:`, `connect-src 'self'`, `0` WHIXPI açık portu).
- **Vokal ayrıştırma (`whixpi-vocal`):** `PassthroughVocalSeparator` konuşma odaklı modlarda sıfır kayıp ve sıfır ek yükle çalışır; `OnnxVocalSeparator` ise `ContentMode::Music` için pencere kenar çıtırtılarını önleyen parçalı **Hann overlap-add** birleştirme mimarisini taşır (`demucs-v4-mit` resmi temiz MIT ONNX yayını pinlenene kadar indirme *fail-closed* tutulur).

---

## 4. Ölçülmüş Performans ve İkili Boyutu (`--release` & Faz 0)

Aşağıdaki CPU ölçümleri gerçek **120,0 sn** uzunluğundaki iki dilli Türkçe+İngilizce kayıt (`ant1_120s_16k.wav`, 16 kHz mono PCM, `3.840.078` bayt) ve **10,0 sn** dijital sıfır sessizlik negatif kontrolü (`silence_10s_16k.wav`) üzerinde **%100 CPU (`0 MiB` GPU VRAM)** ile alınmıştır *(Windows 11, 12 çekirdek CPU, 32.502 MiB RAM; Faz 0 ölçüm ortamı `onnxruntime 1.32.0`, `v1.0.0` dağıtım paketlerinde paketlenen sürüm resmi MIT `onnxruntime.dll v1.31.1`)*.

### 4.1 Uçtan Uca Saf Rust `whixpi.exe` Ölçümü

| Ölçüm | `--release` Profili | `--debug` Profili | Kanıt / Not |
| :--- | :---: | :---: | :--- |
| **`whixpi.exe` ikili boyutu** | **`14,29 MiB`** (`14.979.072` B, `v1.0.0`) | — | Saf Rust `1.101`, `edition 2024`, sıfır Python / sıfır gömülü ağırlık *(ilk `v0.1.0` ölçümü `13,18 MB`)* |
| **120 sn toplam uçtan uca süre** | **`14,36 sn`** | `18,50 sn` | 11 çıktı dosyası + sözlük uygulaması dahil |
| **Gerçek Zaman Faktörü (`RTF`)** | **`0,12`** (`8,4×` gerçek zamanlı) | `0,154` (`6,5×`) | GPU VRAM kullanımı: **`0 MiB`** |
| **Aşama kırılımı (`_veri_timing.json`)** | `decode`: `5 ms` · `vad`: `425 ms` · `asr_align`: `13.815 ms` · `timing`: `32 ms` | `decode`: `215 ms` · `vad`: `492 ms` · `timing`: `334 ms` | `315/315` hizalı kelime (`0` zamansız, `0` geçersiz), `40` Netflix-TR cümlesi |
| **10 sn dijital sessizlik negatif kontrolü** | **`0` kelime · `0` uyarı** | `1,199 sn` · **`0` kelime · `0` uyarı** | `status = "success"`, `0` konuşma segmenti |

### 4.2 Faz 0 Bileşen Bazlı CPU Ölçümleri (`09 — Faz 0 Raporu`)

| Model / Bileşen | Lisans | Disk Boyutu | Yükleme (sn) | 120 sn İşleme (sn) | CPU RTF | 1 Saatlik Video Tahmini (CPU) |
| :--- | :---: | ---: | ---: | ---: | :---: | :---: |
| **Silero VAD v6.2** (FP32 ONNX) | `MIT` (Yeşil) | `2,22 MiB` | `0,047` | `0,428` | `0,0036` (`280×`) | `~13 sn` |
| **QiTV Parakeet TDT 0.6B INT8** | `CC-BY-4.0` (Yeşil) | `646,86 MiB` | `0,959` | `4,376` | `0,0365` (`27,4×`) | `~2 dk 11 sn` |
| **OmniASR CTC 300M INT8** | `Apache-2.0` (Yeşil) | `349,84 MiB` | `0,478` | `~5,82` *(15 sn: `0,727`)* | `0,0485` (`20,6×`) | `~2 dk 55 sn` |

### 4.3 Canlı 18,5 Dakika GPU+CPU Boru Hattı Ölçümü (`v1.0` Hız Paketi · RTX 4060 Ti + Ryzen 5 7500F)

Gerçek **`18,5 dk` (`1.111,6 sn`)** örnek Türkçe YouTube kaydında (`bitig-large-v1.0-q5_0` CUDA `-bs 5` + `omniasr-ctc-300m-int8` + tüm **11 biçim / 13 dosya**):

| Ölçüm | Önceki Ardışık Hat (`10 × 120 sn`) | Yeni Eşzamanlı Boru Hattı (`180 sn` Sessizlik Kesimli) | Kazanım |
| :--- | :---: | :---: | :--- |
| **Toplam uçtan uca süre** | `185,2 sn` | **`108,3 sn`** (`10,27×` gerçek zamanlı) | **-76,9 sn (`%41,5` hızlı · `1,71×`)** |
| **`asr_align` aşaması** | `179,40 sn` | **`101,65 sn`** | **-77,75 sn** |
| **Zirve GPU VRAM artışı / `+5 sn` sonrası** | — | **`+2.186 MB`** (`~2,13 GB` < `4 GB` bütçe) / **`-35 MB`** | `%100` temiz VRAM serbest bırakma |
| **Zirve toplam RAM** | — | **`2.371,5 MB`** (`whixpi`: `1.802,6` + `whisper-cli`: `581,4`) | Sınırlı `sync_channel(1)` bellek izi |
| **Kalite kapısı** | `2823` kelime, `0` uyarı | **`2825` kelime, `399` cümle, `0` uyarı, `0` sınır tekrarı, `0` `>42 CPL`** | Sıfır kalite ödünü |

> **İlgili Belgeler:**
> - Veri ve zamanlama sözleşmesi: [`DMM_TIMING_CONTRACT.md`](DMM_TIMING_CONTRACT.md)
> - STRIDE tehdit modeli ve sertleştirme: [`THREAT_MODEL.md`](THREAT_MODEL.md)
> - 17 araçlı MCP sunucu referansı: [`MCP_REFERENCE.md`](MCP_REFERENCE.md)
> - Crate API sözleşmesi: [`CRATE_API_CONTRACT.md`](CRATE_API_CONTRACT.md)
> - Güvenlik politikası ve CSP/updater ayrıntısı: [`../SECURITY.md`](../SECURITY.md)
> - Model lisansları (`6` katalog girdisi): [`../MODEL_LICENSES.md`](../MODEL_LICENSES.md)
