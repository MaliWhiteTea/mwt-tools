# MWT Tools

Günlük işler için internetsiz çalışan masaüstü uygulaması. Tauri 2 (Rust) + React + TypeScript ile yazıldı; Linux, Windows ve macOS'a aynı koddan derlenir.

## Özellikler

- **Video**: video seç, canlı önizle, hızı 0.25x–4x arasında değiştir (ses perdesi korunur), sesi kapat/aç, sonucu yeni bir MP4 dosyası olarak kaydet.

## Gereksinimler (Arch Linux)

```bash
sudo pacman -S --needed base-devel webkit2gtk-4.1 nodejs npm ffmpeg gst-plugins-good gst-plugins-bad gst-libav
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

`gst-plugins-good` uygulama içi video önizlemesi için gereklidir.

## Çalıştırma

```bash
npm install
npm run tauri dev      # geliştirme
npm run tauri build    # kurulum paketi (src-tauri/target/release/bundle)
```

## Yapı

```
src/
  theme/theme.css          Tüm renkler, yazı tipleri, köşeler (tasarımı buradan değiştir)
  theme/ThemeContext.tsx   Açık/koyu tema seçimi
  categories/registry.ts   Ana ekrandaki kategorilerin listesi
  categories/video/        Video kategorisi (arayüz + backend çağrıları)
src-tauri/src/
  ffmpeg.rs                FFmpeg'i bulma (önce uygulamanın yanındaki kopya, sonra PATH)
  modules/video.rs         Video bilgisi okuma ve dışa aktarma
```

**Yeni kategori eklemek:** `src/categories/<ad>/` altında bir `Category` nesnesi oluştur ve `registry.ts` listesine ekle. Backend gerekiyorsa `src-tauri/src/modules/<ad>.rs` ekleyip komutlarını `lib.rs` içinde kaydet.

## Windows

Kod Windows'a hazırdır (yol ayırıcıları, FFmpeg için konsol penceresi gizleme). Windows'ta `ffmpeg.exe` ve `ffprobe.exe` dosyalarını uygulama klasörüne koymak ya da PATH'e eklemek yeterlidir.
