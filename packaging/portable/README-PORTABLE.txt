========================================================================
WHIXPI Portable (Windows) — Taşınabilir Paket Rehberi
========================================================================

[TR] TÜRKÇE
-----------
Bu klasör WHIXPI'nin taşınabilir Windows sürümüdür.

1. TAŞINABİLİR MOD (portable.flag)
   - Bu klasördeki boş `portable.flag` dosyası bulunduğu sürece WHIXPI;
     yapılandırma, günlük (log), önbellek ve indirilen modelleri
     %LOCALAPPDATA% / %APPDATA% yerine bu klasörün yanında saklar.
   - Kaldırmak için tüm klasörü silmeniz yeterlidir.

2. HIZLI BAŞLANGIÇ
   - Masaüstü arayüzü: `whixpi-desktop.exe` dosyasına çift tıklayın.
   - Komut satırı (CLI):
       .\whixpi.exe --version
       .\whixpi.exe doctor --json
       .\whixpi.exe --help

3. ONNX RUNTIME, MODEL VE FFmpeg NOTU
   - Bu paket, eski Windows System32 `onnxruntime.dll` (1.17.x) sürümüne
     veya `PATH` aramasına bağımlı olmamak için resmi Microsoft MIT
     lisanslı `onnxruntime.dll` (v1.31.1; varsa
     `onnxruntime_providers_shared.dll` ile birlikte) ikilisini
     çalıştırılabilir dosyaların yanında içerir.
   - Lisans metinleri: `ORT-LICENSE.txt` ve `ORT-ThirdPartyNotices.txt`.
   - Bu paket hiçbir yapay zekâ model ağırlığını, FFmpeg ikilisini veya
     tescilli DLL dosyasını içermez.
   - Modeller kullanıcı onayıyla commit-SHA ve SHA-256 doğrulamalı olarak
     indirilir:
       .\whixpi.exe models list
       .\whixpi.exe models download silero-vad-v6.2
       .\whixpi.exe models download qitv-asr-tr-parakeet
       .\whixpi.exe models download omniasr-ctc-300m-int8
   - Ses çözümü için yerleşik Symphonia veya sisteminizde kurulu harici
     FFmpeg kullanılır.

4. GİZLİLİK VE GÜVENLİK
   - Sıfır telemetri, sıfır açık/dinleme ağ portu.
   - MCP sunucusu (`whixpi.exe mcp`, yalnız stdio) varsayılan KAPALIDIR.
   - MCP modunda `ORT_DYLIB_PATH` ve `PATH` araması kapalıdır; yalnız
     ikilinin yanındaki güvenilir `onnxruntime.dll` yüklenir.
   - `security.toml`, `allowed_roots` ve 6 yetki anahtarı yalnız kullanıcı
     tarafından masaüstü arayüzünden veya elle düzenlenerek açılabilir.

5. BÜTÜNLÜK DOĞRULAMA (SHA256SUMS.txt)
   PowerShell:
     Get-FileHash .\whixpi.exe -Algorithm SHA256
     Get-FileHash .\whixpi-desktop.exe -Algorithm SHA256
     Get-FileHash .\onnxruntime.dll -Algorithm SHA256
   Çıktıyı `SHA256SUMS.txt` satırlarıyla karşılaştırın.

6. LİSANS VE BİLDİRİMLER
   `LICENSE`, `ORT-LICENSE.txt`, `ORT-ThirdPartyNotices.txt`,
   `MODEL_LICENSES.md`, `THIRD_PARTY_NOTICES.md`, `NOTICE` ve `README.md`
   dosyalarına bakın.

------------------------------------------------------------------------

[EN] ENGLISH
------------
This folder contains the portable Windows build of WHIXPI.

1. PORTABLE MODE (portable.flag)
   - As long as the empty `portable.flag` file sits beside the binaries,
     WHIXPI stores configuration, redacted logs, cache, and downloaded
     models locally beside this folder instead of %LOCALAPPDATA%/%APPDATA%.
   - To uninstall, delete this folder.

2. QUICK START
   - Desktop GUI: double-click `whixpi-desktop.exe`.
   - CLI:
       .\whixpi.exe --version
       .\whixpi.exe doctor --json
       .\whixpi.exe --help

3. ONNX RUNTIME, MODELS & FFmpeg
   - To avoid relying on the older Windows System32 `onnxruntime.dll`
     (1.17.x) or `PATH` lookup, this package bundles the official
     Microsoft MIT-licensed `onnxruntime.dll` (v1.31.1, plus
     `onnxruntime_providers_shared.dll` when present) right beside the
     executables.
   - Runtime notices: `ORT-LICENSE.txt` and `ORT-ThirdPartyNotices.txt`.
   - No AI model weights, FFmpeg binaries, or proprietary DLLs are bundled.
   - Download pinned, SHA-256-verified models locally:
       .\whixpi.exe models list
       .\whixpi.exe models download silero-vad-v6.2
       .\whixpi.exe models download qitv-asr-tr-parakeet
       .\whixpi.exe models download omniasr-ctc-300m-int8
   - Audio decoding uses built-in Symphonia or an external FFmpeg binary
     installed on your system PATH.

4. PRIVACY & SECURITY
   - Zero telemetry, zero open/listening network ports.
   - The stdio MCP server (`whixpi.exe mcp`) is DISABLED by default.
   - In MCP mode, `ORT_DYLIB_PATH` and `PATH` discovery are disabled; only
     the trusted sibling `onnxruntime.dll` beside the executable is used.
   - Only you can enable `security.toml`, `allowed_roots`, and the 6 MCP
     permission switches manually or via the Desktop GUI.

5. INTEGRITY VERIFICATION (SHA256SUMS.txt)
   PowerShell:
     Get-FileHash .\whixpi.exe -Algorithm SHA256
     Get-FileHash .\whixpi-desktop.exe -Algorithm SHA256
     Get-FileHash .\onnxruntime.dll -Algorithm SHA256
   Compare against the entries in `SHA256SUMS.txt`.

6. LICENSES & NOTICES
   See `LICENSE`, `ORT-LICENSE.txt`, `ORT-ThirdPartyNotices.txt`,
   `MODEL_LICENSES.md`, `THIRD_PARTY_NOTICES.md`, `NOTICE`, and
   `README.md`.
