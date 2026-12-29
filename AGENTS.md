# AGENTS.md — Damla Geliştirme Kuralları

## Amaç
**Damla**, teknik bilgisi olmayan kullanıcılar için tek tıkla çalışan, en yüksek başarı oranlı, sıfır jargonlu, son derece sade ve AI-slop olmayan masaüstü video/ses indiricisidir (**Linux x64 + Windows x64**).

## Mimari Sınır
Depo yalnızca **3 temiz Rust crate** ve **1 frontend dizini** içerir:
- `crates/damla-shared` — Ortak modeller, durumlar, hata sözlüğü, ayarlar ve şema tipleri.
- `crates/damla-app` — Tauri v2 masaüstü çekirdeği, süreç izolasyonu, SQLite, araç yöneticisi ve indirme orkestrasyonu.
- `crates/damla-bridge` *(Faz B1)* — Portsuz Native Messaging tarayıcı köprüsü.
- `ui/` — React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react` arayüzü.

Ayrıntılar için bkz. `docs/SPEC.md`, faz kabul kriterleri için `docs/PHASES.md`, denetim maddeleri için `docs/AUDIT_CHECKLIST.md` ve doğrulanan CLI bayrakları için `docs/VERIFIED_FLAGS.md`.

## 9 Kırmızı Çizgi (Asla İhlal Etme)
1. **Özel indirme motoru YAZMA:** Özel HLS/DASH/AES/Range/Regülatör motoru geliştirme; tekerleği yeniden icat etme. Akışlarda `N_m3u8DL-RE`, genel sitelerde `yt-dlp`, kapsayıcı/dönüşüm/doğrulamada `ffmpeg`/`ffprobe`, JS çözümlemede tam `deno` kullanılır.
2. **Sürüm ve CLI bayrağı tahmin etme:** Hiçbir crate/npm sürümünü veya CLI bayrağını ezberden yazma. `yt-dlp` ve `N_m3u8DL-RE` sarmalayıcısı yazmadan önce gerçek ikiliyi `--help` ile doğrulayıp `docs/VERIFIED_FLAGS.md` dosyasına kaydet.
3. **Teknoloji yığını sabittir:** Kararlı **Tauri v2 (`2.13.x`)** kullan (`v3-alpha` kesinlikle yasak) + React 19 + TypeScript + Vite + Tailwind CSS v4 + `lucide-react`. Frontend kesinlikle `ui/` altında yaşar.
4. **Bellek güvenliği:** Workspace genelinde `#![forbid(unsafe_code)]` zorunludur — **yalnızca `platform_process` modülü hariç**.
5. **Bloklamayan SQLite:** Tüm SQLite okumaları ve yazmaları yalnızca `tokio::task::spawn_blocking` içinde çalışır; Tokio worker thread'leri asla bloklanmaz.
6. **Alt süreç izolasyonu:**
   - **Linux:** `CommandExt::process_group(0)` + `Drop`, uygulama kapanışı ve `SIGINT`/`SIGTERM` yakalayıcısında tüm process group'a `killpg(SIGTERM → 2s → SIGKILL)`. **Tokio thread'lerinden `PR_SET_PDEATHSIG` kullanımı KESİNLİKLE YASAK!**
   - **Windows:** Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) + `CREATE_NO_WINDOW`.
   - **Her iki platformda:** `stdin(Stdio::null())` zorunludur.
7. **Ana arayüzde sıfır teknik jargon:** `HLS`, `DASH`, `MKV`, `M3U8`, `MPD`, `FFmpeg`, `yt-dlp`, `Deno`, `N_m3u8DL-RE`, `Muxing`, `Sidecar`, `HTTP 206`, `stderr`, `exit code`, `RPS` terimleri ana arayüzde, durumlarda ve hata mesajlarında kesinlikle yasaktır (yasal atıflar yalnızca *Ayarlar → Açık Kaynak Lisansları* ekranında yer alır).
8. **Anti-AI-Slop arayüz yasakları:**
   - Dekoratif gradyanlar (`bg-gradient-`, `linear-gradient`), glassmorphism (`backdrop-blur`), neon/mor/pembe/turkuaz parlama efektleri (`purple`, `violet`, `fuchsia`, `indigo`, `cyan`, renkli `shadow-`),
   - Büyük pazarlama/hero başlıkları, sloganlar, emoji ikonları, sahte istatistik kutuları,
   - `animate-bounce` / `animate-pulse` (yalnızca sakin yükleme çubuğu hariç)
   **KESİNLİKLE YASAKTIR.** Yalnızca `docs/SPEC.md`'deki sade açık/koyu palet, sistem fontu, `tabular-nums` ve `680px` tek sütun düzeni kullanılır.
9. **Faz sonu zorunlu doğrulama kapısı:** Her faz sonunda aşağıdaki üç komutun tamamı **sıfır hata ve sıfır uyarıyla** geçmek zorundadır:
   - `cargo test --workspace`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cd ui && npx tsc --noEmit && npm run build`

## Ek İşletim Kısıtları
- Harici 4 araç kurulum paketine gömülmez; ilk açılışta SHA-256 doğrulamalı indirilir.
- `yt-dlp -U` ve `--cookies-from-browser chrome/edge` kullanımı kesinlikle yasaktır.
- Her `yt-dlp` çalıştırmasından önce `<work_dir>/final_path.txt` silinir; her tamamlanan çıktı `ffprobe` ile doğrulanır.
- Görev kapsamı dışında kod üretme; mevcut fazın kabul kriterleri (`docs/PHASES.md`) ve denetim listesi (`docs/AUDIT_CHECKLIST.md`) tamamlanmadan sonraki faza geçme.
