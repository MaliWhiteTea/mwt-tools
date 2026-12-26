// Drives the installed Windows app through its real window and the fake phone.
// The app must be running with WebView2 remote debugging on port 9222.
// Usage: node tests/windows_ui.mjs <screenshot folder>
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";

const shots = process.argv[2];
mkdirSync(shots, { recursive: true });
const sdcard = "C:\\Program Files\\Git\\sdcard";
const work = join(homedir(), "mwt deneme");
mkdirSync(join(work, "alt klasör"), { recursive: true });
writeFileSync(join(work, "şöyle böyle.txt"), "merhaba");
mkdirSync(join(sdcard, "Resimler"), { recursive: true });
writeFileSync(join(sdcard, "telefondan.txt"), "selam");

let browser;
for (let i = 0; !browser; i++) {
  try {
    browser = await chromium.connectOverCDP("http://127.0.0.1:9222");
  } catch (e) {
    if (i === 60) throw e;
    await new Promise((r) => setTimeout(r, 1000));
  }
}
// The debugging port opens a moment before the window has a page.
const context = browser.contexts()[0];
const page = context.pages()[0] ?? (await context.waitForEvent("page", { timeout: 60_000 }));
page.setDefaultTimeout(30_000);
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
const shot = (name) => page.screenshot({ path: join(shots, `${name}.png`) });

try {
  // The window starts on an empty page.
  await page.waitForFunction(() => window.__TAURI_INTERNALS__ && document.querySelector(".category-card"), null, { timeout: 60_000 });

  // Bundled programs
  const ffmpeg = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("ffmpeg_status"));
  console.log(ffmpeg);
  assert.ok(ffmpeg.available && ffmpeg.path.toLowerCase().includes("mwt tools"), "bundled FFmpeg is used");
  await shot("1-ana-ekran");

  // Devices category: the connection starts and shows a pairing code
  await page.getByText("Cihazlarım", { exact: true }).click();
  await page.getByRole("button", { name: "Eşleme kodu göster" }).click();
  await page.getByAltText("Eşleme kodu").waitFor();
  // The code itself stays out of the pictures, which are public.
  await page.getByRole("button", { name: "Vazgeç" }).click();
  await shot("1b-cihazlarim");

  // The same screen with a cable
  await page.getByRole("tab", { name: "Kabloyla" }).click();
  const pc = page.getByRole("region", { name: "Bilgisayar" });
  const phone = page.getByRole("region", { name: "Sahte Telefon" });
  await phone.getByText("telefondan.txt").waitFor();
  console.log("places:", await pc.getByLabel("Bilgisayar: konum").locator("option").allTextContents());
  assert.equal(await pc.getByText("AppData").count(), 0, "hidden folders stay hidden");
  await shot("2-telefon");

  // Up to the drive and back down
  const up = pc.getByTitle("Üst klasör");
  await up.click();
  await pc.getByRole("button", { name: "Users" }).waitFor();
  await up.click();
  await pc.locator(".file-row").first().waitFor();
  assert.match(await pc.getByLabel("Bilgisayar: konum").inputValue(), /^[A-Z]:\/$/);
  assert.ok(await up.isDisabled(), "a drive is the top");
  await shot("3-surucu");
  await pc.getByLabel("Bilgisayar: konum").selectOption({ label: "Ev" });
  await pc.getByRole("button", { name: "mwt deneme" }).click();

  // Computer -> phone
  await pc.getByText("şöyle böyle.txt").click();
  await phone.getByRole("button", { name: "Resimler" }).click();
  await phone.getByText("Bu klasör boş.").waitFor();
  await page.getByTitle("Seçilenleri telefona kopyala").click();
  await page.getByText("1 dosya kopyalandı").waitFor();
  assert.equal(readFileSync(join(sdcard, "Resimler", "şöyle böyle.txt"), "utf8"), "merhaba");

  // Phone -> computer
  await phone.getByTitle("Üst klasör").click();
  await phone.getByText("telefondan.txt").click();
  await pc.getByRole("button", { name: "alt klasör" }).click();
  await pc.getByText("Bu klasör boş.").waitFor();
  await page.getByTitle("Seçilenleri bilgisayara kopyala").click();
  await pc.getByText("telefondan.txt").waitFor();
  assert.equal(readFileSync(join(work, "alt klasör", "telefondan.txt"), "utf8"), "selam");
  await shot("4-kopyalandi");

  // Delete with a backup
  await phone.getByRole("button", { name: "Sil", exact: true }).click();
  await page.getByRole("button", { name: "Yedekle ve sil" }).waitFor();
  await shot("5-silme");
  await page.getByRole("button", { name: "Yedekle ve sil" }).click();
  const done = await page.getByText("öğe telefondan silindi").textContent();
  console.log(done);
  assert.ok(!existsSync(join(sdcard, "telefondan.txt")));
  assert.equal(readFileSync(join(done.split("Yedeği: ")[1], "telefondan.txt"), "utf8"), "selam");

  // Video: preview and export. The file picker is a system window, so skip it.
  const input = process.env.TEST_VIDEO;
  const output = join(work, "çıktı 2x.mp4");
  const result = await page.evaluate(
    async ([input, output]) => {
      const { invoke, convertFileSrc } = window.__TAURI_INTERNALS__;
      const video = document.createElement("video");
      const loaded = new Promise((ok, fail) => {
        video.onloadeddata = () => ok(video.duration);
        video.onerror = () => fail(new Error("preview failed: " + video.error?.message));
      });
      video.src = convertFileSrc(input, "asset");
      const preview = await loaded;
      const info = await invoke("probe_video", { path: input });
      const options = { input, output, speed: 2, mute: false, duration: info.duration, hasAudio: info.hasAudio };
      await invoke("export_video", { options });
      const same = await invoke("export_video", { options: { ...options, output: input.toUpperCase() } }).catch(String);
      const exported = await invoke("probe_video", { path: output });
      const cut = output.replace("2x", "kesit");
      await invoke("export_video", { options: { ...options, output: cut, speed: 1, start: 1, end: 2.5 } });
      const small = output.replace("2x", "küçük");
      const saved = await invoke("export_video", { options: { ...options, output: small, speed: 1, compress: "small" } });
      return { preview, info, same, saved, exported, cut: await invoke("probe_video", { path: cut }) };
    },
    [input, output],
  );
  console.log(result);
  assert.ok(Math.abs(result.exported.duration - result.info.duration / 2) < 0.3);
  assert.ok(Math.abs(result.cut.duration - 1.5) < 0.15, "only the chosen part is saved");
  assert.ok(result.saved.size > 0 && result.saved.size < result.info.size, "compressing makes the file smaller");
  assert.match(String(result.same), /aynı olamaz/, "the source file is never overwritten");
  assert.deepEqual(errors, []);
  console.log("UI test passed");
} catch (e) {
  await shot("hata").catch(() => {});
  throw e;
} finally {
  await browser.close().catch(() => {});
}
