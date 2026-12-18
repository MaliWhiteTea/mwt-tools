<div align="center">

# MWT Tools

**Günlük işler için internetsiz çalışan, hafif bir masaüstü araç kutusu.**

Hiçbir dosyan bilgisayarından çıkmaz. İnternet bağlantısı gerekmez.

![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)
![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?logo=typescript&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![FFmpeg](https://img.shields.io/badge/FFmpeg-007808?logo=ffmpeg&logoColor=white)
![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-555)

</div>

![Ana ekran](docs/ana-ekran.png)

## İçindekiler

- [Neler yapabilir?](#neler-yapabilir)
- [Ekran görüntüleri](#ekran-görüntüleri)
- [Kurulum](#kurulum)
- [Kullanım](#kullanım)
- [Proje yapısı](#proje-yapısı)
- [Yeni kategori eklemek](#yeni-kategori-eklemek)
- [Tasarımı değiştirmek](#tasarımı-değiştirmek)
- [Windows'a taşımak](#windowsa-taşımak)
- [Yol haritası](#yol-haritası)

## Neler yapabilir?

Uygulama ana ekrandaki **kategorilerden** oluşur. Bir kategoriye tıklayınca o işe ait araçlar açılır.

### 🎬 Video

| Özellik | Açıklama |
| --- | --- |
| Video seçme | MP4, MKV, MOV, WebM, AVI ve diğer yaygın biçimler |
| Canlı önizleme | Yaptığın ayarlar önizlemede anında görünür |
| Sınırsız hız | 0.01x'ten 100x'e, hatta 1000x'e kadar. Kaydırıcı, hazır düğmeler ya da elle yazarak |
| Ses perdesi koruma | Hızlandırınca ses incelmez, yavaşlatınca kalınlaşmaz |
| Sesi kapatma | Tek tıkla sessiz video |
| Yeni dosyaya kaydetme | Orijinal dosyaya dokunulmaz, sonuç yeni bir MP4 olarak yazılır |
| İlerleme ve iptal | Kaydederken yüzde gösterilir, istersen iptal edersin |

## Ekran görüntüleri

| Koyu tema | Açık tema |
| --- | --- |
| ![Video ekranı, koyu tema](docs/video-dark.png) | ![Video ekranı, açık tema](docs/video-light.png) |

## Kurulum

### Arch Linux

```bash
# Sistem paketleri
sudo pacman -S --needed base-devel webkit2gtk-4.1 nodejs npm ffmpeg \
  gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav

# Rust (henüz yoksa)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

> **Not:** `gst-plugins-good` ve `gst-plugins-bad` uygulama içindeki video önizlemesi için gereklidir. Bunlar olmadan kaydetme çalışır ama önizleme açılmaz.

### Diğer Linux dağıtımları

Tauri'nin [Linux gereksinimleri](https://v2.tauri.app/start/prerequisites/#linux) sayfasındaki paketleri, FFmpeg'i ve GStreamer eklentilerini kur.

### Projeyi çalıştırma

```bash
git clone https://github.com/MaliWhiteTea/mwt-tools.git
cd mwt-tools
npm install
npm run tauri dev
```

### Bilgisayarına kurma (masaüstü kısayoluyla)

```bash
./scripts/install-linux.sh
```

Uygulamayı derler, `~/.local/share/mwt-tools` içine kurar, uygulama menüsüne ve masaüstüne kısayol ekler. Güncellemek için aynı komutu tekrar çalıştır.

### Kurulum paketi oluşturma

```bash
npm run tauri build
```

Hazır paketler `src-tauri/target/release/bundle/` klasörüne yazılır (Linux'ta `.deb`, `.rpm`, `.AppImage`).

## Kullanım

1. Ana ekranda **Video** kartına tıkla.
2. **Video seç** ile dosyanı aç.
3. Hızı kaydırıcıyla, `0.5x`, `2x`, `100x` gibi düğmelerle ya da kutucuğa istediğin sayıyı yazarak ayarla. Yeni süre altta görünür.
4. İstersen **Ses** düğmesiyle sesi kapat.
5. **Yeni dosya olarak kaydet** ile kaydedeceğin yeri seç. Dosya adı ayarlara göre otomatik önerilir, örneğin `tatil_2x_sessiz.mp4`.

## Proje yapısı

```
mwt-tools/
├── src/                         Arayüz (React + TypeScript)
│   ├── App.tsx                  Üst çubuk ve sayfa geçişleri
│   ├── components/              Ortak bileşenler (ana ekran, ikonlar)
│   ├── theme/
│   │   ├── theme.css            Tüm renkler, yazı tipleri ve ölçüler
│   │   └── ThemeContext.tsx     Açık/koyu tema seçimi
│   ├── styles/base.css          Genel stiller
│   └── categories/
│       ├── registry.ts          Ana ekrandaki kategorilerin listesi
│       ├── types.ts             Kategori tanımı
│       └── video/               Video kategorisi
│           ├── VideoTool.tsx    Ekran
│           ├── api.ts           Backend çağrıları
│           └── video.css
└── src-tauri/                   Backend (Rust)
    └── src/
        ├── lib.rs               Komutların kaydı
        ├── ffmpeg.rs            FFmpeg'i bulma ve çalıştırma
        └── modules/
            └── video.rs         Video bilgisi okuma ve dışa aktarma
```

### Nasıl çalışıyor?

- **Önizleme** tarayıcının kendi video oynatıcısıyla yapılır. Hız ve ses ayarı oynatıcıya anında uygulanır.
- **Kaydetme** işini FFmpeg yapar. Görüntü `setpts` filtresiyle, ses `atempo` filtresiyle hızlandırılır. `atempo` en iyi 0.5 ile 2 arasında çalıştığı için yüksek hızlarda filtre zincirlenir (4x için `atempo=2,atempo=2`, 100x için altı tane `atempo=2` ve bir `atempo=1.5625`). Hız sınırı yoktur, sadece 0.01x altına inilemez.
- Tarayıcının oynatıcısı en fazla 16x oynatabildiği için daha yüksek hızlarda önizleme 16x'te kalır ve bunu belirten bir not çıkar. Kaydedilen dosya ise seçtiğin hızda olur. Çıktı H.264 + AAC MP4'tür.
- **FFmpeg aranırken** önce uygulamanın yanındaki kopyaya, sonra sistemdeki `PATH`'e bakılır.

### Testler

```bash
cd src-tauri
cargo test
```

Testler örnek videolar üretir, 2x, 0.25x (sessiz), 4x, 8x ve 100x hızla dışa aktarır, çıkan dosyaların süresini ve sesini kontrol eder.

## Yeni kategori eklemek

1. `src/categories/<kategori>/` klasörü oluştur ve bir `Category` nesnesi dışa aktar:

   ```ts
   export const pdfCategory: Category = {
     id: "pdf",
     title: "PDF",
     description: "Birleştir, böl, sıkıştır.",
     icon: createElement(PdfIcon),
     component: PdfTool,   // yazmazsan kart "Yakında" olarak görünür
   };
   ```

2. `src/categories/registry.ts` içindeki listeye ekle.
3. Backend gerekiyorsa `src-tauri/src/modules/<kategori>.rs` dosyasını oluştur, `modules/mod.rs`'e ekle ve komutlarını `lib.rs` içindeki `invoke_handler`'a kaydet.

Mevcut kodun başka hiçbir yerine dokunmak gerekmez.

## Tasarımı değiştirmek

Bütün görünüm `src/theme/theme.css` dosyasındaki değişkenlerden gelir:

```css
[data-theme="dark"] {
  --bg: #0f1115;
  --surface: #171a21;
  --accent: #6c8cff;
  ...
}
```

- Renkleri, köşe yuvarlaklığını ya da yazı tipini değiştirmek için sadece bu dosyayı düzenle.
- Yeni bir tema eklemek için bir blok kopyala, adını değiştir (`[data-theme="mavi"]`) ve `ThemeContext.tsx` içindeki `THEMES` listesine ekle.

## Windows'a taşımak

Kod baştan Windows düşünülerek yazıldı:

- Dosya yolları hem `/` hem `\` ile çalışır.
- FFmpeg çalışırken Windows'ta siyah konsol penceresi açılmaz.
- FFmpeg uygulamayla birlikte dağıtılabilir: `ffmpeg.exe` ve `ffprobe.exe` dosyalarını uygulama klasörüne koymak yeterli.

Windows'ta derlemek için [Tauri'nin Windows gereksinimlerini](https://v2.tauri.app/start/prerequisites/#windows) kurup aynı `npm run tauri build` komutunu çalıştır.

## Yol haritası

- [x] Video: sınırsız hız değiştirme ve ses kapatma
- [ ] Video: kırpma, format dönüştürme, sıkıştırma
- [ ] Yeni kategoriler (görsel, PDF, ses, not)
- [ ] Yerel yapay zekâ desteği (Ollama / llama.cpp ile, yine internetsiz)
- [ ] Windows kurulum paketi

## Lisans

Henüz bir lisans seçilmedi.
