<h6 align="center">Yapay zeka araçları kullanılarak geliştirilmiştir.</h6>

<div align="center">

# MWT Tools

**Günlük işler için hafif bir masaüstü araç kutusu ve Android uygulaması.**

Dosyaların yalnızca kendi cihazlarında kalır. Araçlar internetsiz çalışır.

![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)
![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?logo=typescript&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![FFmpeg](https://img.shields.io/badge/FFmpeg-007808?logo=ffmpeg&logoColor=white)
![adb](https://img.shields.io/badge/adb-34A853?logo=android&logoColor=white)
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
- [Windows sürümü](#windows-sürümü)
- [Android uygulaması](#android-uygulaması)
- [Güncellemeler](#güncellemeler)
- [Yol haritası](#yol-haritası)

## Neler yapabilir?

Uygulama ana ekrandaki **kategorilerden** oluşur. Bir kategoriye tıklayınca o işe ait araçlar açılır.

### 🎬 Video

| Özellik | Açıklama |
| --- | --- |
| Video seçme | MP4, MKV, MOV, WebM, AVI ve diğer yaygın biçimler |
| Canlı önizleme | Yaptığın ayarlar önizlemede anında görünür |
| Kırpma | Başını ve sonunu seç, yalnızca o parça kaydedilsin |
| Sınırsız hız | 0.01x'ten 100x'e, hatta 1000x'e kadar. Kaydırıcı, hazır düğmeler ya da elle yazarak |
| Ses perdesi koruma | Hızlandırınca ses incelmez, yavaşlatınca kalınlaşmaz |
| Sesi kapatma | Tek tıkla sessiz video |
| Sıkıştırma | Hafif, Dengeli ve En küçük seçenekleri. Sonucun en fazla ne kadar yer kaplayacağı önceden görünür |
| Yeni dosyaya kaydetme | Orijinal dosyaya dokunulmaz, sonuç yeni bir MP4 olarak yazılır |
| İlerleme ve iptal | Kaydederken yüzde gösterilir, istersen iptal edersin |

### 🔗 Cihazlarım (Linux ve Windows)

Bilgisayarla, MWT Tools Android uygulaması kurulu telefonu bir kez eşler. Sonra ikisi birbirini kendisi bulur: aynı ağda, telefonun hotspot'unda ya da farklı ağlardayken internet üzerinden.

| Özellik | Açıklama |
| --- | --- |
| QR kodla eşleme | Bir kez yapılır, tek tıkla kaldırılır |
| İki yönde gönderme | Bilgisayardan panellerle, telefondan **Paylaş** menüsüyle ya da uygulamadan |
| Dosyalara göz atma | Bilgisayardan telefona, telefondan bilgisayara. Telefonda sıralama ve alt klasörlerde arama |
| Telefonda düzenleme | Bilgisayardan yeni klasör, yeniden adlandırma ve silme. Silmeden önce bilgisayara yedekler |
| Parmak izi | Telefonda bilgisayarın dosyaları yalnızca parmak iziyle açılır, PIN kabul edilmez |
| Hep açık | Bilgisayarda simge olarak bekler, telefonda sessiz bir bildirimle çalışır |
| Mobil veri | Büyük aktarımlarda önce sorar. Sınır telefondan ayarlanır, başta 50 MB'tır |

Aynı adda dosya varsa bilgisayar ne yapacağını sorar. Telefondan gönderirken hiçbir dosyanın üzerine yazılmaz, yenisi `foto (2).jpg` olur.

#### Kabloyla, telefona uygulama kurmadan

**Kabloyla** sekmesi herhangi bir Android telefonla adb üzerinden çalışır, büyük dosyalarda en hızlı yoldur. Kart macOS'ta görünmez.

| Özellik | Açıklama |
| --- | --- |
| İki panel | Solda bilgisayar, sağda telefon. Dosya ve klasörler iki yönde kopyalanır, orijinali yerinde kalır |
| Kablosuz bağlantı | Aynı Wi-Fi ağında ya da bilgisayar telefonun hotspot'una bağlıyken. İnternet gerekmez |
| İlerleme ve iptal | İptal edince yarım dosya kalmaz |
| Aynı isimli dosyalar | Üzerine yazmadan önce sorar: üzerine yaz, atla ya da ikisini de tut |
| Telefonda düzenleme | Silme, yeniden adlandırma, yeni klasör |
| Yedekli silme | Silmeden önce bilgisayara yedekler. Yedek eksikse hiçbir şey silinmez |
| Fotoğraf önizleme | Yalnızca seçtiğin fotoğraf okunur |

Root gerekmez. Dahili depolama ve SD karttaki ortak dosyalara erişir; uygulamaların özel verilerine Android izin vermez.

## Ekran görüntüleri

| Koyu tema | Açık tema |
| --- | --- |
| ![Video ekranı, koyu tema](docs/video-dark.png) | ![Video ekranı, açık tema](docs/video-light.png) |
| ![Cihazlarım ekranı, koyu tema](docs/telefon-dark.png) | ![Cihazlarım ekranı, açık tema](docs/telefon-light.png) |

## Kurulum

### Windows

`MWT Tools_<sürüm>_x64-setup.exe` dosyasını çalıştır. FFmpeg ve adb içinde gelir, ayrıca bir şey kurman gerekmez. Yönetici izni istemez.

Dosyayı almak için [Actions](https://github.com/MaliWhiteTea/mwt-tools/actions/workflows/build.yml) sayfasında en üstteki yeşil çalışmayı aç ve sayfanın altındaki **MWT-Tools-Windows** paketini indir (GitHub'a giriş yapmış olman gerekir).

> **Not:** Kurulum dosyası imzalı olmadığı için Windows "Bilgisayarınız korundu" uyarısı gösterebilir. **Ek bilgi › Yine de çalıştır** ile devam edebilirsin.

### Arch Linux

```bash
# Sistem paketleri
sudo pacman -S --needed base-devel webkit2gtk-4.1 nodejs npm ffmpeg \
  gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav

# Rust (henüz yoksa)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

> **Not:** `gst-plugins-good` ve `gst-plugins-bad` uygulama içindeki video önizlemesi için gereklidir. Bunlar olmadan kaydetme çalışır ama önizleme açılmaz.

**Kabloyla** sekmesi için ayrıca:

```bash
sudo pacman -S --needed android-tools android-udev
```

**Cihazlarım** kategorisinin sistem simgesi için ayrıca:

```bash
sudo pacman -S --needed libayatana-appindicator
```

Güvenlik duvarın (firewalld, ufw) varsa, ara sunucu kullanmadan da telefonun bilgisayara her zaman ulaşabilmesi için 47821 numaralı UDP portunu aç:

```bash
sudo firewall-cmd --permanent --add-port=47821/udp && sudo firewall-cmd --reload
```

### Diğer Linux dağıtımları

Tauri'nin [Linux gereksinimleri](https://v2.tauri.app/start/prerequisites/#linux) sayfasındaki paketleri, FFmpeg'i ve GStreamer eklentilerini kur. **Kabloyla** sekmesi için `adb` de gerekir.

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

Uygulamayı derler, `~/.local/share/mwt-tools` içine kurar, uygulama menüsüne ve masaüstüne kısayol ekler. Sonrasında uygulama [kendini günceller](#güncellemeler).

### Kurulum paketi oluşturma

```bash
npm run tauri build
```

Hazır paketler `src-tauri/target/release/bundle/` klasörüne yazılır (Linux'ta `.deb`, `.rpm`, `.AppImage`). Windows için [Windows sürümü](#windows-sürümü) bölümüne bak.

## Kullanım

### Video

1. Ana ekranda **Video** kartına tıkla.
2. **Video seç** ile dosyanı aç.
3. İstersen kırp: videonun altındaki çubuğun iki ucunu sürükle, süreyi kutuya yaz ya da videoyu istediğin yerde durdurup **Buradan başlat** ve **Burada bitir** düğmelerine bas. Oynatınca yalnızca seçtiğin parça oynar.
4. Hızı kaydırıcıyla, `0.5x`, `2x`, `100x` gibi düğmelerle ya da kutucuğa istediğin sayıyı yazarak ayarla. Yeni süre altta görünür.
5. İstersen **Ses** düğmesiyle sesi kapat.
6. Dosya küçülsün istersen **Sıkıştırma** altından bir düzey seç. Hız, ses ve kırpma ile birlikte kullanılabilir.
7. **Yeni dosya olarak kaydet** ile kaydedeceğin yeri seç. Dosya adı ayarlara göre otomatik önerilir, örneğin `tatil_kesit_2x_sessiz.mp4`.

### Cihazlarım

1. Telefona [Android uygulamasını](#android-uygulaması) kur.
2. Bilgisayarda **Cihazlarım › Eşleme kodu göster**'e bas. İki cihaz aynı ağda ya da telefonun hotspot'unda olsun.
3. Telefonda **Bilgisayar eşle**'ye bas, kodu okut ve parmak izini göster.
4. Telefondaki **Hep bağlı kalması için** listesindeki izinleri ver.

Bağlantının o anki yolu bilgisayarda ve telefonda yazar:

| Yazı | Anlamı |
| --- | --- |
| Bağlı · Kablo | USB kablosuyla |
| Bağlı · Yerel Ağ | Aynı ağda ya da hotspot'ta, doğrudan |
| Bağlı · İnternet | Farklı ağlardan, ara sunucusuz, doğrudan |
| Bağlı · Sunucu | Ara sunucu üzerinden |

Kabloyu takınca eşli cihazlar kendiliğinden kabloya geçer, çıkarınca ağa döner. Süren bir aktarım da kaldığı yerden devam eder. Bunun için telefonda [USB hata ayıklama](#kabloyla) açık olmalı ve bilgisayarda `adb` kurulu olmalı. Şifreleme ve parmak izi kabloda da geçerlidir. Kablo ve Yerel Ağ internet harcamaz.

Telefon uygulamasının **Ayarlar** ekranından indirme klasörünü, mobil veri sınırını, temayı, bildirimi ve telefonun adını değiştirebilirsin.

Bilgisayardan gönderilenler telefonda açık olan klasöre, telefondan gönderilenler bilgisayarda **İndirilenler › MWT Tools** klasörüne yazılır. Eşledikten sonra pencereyi kapatınca uygulama arka planda çalışır; tamamen kapatmak için simgesinden **Çık**'a bas.

Telefona yeni bir parmak izi eklenirse bilgisayara erişim iptal olur ve yeniden eşlemek gerekir. Böylece telefonun PIN'ini bilen biri kendi parmağını ekleyip bilgisayarına giremez.

#### Ara sunucu

Cihazlar farklı ağlardayken birbirini bir ara sunucuyla bulur. Kendi Ubuntu sunucuna kurmak için alan adını sunucuya yönlendir, sonra sunucuda çalıştır:

```bash
./relay/install.sh ornek.com
```

nginx, certbot ve ufw kurulu olmalıdır; betik var olan sitelere dokunmaz. Bitince adresi ve erişim anahtarını **Cihazlarım › Ayarlar › Ara sunucu** bölümüne yaz. Telefon ayarı bilgisayardan, sonradan eşlediğin yeni bir bilgisayar da telefondan kendisi alır.

Kabloyla, aynı ağda ya da hotspot'tayken dosyalar doğrudan gider, ara sunucudan geçmez ve internet harcamaz. Ortak ağ yavaşlasa da başka yola geçilmez. Tamamen koparsa ve cihazlardan biri mobil verideyse aktarım durur ya da önce sorar.

Ara sunucu dosyaların içeriğini göremez. Bağlanan cihazların IP adreslerini, bağlantı zamanını ve aktarılan veri miktarını görebilir.

### Kabloyla

1. Telefonda **Ayarlar › Telefon hakkında** bölümünde yapı numarasına (Xiaomi'de OS sürümüne) 7 kez dokun, sonra **Geliştirici seçenekleri** içinden **USB hata ayıklama**yı aç. Bu bir kez yapılır.
2. Kabloyu tak, telefonda çıkan soruya izin ver ve uygulamada **Cihazlarım › Kabloyla** sekmesini aç.
3. Bir panelde dosyaları seç (Ctrl ve Shift ile çoklu seçim olur), diğer panelde hedef klasörü aç, ortadaki **Telefona** ya da **Bilgisayara** düğmesine bas.
4. Telefondaki dosyaları **Yeni klasör**, **Adlandır** ve **Sil** ile düzenle. Silerken yedekleme seçeneği açık gelir, yedekler `~/Telefon Yedekleri` klasörüne yazılır. Telefondan silinen dosyalar çöp kutusuna gitmez.

#### Kablosuz kullanma

1. Bilgisayarı telefonun hotspot'una bağla ya da ikisini aynı Wi-Fi ağına al.
2. Telefon kabloyla bağlıyken **Kablosuz › Kablosuza geç** düğmesine bas. Bağlanınca kabloyu çıkarabilirsin.
3. Sonraki açılışlarda **Kablosuz bağlan** yeterlidir, kablo gerekmez. Hotspot'un adresi değişse de uygulama telefonu kendisi bulur.
4. İşin bitince **Kablosuz › Kablosuzu kapat** ile telefonu ağa kapat.

- Telefon her yeniden başladığında kablosuz kapanır. Tekrar açmak için bir kez kablo gerekir.
- Ortak Wi-Fi ağında telefonun adresi değişirse yine bir kez kablo gerekir.
- Kablosuz açıkken telefon 5555 numaralı porttan ağdaki bağlantıları dinler. Yalnızca telefonda izin verdiğin bilgisayarlar girebilir, ama dosyalar ayrıca şifrelenmez. Kafe, okul gibi ortak ağlarda işin bitince kapat.
- Kablosuz, kablodan yavaştır.

Windows'ta telefon hiç görünmüyorsa önce başka bir kablo dene. Sonra **Windows Update › Gelişmiş seçenekler › İsteğe bağlı güncellemeler** içinde telefon sürücüsü ara, yoksa telefon markasının USB sürücüsünü kur.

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
│   ├── platform.ts              Linux mu Windows mu
│   └── categories/
│       ├── registry.ts          Ana ekrandaki kategorilerin listesi
│       ├── types.ts             Kategori tanımı
│       ├── devices/             Cihazlarım kategorisi (Linux ve Windows)
│       ├── phone/               Cihazlarım'ın Kabloyla sekmesi
│       │   ├── PhoneTool.tsx    Ekran
│       │   ├── TransferView.tsx İki panelli görünüm (Cihazlarım da kullanır)
│       │   ├── FilePane.tsx     Dosya paneli
│       │   ├── Dialogs.tsx      Silme, adlandırma ve çakışma pencereleri
│       │   └── api.ts           Backend çağrıları
│       └── video/               Video kategorisi
│           ├── VideoTool.tsx    Ekran
│           ├── Trim.tsx         Kırpma çubuğu
│           ├── api.ts           Backend çağrıları
│           └── video.css
├── link/                        Eşleme ve şifreli bağlantı (Rust, bilgisayar ve telefon ortak kullanır)
├── android/                     Android uygulaması (Kotlin) ve Rust köprüsü
├── relay/                       Ara sunucunun kurulum betiği
├── scripts/                     Linux kurulumu, Windows araçlarını indirme, sürüm yayınlama
├── tests/                       Sahte telefon, Windows arayüz ve güncelleme testleri
└── src-tauri/                   Backend (Rust)
    ├── windows/                 Windows kurulum dosyasının ayarları
    └── src/
        ├── lib.rs               Komutların kaydı
        ├── ffmpeg.rs            FFmpeg'i bulma ve çalıştırma
        ├── adb.rs               adb komutları ve dosya aktarım protokolü
        ├── updates.rs           Kendini güncelleme ve eski sürüme dönme
        └── modules/
            ├── devices.rs       Cihazlarım: arka planda çalışma, simge, komutlar
            ├── cable.rs         Eşli telefonun kablo takılınca kabloya geçmesi
            ├── phone/           Kabloyla sekmesi
            │   ├── mod.rs       Komutlar
            │   ├── storage.rs   Telefondaki dosyaları listeleme, adlandırma
            │   ├── plan.rs      Kopyalamadan önce aynı adlı dosyalara karar verme
            │   ├── copy.rs      Kopyalama, yedekli silme
            │   └── wifi.rs      Kablosuz bağlanma ve kapatma
            ├── preview.rs       Linux'ta videoyu önizlemeye verme
            └── video.rs         Video bilgisi okuma ve dışa aktarma
```

### Nasıl çalışıyor?

- **Önizleme** tarayıcının kendi video oynatıcısıyla yapılır. Hız ve ses ayarı oynatıcıya anında uygulanır. Linux'ta video oynatıcıya yalnızca bu bilgisayardan erişilen küçük bir sunucuyla verilir, çünkü Tauri'nin kendi yolu ileri sarınca videoyu yarıda keser.
- **Kaydetme** işini FFmpeg yapar. Görüntü `setpts` filtresiyle, ses `atempo` filtresiyle hızlandırılır. `atempo` en iyi 0.5 ile 2 arasında çalıştığı için yüksek hızlarda filtre zincirlenir (4x için `atempo=2,atempo=2`, 100x için altı tane `atempo=2` ve bir `atempo=1.5625`). Hız sınırı yoktur, sadece 0.01x altına inilemez.
- **Kırpma** kareye kadar kesindir, çünkü video zaten yeniden kodlanır. Ekran kayıtlarında görüntü durağanken dosyada kare bulunmaz; kesim böyle bir ana denk gelirse o anda ekranda olan görüntü kullanılır.
- **Sıkıştırma** sonucu, seçilen parçanın asıl dosyada kapladığı yerin en fazla %70'i (Hafif), %45'i (Dengeli) ya da %25'i (En küçük) olacak şekilde sınırlar (`-maxrate`). Kolay görüntülerde `-crf` sayesinde dosya bundan da küçük olur. Dengeli en fazla 1080p, En küçük en fazla 720p kaydeder. Bit hızı zaten çok düşük videolarda bu sınır tutmayabilir; dosya küçülmediyse uygulama bunu söyler.
- Tarayıcının oynatıcısı en fazla 16x oynatabildiği için daha yüksek hızlarda önizleme 16x'te kalır ve bunu belirten bir not çıkar. Kaydedilen dosya ise seçtiğin hızda olur. Çıktı H.264 + AAC MP4'tür.
- **FFmpeg aranırken** önce uygulamanın yanındaki kopyaya, sonra sistemdeki `PATH`'e bakılır. adb'de sıra terstir, çünkü iki farklı adb sürümü birbirinin sunucusunu kapatır.
- **Kabloyla** sekmesinde listeleme, silme ve adlandırma `adb shell` ile yapılır. Dosyalar adb'nin kendi aktarım protokolüyle kopyalanır, ilerleme yüzdesi buradan gelir.

- **Cihazlarım** açık kaynaklı [iroh](https://github.com/n0-computer/iroh) kütüphanesini kullanır. Cihazlar birbirini genel anahtarlarıyla tanır ve aradaki her şey uçtan uca şifrelidir. Parmak izi denetimi bilgisayarda yapılır: telefonun güvenli donanımındaki anahtar, yalnızca parmak izinden sonra bilgisayarın sorusunu imzalayabilir.

### Testler

```bash
cd src-tauri
cargo test
```

Testler örnek videolar üretir, 2x, 0.25x (sessiz), 4x, 8x ve 100x hızla dışa aktarır, çıkan dosyaların süresini ve sesini kontrol eder. Kırpma testi, çıkan karelerin kaynağın doğru saniyesinden geldiğine de bakar. Sıkıştırma testi, her düzeyin kendi boyut sınırını aşmadığını kontrol eder.

Telefon testi bağlı bir telefon ister ve yalnızca kendi açtığı klasörde çalışır. Seri numarasını `adb devices` gösterir:

```bash
MWT_TEST_PHONE=<seri-no> cargo test real_phone -- --ignored
MWT_TEST_PHONE=<seri-no> cargo test real_wifi -- --ignored   # kablosuzu açar, dener ve kapatır
```

Eşleme ve aktarım testleri iki cihazı aynı bilgisayarda çalıştırır:

```bash
cd link && cargo test
```

Her gönderimde GitHub Actions bir Windows makinesinde kurulum dosyasını derler, kurar ve uygulamayı açıp dener. Orada gerçek telefon olmadığı için `tests/fake_phone.py` adb'ye telefon gibi davranır.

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
3. Kategori her sistemde çalışmayacaksa nesneye `platforms: ["linux", "windows"]` gibi bir liste ekle.
4. Backend gerekiyorsa `src-tauri/src/modules/<kategori>.rs` dosyasını oluştur, `modules/mod.rs`'e ekle ve komutlarını `lib.rs` içindeki `invoke_handler`'a kaydet.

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

## Windows sürümü

Windows'ta derlemek için [Tauri'nin Windows gereksinimlerini](https://v2.tauri.app/start/prerequisites/#windows) kur, sonra:

```bash
npm install
npm run build:windows
```

Bu komut adb ve FFmpeg'i indirir, sağlama toplamlarını kontrol eder ve kurulum dosyasını `src-tauri/target/release/bundle/nsis/` içine yazar.

- Telefondaki bazı dosya adları Windows'ta geçersizdir (`12:30.jpg` gibi). Bilgisayara kopyalarken bu karakterler `_` olur.
- iPhone biçimindeki (HEIC) fotoğraflar ve bazı video biçimleri uygulama içinde önizlenemeyebilir. Kopyalama ve kaydetme yine çalışır.
- Kurulum dosyasıyla gelen FFmpeg (GPL v3) ve adb (Apache 2.0) ayrı programlardır. Lisansları ve kaynak kod adresleri kurulum klasöründeki `licenses` içinde ve [THIRD-PARTY.txt](src-tauri/windows/THIRD-PARTY.txt) dosyasındadır.

## Android uygulaması

Android 12 ve üstü, 64 bit ARM telefonlarda çalışır. Derlemek için Android SDK (platform 36), NDK 28.2, Java 21 ve Rust gerekir:

```bash
rustup target add aarch64-linux-android
cd android
echo "sdk.dir=$HOME/Android/Sdk" > local.properties
./gradlew :app:assembleRelease
```

APK `android/app/build/outputs/apk/release/` içine yazılır. İmza anahtarı repoda değildir; `~/.config/mwt-tools-android/keystore.properties` dosyasından okunur (`storeFile`, `storePassword`, `keyAlias`). Bu dosya yoksa `assembleDebug` kullan.

## Güncellemeler

Kurulu uygulamalar yeni sürümü ara sunucudan bulur ve kendileri kurar. Bunun için **Cihazlarım**'da ara sunucu ayarlı olmalıdır.

- **Bilgisayar:** Yeni sürüm pencere kapalıyken ve aktarım yokken kurulur. İlk ekranı açılmazsa eski sürüm kendiliğinden geri gelir ve o sürüm bir daha denenmez. Ana ekranın altından elle denetleyebilir, önceki sürüme dönebilir ya da bunu kapatabilirsin.
- **Telefon:** **Ayarlar › Kendiliğinden güncelle**. Android eski sürüme dönmeye izin vermez; sorunlu bir sürüm, numarası daha yüksek bir düzeltmeyle değiştirilir.
- **Mobil veri:** Denetleme birkaç KB harcar. İndirmeden önce sorulur.
- Yalnızca geliştiricinin imzasını taşıyan sürümler kurulur. Sunucuyu ele geçiren biri sahte sürüm dağıtamaz.
- Windows'ta yalnızca uygulamanın kendisi güncellenir. Birlikte gelen FFmpeg ve adb'yi yenilemek için kurulum dosyasını yeniden çalıştır.

### Yeni sürüm yayınlamak

```bash
npm version minor --no-git-tag-version   # küçük düzeltmede: patch
```

Bu değişiklik `main`'e girince gerisi kendiliğinden olur:

1. GitHub Actions üç uygulamayı derler ve dener: Windows ve Linux'ta güncelleme ve bozuk sürümden dönüş, Android'de sanal telefonda açılış.
2. Testler geçtiyse geliştiricinin bilgisayarındaki `scripts/publish.py` sürümü imzalar ve sunucuya koyar. Büyük dosyalar GitHub'dan doğrudan sunucuya gider.
3. Cihazlar birkaç saat içinde yeni sürümü bulur.

Bir kez yapılacak kurulum:

```bash
openssl genpkey -algorithm ed25519 -out ~/.config/mwt-tools-android/update-key.pem   # genel yarısı link/src/update.rs içindedir
./scripts/publish.py install    # her saat denetler; kaldırmak için: uninstall
```

Sunucu bilgisi `~/.config/mwt-tools/publish.json` dosyasında durur, repoya girmez. Hatalı bir sürümü dağıtmayı durdurmak için `./scripts/publish.py withdraw` çalıştır. `~/.config/mwt-tools-android` klasörünü yedekle: içindeki anahtarlar kaybolursa kurulu uygulamalar artık güncellenemez.

## Yol haritası

- [x] Video: sınırsız hız değiştirme ve ses kapatma
- [x] Telefon: USB ile dosya aktarımı (Linux ve Windows)
- [x] Telefon: Wi-Fi ya da hotspot ile kablosuz bağlantı
- [x] Android uygulaması: bir kez eşle, iki yönde dosya gönder, dosyalara göz at
- [x] Kendini güncelleyen uygulamalar
- [ ] Cihazlarım: pano ve bildirim paylaşımı
- [x] Video: kırpma
- [x] Video: sıkıştırma
- [ ] Video: format dönüştürme
- [ ] Yeni kategoriler (görsel, PDF, ses, not)
- [ ] Yerel yapay zekâ desteği (Ollama / llama.cpp ile, yine internetsiz)
- [x] Windows kurulum paketi

## Lisans

Henüz bir lisans seçilmedi.
