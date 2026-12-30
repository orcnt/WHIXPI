# WHIXPI DMM Zamanlama Sözleşmesi (`DMM_TIMING_CONTRACT.md`)

> **Sözleşme Sürümü:** `schema_version = "1.0"` (`whixpi_core::DMM_SCHEMA_VERSION`)
> **Kaynak Kod:** `crates/whixpi-core/src/transcript.rs`, `crates/whixpi-export/src/{dmm.rs,util.rs}`, `crates/whixpi-export/tests/dmm_contract_golden.rs`

Bu belge, WHIXPI'nin `OutputFormat::DmmPackage` (`dmm_package`) dışa aktarımıyla ürettiği 3 eşzamanlı veri dosyasının değişmez şema sözleşmesini, durum makinesini, yol maskeleme kuralını ve aşağı akış YouTube tüketici garantilerini tanımlar.

---

## 1. Paket Dosyaları ve Kodlama Garantileri

`whixpi_export::write_dmm_package(doc, output_stem)` çağrısı, tek bir doğrulanmış `DmmDocument` örneğinden birbirine kilitli **3 dosya** üretir:

| Dosya Adı | Rolü | Kodlama ve Biçim Kuralı |
| :--- | :--- | :--- |
| `<stem>_veri.json` | v1.0 geriye dönük uyumlu özet JSON (`LegacyVeriJson`) | Sıkı JSON (RFC 8259), **BOM'suz UTF-8**, `\n` sonlandırıcı |
| `<stem>_veri_timing.json` | Birincil `schema_version = "1.0"` DMM belgesi (`DmmDocument`) | Sıkı JSON (RFC 8259), **BOM'suz UTF-8**, `\n` sonlandırıcı |
| `<stem>_veri_words.csv` | JSON `words[]` dizisiyle 1:1 eşleşen 6 sütunlu kelime tablosu | RFC 4180 CSV (`csv 1.4.0`), **BOM'suz UTF-8**, başlık satırlı |

### Kodlama ve Sayısal Değişmezler
1. **UTF-8 BOM'suzluk:** `util::write_utf8_no_bom` her metin çıktısında olası baş `\u{FEFF}` karakterini soyar ve `0xEF 0xBB 0xBF` bayt öneki tespit ederse yazmayı reddeder (`WhixpiError::Export`). Okuyucu tarafı (`load_timing_doc`) dışarıdan gelen bozuk dosyalarda BOM'u tolere ederek soyar, ancak WHIXPI hiçbir zaman BOM yazmaz.
2. **Sıkı JSON (`NaN` / `Infinity` / `-0.0` Yasak):** Tüm sonlu olmayan sayılar serileştirme öncesi `None`/`null` olarak temizlenir; `-0.0` değerleri `0.0` olarak normalize edilir (`normalize_zero`).
3. **3 Ondalık Basamak Yuvarlama (`round3`):** `duration_seconds`, `start`, `end` ve `alignment_score` alanları milisaniye hassasiyetinde `(v * 1000.0).round() / 1000.0` ile yuvarlanır.
4. **Atomik Yazım:** Tüm dosyalar aynı klasörde geçici `.whixpi_export_<pid>_<seq>.tmp` dosyasına yazılıp `sync_all()` sonrası yeniden adlandırılır (Windows AV kilit hataları `5`/`32` için 8 kez üstel geri çekilmeli yeniden deneme).
5. **Nokta İçeren Gövde Koruması:** `stem_with_suffix` `Path::with_extension` yerine doğrudan sonek ekler; örneğin `video.final.v2` gövdesi `video.final.v2_veri_timing.json` olur, `.v2` kesilmez.

---

## 2. Tam Alan Referansı (`schema_version = "1.0"`)

### 2.1 Üst Düzey `_veri_timing.json` (`DmmDocument`)

| Alan | Tip | Zorunlu | Açıklama |
| :--- | :--- | :---: | :--- |
| `schema_version` | `string` | Evet | Her zaman `"1.0"` (`validate_and_finalize` tarafından zorlanır). |
| `source` | `SourceMetadata` | Evet | Medya kaynağı üstverisi (yalnız dosya taban adı, tam yol içermez). |
| `status` | `string` | Evet | `"success"`, `"success_with_warnings"` veya `"failed"`. `status != "failed"` ise `warnings.is_empty() && validation.invalid_timing_words == 0` koşulu `"success"`, aksi `"success_with_warnings"` üretir. |
| `warnings` | `WarningRecord[]` | Evet | Ölümcül olmayan yapısal uyarılar (asla ham transkript kelimesi veya tam yerel yol içermez). |
| `stages` | `Map<string, StageRecord>` | Evet | `BTreeMap` ile deterministik sıralı aşama kayıtları (`decode`, `vocal`, `vad`, `asr_align`, `timing`, `export`). |
| `processing` | `ProcessingMetadata` | Evet | İşlem parametreleri, motor/donanım bilgisi ve maskelenmiş FFmpeg etiketi. |
| `sentences` | `SentenceRecord[]` | Evet | Miller 2.0 (Netflix TR DP) + Sentence Bridge sonucundaki cümle/altyazı görünümü. |
| `words` | `WordRecord[]` | Evet | Chronos/Word Bridge uygulanmamış tam hizalanmış ham kelime dizisi. |
| `validation` | `ValidationSummary` | Evet | `words[]` için otomatik yeniden hesaplanan zamanlama ve uyarı sayımları. |

### 2.2 Alt Yapılar

#### `SourceMetadata`
| Alan | Tip | Zorunlu | Açıklama |
| :--- | :--- | :---: | :--- |
| `file_name` | `string` | Evet | Yalnızca kaynak dosyanın adı (örn. `"ant1_120s_16k.wav"`), dizin yolu yok. |
| `language` | `string` | Evet | ISO dil kodu (örn. `"tr"`). |
| `duration_seconds` | `number` | Hayır | Sonlu, negatif olmayan saniye (`>= 0.0`, 3 ondalık); yoksa JSON'da yer almaz. |

#### `WarningRecord` & `StageRecord`
- **`WarningRecord`:** `code: string`, `message: string`, `stage?: string`.
- **`StageRecord`:** `status: string`, `code?: string`, `message?: string`, `duration_ms?: u64`.

#### `ProcessingMetadata`
| Alan | Tip | Zorunlu | Açıklama / v1.0 Parite Notu |
| :--- | :--- | :---: | :--- |
| `language` | `string` | Evet | İşlem dili (`"tr"`). |
| `model_name` | `string` | Evet | Çalışan ASR motoru kimliği (örn. `"qitv-asr-tr-parakeet"`). |
| `content_mode` | `string` | Evet | `"video"`, `"film"`, `"music"` veya `"podcast"` (eksikse varsayılan `"video"`). |
| `vram_profile` | `string` | Hayır | Opsiyonel VRAM profil etiketi (`skip_serializing_if = None`). |
| `bridge_ms` | `u64` | Evet | Cümle köprüleme eşiği (ms, örn. `100`). |
| `word_bridge_ms` | `u64` | Evet | Kelime SRT köprüleme eşiği (ms, örn. `50`). |
| `max_lines` | **`string`** | Evet | **100% v1.0 DMM uyumluluğu için `string` tutulur** (örn. `"2"`). |
| `max_words` | **`string`** | Evet | **100% v1.0 DMM uyumluluğu için `string` tutulur** (örn. `"0"`). |
| `base_limit` | `usize` | Evet | Temel karakter limiti (örn. `75` veya `84`). |
| `alignment_engine` | `string` | Evet | Hizalayıcı adı (örn. `"omniasr-ctc-300m-int8"` veya `"parakeet-tdt-native"`). |
| `device` | `string` | Evet | Çalıştırma aygıtı (`"cpu"` vb.). |
| `cuda_available` | `bool` | Evet | CUDA uygunluk bayrağı. |
| `ffmpeg_source` | `string` | Evet | `"bundled"`, `"system_path"` veya `"symphonia_native"`. |
| `ffmpeg_executable` | `string` | Evet | **Yol maskeleme kuralına tabi** (yalnız 3 izinli etiket; bkz. Bölüm 5). |
| `gpu_name` | `string` | Hayır | Tespit edilen GPU adı (yoksa atlanır). |
| `compute_type` | `string` | Hayır | Nicemleme / hesaplama tipi (örn. `"int8"`). |

#### `SentenceRecord`
| Alan | Tip | Zorunlu | Açıklama |
| :--- | :--- | :---: | :--- |
| `id` | `u32` | Evet | `1`-tabanlı ardışık deterministik tam sayı (`1, 2, ...`). |
| `text` | `string` | Evet | Nihai cümle/altyazı metni (2 satırlı cues `\n` içerebilir). |
| `start` | `number \| null` | Evet | Sonlu başlangıç saniyesi veya `null`. |
| `end` | `number \| null` | Evet | Sonlu bitiş saniyesi veya `null`. |
| `speaker` | `string` | Hayır | Konuşmacı etiketi (yalnızca varsa serileştirilir). |

#### `WordRecord`
| Alan | Tip | Zorunlu | Açıklama |
| :--- | :--- | :---: | :--- |
| `id` | `u32` | Evet | Kaynak hizalanmış kelime sırasına göre `1`-tabanlı ardışık tam sayı (`1..=N`). |
| `word` | `string` | Evet | Hizalanmış / NLP normalize edilmiş kelime metni. |
| `start` | `number \| null` | Evet | Sonlu başlangıç saniyesi (3 ondalık) veya `null`. |
| `end` | `number \| null` | Evet | Sonlu bitiş saniyesi (3 ondalık) veya `null`. |
| `alignment_score` | `number \| null` | Evet | `[0.0, 1.0]` aralığına kırpılmış **zorunlu hizalama skoru** (veya `null`). *ASR tanıma güveni değildir.* |
| `timing_status` | `TimingStatus` | Evet | `"timed"`, `"missing_start"`, `"missing_end"`, `"missing_both"` veya `"invalid_timing"`. |

#### `ValidationSummary`
| Alan | Tip | İlişki Değişmezi (v1.0 Paritesi) |
| :--- | :--- | :--- |
| `total_words` | `usize` | `== words.len() == timed_words + untimed_words` |
| `timed_words` | `usize` | `timing_status == "timed"` olan kayıt sayısı |
| `untimed_words` | `usize` | `total_words - timed_words` (`missing_start` + `missing_end` + `missing_both` + `invalid_timing` toplamı) |
| `invalid_timing_words` | `usize` | `untimed_words` içinde `timing_status == "invalid_timing"` olan alt küme kayıt sayısı |
| `warning_count` | `usize` | `== warnings.len()` |

> **Değişmez Kural (v1↔v2 Tam Parite):** `timed_words + untimed_words == total_words` eşitliği her zaman korunur; `invalid_timing_words`, `untimed_words` toplamının alt kümesidir (`0 <= invalid_timing_words <= untimed_words`). Bu kural hem `whixpi_core::DmmDocument::validate_and_finalize` hem de `whixpi_export::util::prepare_document` yeniden sayımında zorlanır.

### 2.3 `_veri.json` (`LegacyVeriJson`) ve `_veri_timing.json` Farkı
`<stem>_veri.json`, v1.0 tüketicileriyle geriye dönük uyumluluk için `source` alanlarını kök düzeye de kopyalar (`file_name`, `language`, `duration_seconds?`) ve `sentences` dizisini `segments` anahtarı altında sunar. `words`, `processing`, `validation` ve `warnings` içeriği `_veri_timing.json` ile birebir aynıdır; `stages` haritası yalnızca `_veri_timing.json` içinde yer alır.

---

## 3. 1:1 Satır ve Alan Paritesi (`_veri_timing.json` ↔ `_veri_words.csv`)

`<stem>_veri_words.csv` dosyası tam olarak şu 6 başlık sütununa sahiptir:

```csv
id,word,start,end,alignment_score,timing_status
1,"Efendim,",0.08,0.34,0.774,timed
2,"merhabalar,",0.36,0.7,0.595,timed
3,hoş,0.72,0.821,0.611,timed
```

### Garantili Parite Kuralları (`dmm_contract_golden.rs` ile Testli)
1. **Satır Sayısı Eşitliği:** `CSV veri satırı sayısı == JSON words.len() == validation.total_words`.
2. **Sıra ve Kimlik Paritesi:** Her `i` indeksi için `csv[i].id == json.words[i].id == i + 1`, `csv[i].word == json.words[i].word`, `csv[i].timing_status == json.words[i].timing_status`.
3. **Boş Değer (`null`) Temsili:** JSON'da `null` olan `start`, `end` veya `alignment_score` alanları CSV'de boş dizge (`""`) olarak yazılır — hiçbir zaman `"null"`, `"NaN"` veya `"0"` yazılmaz.
4. **Sayısal Eşitlik:** CSV'de boş olmayan her sayısal hücre `f64` olarak ayrıştırıldığında JSON'daki sayısal değere tam eşittir (`|jf - cf| == 0.0`, en fazla 3 ondalık basamak, `-0.0` yok).
5. **Türkçe UTF-8 Koruması:** `ğ, ü, ş, ı, İ, ö, ç` ve tırnak/virgül içeren kelimeler (örn. `"\"İstanbul\""`) RFC 4180 kurallarıyla kayıpsız saklanır.

---

## 4. `TimingStatus` Durum Makinesi ve Zaman Uydurma Yasağı

> **Mutlak Kural (Zaman Uydurma Yasağı):** WHIXPI, `DMM schema 1.0` sözleşmesinde eksik veya geçersiz `start`/`end` zaman damgalarını **asla uydurmaz, enterpole etmez veya komşu kelimeden kopyalamaz**. Her hizalanmış kelime kaynak sırasıyla tam olarak bir kez tutulur.

`WordRecord::from_raw(id, word, raw_start, raw_end, raw_score)` (`crates/whixpi-core/src/transcript.rs`) her kaydı deterministik olarak aşağıdaki durumlardan birine sınıflandırır:

```mermaid
flowchart TD
    IN["Ham Girdi: (raw_start, raw_end)"] --> NF{"raw_start veya raw_end\nNaN / ±Infinity mi?"}
    NF -->|"Evet (non-finite → None yapılır)"| INV["invalid_timing"]
    NF -->|"Hayır (sonlu veya None)"| PAIR["(start, end) eşleşmesi"]

    PAIR -->|"Some(s), Some(e)\nve (e < s veya s < 0 veya e < 0)"| INV2["invalid_timing\n(sonlu ters/negatif değerler\ndenetim için görünür kalır)"]
    PAIR -->|"Some(s), Some(e)\nve 0 <= s <= e"| TIMED["timed"]
    PAIR -->|"None, Some(e) ve e < 0"| INV3["invalid_timing"]
    PAIR -->|"None, Some(e) ve e >= 0"| MS["missing_start"]
    PAIR -->|"Some(s), None ve s < 0"| INV4["invalid_timing"]
    PAIR -->|"Some(s), None ve s >= 0"| ME["missing_end"]
    PAIR -->|"None, None"| MB["missing_both"]
```

| `timing_status` | JSON `start` / `end` Temsili | CSV `start` / `end` | `ValidationSummary` Sayacı | `_kelime.srt` / VTT Davranışı |
| :--- | :--- | :--- | :--- | :--- |
| `timed` | Her ikisi sonlu, `0.0 <= start <= end` | `0.08,0.34` | `timed_words` | Dışa aktarılır |
| `missing_start` | `start: null`, `end >= 0.0` | `,2.123` | `untimed_words` | Atlanır (uydurulmaz) |
| `missing_end` | `start >= 0.0`, `end: null` | `2.5,` | `untimed_words` | Atlanır (uydurulmaz) |
| `missing_both` | `start: null`, `end: null` | `,` | `untimed_words` | Atlanır (uydurulmaz) |
| `invalid_timing` | Non-finite girdi `null` yapılır; sonlu `end < start` veya `< 0.0` değerleri görünür kalır | `3.9,3.1` veya `,4` | `untimed_words` + `invalid_timing_words` alt kümesi (`status = "success_with_warnings"`) | Atlanır (uydurulmaz) |

### İdempotent Yeniden Doğrulama ve `WordEdit` Semantiği
- `NaN`/`Infinity` nedeniyle `start` veya `end` alanı `None`'a çekilerek `invalid_timing` işaretlenmiş bir kayıt, sonraki `validate_and_finalize()` veya `prepare_document()` geçişlerinde **`missing_start`/`missing_end`/`missing_both` durumuna düşürülmez** — `invalid_timing` korunur.
- Kullanıcı veya ajan `DmmDocument::apply_word_edits(&[WordEdit])` (veya `whixpi reexport` / `whixpi_reexport`) ile `1`-tabanlı `word_id` için yeni geçerli `new_start` / `new_end` sağladığında kayıt yeniden sınıflandırılır, `sentences` ve `word_srt_words` dalları taze biçimde yeniden kurulur ve `validation` güncellenir.

---

## 5. `ffmpeg_executable` Yol Maskeleme Kuralı

DMM JSON dosyaları paylaşılabilir çıktı belgeleri olduğundan yerel kullanıcı adı veya kurulum yolu sızdıramaz. `processing.ffmpeg_executable` alanı yalnızca şu **3 sabit etiketten** birini alabilir:

- `"bundled"` — uygulama yanındaki `bin/ffmpeg(.exe)`
- `"system_path"` — sistem `PATH` üzerindeki FFmpeg
- `"symphonia_native"` — saf Rust `symphonia` çözücü (FFmpeg kullanılmadı)

Bu kural **üç savunma katmanında** zorlanır:
1. `whixpi-audio/src/ffmpeg.rs::safe_backend_label` yalnızca 3 etiketten birini üretir.
2. `whixpi-core/src/transcript.rs::DmmDocument::validate_and_finalize` içinde `\`, `/` veya `:` karakteri içeren her `ffmpeg_executable` değeri `ProcessingMetadata::safe_ffmpeg_label(&ffmpeg_source)` ile ezilir.
3. `whixpi-export/src/util.rs::prepare_document` yol ayırıcısı içermeyen özel adları bile (örn. `"private_ffmpeg_build.exe"`) 3-etiketli izin listesine zorlar.

---

## 6. Harici Python Tüketici Entegrasyon Garantileri (Örnek Akışlar)

WHIXPI'nin DMM `schema 1.0` paketi, harici Python altyazı ve klip üretim tüketicileriyle doğrudan sıfır uyarlama ile çalışacak biçimde tasarlanmış ve canlı sınanmıştır:

| Örnek Tüketici Deseni | Okuduğu Dosya ve Yöntem | Güvendiği DMM Sözleşme Garantileri | Canlı Doğrulama (`ant1_120s_16k_veri_words.csv`) |
| :--- | :--- | :--- | :--- |
| **Kelime zamanı dilimleyici** (`kelime_zamanlari.py` deseni) | `csv.DictReader(open(csv_yol, encoding="utf-8-sig"))` → `r["word"]`, `float(r["start"])` | Tam sütun adları (`word`, `start`), sonlu noktalı ondalık saniye (`LC_NUMERIC=C`), UTF-8 Türkçe karakterler, `kelime@başlangıç` dilimlemesi için kronolojik sıra. | **`exit = 0`**, `stderr = ""` (pencereler eksiksiz) |
| **Cümle/metin çıkarıcı** (`metin_cikar.py` deseni) | `open(yol, encoding="utf-8")` + `csv.DictReader(fh)` → `r["start"]`, `r["end"]`, `r["word"]` | **BOM'suz UTF-8 zorunluluğu** (`utf-8` ile açıldığı için BOM olsaydı `"id"` sütunu `"\ufeffid"` olarak bozulurdu), zamansız satırlarda `r["start"] == ""` (`if not r["start"]: continue`), cümle sonu noktalama (`.?!`) koruması. | **`exit = 0`**, `stderr = ""` (`38–40` cümle `mm:ss.s–mm:ss.s (sn–sn) \| cümle` biçiminde eksiksiz) |

> **Tüketici Tavsiyesi:** Harici tüketiciler her zaman `validation.total_words == len(words) == len(csv_rows)` eşitliğini doğrulamalı ve sayısal dönüşüm öncesinde `timing_status == "timed"` (veya en azından `start != ""` ve `end != ""`) kontrolü yapmalıdır.
