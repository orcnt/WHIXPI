# WHIXPI MCP Referansı (`MCP_REFERENCE.md`)

> **Aktarım Katmanı:** Yalnızca **`stdio` JSON-RPC 2.0** (`whixpi mcp`) — **0 dinleme ağ portu**, **0 HTTP/WebSocket sunucusu**
> **Protokol Sürümü:** `2025-03-26` (`MCP_PROTOCOL_VERSION`)
> **Kaynak Kod:** `crates/whixpi-cli/src/{mcp.rs,pipeline.rs,setup_ai.rs,cli.rs}`, `crates/whixpi-core/src/config.rs`

---

## 1. Güvenlik Modeli ve 6 Bağımsız Şalter (`security.toml`)

WHIXPI'nin MCP sunucusu **varsayılan kapalı** doğar ve **her `tools/call` isteğinde `security.toml` dosyasını diskten taze olarak yeniden okur** (`McpDispatcher::dispatch_tool_call`). MCP araçları `security.toml` dosyasını hiçbir koşulda değiştiremez (**Yetki Yükseltme Kilidi**); şalterler ve `allowed_roots` yalnızca kullanıcı tarafından masaüstü arayüzünden (`McpBridgeView`) veya elle düzenlenerek açılabilir.

| Şalter | `security.toml` Alanı | `McpPermission` | Varsayılan | Kapsam |
| :---: | :--- | :--- | :---: | :--- |
| **0 (Ana)** | `mcp_enabled` | *(Tümü için ön koşul)* | **`false`** | Kapalıyken **17 aracın tamamı** `McpPermissionDenied` (çıkış kodu `3`) ile reddedilir. |
| **1** | `mcp_allow_read` | `Read` | `true` *(Ana şalter açılınca)* | Salt-okunur durum, tanı, medya inceleme, katalog listeleme, şema, transkript sorgulama (`7` araç). |
| **2** | `mcp_allow_transcribe` | `Transcribe` | `true` *(Ana şalter açılınca)* | `allowed_roots` içinde transkripsiyon ve kelime düzeltmeli yeniden dışa aktarım (`2` araç). |
| **3** | `mcp_allow_config_glossary` | `ConfigGlossary` | **`false`** | Yalnızca güvenlik-dışı `config.toml` tercihleri ve sözlük okuma/yazma (`2` araç). |
| **4** | `mcp_allow_model_manage` | `ModelManage` | **`false`** | Pinli katalogdan model indirme, SHA-256 doğrulama ve kaldırma (`3` araç). |
| **5** | `mcp_allow_batch_queue` | `BatchQueue` | **`false`** | `allowed_roots` içinde 1–25 dosyalık toplu transkripsiyon kuyruğu (`whixpi_batch_transcribe`, kısmi hata izolasyonlu; `1` araç). |
| **6a** | `mcp_allow_update_check` | `UpdateCheck` | **`false`** | Elle güncelleme politikası ve resmi sürüm bağlantısı sorgusu (`1` araç). |
| **6b** | `mcp_allow_update_apply` | `UpdateApply` | **`false`** | Sabitlenmiş `Minisign`/Ed25519 açık anahtarıyla paket imza doğrulaması (`1` araç; imzasız paket daima reddedilir). |

### Örnek `security.toml` (Yalnız İnsan / Masaüstü UI Tarafından Yönetilir)

```toml
# WHIXPI Security Policy (HUMAN-ONLY).
# MCP tools MUST NEVER modify this file.

security_version = 1
mcp_enabled = true
mcp_allow_read = true
mcp_allow_transcribe = true
mcp_allow_config_glossary = false
mcp_allow_model_manage = false
mcp_allow_batch_queue = false
mcp_allow_update_check = false
mcp_allow_update_apply = false
allowed_roots = [
  "E:\\Videolar\\AktifProjeler",
]
allow_unverified_local_models = false
```

---

## 2. 17 MCP Aracı × 6 Yetki Şalteri Tam Tablosu

Aşağıdaki 17 araç `crates/whixpi-cli/src/mcp.rs::tool_definitions()` ve `tool_permission()` fonksiyonlarındaki gerçek tanımlardır (`stdio` satır okuyucusu **`1 MiB` = `1.048.576` bayt** üst sınırla OOM'a karşı korumalıdır):

| # | Araç Adı | Gerekli Şalter | `AllowedRootsGuard` | Zorunlu Parametreler | Opsiyonel Parametreler | Davranış / Güvenlik Notu |
| :-: | :--- | :--- | :---: | :--- | :--- | :--- |
| 1 | `whixpi_status` | **Şalter 1 (`Read`)** | Hayır | — | — | Sürüm, taşınabilir mod, varsayılan mod, VRAM özeti, `allowed_root_count`, `listening_ports: 0`, `telemetry: "disabled"`. |
| 2 | `whixpi_doctor` | **Şalter 1 (`Read`)** | Hayır | — | — | Donanım, maskelenmiş `ffmpeg_source`, model kurulum/doğrulama listesi ve gizlilik-güvenli şalter özeti. |
| 3 | `whixpi_probe_media` | **Şalter 1 (`Read`)** | **Evet** | `path` | — | Medya kapsayıcısı, kodek, örnekleme hızı, kanal düzeni ve 5.1 merkez kanal bilgisi. |
| 4 | `whixpi_models_list` | **Şalter 1 (`Read`)** | Hayır | — | — | 6 yerleşik katalog modelinin lisans rozeti, kurulum ve SHA-256 doğrulama durumu. |
| 5 | `whixpi_schema` | **Şalter 1 (`Read`)** | Hayır | — | — | DMM `1.0` JSON Schema, 4 içerik modu ön ayarları, 11 çıktı biçimi ve çıkış kodları. |
| 6 | `whixpi_query_transcript` | **Şalter 1 (`Read`)** | **Evet** | `timing_path` | `search`, `low_confidence` (`0..1`), `range` (`start:end`), `limit` (`1..=5000`, vars. `200`) | Uzun kaydı tümüyle bağlama yüklemeden dile duyarlı arama, düşük hizalama skoru veya zaman penceresi sorgusu (`64 MiB` dosya sınırı). |
| 7 | `whixpi_diagnostic_summary` | **Şalter 1 (`Read`)** | Hayır | — | — | Çift-sansürlü sorun giderme tanı paketi (donanım + modeller + son 200 sansürlü log satırı). |
| 8 | `whixpi_transcribe` | **Şalter 2 (`Transcribe`)** | **Evet** (girdi + çıktı) | `input_path` | `output_dir`, `mode` (`video`/`film`/`music`/`podcast`), `language` (`tr`/`en`/`auto`), `model_id`, `formats`, `timing_overrides` (`bridge_ms`, `word_bridge_ms`, `base_limit`, `max_lines`, `max_words`) | Uçtan uca transkripsiyon boru hattını `allow_env_override = false` güvenlik politikasıyla çalıştırır (`WHIXPI_MODELS_DIR` ve `ORT_DYLIB_PATH` yok sayılır) ve bağlam dostu `TranscribeSummary` döner. |
| 9 | `whixpi_reexport` | **Şalter 2 (`Transcribe`)** | **Evet** (girdi + çıktı) | `timing_path`, `edits` (`WordEdit[]`: `{ word_id: integer >= 1, new_word: string, new_start?: number, new_end?: number }`) | `output_dir`, `formats` | 1-tabanlı kelime düzeltmelerini uygular, izole dalları yeniler ve seçili biçimleri yeniden dışa aktarır. |
| 10 | `whixpi_config_get` | **Şalter 3 (`ConfigGlossary`)** | Hayır | — | `key` | `config.toml` ayarlarını okur; `models_dir` ve `output_dir_override` alanlarını `<configured_path>` olarak maskeler. |
| 11 | `whixpi_config_set` | **Şalter 3 (`ConfigGlossary`)** | Hayır | `key`, `value` | — | Yalnızca güvenlik-dışı tercih ve sözlük anahtarlarını günceller; tüm kilitli/kısıtlı anahtarları reddeder (Bölüm 4). |
| 12 | `whixpi_models_download` | **Şalter 4 (`ModelManage`)** | Hayır | `model_id` | `accept_license_id` | 40-hex commit SHA + `SHA-256` pinli indirme; Sarı rozetli model için `accept_license_id` zorunlu. |
| 13 | `whixpi_models_verify` | **Şalter 4 (`ModelManage`)** | Hayır | `model_id` | — | Kurulu model dosyalarının boyut ve sabit-zamanlı `SHA-256` bütünlüğünü doğrular. |
| 14 | `whixpi_models_remove` | **Şalter 4 (`ModelManage`)** | Hayır | `model_id` | — | Katalog modelini yerel model dizininden siler (symlink güvenliği denetimli). |
| 15 | `whixpi_batch_transcribe` | **Şalter 5 (`BatchQueue`)** | **Evet** (her girdi + çıktı) | `input_paths` (`string[]`, **1–25** dosya) | `output_dir`, `mode`, `language` (`tr`/`en`/`auto`), `model_id`, `formats`, `timing_overrides` | 1–25 dosyayı sıralı olarak işler; her dosya yolu ve çıktı dizini `AllowedRootsGuard` ile doğrulanır, boş veya `>25` diziler reddedilir. Kısmi hata izolasyonu uygular (`succeeded`, `failed`, sansürlü `items[]` döner). |
| 16 | `whixpi_update_check` | **Şalter 6a (`UpdateCheck`)** | Hayır | — | — | Arka plan ağı açmadan elle imzalı güncelleme politikasını, `pubkey_pinned`, `allow_downgrades` ve resmi sürüm önekini (`OFFICIAL_RELEASE_URL_PREFIX`: `https://github.com/orcnt/WHIXPI/releases/`) döner. |
| 17 | `whixpi_update_apply` | **Şalter 6b (`UpdateApply`)** | **Evet** | `payload_path`, `signature_text` | — | `<= 256 MiB` paketi sabitlenmiş `PINNED_RELEASE_PUBKEY` ile `Minisign`/Ed25519 doğrular; imzasız veya sabit anahtarsız istekleri reddeder. |

> **Toplam Araç Dağılımı:** `7 (Read) + 2 (Transcribe) + 2 (ConfigGlossary) + 3 (ModelManage) + 1 (BatchQueue) + 1 (UpdateCheck) + 1 (UpdateApply) = 17 araç`.

> **`stdio` Satır Boyutu Sınırı:** `whixpi mcp` ve `whixpi serve-ipc` sınırsız satır yerine `1 MiB` (`1.048.576` bayt) tavanlı satır okuyucu kullanır; sınırı aşan satırlarda OOM oluşmadan güvenli hata yanıtı döndürülür.

---

## 3. `stdio` JSON-RPC 2.0 Örnek İstek ve Yanıtları

`whixpi mcp` her satırda bir JSON-RPC 2.0 nesnesi okur ve yanıtı tek satır JSON olarak `stdout`'a yazar. `id` alanı olmayan bildirimlere (`notifications/initialized` vb.) yanıt döndürülmez. Hata yanıtları `whixpi_log::sanitize_line` ile sansürlenir.

### 3.1 El Sıkışma (`initialize`)

**İstek (`stdin`):**
```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"example-client","version":"1.0"}}}
```

**Yanıt (`stdout`):**
```json
{"jsonrpc":"2.0","id":1,"result":{"capabilities":{"tools":{"listChanged":false}},"protocolVersion":"2025-03-26","serverInfo":{"name":"whixpi","version":"1.0.0"}}}
```

### 3.2 Başarılı Araç Çağrısı (`whixpi_query_transcript` — 2. Beyin Bağlam Koruma Deseni)

**İstek (`stdin`):**
```json
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"whixpi_query_transcript","arguments":{"timing_path":"E:\\Videolar\\AktifProjeler\\ant1_120s_16k_veri_timing.json","search":"Claude","low_confidence":0.75,"range":"0:60","limit":20}}}
```

**Yanıt (`stdout`):**
```json
{
  "jsonrpc": "2.0",
  "id": 2,
  "result": {
    "content": [
      {
        "type": "text",
        "text": "{\n  \"total_words\": 315,\n  \"total_sentences\": 40,\n  \"total_matching_words\": 2,\n  \"total_matching_sentences\": 2,\n  \"truncated\": false,\n  \"words\": [ ... ],\n  \"sentences\": [ ... ]\n}"
      }
    ],
    "isError": false
  }
}
```

### 3.3 Yetki Yükseltme Kilidi Reddi (`whixpi_config_set` → `mcp_enabled`)

**İstek (`stdin`):**
```json
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"whixpi_config_set","arguments":{"key":"mcp_allow_model_manage","value":true}}}
```

**Yanıt (`stdout`):**
```json
{
  "jsonrpc": "2.0",
  "id": 3,
  "result": {
    "content": [
      {
        "type": "text",
        "text": "{\"error\":\"privilege escalation blocked: refusing to modify protected policy key 'mcp_allow_model_manage'\",\"exit_code\":3}"
      }
    ],
    "isError": true
  }
}
```

### 3.4 JSON-RPC Protokol Hata Kodları ve Araç Çıkış Kodları

| Kod | Katman | Anlamı |
| :---: | :--- | :--- |
| `-32700` | JSON-RPC | Ayrıştırma hatası (geçersiz JSON satırı veya UTF-8 dışı bayt) |
| `-32600` | JSON-RPC | Geçersiz istek (ör. JSON-RPC 2.0 dışı sürüm veya toplu dizi/batch isteği) |
| `-32601` | JSON-RPC | Yöntem bulunamadı (`initialize`, `ping`, `tools/list`, `tools/call` dışı) |
| `-32602` | JSON-RPC | Geçersiz parametre (`tools/call` içinde boş `name` veya nesne olmayan `arguments`) |
| `exit_code: 2` | Araç (`isError: true`) | Geçersiz girdi, yapılandırma veya bilinmeyen biçim |
| `exit_code: 3` | Araç (`isError: true`) | Güvenlik ihlali, yetki yükseltme kilidi, klasör çiti, kapalı MCP şalteri veya imza hatası |
| `exit_code: 4` | Araç (`isError: true`) | Model eksik/bozuk, lisans onayı gerekli, disk/VRAM yetersiz veya motor meşgul |
| `exit_code: 5` | Araç (`isError: true`) | Çalışma zamanı, ses çözme, G/Ç veya ağ hatası |
| `exit_code: 130` | Araç (`isError: true`) | İptal edildi |

---

## 4. Yasaklı `security.toml` ve MCP-Kısıtlı Anahtar Listesi

`crates/whixpi-cli/src/pipeline.rs` anahtar adlarını `trim().to_ascii_lowercase().replace('-', "_")` ile normalize ettikten sonra iki katmanda denetler:

### 4.1 Mutlak Kilitli Anahtarlar (`is_security_locked_key` — CLI `config` ve MCP'de Yasak)
Aşağıdaki anahtarlar veya kalıplar hem `whixpi config get/set` hem `whixpi_config_get/set` çağrılarında **`WhixpiError::PrivilegeEscalationBlocked`** (çıkış kodu `3`) döndürür:

- `mcp`, `mcp_*` *(ör. `mcp_enabled`, `mcp_allow_read`, `mcp_allow_transcribe`, `mcp_allow_config_glossary`, `mcp_allow_model_manage`, `mcp_allow_batch_queue`, `mcp_allow_update_check`, `mcp_allow_update_apply`)*, `mcp.*`
- `allowed_roots`, `allowed_root`, `allowed_roots*`
- `security`, `security_*` *(ör. `security_version`)*, `security.*`
- `allow_unverified_local_models`
- `require_signed_version`
- `enable_unsafe_trace`
- İçinde `redaction` veya `redact` geçen herhangi bir anahtar *(ör. `log_redaction`, `disable_redact`)*

### 4.2 Ek MCP-Kısıtlı Anahtarlar (`is_mcp_restricted_key` — `whixpi_config_set` ile Yasak)
Yerel insan CLI/GUI tarafından değiştirilebilen ancak MCP üzerinden bir ajanın dosya sistemi yönlendirmesini, ağ hedefini veya denetim izini değiştirmemesi için **`from_mcp = true`** durumunda engellenen anahtarlar:

- `output_dir_override`
- `models_dir`
- `hf_endpoint_override`
- `check_updates_on_start`
- `log_level`
- `history_mode`

### 4.3 MCP `whixpi_config_set` İzinli Anahtarları (Şalter 3 Açıkken)
`ui_language` (`tr`/`en`), `ui_theme` (`dark`/`light`/`system`), `default_mode` (`video`/`film`/`music`/`podcast`), `default_model` (`"auto"` / `null` veya katalogdaki yerleşik bir `asr` model kimliği), `default_formats`, `enable_diarization`, `glossary`, `glossary_add` (`wrong=correct` veya JSON `GlossaryEntry`), `glossary_remove`. *(Bozuk `config.toml` varsa *fail-closed* hata döner, dosya sessizce sıfırlanmaz.)*

---

## 5. 8 AI İstemcisi Kurulum Komutları (`whixpi setup-ai`)

`whixpi setup-ai` komutu (`crates/whixpi-cli/src/cli.rs` ve `setup_ai.rs`), 8 AI istemcisi için sıfır portlu `stdio` MCP yapılandırması, `agentskills.io` uyumlu `SKILL.md` dosyası ve tek seferlik TR/EN kurulum istemi üretir.

### 5.1 8 Desteklenen İstemci Tablosu

| # | İstemci (`--print-mcp`) | Komut | Üretilen Biçim |
| :-: | :--- | :--- | :--- |
| 1 | `antigravity` | `whixpi setup-ai --print-mcp antigravity` | JSON (`mcpServers.whixpi`) |
| 2 | `claude-desktop` | `whixpi setup-ai --print-mcp claude-desktop` | JSON (`mcpServers.whixpi`) |
| 3 | `claude-code` | `whixpi setup-ai --print-mcp claude-code` | JSON (`mcpServers.whixpi`) *(ek CLI kısayolu: `claude mcp add whixpi -- "<whixpi.exe>" mcp`)* |
| 4 | `cursor` | `whixpi setup-ai --print-mcp cursor` | JSON (`mcpServers.whixpi`) |
| 5 | `codex` | `whixpi setup-ai --print-mcp codex` | TOML (`[mcp_servers.whixpi]`, Windows `\\` kaçışlı) |
| 6 | `vscode` | `whixpi setup-ai --print-mcp vscode` | JSON (`servers.whixpi`, `"type": "stdio"`) |
| 7 | `gemini-cli` | `whixpi setup-ai --print-mcp gemini-cli` | JSON (`mcpServers.whixpi`) |
| 8 | `generic` | `whixpi setup-ai --print-mcp generic` | JSON (`mcpServers.whixpi`) |

> **Ek Bayraklar:**
> - `--exe-path <yol>`: Geçerli çalışan ikili yerine özel bir `whixpi.exe` yolu yazdırır.
> - `--export-skill <klasör-veya-dosya>`: Gömülü `SKILL.md` dosyasını **BOM'suz UTF-8** olarak atomik dışa aktarır (örn. `whixpi setup-ai --export-skill .agents/skills/whixpi`).
> - `--print-skill`: Gömülü tek kaynak `SKILL.md` belgesini doğrudan `stdout`'a yazar.
> - `--print-prompt tr|en`: AI asistanına önce `whixpi doctor --json` çalıştırıp onay almadan dosya yazmamasını ve `security.toml` dosyasına dokunmamasını söyleyen tek seferlik kurulum istemini basar.

### 5.2 Üretilen Yapılandırma Örnekleri

#### Standart JSON (`antigravity`, `claude-desktop`, `claude-code`, `cursor`, `gemini-cli`, `generic`)
```json
{
  "mcpServers": {
    "whixpi": {
      "command": "C:\\Tools\\WHIXPI\\whixpi.exe",
      "args": ["mcp"]
    }
  }
}
```

#### VS Code (`vscode` — `.vscode/mcp.json`)
```json
{
  "servers": {
    "whixpi": {
      "type": "stdio",
      "command": "C:\\Tools\\WHIXPI\\whixpi.exe",
      "args": ["mcp"]
    }
  }
}
```

#### OpenAI Codex (`codex` — `config.toml`)
```toml
[mcp_servers.whixpi]
command = "C:\\Tools\\WHIXPI\\whixpi.exe"
args = ["mcp"]
```
