# WHIXPI Kullanıcı Kılavuzu (Türkçe)

**WHIXPI**; tamamen kendi bilgisayarınızda çalışan, **sıfır telemetrili**, **sıfır ağ portu açan** yerel Türkçe ve İngilizce transkripsiyon, 20 ms kelime düzeyinde zorunlu hizalama ve altyazı üretim stüdyosudur.

İster masaüstü uygulamasından sürükle-bırak ile kullanın, ister komut satırından (`whixpi`) betiklere bağlayın, ister 6 şalterli güvenli yapay zekâ köprüsü (`whixpi mcp`) üzerinden ajanınıza kontrollü yetki verin — üç kapıda da aynı saf Rust motoru çalışır.

---

## 1. Hızlı Bakış ve Gerçek Ölçümler

| Özellik | Gerçek Durum (`v1.0.0`) |
| :--- | :--- |
| **Dağıtım & motor boyutu** | **`13,77 MiB`** Windows Kurulum (`WHIXPI_1.0.0_x64-setup.exe`) · **`19,58 MiB`** Taşınabilir ZIP (`WHIXPI-v1.0.0-windows-x64-portable.zip`; `whixpi.exe` `14,29 MiB` + `whixpi-desktop.exe` `21,57 MiB` + MIT `onnxruntime.dll v1.31.1` `16,45 MiB`, sıfır gömülü ağırlık) |
| **CPU hızı (`0 MiB` GPU VRAM)** | 120 sn Türkçe + İngilizce kayıt **`14,36 sn`** (**`RTF 0,12`** — `8,4×` gerçek zamanlı) |
| **GPU+CPU hızı (`Bitig` + `OmniASR`)** | 18,5 dk gerçek video **`108,3 sn`** (**`10,27×`** gerçek zamanlı, peak `ΔVRAM +2,13 GB`, `+5 sn` sonra `%100` serbest) |
| **Sessizlik koruması** | 10 sn dijital sessizlikte **`0` kelime · `0` uyarı** (`bitig` + Silero VAD sessizlikte de **`0`** kelime) |
| **Gizlilik & ağ güvenliği** | **0 telemetri**, **0 WHIXPI dinleme portu** (`stdio`; bkz. `PRIVACY.md`) |
| **İçerik modları** | **4 mod:** Video/YouTube, Film/Dizi, Müzik/Şarkı, Podcast/Ders |
| **Dışa aktarım** | **11 çıktı biçimi** (en fazla **13 dosya**, tamamı BOM'suz UTF-8) |
| **Lisans** | Kaynak kodu %100 **MIT**; yapay zekâ modelleri ayrı indirilir (5/6 model canlı `SHA-256` pinli, `demucs-v4-mit` *fail-closed*) |

> **Çevrimdışı çalışma garantisi:** İstediğiniz modelleri bir kez indirdikten sonra WHIXPI internete hiç bağlanmadan %100 çevrimdışı çalışır.

---

## 2. Kurulum ve İlk Hazırlık

### 2.1 Uygulamayı Kurma veya Taşınabilir Çalıştırma

WHIXPI'yi iki şekilde kullanabilirsiniz:

1. **Windows Kurulum (`WHIXPI_1.0.0_x64-setup.exe`, `13,77 MiB`):** Türkçe/İngilizce sihirbaz ile istediğiniz klasöre kurulur (varsayılan `%LOCALAPPDATA%\WHIXPI`, yönetici izni gerekmez). Modeller, ayarlar ve loglar `%LOCALAPPDATA%\whixpi\WHIXPI\data\` altında saklanır (**Modeller → Model Klasörünü Aç** ile hemen açılır); kaldırmak için Windows *Yüklü Uygulamalar* kullanılır.
2. **Taşınabilir Sürüm (`WHIXPI-v1.0.0-windows-x64-portable.zip`, `19,58 MiB`):** Arşivdeki `portable.flag` sayesinde tüm ayarlar, modeller ve loglar doğrudan uygulama klasörü (`data/`) içinde tutulur; sol altta **Taşınabilir mod** etiketi görünür. Kaldırmak için yalnızca klasörü silmek yeterlidir. Her iki resmi dağıtım da `SHA-256` doğrulamalı resmi Microsoft MIT **`onnxruntime.dll v1.31.1`** dosyasını hazır getirir (kaynak deposuna gömülü değildir).
3. **Kaynaktan tek tıkla derleme:** Depo kökündeki **`build.bat`** dosyasına çift tıklayarak veya PowerShell'de `.\build.ps1 -Target portable` (`setup` / `all`) çalıştırarak kendi paketlerinizi üretebilirsiniz.

> **Ses çözme ve ONNX Runtime notu:** WHIXPI standart ses dosyalarını yerleşik Rust çözücüsüyle (`symphonia`) doğrudan açar. Video kapsayıcıları (`.mp4`, `.mkv`, `.mov` vb.) için uygulamanın yanındaki `bin/` klasöründe veya sistem `PATH`'inde `ffmpeg` bulunması önerilir. Canlı CPU yapay zekâ motoru `onnxruntime.dll` kitaplığını güvenilir uygulama/modeller dizininden dinamik olarak yükler (`ORT_DYLIB_PATH` MCP modunda güvenlik gereği yok sayılır) ve ONNX Runtime telemetrisini açıkça kapatır (`with_telemetry(false)`).

### 2.2 Sisteminizi 1 Saniyede Kontrol Edin

Kurulum sonrası donanım, RAM/VRAM, FFmpeg kaynağı, çalışma zamanları (`onnxruntime`, `whisper-cli`, `transcribe-cli`), modeller ve güvenlik durumunu tek bakışta görmek için terminalde şunu çalıştırabilirsiniz:

```powershell
whixpi doctor
```

JSON çıktı almak isterseniz `whixpi doctor --json` yazabilirsiniz.

### 2.3 Arayüzdeki 5 Ana Sekme ve Bilgi Baloncukları

Masaüstü uygulamasının sol menüsünde 5 sade ekran bulunur:

1. **Dönüştür:** İçerik modu, Transkripsiyon Dili (`TR`/`EN`/`Auto`), **Konuşma Modeli** seçici (`Otomatik / QiTV / Bitig / Nizarcan`), katlanır Gelişmiş Zamanlama, dosya sürükle-bırak, çıktı biçimleri, özel sözlük ve iş kuyruğu.
2. **Önizleme:** **Tıkla-dinle ses oynatıcı**, canlı aktif kelime vurgusu, dile duyarlı arama, **Toplu Bul & Değiştir (+ Özel Sözlüğe Ekle)**, `< 0.50` düşük güven süzgeci, `_veri.json`/`_veri_timing.json` açma, satır içi düzeltme ve tek tıkla yeniden dışa aktarma.
3. **Modeller:** Yan yana **Standart Başlangıç Paketi** (CPU) ve **Yüksek Doğruluk Paketi** (GPU + resmi `whisper.cpp` kurucusu), canlı `% / MB` indirme ilerlemesi, `Model Klasörünü Aç`, `SHA-256` doğrulama ve silme.
4. **Yapay Zekâ (MCP):** Ana şalter, 6 bağımsız yetki anahtarı, İzinli Klasörler ve 8 istemcilik kolay/elle kurulum merkezi.
5. **Ayarlar & Gizlilik:** Dil (`TR`/`EN`), tema (`Karanlık`/yumuşatılmış `Aydınlık`/`Sistem`), geçmiş politikası, Özel Sözlük, kayıt seviyesi ve Temiz Tanı Paketi.

> **İpucu — Bilgi Baloncukları:** Arayüzde ne işe yaradığından emin olmadığınız herhangi bir düğme, anahtar veya ayarın üzerinde fareyi ~`0,7 sn` (`~700 ms`) bekletin (veya `Tab` ile odaklanın). Turuncu çerçeveli kısa açıklama baloncuğu ne yaptığını sade Türkçe (veya İngilizce) ile anında gösterir.

---

## 3. Model İndirme, İkili Başlangıç Paketi ve Lisans Rozetleri

WHIXPI'nin kaynak kodu saf **MIT** lisanslıdır ve uygulama paketinin içinde hiçbir yapay zekâ model ağırlığı gömülü değildir.

### 3.1 İkili Başlangıç Paketi (Standart CPU + Yüksek Doğruluk GPU)

Yeni kurulumda hangi modelleri indireceğinizi tek tek seçmekle uğraşmayın — **Modeller** sekmesinde ihtiyacınıza göre iki hazır paket sunulur:

- **Standart Başlangıç Paketi (Hızlı · Her Bilgisayar):** Ekran kartı gerektirmeyen (`0 MiB` VRAM) **3 Yeşil lisanslı temel CPU modeli** (`silero-vad-v6.2`, `qitv-asr-tr-parakeet`, `omniasr-ctc-300m-int8` — toplam **`~999 MB`**) tek tıkla indirilir.
- **Yüksek Doğruluk Paketi (En İyi Türkçe · GPU Önerilir):** `silero-vad-v6.2`, `bitig-large-v1.0-q5_0` (`1,01 GB`), `omniasr-ctc-300m-int8` ve resmi `ggml-org/whisper.cpp b5907` motorunu (NVIDIA GPU algılanırsa `CUDA 12.4` `~701 MB`, GPU yoksa saf MIT CPU `~8,7 MB`) `SHA-256` doğrulamasıyla tek tıkla kurar. *(Motor kurulumu yalnız masaüstü arayüzünden insan eylemiyle yapılabilir; MCP'ye kapalıdır.)*
- İndirme boyunca canlı **`%` ve `MB` ilerleme çubuğu** görünür; her dosya tamamlanınca otomatik olarak **`SHA-256`** ile doğrulanır. Kurulum sonrası **Dönüştür → Konuşma Modeli** menüsünden `Otomatik (Kurulu en iyi)` veya istediğiniz kurulu modeli seçebilirsiniz.

### 3.2 Güvenlik Kuralları ve Yeşil / Sarı Rozetler

- **Sıfır pickle kuralı:** Yalnız pasif tensör ve metin dosyalarına (`.onnx`, `.gguf`, `.safetensors`, `.json`, `.txt` vb.) izin verilir; kod çalıştırabilen `.pt`, `.pth`, `.pkl`, `.ckpt` dosyaları reddedilir.
- **Kriptografik pinleme:** Her dosya izinli HTTPS alan adlarından **40 karakterlik değiştirilemez commit SHA** adresiyle `.part` olarak indirilir ve **`SHA-256`** özeti doğrulanır.
- **Yeşil Rozet (Açık):** `MIT`, `Apache-2.0`, `CC-BY-4.0`. Kişisel ve ticari kullanımda atıf koşuluyla serbesttir.
- **Sarı Rozet (Onay Gerekli):** Ek upstream lisans koşulları içerir. İndirirken açılan modalda (klavye için `Escape` ve odak kilidi destekli) koşulları onaylamanız, CLI'da ise `--accept-license <lisans-kimliği>` vermeniz gerekir.

### 3.3 Yerleşik Model Kataloğu (`v1.0.0` — 6 Model)

Ayrıntılı lisans ve atıf bilgileri: [`../MODEL_LICENSES.md`](../MODEL_LICENSES.md).

| Model Kimliği | Görevi | Rozet & Lisans | Boyut | Min. VRAM | Durum (`v1.0.0`) |
| :--- | :--- | :---: | ---: | :---: | :--- |
| `silero-vad-v6.2` | Konuşma tespiti (VAD) | Yeşil (`MIT`) | `2,22 MiB` | `0 MB` (CPU) | **Pinli · Başlangıç Paketi** |
| `qitv-asr-tr-parakeet` | Türkçe ASR (INT8 ONNX) | Yeşil (`CC-BY-4.0`) | `646,86 MiB` | `0 MB` (CPU) | **Pinli · Başlangıç Paketi** |
| `omniasr-ctc-300m-int8` | 20 ms Zorunlu Hizalama | Yeşil (`Apache-2.0`) | `349,84 MiB` | `0 MB` (CPU) | **Pinli · Başlangıç Paketi** |
| `bitig-large-v1.0-q5_0` | Türkçe ASR (GGML q5_0) | Yeşil (`Apache-2.0`) | `1.031,06 MiB` | `2048 MB` | Pinli · Yüksek Doğruluk Paketi / GPU (taban: `openai/whisper-large-v3`, `MIT` / HF kartı: `Apache-2.0`; **zorunlu VAD kalkanı**, çıktıların *makine üretimi* olduğu belirtilmeli) |
| `nizarcan-parakeet-tr-en-0.6b` | TR-EN Çift Dilli ASR (GGUF) | **Sarı** (`NVIDIA-Open-Model-2025-10-24`) | `697,48 MiB` | `1536 MB` | Pinli · Opsiyonel hızlı GPU + Sarı Onay |
| `demucs-v4-mit` | Vokal ayrıştırma (Müzik) | Yeşil (`MIT`) | `PENDING_SHA256` *(tahmini `~288,9 MiB`)* | `3072 MB` | **Devre Dışı (`"Yakında"`)** — *fail-closed*, resmi temiz MIT ONNX yayını bekleniyor |

---

## 4. 4 İçerik Modu Seçim Rehberi

| Mod | Ne Zaman Seçmelisiniz? | Arka Planda Otomatik Ayarlananlar |
| :--- | :--- | :--- |
| **Video / YouTube** (`video`) | YouTube videoları, eğitim anlatımları, ekran kayıtları, vloglar *(varsayılan)* | Dengeli VAD (`0,45`), temiz noktalama, Netflix TR ritmi (`17 CPS`, maks `42` karakter/satır, `2` satır, `833–7000 ms`, `84 ms` boşluk, `75` temel sınır) |
| **Film / Dizi** (`film`) | Sinema filmleri, diziler, çok kanallı diyaloglar | `5.1` merkez diyalog kanalına öncelik, fısıltı dostu VAD (`0,40`), günlük dili koruma, `84` karakter temel sınır, `2` satır DP |
| **Müzik / Şarkı** (`music`) | Şarkı sözleri, klip altyazıları, karaoke (`.ass` / `.lrc`) | En düşük VAD (`0,25`), hızlı tempo (`20 CPS`, `500–8000 ms`, `40 ms` boşluk) ve vokal ayrıştırma bayrağı *(Not: `demucs-v4-mit` yayınlanana kadar passthrough çalışır)* |
| **Podcast / Ders** (`podcast`) | Uzun söyleşiler, üniversite dersleri, seminerler (1–3+ saat) | Kararlı sessizlik eşiği (`0,50`, `450 ms`), sıfır kaymalı `16 kHz u64` saat, temiz `.md` not çıktısı |

---

## 5. Dönüştürme, Gelişmiş Zamanlama ve 11 Çıktı Biçimi

### 5.1 Masaüstünde Adım Adım Dönüştürme

1. **Dönüştür** sekmesinde **İçerik Modu**nu ve **Transkripsiyon Dili**ni (`TR` / `EN` / `Auto`) seçin. *(`EN` seçildiğinde Türkçe kesme işareti ve ITN kuralları otomatik atlanır.)*
2. Gerekirse katlanır **Gelişmiş Zamanlama** çekmecesini açıp hazır bir ön ayar veya özel değer belirleyin (bkz. Bölüm 5.2).
3. **Çıktı Biçimleri** alanından ihtiyacınız olan formatları işaretleyin (en az 1 biçim gerekir).
4. Bir veya daha fazla medya dosyasını sürükleyip bırakın ya da **Dosya Ekle** ile seçin. Sürükle-bırak işlemi o an seçili **mod, dil, çıktı biçimleri ve Gelişmiş Zamanlama** ayarlarınızı birebir korur.
5. Kuyruktaki bekleyen öğeyi **`×`** ile kaldırabilirsiniz. Hata alan veya iptal edilen bir işi ise baştan eklemeden **Yeniden Dene** düğmesiyle tekrar başlatabilirsiniz.
6. Tek dosya için **Başlat**, 2+ bekleyen iş için sıralı **Tümünü Başlat** düğmesine basın.

### 5.2 Gelişmiş Zamanlama Ön Ayarları (`TimingOverrides`)

Varsayılan mod ayarları çoğu iş için yeterlidir; özel kurgu ihtiyaçlarında katlanır **Gelişmiş Zamanlama** çekmecesinden şu ön ayarları veya tek tek alanları kullanabilirsiniz (`TranscribeView.svelte` birebir değerleri):

| Ön Ayar | `max_lines` | `base_limit` | `max_words` | `bridge_ms` | `word_bridge_ms` | Kullanım Senaryosu |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **YouTube** | `2` | `75` | *(boş · sınırsız)* | `100` | `50` | Standart 16:9 YouTube ve eğitim videoları |
| **Reels / Shorts** | `1` | `24` | *(boş · sınırsız)* | `150` | `80` | Dikey 9:16 kısa videolar, tek satır dinamik altyazı |
| **Film / Netflix** | `2` | `84` | *(boş · sınırsız)* | `80` | `40` | Uzun sinema/dizi diyalogları |
| **Ham (Kırılımsız)** | `0` *(sınırsız)* | *(boş · mod varsayılanı)* | *(boş · sınırsız)* | `0` | `0` | Köprülemesiz ham cümle blokları ve analiz |

> **Otomatik `+%15` Doğal Durak Tamponu:** Cümle bir nokta, soru işareti, ünlem veya virgül gibi doğal bir duraklamayla bitiyorsa motor temel karakter sınırını otomatik olarak en fazla `+%15` esnetir (2 satırda en fazla `84` karakter / `42 CPL`); böylece cümlenin son kelimesi anlamsızca sonraki karta sarkmaz.
>
> **Önemli:** Bir belgede **Önizleme** sekmesinden kelime düzeltip **Tüm Formatları Yeniden Dışa Aktar** dediğinizde, `doc.processing` içinde saklı olan tüm özel zamanlama ayarlarınız (ör. Reels 1-satır) birebir korunur.

### 5.3 Tüm 11 Çıktı Biçimi (En Fazla 13 Dosya)

Tüm metin ve altyazı çıktıları **UTF-8 (BOM'suz)** olarak atomik yazılır. **9 temel biçim** seçildiğinde **11 dosya**, isteğe bağlı `plain_txt` ve `timed_txt` de eklendiğinde **13 dosya** üretilir:

| # | Arayüz Adı | CLI Anahtarı (Kısaltma) | Üretilen Dosya(lar) | Kullanım Amacı |
| :-: | :--- | :--- | :--- | :--- |
| 1 | **DMM Paket** | `dmm_package` (`dmm`) | `<ad>_veri.json`, `<ad>_veri_timing.json`, `<ad>_veri_words.csv` | Ham kelime zamanları, hizalama skoru, Önizleme & otomasyon (`schema 1.0`) |
| 2 | **Cümle SRT** | `sentence_srt` (`srt`) | `<ad>_cumle.srt` | YouTube, DaVinci Resolve, Premiere ve medya oynatıcılar |
| 3 | **Kelime SRT** | `word_srt` (`word`) | `<ad>_kelime.srt` | Kelime kelime akan Shorts / Reels / kurgu altyazısı |
| 4 | **Düz TXT** | `plain_txt` (`txt`) | `<ad>_duz_metin.txt` | Boş satırla ayrılmış, cümle ortası kesimsiz okunabilir düzyazı paragrafları |
| 5 | **Zamanlı TXT** | `timed_txt` (`timed`) | `<ad>_zamanli.txt` | `[HH:MM:SS,mmm] metin [HH:MM:SS,mmm]` v1 uyumlu zaman damgalı metin |
| 6 | **VTT** | `vtt` (`webvtt`) | `<ad>.vtt` | Web video oynatıcıları (`WebVTT`) |
| 7 | **ASS Karaoke** | `ass_karaoke` (`ass`) | `<ad>.ass` | Kelime vurgulu karaoke / gelişmiş stil altyazısı |
| 8 | **LRC** | `lrc` (`enhanced_lrc`) | `<ad>.lrc` | Müzik çalarlar için zamanlı şarkı sözü |
| 9 | **Markdown** | `markdown` (`md`) | `<ad>.md` | YAML başlık + her paragraf başında `**[MM:SS]**` zaman damgası (Obsidian / 2. Beyin) |
| 10 | **DOCX** | `docx` | `<ad>.docx` | Temiz, zaman damgasız düzyazı Microsoft Word belgesi |
| 11 | **ODT** | `odt` | `<ad>.odt` | Temiz, zaman damgasız düzyazı LibreOffice / OpenDocument belgesi (Koyu Tema uyumlu) |

---

## 6. Özel Sözlük (Glossary) Örnekleri (`.txt` / `.json`)

Türkçe konuşma içinde geçen marka ve yazılım terimleri (*Claude*, *Anthropic*, *Haiku*, *WHIXPI*) bazen fonetik yazılabilir. Özel Sözlük bu kelimeleri **zamanlamayı bozmadan** otomatik düzeltir.

- **Kalıcı kayıt:** **Ayarlar & Gizlilik → Özel Sözlük** altından ekleyin ve **Ayarları Kaydet**'e basın.
- **Dosyadan yükleme:** **Dönüştür → Özel Sözlük Dosyası (`.txt` / `.json`)** ile anında içe aktarın.

**`.txt` örneği (`yanlış=doğru`, `#` yorum):**

```text
# Yapay zekâ ve teknik terimler
Cloud=Claude
Antropik=Anthropic
hiQ=Haiku
son net=Sonnet
viks pi=WHIXPI
```

**`.json` örneği (ince ayar):**

```json
[
  { "wrong": "Cloud", "correct": "Claude", "case_sensitive": false, "whole_word": true },
  { "wrong": "Antropik", "correct": "Anthropic", "case_sensitive": false, "whole_word": true },
  { "wrong": "hiQ", "correct": "Haiku", "case_sensitive": false, "whole_word": true }
]
```

> **İpucu:** CLI'da `--glossary sozluk.txt` parametresi `config.toml` içindeki kalıcı sözlüğünüzle birleştirilir.

---

## 7. Önizleme, Tıkla-Dinle Ses Oynatıcı ve Klavye Kısayolları

Bir işi dönüştürdükten sonra (veya `*_veri_timing.json` / `*_veri.json` açarak) **Önizleme** sekmesinde kelimeleri dinleyip düzenleyebilirsiniz:

- **Tıkla-dinle:** Kaynak ses dosyası erişilebiliyorsa güvenli yerel köprü (`read_preview_audio`, sıfır ağ portu) üzerinden oynatılır; herhangi bir kelime satırına tıkladığınızda doğrudan o kelimenin `start` zamanına atlar ve çalarken **aktif kelime canlı olarak vurgulanır**.
- **Oynatma hızı:** Hız seçicisinden konuşmayı yavaşlatıp hızlandırarak zor kelimeleri kolayca kontrol edebilirsiniz.
- **Klavye kısayolları:**

| Tuş | İşlev |
| :---: | :--- |
| **`Space`** | Sesi oynat / duraklat |
| **`←` / `→`** | Geri / ileri sar (kısa atlama) |
| **`Enter`** | Seçili kelimeden oynatmayı başlat veya satır içi düzenlemeyi aç / onayla |
| **`Esc`** | Açık satır içi düzenlemeyi veya modalı iptal et |

- **Satır içi düzenleme & doğrulama:** Çift tıkladığınızda (veya `Enter` ile açtığınızda) giriş kutusu otomatik odaklanır; DMM sözleşmesi gereği tek kelime bütünlüğü için boşluk içeren girişlerde anında uyarı gösterilir.
- **Toplu Bul & Değiştir (+ Özel Sözlüğe Ekle):** Aynı hatalı özel adı (ör. `Cloud → Claude`) tek tıkla belgedeki tüm geçişlerde değiştirebilir, isterseniz aynı adımda kalıcı Özel Sözlüğünüze ekleyerek gelecek kayıtlarda otomatik düzelmesini sağlayabilirsiniz.
- **Süzme ve yeniden dışa aktarım:** Dile duyarlı arama, **Düşük Güven (< 0.50)** *(hizalayıcı kare skoru)* ve zaman durumu süzgeçlerini kullanıp işiniz bitince **Tüm Formatları Yeniden Dışa Aktar** düğmesine basın; özel zamanlama ayarlarınız ve izole `_kelime.srt` dalı korunarak tüm biçimler güncellenir.

---

## 8. Yapay Zekâ / MCP Köprüsü (6 Şalter + 8 İstemci)

WHIXPI, **hiçbir ağ portu açmadan** `stdio` (`whixpi mcp`) üzerinden **8 istemci** profiliyle bağlanır: `antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`.

### 8.1 Güvenlik Kilidi ve 6 Şalter

- **MCP varsayılan olarak KAPALIDIR.** Güvenlik ayarları ayrı `security.toml` dosyasındadır; yapay zekâ araçları bu dosyayı **ASLA** değiştiremez.
- Her çağrıda `security.toml` diskten taze okunur.

| Şalter | Varsayılan | Gerçek Yetki Kapsamı (`17` Araç) |
| :--- | :---: | :--- |
| **0. Ana Şalter** | **Kapalı** | Kapalıyken tüm **17** aracı engeller. |
| **1. Okuma & Sorgulama** | Açık *(ana şalter açınca)* | 7 araç: durum, `doctor`, medya bilgisi, model listesi, şema, sorgulama, sansürlü tanı özeti. |
| **2. Dönüştürme & Yeniden Dışa Aktarma** | Açık *(ana şalter açınca)* | 2 araç: **İzinli Klasörler** içinde `whixpi_transcribe` ve `whixpi_reexport`. |
| **3. Ayarlar & Özel Sözlük** | **Kapalı** | 2 araç: güvenlik dışı `config.toml` ve Özel Sözlük okuma/güncelleme. |
| **4. Model Yönetimi** | **Kapalı** | 3 araç: pinli model indirme, `SHA-256` doğrulama ve silme. |
| **5. Toplu Kuyruk** | **Kapalı** | 1 araç: **İzinli Klasörler** içinde `1–25` dosyalık toplu dönüştürme (`whixpi_batch_transcribe`, kısmi hata izolasyonlu). |
| **6a. Güncelleme Politikası** | **Kapalı** | 1 araç: elle güncelleme politikasını ve resmi GitHub Releases bağlantısını sorgulama (`whixpi_update_check`, otomatik ağ isteği yok). |
| **6b. İmzalı Güncelleme Uygulama** | **Kapalı** | 1 araç: yalnız `Minisign` (Ed25519) imzası doğrulanmış paketleri uygulama (`whixpi_update_apply`). |

### 8.2 Tek Tık Kurulum ve Tek Kaynak `SKILL.md`

```powershell
# Kanonik tireli istemci adıyla hazır MCP yapılandırmasını yazdır
whixpi setup-ai --print-mcp claude-code
# Desteklenen 8 istemci: antigravity | claude-desktop | claude-code | cursor | codex | vscode | gemini-cli | generic

# Tek kaynak (SSOT) agentskills.io SKILL.md dosyasını dışa aktar
whixpi setup-ai --export-skill .agents/skills/whixpi

# Kurulum promptunu yazdır (TR / EN)
whixpi setup-ai --print-prompt tr
```

---

## 9. Gizlilik, Güncelleme Politikası ve Sorun Bildirme

- **Sıfır telemetri:** Kullanım verisi, ses, transkript veya çökme raporu gönderilmez.
- **Otomatik güncelleme yok:** `v1.0.0` sürümünde güncelleme kontrolü hiçbir otomatik ağ isteği yapmaz; çevrimdışı `Minisign` (Ed25519) açık anahtarı sabitlendikten sonra yalnız açık kullanıcı isteğiyle doğrulama çalışır.
- **Geçmiş ve loglar:** İşlem geçmişi varsayılan olarak **yalnız RAM'de** tutulur (isteğe bağlı `LocalRecent20` yalnız meta-veri tutar). Yerel loglar (`5 MiB × 5`, `14` gün) `SanitizingRollingWriter` ile sansürlenir.
- **Temiz Tanı Paketi:** **Ayarlar & Gizlilik → Temiz Tanı Paketi Önizle** ile içeriği kontrol edip kopyalayabilirsiniz. Güvenlik bulguları için [`../SECURITY.md`](../SECURITY.md) yönergesini izleyin.

---

## 10. CLI Hızlı Başlangıç ve Çıkış Kodları

```powershell
whixpi doctor --json
whixpi probe kayit.mp4 --json
whixpi models list
whixpi models download silero-vad-v6.2
whixpi models download qitv-asr-tr-parakeet
whixpi models download omniasr-ctc-300m-int8
whixpi transcribe video.mp4 --mode video --lang tr --glossary sozluk.txt `
  --formats dmm_package,sentence_srt,word_srt,vtt,ass,lrc,markdown,docx,odt --json --summary-only
whixpi query video_veri_timing.json --search "Claude" --low-confidence 0.5 --range 10:60 --json
whixpi reexport video_veri_timing.json --edits duzeltmeler.json --formats sentence_srt,markdown --json
```

| Kod | Anlamı |
| :---: | :--- |
| `0` | Başarılı |
| `2` | Geçersiz girdi, yapılandırma veya bilinmeyen çıktı biçimi |
| `3` | Güvenlik ihlali, MCP yetki reddi, Klasör Çiti veya imza doğrulama hatası |
| `4` | Model eksik/bozuk/pinlenmemiş, lisans onayı gerekli, yetersiz disk/VRAM veya motor meşgul |
| `5` | Çalışma zamanı, ses çözme, G/Ç veya dışa aktarım hatası |
| `130` | Kullanıcı tarafından iptal edildi |
