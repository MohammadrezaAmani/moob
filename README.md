<div dir="rtl">

# ⌨️ moob

[![CI](https://github.com/mohammadrezaamani/moob/actions/workflows/ci.yml/badge.svg)](https://github.com/mohammadrezaamani/moob/actions/workflows/ci.yml)
[![Release](https://github.com/mohammadrezaamani/moob/actions/workflows/release.yml/badge.svg)](https://github.com/mohammadrezaamani/moob/actions/workflows/release.yml)
[![PyPI](https://img.shields.io/pypi/v/moob.svg)](https://pypi.org/project/moob/)

گوشی خود را به کیبورد، تاچ‌پد، ریموت رسانه، میکروفون و **مدیریت فایل** بی‌سیم برای کامپیوتر تبدیل کنید — روی **Fedora، Debian/Ubuntu، Arch، macOS و Windows** (x64 و ARM64).

**نسخهٔ ۲.۰.۰ بازنویسی کامل با Rust است**: یک باینری کاملاً ایستا، بدون هیچ وابستگی پایتونی یا سیستمی، با همان رابط کاربری فارسی و همان پروتکل — و تا چند ده برابر سریع‌تر (بنچمارک‌ها در [docs/BENCHMARKS.md](docs/BENCHMARKS.md)).

| | v1 (پایتون) | v2 (Rust) |
| --- | --- | --- |
| نصب | پایتون ۳.۱۰+، ۴ پکیج PyPI | **یک باینری ایستا** یا همان `pip install moob` |
| وابستگی سیستمی | pynput/evdev/xlib + wl-clipboard + … | **صفر** (۱) |
| پلتفرم‌ها | Linux x64 (بیشتر) | Linux/macOS/Windows — x64 + ARM64 |
| سرعت رویدادها | حلقهٔ asyncio تکی | چندنخی؛ ping p50 = **۰.۰۳ms**، آپلود **~400MB/s** |
| میکروفون روی ویندوز/مک | نیازمند نصب اضافه | **بدون هیچ تنظیمی کار می‌کند** |
| صدای سیستم روی ویندوز | ندارد | **WASAPI loopback بدون هیچ درایوری** |

(۱) روی لینوکس فقط برای صدای PipeWire (اختیاری) و متنِ یونیکد در حالت Waylandِ بدون درایور مجازی، ابزارهایی مثل wl-clipboard مفیدند — `moob doctor` دستور نصب دقیق را چاپ می‌کند. ALSA در زمان اجرا با `dlopen` بارگذاری می‌شود، پس هیچ وابستگی hard-ای وجود ندارد.

## 🚀 نصب

هر کدام راح‌تر است:

```bash
# ۱) اجرای فوری بدون نصب دائمی (پیشنهادی برای امتحان)
uvx moob serve --host 0.0.0.0 --virtual-mic --system-audio

# ۲) نصب دائمی به‌صورت ابزار مجزا
uv tool install moob        # یا: pipx install moob
moob serve --host 0.0.0.0

# ۳) داخل venv با pip
pip install moob

# ۴) بدون پایتون: دانلود باینری از GitHub Releases
curl -LO https://github.com/mohammadrezaamani/moob/releases/latest/download/moob-$(uname -m)-unknown-linux-musl.tar.gz
tar xzf moob-*-unknown-linux-musl.tar.gz && ./moob serve --host 0.0.0.0
```

باینری‌های استاتیک آماده برای همهٔ پلتفرم‌ها در [Releases](https://github.com/mohammadrezaamani/moob/releases) هستند: لینوکس musl (x64/ARM64 — روی هر توزیعی از Alpine تا Fedora و Raspberry Pi)، ویندوز x64/ARM64، macOS (univeral). بدون نیاز به نصب هیچ‌چیز، حتی پایتون.

## ▶️ اجرا و اتصال

```bash
moob serve --host 0.0.0.0 --virtual-mic --system-audio
```

1. در ترمینال **QR Code** نمایش داده می‌شود؛ با دوربین گوشی اسکن کنید — آدرس و کد اتصال خودکار وارد می‌شوند.
2. یا در مرورگر گوشی (در همان WiFi) آدرس چاپ‌شده مثل `http://192.168.1.10:8765/` را باز کنید.
3. اگر وصل نشد: `sudo firewall-cmd --add-port=8765/tcp` (فدورا) یا `sudo ufw allow 8765/tcp` (اوبونتو).

### گزینه‌های مهم

| گزینه | توضیح |
| --- | --- |
| `--host 0.0.0.0` | گوشی از شبکهٔ محلی وصل شود |
| `--port N` | پورت (پیش‌فرض 8765) |
| `--token ABC` | کد جفت‌سازی ثابت (پیش‌فرض: تصادفی در هر اجرا) |
| `--virtual-mic` | میکروفون گوشی به‌صورت میکروفون مجازی PipeWire/PulseAudio ثبت شود (لینوکس) — در ویندوز/مک بدون هیچ فلگی کار می‌کند |
| `--system-audio` | صدای خروجی کامپیوتر به گوشی استریم شود (لینوکس: مانیتور PulseAudio؛ ویندوز: WASAPI loopback) |
| `--mic-out DEV` / `--speaker-in DEV` | مسیر صوتی صریح (ID/اسم دستگاه) |
| `--files-root DIR` | ریشهٔ اشتراک فایل‌منیجر (پیش‌فرض `$HOME`) |
| `--no-files` | فایل‌منیجر کاملاً خاموش |
| `--cert/--key` | فعال‌سازی HTTPS/WSS |
| `--no-input` | اجرای فقط فایل‌منیجر (سرور headless) |
| `--qr-file qr.png` | ذخیرهٔ QR به‌صورت PNG خصوصی |

## 🩺 دکتر

```bash
moob doctor          # گزارش کامل + دستورات نصب دقیق
moob doctor --json   # خروجی ماشین‌خوان
moob list-audio      # لیست دستگاه‌های صوتی
```

نمونه روی فدورا (Wayland):

```
[FAIL] /dev/uinput device — kernel module not loaded
         → sudo modprobe uinput
[ OK ] Input backend: uinput (169 keys ready)
[ OK ] Unicode text: wl-copy
[ OK ] Audio: PipeWire/PulseAudio tools found
```

## 🖥️ Wayland (فدورا به‌صورت پیش‌فرض)

روی Wayland برنامه خودکار از uinput استفاده می‌کند؛ یک‌بار دسترسی بدهید:

```bash
sudo modprobe uinput
sudo setfacl -m u:$USER:rw /dev/uinput        # موقت (بعد از ری‌بوت از بین می‌رود)
# دائمی:
sudo sh -c 'echo "KERNEL==\"uinput\", MODE=\"0660\", GROUP=\"input\"" > /etc/udev/rules.d/99-moob-uinput.rules'
sudo usermod -aG input $USER                  # سپس خارج/وارد شوید
```

تایپ متن یونیکد (فارسی/اموجی) روی ویندوز و مک **ذاتی** است. روی لینوکس X11 با XTest مستقیماً تایپ می‌شود؛ روی Wayland از کلیپ‌بورد (wl-copy/xclip) با Ctrl+V استفاده می‌شود — `moob doctor` می‌گوید چه چیزی لازم دارد.

## 📂 مدیریت فایل‌ها

از صفحهٔ گوشی روی «مدیریت فایل‌ها» بزنید — همان کد، همان پورت. رابط کاربری در نسخهٔ ۲.۱.۱ از پایه بازطراحی شده: موبایل‌محور، مینیمال و آرام؛ منوی عملیات هر فایل به‌صورت bottom-sheet، نوار انتخاب گروهی در پایین، لمس طولانی = انتخاب، تم روشن/تاریک و آیکون‌های SVG به تفکیک نوع فایل. `files.html` به‌عنوان فایل مستقل هم منتشر می‌شود — دانلودش کنید و مستقیم از دیسک باز کنید؛ سرور حالا CORS همان صفحه را سرو می‌کند پس همهٔ امکانات کار می‌کند:

- **مرورگر**: breadcrumb، سورت سمت سرور (نام/حجم/تاریخ)، پوشه‌ها همیشه اول، جمع‌بندی پوشه/فایل/حجم، منوی عملیات برای هر مورد
- **ادیتور**: فایل‌های متنی تا ۲ مگابایت با تشخیص خودکار انکودینگ (UTF-8 / **Windows-1256** برای فایل‌های فارسی قدیمی) و بازخوانی با انکودینگ دلخواه، شماره سطر، وضعیت ذخیره، Ctrl/Cmd+S، تورفتگی Tab؛ فایل‌های بزرگ فقط‌خواندنی باز می‌شوند تا فایل اصلی خراب نشود
- **پیش‌نمایش**: عکس/ویدیو/صدا/PDF داخل خود صفحه (با پشتیبانی Range — seek ویدیو کار می‌کند)
- **دانلود**: فایل تکی و **ZIP چند مورد یا کل پوشه** استریم زنده با حافظهٔ ثابت و بدون فشرده‌سازی مجدد رسانه‌ها
- **آپلود**: چند فایل و کل پوشه، **کشیدن‌ورهاکردن** فایل/پوشه روی صفحه، تکه‌ای روی WebSocket با احراز هویت و سرعت **~400MB/s**؛ مدیر بارگذاری با پیشرفت و لغو — بدون فایل نیمه‌کاره
- **جستجو**: در **نام** (زیررشته یا glob مثل `*.pdf`) و در **محتوای** فایل‌ها (متن یا **regex**، حساس به بزرگی/کوچکی، فیلتر مثل `*.py`) با شماره سطر و پرش مستقیم به همان سطر — اسکن موازی همهٔ هسته‌ها
- **حجم**: محاسبهٔ موازی حجم همهٔ زیرپوشه‌های پوشهٔ فعلی با یک دکمه
- **عملیات**: ساخت فایل/پوشه، تغییر نام، کپی، انتقال (با انتخابگر مقصد)، حذف تکی/گروهی

همهٔ مسیرها در برابر خروج از ریشهٔ اشتراک (traversal، symlink، مسیر مطلق) بررسی می‌شوند.

## ⚡ چرا Rust؟

- **باینری ایستا**: خروجی `musl`/MSVC یک فایل ~5MB است که روی هر توزیعی بدون نصب هیچ‌چیز اجرا می‌شود
- **صفر وابستگی سیستمی**: ALSA با dlopen (اگر نبود، فقط صدا غیرفعال می‌شود)، WASAPI/CoreAudio/X11/XTest از API خود سیستم
- **سریع**: پینگ 0.03ms، UI در 0.1ms سرو می‌شود، جستجوی موازی، ZIP استریم 90MB/s+
- **همان پروتکل v1**: گوشی‌های با نشانک قبلی بدون تغییر کار می‌کنند

برای مقایسهٔ کامل عددی، [docs/BENCHMARKS.md](docs/BENCHMARKS.md) را ببینید.

## 🧑‍💻 ساخت از سورس

```bash
cargo build --release                     # همان‌جا اجرا می‌شود
# باینری استاتیک لینوکس (هر توزیع):
pip install ziglang && cargo install cargo-zigbuild
cargo zigbuild --release --target x86_64-unknown-linux-musl
cargo zigbuild --release --target aarch64-unknown-linux-musl
```

نیازمندی ساخت: فقط Rust (+ zig برای بیلدهای cross-musl). بدون CMake، بدون system dev package — حتی `ring` از asm از پیش تولیدشده استفاده می‌کند. برای کم‌حجم‌تر: `cargo build --no-default-features` پشتیبانی TLS را حذف می‌کند.

## 🚀 انتشار

ریلیس **مرحلهٔ دستی ندارد**: به‌محض push روی `main`، workflow «Release» اجرا می‌شود، تست‌ها را می‌گیرد، نسخه را از `Cargo.toml` می‌خواند (اگر همان نسخه قبلاً ریلیس شده باشد patch یکی بالا می‌رود و کمیت خودکار push می‌شود)، برای همهٔ پلتفرم‌ها باینری و wheel می‌سازد و GitHub Release + PyPI را منتشر می‌کند. یعنی برای ریلیز بعدی فقط کد را روی `main` بگذارید — نه تگ، نه دکمه.

تنها جای نسخه `Cargo.toml` است: wheelها موقع ساخت همان نسخه را از آن می‌خوانند و `__version__` پکیج پایتون هم همان لحظه تولید می‌شود.

## 🔒 امنیت

- اتصال فقط با کد جفت‌سازی (مقایسهٔ constant-time)؛ بدون کد، هیچ‌کس وصل نمی‌شود
- API فایل‌ها فقط با توکن (کوئری یا هدر) پاسخ می‌دهد
- پیش‌نمایش فایل‌های HTML/SVG به‌صورت text/plain سرو می‌شود (نه اسکریپت در مبدأ گیرنده)
- مسیرها sandbox شده به ریشهٔ اشتراک؛ symlinkهای خروجی رد می‌شوند
- برای شبکهٔ بی‌اعتماد از `--cert/--key` استفاده کنید

## 📄 مجوز

MIT — مثل همیشه.
