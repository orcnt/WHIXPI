<div align="center">

# WHIXPI

**Türkçe** | [English](README.en.md)

**%100 yerel, sıfır telemetrili, sıfır açık portlu, Türkçe öncelikli kelime/cümle zamanlamalı altyazı stüdyosu, CLI ve `stdio` MCP sunucusu — saf Rust + Tauri v2.**

[![Lisans: MIT](https://img.shields.io/badge/Lisans-MIT-2ea44f.svg)](LICENSE)
[![Rust 1.101 · Edition 2024](https://img.shields.io/badge/Rust-1.101%20%7C%202024-orange.svg)](Cargo.toml)
[![Tauri v2.13.1](https://img.shields.io/badge/Tauri-v2.13.1-24C8DB.svg)](apps/whixpi-desktop)
[![Telemetri: 0](https://img.shields.io/badge/Telemetri-0-brightgreen.svg)](PRIVACY.md)
[![Açık Port: 0](https://img.shields.io/badge/A%C3%A7%C4%B1k%20Port-0%20(stdio)-brightgreen.svg)](SECURITY.md)

</div>

---

**WHIXPI**; ekran kartı olmadan bile hızlı çalışan, sesinizi ve transkriptinizi bilgisayardan dışarı çıkarmayan, **20 ms** kelime düzeyinde zorunlu hizalama yapan açık kaynaklı bir transkripsiyon ve altyazı üretim motorudur.

Tek bir saf Rust motoru (`whixpi.exe`), **hiçbir ağ portu açmadan** üç kapıdan sunulur:

- **Masaüstü Arayüzü (`Tauri v2.13.1` · `Svelte 5` · `Tailwind CSS v4`):** Motorla yalnız `stdio` JSON Lines (`serve-ipc`) üzerinden haberleşir. Çoklu dosya kuyruğu, Transkripsiyon Dili (`TR`/`EN`/`Auto`), Konuşma Modeli seçici, katlanır Gelişmiş Zamanlama ayarları, tıkla-dinle Önizleme oynatıcısı, gecikmeli bilgi baloncukları ve meta-veri tabanlı yerel geçmiş içerir.
- **Komut Satırı (`whixpi`):** `11` alt komutlu, betiklenebilir, deterministik çıkış kodlu, JSON/JSONL çıktılı otomasyon aracı.
- **Yapay Zekâ Köprüsü (`whixpi mcp`):** `stdio` JSON-RPC 2.0 MCP sunucusu — `17` araç, varsayılan kapalı ana şalter (`mcp_enabled = false`), granüler `6` yetki grubu ve `cap-std` klasör çiti.

> **Lisans ilkesi:** Kaynak kod **%100 MIT** lisanslıdır ([`LICENSE`](LICENSE)). Depoda **hiçbir yapay zekâ model ağırlığı bulunmaz**; modeller ilk kullanımda 40 karakterlik commit SHA + tam bayt boyutu + `SHA-256` doğrulamasıyla doğrudan upstream kaynaklardan indirilir.

---

## Ekran Görüntüleri

| Çeviri Ekranı (Karanlık Mod · TR) | Çeviri Ekranı (Sıcak Taş Aydınlık Mod · TR) |
| :---: | :---: |
| ![WHIXPI Çeviri Ekranı — Karanlık Mod](docs/screenshots/01-transcribe-dark-tr.png) | ![WHIXPI Çeviri Ekranı — Aydınlık Mod](docs/screenshots/02-transcribe-light-tr.png) |
| **Bilgi Baloncuğu (~700 ms gecikmeli)** | **Tıkla-Dinle Önizleme ve Düzenleme (Karanlık Mod)** |
| ![Bilgi Baloncuğu](docs/screenshots/03-tooltip-dark-tr.png) | ![Önizleme Ekranı — Karanlık Mod](docs/screenshots/04-preview-dark-tr.png) |
| **Modeller ve Başlangıç Paketi (Karanlık Mod)** | **MCP ve Güvenlik Anahtarları (Karanlık Mod)** |
| ![Modeller Ekranı — Karanlık Mod](docs/screenshots/05-models-dark-tr.png) | ![MCP Ayarları Ekranı — Karanlık Mod](docs/screenshots/06-mcp-dark-tr.png) |

---

## Öne Çıkan Yenilikler (`v1.0`)

- **İkili Başlangıç Paketi (Standart CPU + Yüksek Doğruluk GPU):** `Modeller` sekmesinde herkes için hızlı **Standart Başlangıç Paketi** (`~999 MB`, `0 MiB` VRAM) ve en yüksek Türkçe doğruluğu için **Yüksek Doğruluk Paketi** (`Bitig Large v1.0` + `Silero VAD` + `OmniASR` + tek tıkla `SHA-256` doğrulamalı resmi `ggml-org/whisper.cpp` kurucusu).
- **Sıfır kalite kayıplı GPU+CPU eşzamanlı boru hattı (`~10,3×` gerçek zamanlı):** GPU sonraki parçayı çözerken CPU önceki parçanın `20 ms` `OmniASR` hizalamasını paralel yürütür; sessizlik-duyarlı `180 sn` parça kesimi sayesinde kelimeler sınırdan bölünmez (`18,5 dk` videoda `108,3 sn`, peak `ΔVRAM +2,13 GB`, `+5 sn` sonra `%100` serbest).
- **Okunabilir metin ve ofis belgeleri:** Akıllı paragraf motoru sayesinde `_duz_metin.txt` akıcı paragraflar hâlinde, `.md` her paragraf başında `**[MM:SS]**` zaman damgasıyla, `.docx` ve `.odt` ise temiz zaman damgasız düzyazı olarak üretilir.
- **2 GB+ videolarda çalışan tıkla-dinle Önizleme oynatıcısı & bilgi baloncukları:** Kelimeye tıklayarak dinleme, `< 0.50` düşük güven filtresi, `_veri.json` / `_veri_timing.json` desteği ve **Toplu Bul & Değiştir (+ Özel Sözlüğe Ekle)** — sıfır ağ portu açmadan.
- **Resmî Windows Kurulum + Taşınabilir Paketler & `SHA256SUMS.txt`:** `WHIXPI_1.0.0_x64-setup.exe` (`13,77 MiB`) ve `WHIXPI-v1.0.0-windows-x64-portable.zip` (`19,58 MiB`) resmi Microsoft MIT `onnxruntime.dll v1.31.1` ile paketlenir ve `SHA256SUMS.txt` ile doğrulanır; uygulama içi güncelleme doğrulayıcısı (`Minisign` verify-before-parse, `ALLOW_DOWNGRADES = false`) üretim anahtarı sabitlenene kadar bilinçli olarak *fail-closed* çalışır.

---

## Kurulum ve Dağıtım Seçenekleri (`v1.0.0`)

| Paket | Boyut | Kurulum & Model Klasörü | Kaldırma |
| :--- | :---: | :--- | :--- |
| **Windows Kurulum (`WHIXPI_1.0.0_x64-setup.exe`)** | **`13,77 MiB`** | Türkçe/İngilizce sihirbaz, hedef klasör seçilebilir (varsayılan `%LOCALAPPDATA%\WHIXPI`, yönetici izni gerekmez). Modeller ve ayarlar `%LOCALAPPDATA%\whixpi\WHIXPI\data\` altında saklanır (`Modeller → Model Klasörünü Aç`). | Windows *Yüklü Uygulamalar* üzerinden temiz kaldırılır. |
| **Taşınabilir (`WHIXPI-v1.0.0-windows-x64-portable.zip`)** | **`19,58 MiB`** | Kurulum gerekmez; arşivdeki `portable.flag` sayesinde tüm modeller, ayarlar ve loglar doğrudan uygulama klasöründeki `data/` içinde tutulur. | Yalnızca uygulama klasörünü silmek yeterlidir. |

```powershell
# İndirilen paketin SHA-256 doğrulaması (SHA256SUMS.txt ile karşılaştırın)
Get-FileHash -Path ".\WHIXPI_1.0.0_x64-setup.exe" -Algorithm SHA256
Get-FileHash -Path ".\WHIXPI-v1.0.0-windows-x64-portable.zip" -Algorithm SHA256
```

---

## Eski Python Sürümü → WHIXPI `v1.0` Karşılaştırması (Doğrulanmış Ölçümler)

Eski Python/PyInstaller/CUDA paketinden (`~6,9 GB`) saf Rust + Tauri v2 mimarisine geçiş:

| Ölçüt | Eski Python Sürümü (WhisperX) | WHIXPI `v1.0` (Saf Rust / Tauri v2) |
| :--- | :--- | :--- |
| **Dağıtım paket boyutu** | `~6,9 GB` (5 parçalı zip, PyTorch/CUDA dahil) | **`13,77 MiB`** Setup `.exe` · **`19,58 MiB`** Portable `.zip` · **`52,71 MiB`** açık (`whixpi-desktop.exe` `21,57 MiB` + `whixpi.exe` `14,29 MiB` + MIT `onnxruntime.dll v1.31.1` `16,45 MiB`) |
| **Mimari** | Python + CustomTkinter + CUDA zorunlu | **`15` saf Rust crate** (`edition 2024`, `unsafe_code = "deny"`) + `Tauri v2.13.1` + `Svelte 5` |
| **Telemetri / Açık ağ portu** | Belirsiz ekosistem / GUI | **`0` telemetri** · **`0` WHIXPI dinleme portu** (`stdio`) |
| **Varsayılan CPU hızı (`120 sn` TR+EN)** | CUDA GPU pratikte şarttı | Ham ASR (`qitv`): **`4,38 sn`** (`RTF 0,0365`, `~27×` RT) · **Tam 11-dosya hat:** **`14,36 sn`** (`RTF 0,12`, `8,4×` RT, **`0 MiB` VRAM**) |
| **Boş RTX 4060 Ti GPU hızı** | Python/CUDA yığını | **`Bitig` (`A2`):** `9,65 sn` (`12,4×` RT) · **15 dk stres:** `63,58 sn` (**`14,2×` RT**, `drift 0,0 sn`) · **`Nizarcan` (`B1`):** `1,78 sn` saf çıkarım (**`67,6×` RT**) |
| **Sessizlik halüsinasyon testi (`10 sn`)** | Whisper kapanış uydurma riski | Varsayılan `qitv` (CPU) **`0` kelime** · `nizarcan` (GPU) **`0` kelime** · `bitig` tek başına *FAIL* → **Silero VAD v6.2 + `HallucinationShield`** zorunlu |
| **Çıktı biçimleri** | `7` temel dosya | **`11` çıktı biçimi (`13` dosya)** — UTF-8 BOM'suz, DMM `schema 1.0` pariteli |
| **CLI & Otomasyon** | Yok | **`11` alt komut** · deterministik çıkış kodları (`0, 2, 3, 4, 5, 130`) |
| **Yapay Zekâ (MCP) Köprüsü** | Yok | **`17` araç** · `mcp_enabled = false` (tüm araçlar kilitli); Switch 1–2 açık / Switch 3–6b kapalı · `cap-std 4.0.3` klasör çiti · `1 MiB` satır sınırı |
| **Otomatik test & denetim kapsamı** | Ayrı birim/güvenlik paketi yoktu | **`607/607`** Rust+Tauri testi (`--locked`), `clippy -D warnings` **`0`**, `svelte-check` **`0`**, `60/60` canlı MCP & `16/16` gizlilik/taşınabilirlik kontrolü |

> **Ölçüm ayrımı:** Paket boyutu (`13,77 MiB` Setup · `19,58 MiB` Portable ZIP · `52,71 MiB` açık) `whixpi-desktop.exe`, `whixpi.exe` ve resmi MIT `onnxruntime.dll v1.31.1` toplamıdır; yapay zekâ model ağırlıkları pakete gömülmez. Ham ASR süresi (`4,38 sn`) ile tam 11-biçim uçtan uca hat (`14,36 sn` CPU / `108,3 sn` `18,5 dk` GPU+CPU boru hattı) ayrı kapsamlardır.

---

## Boş RTX 4060 Ti Hız ve Donanım Profili

Ölçümler temiz boş GPU'da (RTX 4060 Ti 16 GB + Ryzen 5 7500F 6C/12T) gerçek Türkçe+İngilizce kayıtlar üzerinde alınmıştır:

| Koşu / Senaryo | Süre | RTF / Hız | 1 Saatlik Video | İzole `ΔVRAM` | VRAM Sızıntısı (`+5 sn`) | Doğruluk / Kararlılık Notu |
| :--- | ---: | :---: | :---: | ---: | :---: | :--- |
| **`Bitig CUDA` + `OmniASR` (tam `18,5 dk` / `1111,6 sn`, 11 biçim)** | **`108,3 sn`** *(uçtan uca)* | **`0,097×`** (**`10,27×`** RT) | **`~5,8 dk`** | **`+2.186 MB`** (`~2,13 GB`) | **`-35 MB`** (**PASS**) | GPU+CPU eşzamanlı boru hattı + sessizlik-duyarlı `180 sn` kesim; `2825` kelime, `0` uyarı, `0` sınır tekrarı |
| **`Bitig CUDA` (`A2` saf ASR, `120 sn`)** | **`9,65 sn`** *(duvar medyan)* | **`0,0805×`** (**`12,4×`** RT) | `~4,83 dk` | `2.204 MiB` | `+14 MiB` (**PASS**) | `A1` ham: `10,63 sn` (`0,0885×`), `leak 6 MiB` |
| **`Bitig CUDA` Stres (`15 dk` / `900 sn` saf ASR)** | **`63,58 sn`** *(duvar)* | **`0,0706×`** (**`14,2×`** RT) | **`~4,24 dk`** | **`2.215 MiB`** (`~2,2 GB`) | **`+5 MiB`** (**PASS**) | **`drift = 0,0 sn`**, `2.340` kelime |
| **`Nizarcan CUDA` (`B1` saf ASR, `120 sn`)** | **`1,78 sn`** *(saf çıkarım)* | **`0,0148×`** (**`67,6×`** RT) | **`~1,18 dk`** | **`1.383 MiB`** (`~1,38 GB`) | **`0 MiB`** (**PASS**) | Duvar medyanı `3,06 sn` |

> **Ölçüm notu:** Yukarıdaki WER/CER değerleri yarı-otomatik taslak referansa (`ant1_120s_ref.txt`) göre ölçülmüştür (**taslak WER**; insan kulağı doğrulaması bekleniyor). Tüm `7/7` boş-GPU kolu `leak ≤ 32 MiB` kapısını geçti.

---

## 4 İçerik Modu

| Mod (`--mode`) | Kullanım Alanı | Öne Çıkan Varsayılan Ayarlar |
| :--- | :--- | :--- |
| **`video`** | YouTube, eğitim, anlatım | Dengeli VAD (`0,45`), `42 CPL`, `2` satır, `17 CPS`, `833–7000 ms`, `84 ms` boşluk |
| **`film`** | Film ve dizi | 5.1 merkez kanal (`FC`) önceliği, fısıltı dostu VAD (`0,40`), günlük dil koruması, Netflix TR TTSG |
| **`music`** | Müzik ve şarkı | Düşük VAD (`0,25`), `20 CPS`, `40 ms` boşluk, karaoke ASS/LRC *(vokal ayrıştırma için `demucs-v4-mit` bekleniyor)* |
| **`podcast`** | Uzun sohbet ve ders | Daha sıkı VAD (`0,50`), `450 ms` sessizlik eşiği, bağlam dostu Markdown ve özet akışı |

---

## 11 Çıktı Biçimi (`13` Dosya)

Tüm çıktılar **UTF-8 (BOM'suz)** olarak üretilir ve **3 izole zamanlama dalını** (`dmm_words` ham hizalı · `word_srt_words` `_kelime.srt` · `miller_sentences` `_cumle.srt`) birbirinden korur:

1. **`dmm_package` (`3` dosya):** `<ad>_veri.json`, `<ad>_veri_timing.json`, `<ad>_veri_words.csv` — DMM `schema 1.0` sözleşmesi (`timed_words + untimed_words == total_words`)
2. **`sentence_srt`:** `<ad>_cumle.srt` — cümle bazlı SRT (`Miller 2.0` Netflix TR DP)
3. **`word_srt`:** `<ad>_kelime.srt` — kelime bazlı izole SRT
4. **`vtt`:** `<ad>.vtt` — WebVTT
5. **`ass_karaoke`:** `<ad>.ass` — ASS kelime karaoke
6. **`lrc`:** `<ad>.lrc` — şarkı sözü / zamanlı metin
7. **`markdown`:** `<ad>.md` — Obsidian YAML üst bilgili, `**[MM:SS]**` zaman damgalı paragraf notu
8. **`docx`:** `<ad>.docx` — temiz zaman damgasız Microsoft Word belgesi
9. **`odt`:** `<ad>.odt` — temiz zaman damgasız OpenDocument metin belgesi
10. **`plain_txt`:** `<ad>_duz_metin.txt` — boş satırla ayrılmış okunabilir düzyazı paragrafları
11. **`timed_txt`:** `<ad>_zamanli.txt` — `[HH:MM:SS,mmm] metin [HH:MM:SS,mmm]` *(v1 uyumlu)*

---

## 1 Dakikada Yapay Zekâ / MCP Kurulumu (`whixpi setup-ai`)

WHIXPI, yerel HTTP veya WebSocket portu açmadan doğrudan `whixpi mcp` (`stdio` JSON-RPC 2.0) üzerinden bağlanır. **8 istemci** desteklenir: `claude-code`, `antigravity`, `claude-desktop`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`.

```powershell
# 1. Tek seferlik güvenli kurulum istemini yazdır (TR veya EN)
whixpi setup-ai --print-prompt tr

# 2. İstemciye özel hazır MCP yapılandırmasını yazdır
whixpi setup-ai --print-mcp claude-code
whixpi setup-ai --print-mcp antigravity
whixpi setup-ai --print-mcp gemini-cli

# 3. agentskills.io uyumlu SKILL.md dosyasını dışa aktar
whixpi setup-ai --export-skill .agents/skills/whixpi
```

### Varsayılan Güvenlik Politikası ve `17` Araç

Ana şalter (**`mcp_enabled`**) varsayılan olarak **KAPALI (`false`)** doğar ve bu hâlde **17 aracın tamamı kilitlidir**. İnsan kullanıcı ana şalteri açtığında, okuma (Switch 1) ve transkripsiyon (Switch 2) varsayılan olarak **açık (`true`)**; yapılandırma/sözlük, model yönetimi, toplu kuyruk ve güncelleme yetkileri (Switch 3–6b) varsayılan olarak **kapalı (`false`)** gelir (`SECURITY.md` ve `crates/whixpi-core/src/config.rs` ile birebir).

Her çağrıda `security.toml` diskten yeniden okunur; yapay zekâ `whixpi_config_set` ile `mcp_*`, `allowed_roots`, `security_*` gibi güvenlik anahtarlarını **değiştiremez** (*Yetki Yükseltme Kilidi*).

| Şalter | `security.toml` Anahtarı | Varsayılan | Araç Sayısı | Araçlar |
| :---: | :--- | :---: | :---: | :--- |
| **0 (Ana)** | `mcp_enabled` | **`false`** | `17` | Tüm **17** aracı kilitler / açar |
| **1 (`Read`)** | `mcp_allow_read` | `true` *(ana şalter açıkken)* | `7` | `whixpi_status`, `whixpi_doctor`, `whixpi_probe_media`, `whixpi_models_list`, `whixpi_schema`, `whixpi_query_transcript`, `whixpi_diagnostic_summary` |
| **2 (`Transcribe`)** | `mcp_allow_transcribe` | `true` *(ana şalter açıkken)* | `2` | `whixpi_transcribe`, `whixpi_reexport` |
| **3 (`ConfigGlossary`)** | `mcp_allow_config_glossary` | **`false`** | `2` | `whixpi_config_get`, `whixpi_config_set` |
| **4 (`ModelManage`)** | `mcp_allow_model_manage` | **`false`** | `3` | `whixpi_models_download`, `whixpi_models_verify`, `whixpi_models_remove` |
| **5 (`BatchQueue`)** | `mcp_allow_batch_queue` | **`false`** | `1` | `whixpi_batch_transcribe` (`1..=25` dosya, kısmi hata izolasyonu) |
| **6a (`UpdateCheck`)** | `mcp_allow_update_check` | **`false`** | `1` | `whixpi_update_check` (yerel politika & resmî Releases URL) |
| **6b (`UpdateApply`)** | `mcp_allow_update_apply` | **`false`** | `1` | `whixpi_update_apply` (imzasız güncelleme reddedilir) |

---

## Model Kataloğu ve Lisans Rozetleri

Hiçbir model ağırlığı depoda yer almaz. Katalogdaki **6 yerleşik modelin** tam lisans ayrıntıları için [`MODEL_LICENSES.md`](MODEL_LICENSES.md) dosyasına bakın.

| Model Kimliği | Rol | Lisans / Rozet | Durum & Ölçülen Not |
| :--- | :--- | :---: | :--- |
| `silero-vad-v6.2` | Konuşma algılama (VAD) | ![MIT](https://img.shields.io/badge/Ye%C5%9Fil-MIT-2ea44f.svg) | **Aktif (pinli · Başlangıç Paketi)** · `0 MiB` VRAM; tüm ASR motorlarından önce çalışır |
| `qitv-asr-tr-parakeet` | **Varsayılan CPU ASR** | ![CC-BY-4.0](https://img.shields.io/badge/Ye%C5%9Fil-CC--BY--4.0-2ea44f.svg) | **Aktif (pinli · Başlangıç Paketi)** · `0 MiB` VRAM; ham `4,38 sn`, 5-kural sözlükle `7,67%` taslak WER / `7/9` EN, sessizlikte `0` kelime |
| `omniasr-ctc-300m-int8` | 20 ms zorunlu hizalama | ![Apache-2.0](https://img.shields.io/badge/Ye%C5%9Fil-Apache--2.0-2ea44f.svg) | **Aktif (pinli · Başlangıç Paketi)** · `0 MiB` VRAM; sütun budamalı CTC Viterbi (`MAX_VITERBI_CELLS` korumalı) |
| `bitig-large-v1.0-q5_0` | Opsiyonel yüksek kalite GPU ASR | ![Apache-2.0](https://img.shields.io/badge/Ye%C5%9Fil-Apache--2.0-2ea44f.svg) | **Aktif (pinli)** · taban model: `openai/whisper-large-v3` (`MIT` / HF kartı: `Apache-2.0`); boş GPU `A2` `9,65 sn` (`RTF 0,0805×`), `6,71%` taslak WER / `1,69%` CER, `Δ 2.204 MiB`. **Silero VAD zorunlu** |
| `nizarcan-parakeet-tr-en-0.6b` | Opsiyonel ultra-hızlı TR/EN GPU ASR | ![Sarı Lisans](https://img.shields.io/badge/Sar%C4%B1-NVIDIA--Open--Model-d97706.svg) | **Aktif (pinli, açık `--accept-license` onayı ister)** · boş GPU `B1` **`67,6×` RT** (`1,78 sn` saf çıkarım), `Δ 1.383 MiB`, sessizlikte `0` kelime |
| `demucs-v4-mit` | Müzik modu vokal ayrıştırma | ![MIT](https://img.shields.io/badge/Ye%C5%9Fil-MIT-2ea44f.svg) | **Beklemede (*fail-closed* / `"Yakında"`)** · Resmî temiz MIT ONNX dışa aktarımı ve `SHA-256` pinlemesi bekleniyor |

> *Referans notu:* Yukarıdaki WER/CER değerleri yarı-otomatik taslak referansa (`ant1_120s_ref.txt`) göre ölçülmüştür (**taslak WER**). `openai/whisper-large-v3` (`MIT`) ayrı bir katalog girdisi değil, yalnızca `bitig-large-v1.0-q5_0` modelinin upstream taban modelidir.

---

## Hızlı Başlangıç (CLI)

```powershell
# 1. Donanım, VRAM, FFmpeg/çalışma zamanı, model bütünlüğü ve güvenlik özetini denetle
whixpi doctor --json

# 2. CPU varsayılan hattı için 3 temel modeli indir
whixpi models list
whixpi models download silero-vad-v6.2
whixpi models download qitv-asr-tr-parakeet
whixpi models download omniasr-ctc-300m-int8

# 3. 11 biçime kadar dışa aktar (özet JSON; isteğe bağlı --glossary / zamanlama bayrakları)
whixpi transcribe video.mp4 `
  --mode video `
  --lang tr `
  --formats dmm_package,sentence_srt,word_srt,vtt,ass_karaoke,lrc,markdown,docx,odt,plain_txt,timed_txt `
  --json `
  --summary-only

# 4. Uzun kaydın tamamını okumadan yalnız ilgili aralığı / düşük güvenli kelimeleri sorgula
whixpi query video_veri_timing.json --search "Claude" --low-confidence 0.5 --range 10:60 --json

# 5. Kelime düzeltmelerini uygulayıp yeniden dışa aktar
whixpi reexport video_veri_timing.json --edits edits.json --formats sentence_srt,markdown --json
```

**Çıkış kodları:** `0` başarılı · `2` girdi/biçim hatası · `3` güvenlik/izin/imza reddi · `4` model/lisans/disk/VRAM · `5` çalışma zamanı/G/Ç · `130` iptal.

---

## Mimari ve Güvenlik Garantileri

- **0 Telemetri:** Sentry, Analytics ve arka plan ağ çağrısı yoktur; ONNX Runtime telemetrisi kapalıdır (`with_telemetry(false)`).
- **0 Dinleme Portu:** `whixpi.exe` ve `whixpi-desktop.exe` süreçleri `0` TCP/UDP portu açar; tüm masaüstü ve MCP iletişimi `stdio` üzerinden yürür *(yalnız masaüstü arayüzündeki standart Windows WebView2 alt süreci geçici yüksek UDP soketleri açabilir, `0` TCP Listen — bkz. [`PRIVACY.md`](PRIVACY.md))*.
- **Klasör Çiti (`cap-std 4.0.3`):** `..`, ADS `:`, Windows ayrılmış aygıt adları ve symlink/junction kaçışları reddedilir.
- **Yetki Yükseltme Kilidi:** `security.toml` MCP tarafından değiştirilemez; `mcp` kipinde ortam değişkeniyle dış DLL/model enjeksiyonu kapalıdır.
- **Çift Katmanlı Sansürlü Loglar:** `SanitizingRollingWriter` (`5 MiB × 5`, 14 gün otomatik budama) PII, dosya yolu, token ve transkript sızıntılarını maskeler.
- **Model Tedarik Zinciri:** `.pt`/`.pth`/`.pkl`/`.ckpt` reddedilir; 40 karakterlik commit SHA, izinli HTTPS host ve atomik `SHA-256` doğrulaması zorunludur.
- **İmzalı Güncelleme Altyapısı:** `Ed25519` / `Minisign` verify-before-parse imza doğrulama (`requireSignedVersion: true`, `ALLOW_DOWNGRADES = false`).
- **Windows Sertleştirme:** `SetDefaultDllDirectories`, `Job Object` (`KILL_ON_JOB_CLOSE`), kabuksuz alt süreç ve `-protocol_whitelist file,pipe`.

---

## Dürüst Sınırlamalar ve Bilinen Notlar

Abartı yok — canlı ölçümlerde açık kalan maddeler:

1. **Taslak referans (`ant1_120s_ref.txt`):** GPU benchmark WER/CER sayıları dört model uzlaşısıyla hazırlanan yarı-otomatik taslak referansa göre hesaplandı (`±1–2` puan belirsizlik). İnsan kulağı doğrulaması bekleniyor.
2. **Fiziksel `4 GB` VRAM testi yapılmadı:** Boş GPU ölçümlerinde `Bitig` (`Δ 2.202–2.215 MiB`) ve `Nizarcan` (`Δ 1.360–1.407 MiB`) `4 GB` sınıfı bütçe hesabını geçti ve `7/7` kolda `vram_leak ≤ 32 MiB` doğrulandı; ancak fiziksel `4 GB` kartta duman testi topluluk katkısına açıktır.
3. **`Bitig` tek başına sessizlik halüsinasyonu & Windows Vulkan:** `bitig-large-v1.0-q5_0`, VAD olmadan `10 sn` dijital sıfırda `"İzlediğiniz için teşekkür ederim."` üretti (`4` kelime). WHIXPI'de yalnız **Silero VAD v6.2 + `HallucinationShield`** arkasında kullanılır. Ayrıca `whisper.cpp` `b5907` Windows CUDA 12.4 paketinde `ggml-vulkan.dll` yoktur.
4. **`v1.0.0` doğrulama politikası (`SHA256SUMS.txt` · fail-closed `Minisign`):** `v1.0.0` kurulum ve taşınabilir paketleri `SHA256SUMS.txt` bütünlük özetleriyle doğrulanır; `PINNED_RELEASE_PUBKEY` ve `tauri.conf.json` `pubkey` bilinçli olarak boştur, bu nedenle uygulama içi otomatik/imzasız güncellemeler (`whixpi_update_apply`) *fail-closed* reddedilir (çevrimdışı `Minisign` imzası gelecek `1.x` sürümleri için isteğe bağlıdır).
5. **`demucs-v4-mit` beklemede:** Temiz MIT ONNX aktarımı yayınlanıp `SHA-256` ile pinlenene kadar Müzik modu vokal ayrıştırma kapalıdır (*passthrough* + `20 CPS` + ASS/LRC çalışır; arayüzde `"Yakında"` rozeti görünür).
6. **Kurulum sürümünde model dizini (`v1.0.0` vs. `v1.1`):** `WHIXPI_1.0.0_x64-setup.exe` ikilileri seçtiğiniz klasöre kurar, indirilen modelleri ise `%LOCALAPPDATA%\whixpi\WHIXPI\data\models` altında tutar (taşınabilir ZIP'te her şey `<klasör>\data\` içindedir). `v1.1` sürümünde kurulum sürümü için yazılabilir kurulum dizini içi `models\` varsayılanı, arayüzden 3 seçenekli model klasörü seçici ve kaldırma sihirbazında model temizleme onay kutusu eklenecektir.

---

## Kaynaktan Derleme

**Hızlı yol (Windows — tek adım):**
Repo kökündeki **`build.bat`** dosyasına çift tıklayıp Portable / Setup seçin veya PowerShell'de çalıştırın:

```powershell
# Portable ZIP + SHA256SUMS.txt (resmi Microsoft MIT onnxruntime.dll otomatik iner ve dogrulanir)
.\build.ps1 -Target portable

# Windows NSIS Setup (.exe) veya ikisi birden (+ istege bagli -RunTests)
.\build.ps1 -Target all -RunTests
```

**Adım adım elle derleme:**

```powershell
# 1. Çekirdek Rust çalışma alanı (15 crate)
cargo build --release --locked -p whixpi-cli
cargo test --workspace --locked

# 2. Masaüstü ön yüzü (Tauri v2 + Svelte 5)
Push-Location apps/whixpi-desktop
npm ci
npm run check
npm run build
Pop-Location

# 3. Masaüstü ikilisi (--features custom-protocol ZORUNLUDUR)
# Not: src-tauri çalışma alanı dışında (exclude) olduğu için ortak CARGO_TARGET_DIR yoksa
# ikili apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe yoluna üretilir.
cargo build --release --locked --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol

# 4. Taşınabilir paketleme (mevcut data/ ve bin/ klasörlerini korumak için -PreserveUserData)
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/scripts/build_portable.ps1 `
  -CliExe target/release/whixpi.exe `
  -DesktopExe apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe `
  -PreserveUserData
```

Geliştirici ve yapay zekâ katkı kuralları için [`CONTRIBUTING.md`](CONTRIBUTING.md), [`AGENTS.md`](AGENTS.md) ve [`AI_POLICY.md`](AI_POLICY.md) dosyalarına bakın.

---

## Belgeler ve Topluluk

- [`README.en.md`](README.en.md) — İngilizce ana sayfa
- [`ROADMAP.md`](ROADMAP.md) — `v1.0` → `v1.1` → `v2.0` yol haritası
- [`docs/USER_GUIDE_TR.md`](docs/USER_GUIDE_TR.md) · [`docs/USER_GUIDE_EN.md`](docs/USER_GUIDE_EN.md) — Kullanıcı rehberi
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) · [`docs/MCP_REFERENCE.md`](docs/MCP_REFERENCE.md) · [`docs/DMM_TIMING_CONTRACT.md`](docs/DMM_TIMING_CONTRACT.md)
- [`MODEL_LICENSES.md`](MODEL_LICENSES.md) · [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) · [`LICENSE`](LICENSE) (MIT)
- [`SECURITY.md`](SECURITY.md) · [`PRIVACY.md`](PRIVACY.md) · [`DISCLAIMER.md`](DISCLAIMER.md)
- [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) · [`CHANGELOG.md`](CHANGELOG.md)
