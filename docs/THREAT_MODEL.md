# WHIXPI Tehdit Modeli (`THREAT_MODEL.md`)

> **Metodoloji:** STRIDE (**S**poofing, **T**ampering, **R**epudiation, **I**nformation Disclosure, **D**enial of Service, **E**levation of Privilege)
> **Kapsam:** `whixpi-cli` (`whixpi.exe`), 14 destek crate'i ve `apps/whixpi-desktop` (Tauri v2.13.1 + Svelte 5).
> **Temel Mimari Duruş:** **0 dinleme ağ portu**, **0 telemetri**, **varsayılan kapalı (fail-closed)** yetki ve tedarik zinciri kapıları.

---

## 1. Güven Sınırları ve Saldırı Yüzeyi

WHIXPI hiçbir koşulda yerel HTTP veya WebSocket sunucusu açmaz (`whixpi.exe` ve `whixpi-desktop.exe` kendi süreçlerinde `0` TCP Listen / `0` UDP tutar; masaüstü katmanındaki işletim sistemi WebView2 alt süreci `msedgewebview2.exe` standart geçici yüksek UDP soketleri açabilir, `0` TCP Listen). Tüm bileşenler arası iletişim `stdio` boruları (JSON-RPC 2.0 veya JSON Lines) ve Tauri v2 IPC üzerinden yürür. Masaüstü WebView katmanı `withGlobalTauri: false`, katı CSP (`default-src 'self'; script-src 'self'; connect-src 'self'`) ve asgari yetkili capability politikasıyla (`capabilities/default.json` — ham `fs` veya `shell` izni yok; `opener` yalnızca `https://github.com/**` ve `https://huggingface.co/**` adreslerine açık) sınırlandırılmıştır.

```mermaid
flowchart TD
    subgraph EXT["Dış Güvenilmez Bölge (Ağ & Medya)"]
        HF["HTTPS Model Kaynakları\n(huggingface.co · *.hf.co · github.com · raw.githubusercontent.com)"]
        MEDIA["Güvenilmez Medya / DMM JSON / Sözlük Dosyaları\n(kötü amaçlı adlar, prompt injection, dev boyutlar)"]
        AI["AI İstemcisi / LLM\n(prompt injection riski altında)"]
    end

    subgraph TB1["Güven Sınırı 1: MCP stdio Kapısı"]
        MCP["whixpi mcp\n(security.toml her çağrıda yeniden okunur\n+ 6 Şalter + AllowedRootsGuard cap-std 4.0.3)"]
    end

    subgraph TB2["Güven Sınırı 2: Masaüstü Kabuk"]
        WV["Svelte 5 WebView\n(Katı CSP · Ham FS/Shell Yok)"]
        TAURI["Tauri v2 Rust Arka Ucu\n(64 MiB JSON · 2 MiB Sözlük Sınırı\n+ save_security_config_human_only)"]
    end

    subgraph TB3["Güven Sınırı 3: Yerel Motor & Depolama"]
        ENG["whixpi.exe Motoru\n(SetDefaultDllDirectories · WerSetFlags NOHEAP\n· EngineMutexGuard · ChildJobObject)"]
        MOD["ModelManager\n(40-hex SHA · Pasif Uzantı · .part Cap · SHA-256)"]
        LOG["SanitizingRollingWriter\n(5 MiB x 5 · Çift Katmanlı PII Sansürü)"]
        SEC_FILE["security.toml\n(Yalnız İnsan / Masaüstü UI Yazabilir)"]
    end

    AI <-->|"stdio JSON-RPC 2.0"| MCP
    WV <-->|"Tauri Commands"| TAURI
    TAURI <-->|"stdio JSONL (serve-ipc)"| ENG
    MCP --> ENG
    MCP -.->|"Yalnız Salt-Okunur"| SEC_FILE
    TAURI -->|"Yalnız İnsan Eylemi"| SEC_FILE
    HF -->|"HTTPS TLS>=1.2 · Max 5 Redirect"| MOD
    MEDIA --> ENG
    ENG --> LOG
    TAURI --> LOG
```

---

## 2. STRIDE Tehdit Analizi ve Uygulanan Kontroller

### Tehdit 1 — MCP Prompt Injection ve Yetki Yükseltme
- **STRIDE Kategorisi:** Elevation of Privilege (E), Tampering (T), Information Disclosure (I)
- **Saldırı Senaryosu:** Kötü amaçlı bir video ses kaydı, dosya adı veya transkript metni içinde gizlenen prompt injection talimatı, bağlı AI ajanını `whixpi_config_set` çağırarak kendi yetkilerini (`mcp_enabled`, `mcp_allow_model_manage`, `allowed_roots`) genişletmeye, log sansürünü kapatmaya ya da `..`, symlink/junction, NTFS Alternate Data Stream (`file.mp4:hidden`), UNC (`\\server\share`) veya Windows ayrılmış aygıt adlarıyla (`CON`, `NUL`, `COM¹`, `LPT³`) izinli klasör dışındaki özel dosyalara erişmeye zorlar.
- **Uygulanan Kontroller:**
  1. **`security.toml` Fiziksel Ayrımı ve Yetki Yükseltme Kilidi:** Güvenlik politikası (`security.toml`) uygulama tercihlerinden (`config.toml`) fiziksel olarak ayrılmıştır (`crates/whixpi-platform/src/config_store.rs`). `save_security_config_human_only` fonksiyonuna MCP katmanından hiçbir çağrı yolu yoktur. `whixpi-cli/src/pipeline.rs` içindeki `is_security_locked_key` ve `is_mcp_restricted_key` fonksiyonları tüm `mcp*`, `allowed_root*`, `security*`, `allow_unverified_local_models`, `require_signed_version`, `enable_unsafe_trace`, `*redact*`, `output_dir_override`, `models_dir`, `hf_endpoint_override`, `check_updates_on_start`, `log_level` ve `history_mode` yazımlarını `WhixpiError::PrivilegeEscalationBlocked` (çıkış kodu `3`) ile reddeder.
  2. **6 Bağımsız Şalter + Varsayılan Kapalı Ana Şalter:** `SecurityConfig::default()` içinde `mcp_enabled = false` doğar; her `dispatch_tool_call` çağrısı `security.toml` dosyasını diskten taze okur.
  3. **Tutamak Tabanlı Klasör Çiti (`cap-std 4.0.3`):** `whixpi-security/src/paths.rs::AllowedRootsGuard` (`RUSTSEC-2026-0482` yamalı `cap-std 4.0.3` `Dir` tutamakları):
     - Boş `allowed_roots` listesi *fail-closed* çalışır (`PathOutsideAllowedRoots`).
     - Her yol sözdizimsel olarak denetlenir: NUL/kontrol baytları, `\\`, `//` ve karışık eğik çizgi UNC/cihaz ad alanları (`/\`, `\/`), `..` üst dizin geçişi, sürücü harfi dışındaki `:` (NTFS ADS), `< > " | ? *`, sonda nokta/boşluk ve Windows ayrılmış aygıt adları (`CON`, `PRN`, `AUX`, `NUL`, `COM0..9`, `LPT0..9` ile ISO-8859-1 üst simgeli `COM¹/²/³`, `LPT¹/²/³`) reddedilir.
     - Dizin segmentleri `cap_std::fs::Dir` üzerinden tek tek yürünür; her segmentte `symlink_metadata` + Win32 reparse-tag denetimiyle gerçek symlink ve NTFS junction kaçışları engellenir *(OneDrive `IO_REPARSE_TAG_CLOUD*` yer tutucuları gerçek symlink/mount-point'ten ayrılır, `>260` krk `\\?\C:\` önekleri sürücü harfi bazında normalize edilir)*, dosya tutamak üzerinden TOCTOU-dirençli açılır ve `dunce::canonicalize` ile derinlemesine doğrulama yapılır.
  4. **Yol Maskeleme:** `whixpi_config_get` çıktısında `models_dir` ve `output_dir_override` alanları `<configured_path>` olarak maskelenir (`mask_mcp_config_value`).
- **Doğrulama:** `crates/whixpi-security/tests/security_adversarial.rs`, `crates/whixpi-cli/src/mcp.rs` birim testleri.

---

### Tehdit 2 — Model Tedarik Zinciri ve Pickle RCE
- **STRIDE Kategorisi:** Tampering (T), Elevation of Privilege (E)
- **Saldırı Senaryosu:** Saldırgan bir Hugging Face deposunun `main` dalını değiştirir, PyTorch pickle (`.pt`/`.pth`/`.pkl`/`.ckpt`) aracılığıyla kod yürütmeye çalışır, HTTP yönlendirmesiyle trafiği sahte sunucuya çeker veya devasa bozuk bir akış göndererek diski doldurur.
- **Uygulanan Kontroller:**
  1. **HTTPS İzin Listesi, Ham Pre-Parse URL Güvenliği & Yönlendirme Politikası (`whixpi-security/src/download.rs`, `whixpi-models/src/manager.rs`):** `reqwest` (`rustls`, `openssl-sys` `deny.toml` ile yasaklı) `https_only(true)` ve `TLS_1_2` minimum sürümüyle kurulur. `Url::parse` öncesinde `verify_raw_url_safety` çalışarak ham `\`, `\0`/kontrol karakterleri (`< 0x20`, `0x7F`, `\r\n`/`\t`), `..` segmentleri ve çok-katmanlı `%2e`/`%2f`/`%5c`/`%00`/`%252e`/`%252f`/`%255c` (*double/nested encoding*) kaçışlarını reddeder (imzalı CDN query string'lerindeki meşru `%2F` korunur). `hf_endpoint_override` değeri `trim()` öncesi kontrol/ters-bölü denetiminden geçirilir ve `localhost`, `*.localhost`, IPv4/IPv6 (ondalık biçimler dâhil), sonda `.` ve `..` barındıran değerler reddedilir. Gömülü URL kimlik bilgileri (`user:pass@`) yasaktır. İzinli sunucular: `huggingface.co`, `*.hf.co`, `github.com`, `raw.githubusercontent.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com` (+ yalnızca HTTPS `hf_endpoint_override`). Özel yönlendirme politikası en fazla `5` sıçramaya izin verir ve **her sıçramada** `verify_redirect_url` çalıştırır.
  2. **Değişmez 40-Hex Commit SHA Pinleme:** Hugging Face `/resolve/<40-hex>/` ve `raw.githubusercontent.com/<owner>/<repo>/<40-hex>/` biçimi zorunludur; hareketli referanslar (`/resolve/main/`, `/master/`) ve kısa hash'ler reddedilir.
  3. **Pasif Tensör Uzantı İzin Listesi:** Yalnızca `.onnx`, `.onnx_data`, `.gguf`, `.bin`, `.safetensors`, `.json`, `.txt`, `.vocab`, `.model`, `.tokens`, `.bpe` kabul edilir. `.pt`, `.pth`, `.pkl`, `.pickle`, `.ckpt`, `.exe`, `.dll`, `.bat`, `.cmd`, `.ps1`, `.sh`, `.py`, `.pyc`, `.msi`, `.vbs`, `.js`, `.so`, `.dylib` açıkça reddedilir.
  4. **Atomik `.part` Bayt Tavanı & Sabit-Zamanlı `SHA-256`:** İndirme öncesi `fs4::available_space >= total_bytes * 2` disk alanı ve `Content-Length <= spec.bytes` denetlenir. Akış `<dosya>.part` içine yazılırken `next_written > spec.bytes` anında kesilir ve `.part` silinir. İndirme sonunda `written == spec.bytes` ve sabit-zamanlı `SHA-256` (`constant_time_eq_bytes` + `verify_sha256_file`) doğrulanmadan atomik yeniden adlandırma yapılmaz; uyumsuzlukta `.part` silinir.
  5. **Fail-Closed Katalog & Lisans Kapısı:** Yer tutucu sabitleri (`PENDING_COMMIT_SHA`, `PENDING_SHA256`) taşıyan modeller (`demucs-v4-mit`) indirilmez. Sarı lisans rozetli modeller (`nizarcan-parakeet-tr-en-0.6b`) ağ/disk işlemi öncesi açık `accept_license_id` onayı ister.
  6. **Rust Bağımlılık Tedarik Zinciri (`deny.toml`):** `unknown-registry = "deny"`, `unknown-git = "deny"`, `wildcards = "deny"`, yasaklı crate'ler (`openssl-sys`, `fs2`, `file-rotate`).
- **Doğrulama:** `crates/whixpi-security/tests/security_adversarial.rs`, `crates/whixpi-models/tests/model_manager.rs`, Faz 0 canlı 5/6 model pin doğrulaması.

---

### Tehdit 3 — Yerel Log PII ve Gizli Anahtar Sızıntısı
- **STRIDE Kategorisi:** Information Disclosure (I)
- **Saldırı Senaryosu:** Kullanıcının Windows/macOS/Linux kullanıcı adı, boşluk içeren klasör/medya adları (`D:\Media\Project V2\Gizli Dosya.mp4`, `C:\Users\Ali Yilmaz\My Documents\kayit.mp4`, `\\nas\My Share\...`), gizli transkript metni veya ortamda bulunan API token'ları (`hf_*`, `ghp_*`, `Bearer`, `sk-*`) yerel loglara, FFmpeg `stderr` mesajlarına, çökme dökümlerine veya GitHub Issue tanı paketine sızar.
- **Uygulanan Kontroller:**
  1. **Katman 1 — İzin-Listeli Yapısal Loglama & RAM Geçmişi:** Motor logları (`TRANSCRIBE_DONE` vb.) yalnızca `job_hash_8hex`, `mode`, `file_ext`, `has_non_ascii_path`, sayısal istatistikler ve `exit_code` yazar; ham transkript veya tam dosya yolu içermez. `HallucinationShield` uyarıları metin alıntılamaz. Geçmiş modu varsayılan `HistoryMode::SessionRamOnly` olarak diske yazmaz.
  2. **Katman 2 — `SanitizingRollingWriter` ve Tek-Geçişli Boşluklu Yol Maskeleme (`whixpi-log`):**
     - Diske giden her satır (`tracing` + panic kancası + parçalı `Write` tamponlaması) `sanitize_line()` süzgecinden geçer.
     - Aktif `%USERPROFILE%`/`$HOME` ve `%USERNAME%`/`$USER`/`$LOGNAME` değerleri dinamik derlenir; tırnaklı ve tırnaksız boşluk içeren Windows, UNC (`\\?\UNC\`, `\\sunucu\paylaşım`), Unix (`/Users/`, `/home/`, `/tmp/`, `/var/`, `/opt/`) ve `<USER>\...` yolları **tek-geçişli tarayıcıyla** (`redact_unquoted_paths` + `scan_unquoted_path_end`) `<USER>\<PATH:ext=.mp4,non_ascii=false>` biçimine indirgenir.
     - `hf_*` (güvenli `hf_endpoint_override` gibi anahtar adları hariç), `gh[pousr]_*`/`github_pat_*`, `Bearer`, `sk-*`, `key=value` gizli alanları ve URL `user:pass@` kimlikleri `[REDACTED_SECRET]` ile değiştirilir. `sanitize_line` idempotenttir (`kv_secret` ve `bearer_token` kuralları `[REDACTED_SECRET]]` üretmez; `quoted_path` önceden maskelenmiş `<USER>\<PATH:...>` belirtecini korur).
     - `\r`/`\n` düzleştirilir (log injection önleme) ve satırlar `<= 1024` UTF-8 karakterde kesilir.
     - `SanitizingRollingWriter`, `pending_line` tamponunu paylaşılan mutex yerine **handle-yerel** tutarak çok iş parçacıklı parçalı yazımların birbirine karışmasını veya sızıntı yapmasını önler (`Drop` anında yarım kalan satırı kilit altında sansürleyip yazar).
     - Sabit `5 MiB × 5` kademesiz yuva (`whixpi-0.log`..`whixpi-4.log`), 14 günlük otomatik budama ve `purge_all_logs`.
  3. **FFmpeg `stderr` ve Tanı Paketi Çift Sansürü:** `whixpi-audio/src/ffmpeg.rs::redact_inline_paths` alt süreç hata çıktılarını ham hâliyle yukarı taşımaz; `whixpi-log/src/bundle.rs::build_diagnostic_bundle` donanım, model ve son 200 log satırını ikinci kez sansürler ve kullanıcıya tam önizleme gösterir.
  4. **Yığın Dökümü Engeli:** `WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP)` Windows çökme dökümlerinde ses/transkript tamponlarının bellekle birlikte diske yazılmasını engeller.
- **Doğrulama:** `proptest 1.12.0` özellik testleri (`proptest_writer_output_never_leaks_pii` + `whixpi-log/src/sanitize.rs` testleri).

---

### Tehdit 4 — Windows DLL Hijacking ve Güvenilmeyen Arama Yolu
- **STRIDE Kategorisi:** Elevation of Privilege (E), Tampering (T)
- **Saldırı Senaryosu:** Saldırgan kullanıcının çalışma dizinine (`CWD`) veya yazılabilir bir klasöre zararlı bir `onnxruntime.dll`, sistem DLL'i veya sahte `whixpi.exe` bırakarak sürecin bağlamında kod çalıştırır; ya da FFmpeg komut satırına enjekte edilen özel medya/playlist protokolüyle ağ isteği (SSRF) tetikler.
- **Uygulanan Kontroller:**
  1. **Süreç Başlangıç Sertleştirmesi (`whixpi-platform/src/win.rs::harden_process_startup`):** Hem `whixpi-cli/src/main.rs` hem de `apps/whixpi-desktop/src-tauri/src/lib.rs` açılışının ilk adımı olarak çağrılır:
     - `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)` — geçerli çalışma dizini (CWD) ve güvenilmeyen `PATH` girdilerinden DLL yüklenmesini engeller.
     - `WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP)` — yığın bellek dökümünü kapatır.
  2. **Kabuksuz Alt Süreçler, `ChildJobObject` & FFmpeg Protokol Kilidi:** Hiçbir yerde `cmd /c` veya kabuk çağrılmaz (`Command::new` doğrudan + `CREATE_NO_WINDOW` + `LC_NUMERIC=C`). FFmpeg/FFprobe her çağrıda `-nostdin -hide_banner -loglevel error -protocol_whitelist file,pipe` ile yerel dosya/boru dışındaki tüm ağ protokollerine kapatılır. Hem `whixpi-audio/src/ffmpeg.rs` (`DEFAULT_FFPROBE_TIMEOUT = 30 s`, `DEFAULT_FFMPEG_TIMEOUT = 15 dk`, stdout tavanları `4 MiB`/`1 GiB`, stderr `64 KiB` + drenaj) hem de `whixpi-asr/src/subprocess_runner.rs` (`DEFAULT_SUBPROCESS_TIMEOUT_SECS = 1200 s`, `16 MiB` bounded pipe drenajı, `create_new(true)` atomik geçici dosya) alt süreçleri **`ChildJobObject` (`KILL_ON_JOB_CLOSE`)** içinde çalıştırır.
  3. **Zombi Süreç Engeli:** Tauri, `whixpi.exe serve-ipc` sürecini `ChildJobObject` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) içine atar.
  4. **ORT DLL ve Model Bütünlük Politikası (`whixpi-cli/src/live_engine.rs`):** MCP modunda (`allow_env_override == false`) `WHIXPI_MODELS_DIR`, `ORT_DYLIB_PATH` ve yazılabilir `<models_dir>/onnxruntime.dll` **kesinlikle yüklenmez**; yalnız ikili yanındaki güvenilir `onnxruntime.dll` kabul edilir. `allow_unverified_local_models == false` (varsayılan) iken `LiveOnnxPipelineEngine` ve `SileroVad`, `ModelManager::verify_model` `SHA-256` doğrulaması geçmeyen ağırlıkları yüklemeyi reddeder.
  5. **Sabit Geliştirici Yolu Yasağı (Kapandı):** `apps/whixpi-desktop/src-tauri/src/lib.rs` içinde sabit geliştirici yolu kullanılmaz; `CARGO_TARGET_DIR` yalnızca `#[cfg(debug_assertions)]` geliştirme derlemelerinde okunur, üretim (`--release`) derlemelerinde devre dışıdır.

---

### Tehdit 5 — İmzalanmamış Güncelleme ve Sürüm Düşürme
- **STRIDE Kategorisi:** Tampering (T), Repudiation (R)
- **Saldırı Senaryosu:** MITM saldırganı, ele geçirilmiş bir ayna sunucu veya kötü niyetli bir MCP çağrısı; imzasız, kendi-imzalı (*self-signed*) ya da bilinen bir açığı içeren eski sürümlü bir WHIXPI paketi kurmaya çalışır.
- **Uygulanan Kontroller:**
  1. **Tauri Updater Politikası (`apps/whixpi-desktop/src-tauri/tauri.conf.json`):**
     - `"requireSignedVersion": true`
     - `"allowDowngrades": false`
     - `"endpoints": []` ve `"pubkey": ""` *(üretim sürüm anahtarı atanana kadar fail-closed)*.
     - `AppConfig::check_updates_on_start = false` (varsayılan sıfır arka plan ağ isteği).
  2. **MCP Güncelleme Kapısı (`whixpi_update_apply`):**
     - Ayrı Şalter 6b (`mcp_allow_update_apply`, varsayılan `false`) gerektirir.
     - Boş `signature_text` anında reddedilir (`WhixpiError::SignatureVerification`, çıkış kodu `3`).
     - Boş `PINNED_RELEASE_PUBKEY` (geliştirme derlemeleri) *fail-closed* reddedilir; dışarıdan gönderilen açık anahtar asla kabul edilmez.
     - Paket dosyası `AllowedRootsGuard` içinde doğrulanır, `<= 256 MiB` sınırından geçer ve **`minisign-verify 0.3.2`** (`verify_minisign_bytes`, Ed25519/Minisign) ile kriptografik olarak doğrulanır.
     - Doğrulama geçse bile MCP doğrudan yürütülebilir dosya çalıştırmaz; yalnızca imzalı yükleyiciye devir durumunu döner (`"applied": false`).

---

### Tehdit 6 — Bellek Tükenmesi, DoS ve Çıktı Enjeksiyonu
- **STRIDE Kategorisi:** Denial of Service (D), Tampering (T)
- **Saldırı Senaryosu:** Çok büyük bir DMM JSON/sözlük/güncelleme dosyası belleği tüketir; eşzamanlı çoklu iş çağrıları OOM oluşturur; özel karakter içeren medya adları veya transkript metinleri DOCX/ODT XML, ASS stil veya WebVTT yapısını bozar.
- **Uygulanan Kontroller:**
  1. **Sıkı Boyut Tavanları:**
     - DMM JSON yükleme (`load_dmm_document` — `src-tauri/src/lib.rs`): **`64 MiB`** (`MAX_DMM_JSON_BYTES = 64 * 1024 * 1024`), hem `metadata().len()` hem okunan bayt uzunluğu üzerinde çift denetimli.
     - Sözlük dosyası içe aktarma (`load_glossary_entries_from_path`): **`2 MiB`** (`MAX_GLOSSARY_BYTES = 2 * 1024 * 1024`).
     - MCP güncelleme paketi (`validate_update_payload_size` — `whixpi-cli/src/mcp.rs`): **`256 MiB`** (`MAX_UPDATE_PAYLOAD_BYTES = 256 * 1024 * 1024`).
     - Model indirme: her dosya için tam manifest bayt tavanı + `2×` boş disk alanı; transkripsiyon çıktısı öncesi `MIN_FREE_DISK_BYTES = 32 MiB`.
     - `stdio` JSON satır tavanı (`whixpi mcp` ve `whixpi serve-ipc`): **`1 MiB`** (`1.048.576` bayt bounded line reader; aşırı uzun satırlar OOM yapmadan güvenli hata yanıtıyla reddedilir).
     - CTC Viterbi bellek sınırı (`whixpi-align/src/viterbi.rs`): **`MAX_VITERBI_CELLS = 64_000_000`** (~`256 MiB` `u32` backpointer matrisi, `checked_mul` korumalı).
     - Resample üst sınırları (`whixpi-audio/src/resample.rs`): `MAX_SOURCE_SAMPLE_RATE_HZ = 768_000`, giriş/çıkış tavanı `256 Mi` örnek.
     - Log sınırı: satır `<= 1024` karakter, tampon `<= 64 KiB`, toplam disk `<= 25 MiB` (`5 MiB × 5`).
  2. **Eşzamanlılık Koruması:** `EngineMutexGuard` (`Local\WhixpiEngineGpuLock`) aynı anda yalnızca tek ağır motor koşusuna izin verir (`EngineBusy`, çıkış kodu `4`).
  3. **Çıktı Biçimi Enjeksiyon Koruması (`whixpi-export`):**
     - `DOCX` / `ODT`: tüm XML metinleri ve konuşmacı adları kaçışlanır, geçersiz XML kontrol karakterleri (`\0`, `\x08`, `\x0B`, `\u{FFFE}`, `\u{FFFF}`) ayıklanır; `ODT` `mimetype` girdisi sıkıştırmasız (`Stored`) ve ilk sırada yazılır.
     - `ASS`: kullanıcı metnindeki `{...}` stil geçersiz kılma blokları etkisizleştirilir, yalnızca WHIXPI'nin ürettiği `{\kf...}` karaoke etiketine izin verilir.
     - `VTT`: cue gövdesindeki `-->` dizileri `->` olarak etkisizleştirilir.
     - Dosya adı gövdesi: `sanitize_output_stem` (120 karakter sınırı, geçiş/özel karakter temizliği, Windows ayrılmış ad öneki).

---

## 3. Sürüm Politikası ve Fail-Closed Güvenlik Kapıları (`v1.0.0`)

Kod tabanında şeffaf olarak izlenen güvenlik kapıları:

| # | Konum | Mevcut Durum (`v1.0.0`) | Politika / Gelecek Sürüm Notu |
| :-: | :--- | :--- | :--- |
| 1 | `apps/whixpi-desktop/src-tauri/src/lib.rs` (geliştirici yolu arama) | **KAPANDI (`v1.0.0`)** — sabit yol kaldırıldı; `dev_target_dir = None` ve `PATH` fallback'i `--release`'te kapalı (`CARGO_TARGET_DIR` yalnız `#[cfg(debug_assertions)]`) | Üretim (`--release`) derlemelerinde mevcut değildir |
| 2 | `tauri.conf.json` (`plugins.updater.pubkey`) & `whixpi-cli/src/mcp.rs` (`PINNED_RELEASE_PUBKEY`) | Bilinçli olarak boş (`""`, *fail-closed*) | `v1.0.0` `SHA256SUMS.txt` ile doğrulanır; uygulama içi imzasız güncellemeler reddedilir (çevrimdışı `Minisign` gelecek `1.x` için isteğe bağlı) |
| 3 | `crates/whixpi-models/src/catalog.rs` (`demucs-v4-mit`) | Bilinçli olarak `PENDING_SHA256` (*fail-closed*) | `v1.1` hedefi: resmi temiz MIT ONNX dışa aktarımı yayınlanıp tam bayt boyutu + `SHA-256` pinlenecek |
