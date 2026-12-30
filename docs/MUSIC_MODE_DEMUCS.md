# Müzik Modu ve Demucs v4 (`htdemucs`) MIT ONNX Mimarisi

> **Durum (`v1.0.0`):** **Fail-Closed** — `demucs-v4-mit` katalog girdisi `PENDING_SHA256` (`bytes: 0`) olarak bilinçli şekilde kapalı tutulur. Temiz, kendi ürettiğimiz MIT lisanslı `htdemucs.onnx` artefaktı **`v1.1`** ile GitHub Releases üzerinde yayınlanıp pinlendikten sonra indirilebilir hâle gelecektir.

---

## 1. Amaç ve Sinyal Akışı

`ContentMode::Music` modunda arka plan enstrümanları konuşma tanıma (ASR) ve kelime hizalama doğruluğunu düşürür. `whixpi-vocal` crate'i:

- **Video / Film / Podcast modlarında** `PassthroughVocalSeparator` ile **sıfır yük, sıfır kalite kaybı** sağlar.
- **Müzik modunda** `OnnxVocalSeparator` + saf Rust **Hann Crossfade Weighted Overlap-Add (WOLA)** motoru ile sabit boyutlu pencereler hâlinde vokal ayrıştırma yapar.

```mermaid
flowchart LR
    A["Ses Girişi\n(AudioChunk, 16 kHz mono)"] --> B["NaN/Inf Temizliği\n(sanitize_non_finite)"]
    B --> C["Dual-Mono [L, R]\n+ Sabit Pencereleme\n(124.800 örnek / %25 örtüşme)"]
    C --> D["VocalChunkRunner\n(htdemucs.onnx / ORT\n[1, 2, N] → [1, 2, N])"]
    D --> E["NaN/Inf + Clipping Guard\n([-1.0, 1.0])"]
    E --> F["Hann Crossfade WOLA\n(COLA tam enerji koruma)"]
    F --> G["Mono İndirgeme\n(L + R) * 0.5"]
    G --> H["VAD → ASR → Chronos 2.0 → Miller 2.0"]
```

---

## 2. 4 GB VRAM Bütçesi ve Overlap-Add (WOLA) Tasarımı

`crates/whixpi-vocal/src/overlap_add.rs` modülü sıfır dış bağımlılıkla (yalnız `std` + `whixpi-core`) çalışır:

| Parametre | Değer (16 kHz WHIXPI) | Değer (44,1 kHz Meta `htdemucs`) | Gerekçe |
| :--- | :---: | :---: | :--- |
| **Pencere Süresi** | `7,8 sn` | `7,8 sn` | Meta `htdemucs` doğal segment uzunluğu |
| **Örnek Sayısı (`chunk_samples`)** | `124.800` | `343.980` | `4 GB` VRAM (`min_free_vram_mb = 3072`) güvenli sınırı |
| **Örtüşme (`overlap_samples`)** | `31.200` (`%25`) | `85.995` (`%25`) | Sınır süreksizliğini ve faz sıçramasını giderir |
| **Adım (`hop_samples`)** | `93.600` (`5,85 sn`) | `257.985` (`5,85 sn`) | Tekrarlanan hesaplamayı düşük tutar |
| **Pencereleme** | Orta-nokta Hann crossfade + WOLA | — | `fade_in + fade_out = 1.0` tam COLA, `< 1e-4` yeniden oluşturma hatası |

### Kenar Durumları ve Güvenlik Korumaları
- **0 örnek, 1 örnek, kısa (`< chunk`), tam katlı ve artıklı uzunluklar:** Son pencere sıfırla doldurulup `chunk_samples` boyutunda modele verilir, çıktı tam `valid_len` uzunluğunda kırpılır. İlk/son örneklerde pencere ağırlığı `0`'a düşmez.
- **Sıfır `NaN`/`Inf` sızıntısı ve clipping guard:** Hem girişte hem çıkışta sonlu olmayan örnekler `0.0`'a çekilir; çıkışlar `[-1.0, 1.0]` aralığına kırpılır.
- **Stereo kanallar:** `run_overlap_add_stereo` bağımsız sol/sağ kanalları işler; `AudioChunk` tabanlı mono hat `run_overlap_add_mono` ile dual-mono besleyip `(L + R) * 0.5` ile indirger.

---

## 3. `whixpi-vocal` API Katmanları

| Tip / Fonksiyon | Durum | Sorumluluk |
| :--- | :--- | :--- |
| `PassthroughVocalSeparator` | Aktif (korundu) | Konuşma modları için sıfır ek yükle `chunk.clone()` |
| `DemucsVocalSeparator` | Eski sarmalayıcı (imzası korundu · *fail-closed*) | Gerçek vokal ayrıştırma olmadan sahte passthrough dönmez; `OnnxVocalSeparator` kullanımını zorlar |
| `OverlapAddConfig` / `OverlapAddReport` | Yeni (`overlap_add.rs`) | Sabit pencere geometrisi, doğrulama ve temizlik/kırpma istatistikleri |
| `VocalChunkRunner` | Yeni (`separator.rs`) | Gerçek ORT oturumu veya test sahte ayırıcısını bağlayan `Send` trait |
| `OnnxVocalSeparator` | Yeni (`separator.rs`) | **Fail-closed** ayırıcı: dosya yok / `0` bayt / symlink / dizin / boş veya `PENDING_SHA256` / SHA-256 uyuşmazlığı / runner yok / yanlış örnekleme hızı / çalışma anında silinen model → kesin hata |
| `sha256_file_hex` | Yeni (`separator.rs`) | Saf Rust, `unsafe`'siz FIPS 180-4 akış SHA-256 doğrulayıcı |

> **Tasarım ilkesi:** `OnnxVocalSeparator`, model eksik veya bozuk olduğunda **asla** sessizce passthrough moduna düşmez; üst katman (CLI/GUI) kullanıcıya açık bir uyarı ve çıkış kodu (`4`) üretir.

---

## 4. MIT Lisans Zinciri

| Bileşen | Kaynak | Lisans | WHIXPI Rozeti |
| :--- | :--- | :---: | :---: |
| Kod & Mimari (`htdemucs`) | `https://github.com/facebookresearch/demucs` | **MIT** | Yeşil (`Green`) |
| Önceden Eğitilmiş Ağırlıklar | Meta resmi `htdemucs` kontrol noktası | **MIT** | Yeşil (`Green`) |
| ONNX Dışa Aktarım Betiği | `packaging/scripts/export_demucs_mit_onnx.py` | **MIT** | — |
| Nihai ONNX Dosyası (`htdemucs.onnx`) | Kendi temiz derlememiz (`orcnt/WHIXPI` Releases) | **MIT** | Yeşil (`Green`) |

Üçüncü parti belirsiz kaynaklı ONNX aynaları **kullanılmaz**. Tüm ağırlıklar doğrudan Meta'nın resmi MIT deposundan izole ortamda dışa aktarılır ve değişmez `SHA-256` özetiyle sabitlenir.

---

## 5. Neden `v1.0.0`'da Fail-Closed?

1. **Doğrulanmamış üçüncü parti aynaları reddetmek:** Hazır ONNX kopyalarının kaynak ağırlık zinciri ve değiştirilmemişlik garantisi yoktur.
2. **Tek dosya & atomik pinleme:** `whixpi-models`, her model dosyasını tam bayt boyutu ve 64 hex karakterli `SHA-256` ile doğrular; harici `.data` yan dosyaları istenmez.
3. **STFT/iSTFT doğrulaması:** `htdemucs` karmaşık `torch.stft` / `torch.istft` işlemleri içerdiği için dışa aktarılan grafiğin gerçek ONNX Runtime oturumunda (CPU + DirectML/CUDA) `NaN`/`Inf` üretmediği canlı doğrulanmalıdır.

Bu nedenle `crates/whixpi-models/src/catalog.rs` içinde `demucs-v4-mit` girdisi `PENDING_SHA256` ve `bytes: 0` ile bırakılmıştır. `download_model` bu gözcü değeri görünce indirmeyi kesin olarak reddeder.

---

## 6. `v1.1` Resmi Yayın Adımları

### A. Temiz Export Ortamı Kurulumu
```powershell
python -m venv .venv-demucs-export
.\.venv-demucs-export\Scripts\Activate.ps1
pip install --upgrade pip
pip install torch demucs onnx onnxruntime numpy
```

### B. Dışa Aktarım Planını Önizleme (Torch gerekmez)
```powershell
$env:PYTHONUTF8 = "1"
python -X utf8 packaging/scripts/export_demucs_mit_onnx.py --dry-run
```

### C. Resmi MIT ONNX Üretimi ve Doğrulama
```powershell
$env:PYTHONUTF8 = "1"
python -X utf8 packaging/scripts/export_demucs_mit_onnx.py `
  --model htdemucs `
  --output-mode vocals `
  --output dist/demucs-v4-mit/htdemucs.onnx `
  --release-tag models-demucs-v4-mit-v1 `
  --verify-ort
```

Betik şunları otomatik doğrular ve basar:
1. Çıktının tek dosya `.onnx` olduğunu (harici `.data` yan dosyası olmadığını),
2. `onnx.checker.check_model` yapısal kontrolünü (kuruluysa),
3. `--verify-ort` ile deterministik sinüs testinde `[1, 2, 343980]` çıkış şeklini ve sonluluğunu,
4. Akış `SHA-256` özetini, tam bayt boyutunu ve doğrudan `catalog.rs`'ye yapıştırılacak Rust kod bloğunu.

### D. GitHub Releases + Katalog Pinleme Kontrol Listesi
- [ ] `htdemucs.onnx` dosyasını `orcnt/WHIXPI` üzerinde `models-demucs-v4-mit-v1` release'ine yükle.
- [ ] `SHA256SUMS.txt` üret ve çevrimdışı Minisign anahtarıyla imzala.
- [ ] Betiğin bastığı `ModelCatalogEntry` bloğunu `crates/whixpi-models/src/catalog.rs` içine yapıştır (`PENDING_SHA256` ve `bytes: 0` kalkmalı).
- [ ] `whixpi-vocal` içindeki `VocalChunkRunner` trait'ine `ort` (dinamik `load-dynamic`) uygulamasını bağla ve 16 kHz ↔ 44,1 kHz `rubato` yeniden örneklemesini ekle.
- [ ] Canlı `4 GB` VRAM + `content_mode = "music"` regresyon testinde `vram_leak <= 32 MiB` ve işitsel kalite kontrolünü geçir.
- [ ] `docs/USER_GUIDE_TR.md` ve `docs/USER_GUIDE_EN.md` içindeki "Fail-Closed" notunu güncelle.
