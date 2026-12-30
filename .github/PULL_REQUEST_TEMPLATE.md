## Özet / Summary
<!-- Bu PR neyi değiştiriyor ve neden gerekli? / What does this PR change and why? -->

## İlgili Kayıt / Related Issue
<!-- Closes #... -->

## Doğrulama / Verification
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `apps/whixpi-desktop`: `npm run check` ve `npm run build` (arayüz değiştiyse)
- [ ] `apps/whixpi-desktop/src-tauri`: `fmt`, `clippy -D warnings`, `test --locked` (masaüstü crate değiştiyse)
- [ ] `cargo deny` ve `cargo audit` (bağımlılık değiştiyse)
- [ ] `.github/ISSUE_TEMPLATE/*.yml` veya belgeler değiştiyse YAML sözdizimi ve TR↔EN eşliği kontrol edildi

## Güvenlik ve Mimari Kontrol Listesi / Security & Architecture Checklist
- [ ] Sıfır telemetri korundu (analitik / `with_telemetry(true)` eklenmedi).
- [ ] Sıfır dinleme portu korundu (yerel HTTP/WebSocket sunucusu eklenmedi).
- [ ] `security.toml` yetki yükseltme kilidi ve `cap-std` klasör çiti zayıflatılmadı.
- [ ] Loglarda ve testlerde ham PII / gerçek kullanıcı yolu sızdırılmadı.
- [ ] Depoya model ağırlığı veya `.pt`/`.pth`/`.pkl`/`.ckpt` dosyası eklenmedi.
- [ ] Model kataloğu değiştiyse: lisans rozeti (`MODEL_LICENSES.md`), 40 karakter commit SHA, tam bayt boyutu ve `SHA-256` doğrulandı.
- [ ] Arayüz değiştiyse: sabit UI metni, `{@html}` ve harici CDN/Google Fonts eklenmedi.
- [ ] Taşınabilir paket değiştiyse: `portable.flag`, `SHA256SUMS.txt` ve duman testi doğrulandı.
