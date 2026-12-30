# WHIXPI — Tek Seferlik Hızlı Kurulum Promptu (TR)

Aşağıdaki metni kopyalayıp kullandığınız yapay zekâ asistanına (**Claude Code**, **Antigravity**, **Cursor**, **Codex**, **VS Code**, **Gemini CLI** vb.) yapıştırın. İsterseniz `<WHIXPI_EXE_YOLU>` alanını önceden doldurun.

---

```text
WHIXPI yerel, sıfır-telemetrili transkripsiyon ve altyazı motorunu bu ortama ve 2. beyin / not iş akışıma güvenli biçimde bağlamak istiyorum.

WHIXPI yürütülebilir dosyası (varsa): <WHIXPI_EXE_YOLU — örn. C:\Tools\WHIXPI\whixpi.exe; bilmiyorsan önce benden sor veya PATH üzerinde ara>

Lütfen şu adımları sırayla uygula:

1. DURUM VE DONANIM KONTROLÜ
   - `whixpi.exe --version` ve `whixpi.exe doctor --json` komutlarını çalıştır.
   - Bana kısa bir tablo halinde sürüm, taşınabilir mod (`portable_mode`), donanım/VRAM, FFmpeg kaynağı (`bundled` / `system_path` / `symphonia_native`), model kurulum/SHA-256 doğrulama durumu ve güvenlik şalterlerinin (`mcp_enabled`, 6 anahtar) özetini göster.

2. ONAY ALMADAN HİÇBİR AYAR DOSYASINA YAZMA
   - Mevcut istemciyi tespit et (`antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli` veya `generic`).
   - `whixpi.exe setup-ai --print-mcp <istemci>` çıktısını üret ve nereye ekleneceğini göster (`claude-code` için `.mcp.json` JSON çıktısı veya eşdeğer `claude mcp add whixpi -- "<WHIXPI_EXE_YOLU>" mcp` CLI komutu kullanılabilir).
   - Açık onayımı almadan hiçbir yapılandırma dosyasına yazma.
   - Onayımdan sonra yapılandırmayı yalnız `stdio` olarak ekle (ağ portu açılmaz, HTTP/WebSocket yok).

3. BECERİ (SKILL) VE 2. BEYİN / HAFIZA UYUMU
   - `whixpi.exe setup-ai --export-skill <skills-klasoru>` ile `agentskills.io` uyumlu `SKILL.md` dosyasını beceri klasörüne dışa aktar (UTF-8, BOM'suz).
   - Eğer bir 2. beyin / Obsidian / Markdown not klasörüm varsa şu çalışma ilkesini benimle teyit et:
     * Uzun kayıtları bağlama tümüyle YÜKLEME; CLI'da `--summary-only`, MCP'de `whixpi_transcribe` özetini kullan.
     * İçerik ararken `whixpi_query_transcript` (veya `whixpi query`) ile `--search`, `--low-confidence`, `--range` ve `--limit` filtrelerini kullan.
     * Notları `[HH:MM:SS]` zaman damgalı kaynak atfıyla ve `*_veri_timing.json` bağlantısıyla kaydet; eksik zaman damgasını asla uydurma.
     * Düşük güvenli kelimeleri (`low_confidence: 0.7`) onaylandıktan sonra `whixpi_reexport` ile toplu güncelle.

4. KESİN GÜVENLİK SINIRI
   - `security.toml` içindeki ana şalteri (`mcp_enabled`), izinli klasör listesini (`allowed_roots`) ve 6 yetki anahtarını (`mcp_allow_read`, `mcp_allow_transcribe`, `mcp_allow_config_glossary`, `mcp_allow_model_manage`, `mcp_allow_batch_queue`, `mcp_allow_update_check` / `mcp_allow_update_apply`) DEĞİŞTİRMEYE ÇALIŞMA.
   - Bu şalterleri yalnız ben elle veya WHIXPI masaüstü arayüzünden (`MCP Köprüsü` ekranı) açacağım.
   - Eksik model varsa indirmeden önce lisans rozetini (Yeşil/Sarı) bildir; Sarı lisanslı modelde açık onayım olmadan `--accept-license` kullanma.

5. KURULUM SONRASI DOĞRULAMA
   - Bağlantı yeniden yüklendikten sonra MCP `initialize` ve `tools/list` çıktısında **17 aracın** göründüğünü doğrula.
   - `mcp_enabled = true` ise `whixpi_status` çağrısıyla `listening_ports: 0` ve `telemetry: "disabled"` değerlerini teyit et.
   - Sonunda bana yapılan değişiklikleri, hangi şalterleri benim açmam gerektiğini ve ilk örnek kullanım komutunu kısa maddelerle özetle.
```

---

## İstemci Ayar Dosyası Konumları (Referans)

| İstemci | Tipik Konum (Windows) | `setup-ai --print-mcp` Adı |
| :--- | :--- | :--- |
| Antigravity | `%USERPROFILE%\.gemini\antigravity\mcp_config.json` (veya IDE MCP ayarları) | `antigravity` |
| Claude Desktop | `%APPDATA%\Claude\claude_desktop_config.json` | `claude-desktop` |
| Claude Code | Proje kökü `.mcp.json` veya `~/.claude.json` | `claude-code` |
| Cursor | `%USERPROFILE%\.cursor\mcp.json` veya proje `.cursor\mcp.json` | `cursor` |
| Codex | `%USERPROFILE%\.codex\config.toml` | `codex` |
| VS Code | Proje `.vscode\mcp.json` | `vscode` |
| Gemini CLI | `%USERPROFILE%\.gemini\settings.json` | `gemini-cli` |

> **Hazır JSON şablonları:** `integrations/templates/{claude-desktop,antigravity,cursor}-mcp.json`
> **Tam araç ve şalter referansı:** `docs/MCP_REFERENCE.md`
