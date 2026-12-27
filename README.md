<div dir="rtl">

# ⌨️ moob

[![CI](https://github.com/mohammadrezaamani/moob/actions/workflows/ci.yml/badge.svg)](https://github.com/mohammadrezaamani/moob/actions/workflows/ci.yml)
[![Release](https://github.com/mohammadrezaamani/moob/actions/workflows/release.yml/badge.svg)](https://github.com/mohammadrezaamani/moob/actions/workflows/release.yml)
[![PyPI](https://img.shields.io/pypi/v/moob.svg)](https://pypi.org/project/moob/)
[![Python](https://img.shields.io/pypi/pyversions/moob.svg)](https://pypi.org/project/moob/)

گوشی خود را به کیبورد، تاچ‌پد، ریموت رسانه و میکروفونِ بی‌سیم برای کامپیوتر تبدیل کنید — روی **Fedora، Debian/Ubuntu، Arch، macOS و Windows**.

گیرنده یک پکیج پایتونی است که روی کامپیوتر اجرا می‌شود؛ رابط کاربری فارسی (همان صفحهٔ Peripheral) **داخل خود پکیج** تعبیه شده و از همان پورت سرو می‌شود. کافی است QR نمایش‌داده‌شده در ترمینال را با گوشی اسکن کنید.

| قابلیت | توضیح |
| --- | --- |
| ⌨️ کیبورد | کلیدهای فیزیکی (چیدمان‌مستقل)، ۳۰ چیدمان/IME، F1–F24، Numpad، کلیدهای رسانه |
| 🖱️ موس/تاچ‌پد | حرکت نسبی، اسکرول، درگ، معکوس‌سازی محورها، حساسیت |
| 🔤 متن یونیکد | فارسی/عربی/چینی/ایموجی از طریق کلیپ‌بورد (wl-clipboard / xclip / pbcopy / PowerShell) |
| 🎙️ میکروفون | میکروفون مجازی PipeWire/PulseAudio روی لینوکس، مسیر صریح روی macOS/Windows |
| 🔊 صدای سیستم | استریم مانیتورِ خروجی پیش‌فرض (برای شنیدن صدای کامپیوتر از گوشی) |
| 🖥️ Wayland + X11 | uinput برای Wayland (و X11)، XTest/pynput برای X11، pynput در macOS/Windows |
| 🩺 دکتر | `moob doctor` سیستم را بررسی می‌کند و **دستور نصب دقیق** (dnf/apt/pacman/…) را چاپ می‌کند |

---

## 🚀 نصب (فدورا و توزیع‌های مشابه)

روی فدورا (و اکثر توزیع‌های مدرن) `pip install` سیستمی به‌خاطر PEP 668 مجاز نیست؛ سه راه تمیز دارید:

```bash
# ۱) اجرای فوری بدون نصب دائمی (پیشنهادی برای امتحان)
uvx moob serve --host 0.0.0.0

# ۲) نصب دائمی به‌صورت ابزار مجزا (به‌روزرسانی: uv tool upgrade moob)
uv tool install moob
moob serve --host 0.0.0.0

# ۳) با pipx
sudo dnf install pipx
pipx install moob
```

اگر `uv` ندارید: `curl -LsSf https://astral.sh/uv/install.sh | sh` یا `sudo dnf install uv`.
داخل **venv** هم می‌توانید `pip install moob` بزنید.

وابستگی‌های سیستمی که ممکن است لازم شوند (فدورا):

```bash
sudo dnf install pulseaudio-utils wl-clipboard xclip acl
```

> 💡 لازم نیست حفظ کنید — خود برنامه در اولین اجرا و با فرمان `moob doctor` می‌گوید **دقیقاً چه چیزی** کم دارد و **دستور نصبش را** بر اساس سیستم‌عامل شما چاپ می‌کند.

## ▶️ اجرا و اتصال

```bash
moob serve --host 0.0.0.0 --virtual-mic --system-audio
```

1. در ترمینال **QR Code** نمایش داده می‌شود؛ با دوربین گوشی اسکن کنید — آدرس و کد اتصال خودکار وارد می‌شوند.
2. یا در مرورگر گوشی (در همان شبکهٔ WiFi) آدرس چاپ‌شده مثل `http://192.168.1.10:8765/` را باز کنید.
3. اگر گوشی وصل نشد، پورت فایروال را باز کنید:

```bash
sudo firewall-cmd --add-port=8765/tcp            # موقت
sudo firewall-cmd --permanent --add-port=8765/tcp # دائمی
```

## 🩺 دکتر

```bash
moob doctor          # گزارش کامل + دستورات نصب دقیق
moob doctor --json   # خروجی ماشین‌خوان برای اسکریپت‌ها
```

نمونهٔ خروجی روی فدورا:

```
[ OK ] Input backend — uinput (153 keys ready)
[FAIL] Unicode text tool — wl-copy/xclip/xsel not found
       → sudo dnf install wl-clipboard xclip
[FAIL] PipeWire/PulseAudio tools — missing: pactl, paplay, parec
       → sudo dnf install pulseaudio-utils
...
One command to install everything missing (most systems):
  sudo dnf install wl-clipboard xclip pulseaudio-utils
```

## 🖥️ Wayland (فدورا به‌صورت پیش‌فرض)

روی جلسهٔ Wayland برنامه **خودکار** از uinput استفاده می‌کند؛ فقط یک‌بار دسترسی را بدهید:

```bash
sudo modprobe uinput
sudo setfacl -m u:$USER:rw /dev/uinput        # سریع (بعد از ری‌بوت از بین می‌رود)
```

راه دائمی (نیاز به خروج/ورود مجدد):

```bash
sudo sh -c 'echo "KERNEL==\"uinput\", MODE=\"0660\", GROUP=\"input\"" > /etc/udev/rules.d/99-moob-uinput.rules'
sudo usermod -aG input $USER
```

برای بارگذاری خودکار ماژول هنگام بوت:

```bash
sudo sh -c 'echo uinput > /etc/modules-load.d/uinput.conf'
```

روی X11 هیچ کار خاصی لازم نیست (XTest استفاده می‌شود).

## 🎙️ صدا

```bash
# میکروفون گوشی → کامپیوتر: یک «Peripheral_Remote_Microphone» واقعی ساخته می‌شود؛
# در تنظیمات برنامهٔ مقصد (مرورگر، OBS، Discord، …) همین را به‌عنوان میکروفون انتخاب کنید.
moob serve --host 0.0.0.0 --virtual-mic

# صدای کامپیوتر → گوشی: مانیتورِ خروجی پیش‌فرض استریم می‌شود
moob serve --host 0.0.0.0 --system-audio

# هر دو + مشاهدهٔ دستگاه‌ها
moob serve --host 0.0.0.0 --virtual-mic --system-audio
moob list-audio
```

روی macOS/Windows به‌جای مسیر خودکار، مسیر صریح با `--mic-out` / `--speaker-in` (و نصب `[audio]`) کار می‌کند:

```bash
pip install "moob[audio]"
```

## 📋 مرجع کامل فرمان‌ها

```
moob serve [گزینه‌ها]   اجرای گیرنده (پیش‌فرض؛ بدون ذکر serve هم کار می‌کند)
moob doctor [--json]    بررسی سیستم + دستورات نصب دقیق
moob list-audio         فهرست دستگاه‌های صوتی (pactl یا PortAudio)
moob version            نسخه
```

| گزینه | پیش‌فرض | توضیح |
| --- | --- | --- |
| `--host` | `127.0.0.1` | آدرس اتصال؛ برای دسترسی گوشی `0.0.0.0` |
| `--port` | `8765` | پورت WebSocket و HTTP (هم‌زمان) |
| `--token` | تصادفی | کد جفت‌سازی؛ با `--token X` ثابت کنید |
| `--advertise-host` | خودکار | IP/نامی که در QR تبلیغ می‌شود |
| `--qr-file FILE` | — | ذخیرهٔ PNG خصوصی QR (نیاز به `[png]`) |
| `--no-qr` | — | چاپ نکردن QR در ترمینال |
| `--cert` `--key` | — | فعال‌سازی TLS (wss/https) برای iOS/میکروفون |
| `--uinput` / `--x11` | خودکار | اجبار بک‌اند ورودی (Wayland خودکار uinput) |
| `--virtual-mic` | خاموش | میکروفون مجازی PipeWire/Pulse (فقط لینوکس) |
| `--system-audio` | خاموش | استریم صدای سیستم (فقط لینوکس) |
| `--mic-out DEV` | — | مسیر صریح خروجی صوت گوشی (PortAudio) |
| `--speaker-in DEV` | — | مسیر صریح ورودی/مانیتور برای صدای سیستم |
| `--speaker-rate` | `48000` | نرخ نمونهٔ صدای ارسالی |
| `--speaker-channels` | `2` | ۱ (مونو) یا ۲ (استریو) |
| `--html FILE` | تعبیه‌شده | سرو نسخهٔ سفارشی UI |
| `--list-audio` | — | فهرست دستگاه‌ها و خروج |

## 🔒 HTTPS / WSS (برای میکروفون iOS)

مرورگرها فقط در `localhost` یا `HTTPS` اجازهٔ میکروفون می‌دهند:

```bash
# گواهی خودامضا (در گوشی باید trust شود)
openssl req -x509 -newkey rsa:2048 -keyout key.pem -out cert.pem -days 365 -nodes \
  -subj "/CN=$(hostname -I | awk '{print $1}')"

moob serve --host 0.0.0.0 --cert cert.pem --key key.pem --virtual-mic
```

نکتهٔ امنیتی: توکن جفت‌سازی تصادفی در هر اجرا تولید می‌شود و همهٔ پیام‌ها با آن احراز می‌شوند؛ اتصال رمزنگاری‌نشده فقط برای شبکهٔ محلیِ مطمئن است. هیچ ضبط صوتی‌ای ذخیره نمی‌شود و در پس‌زمینه‌شدن صفحه، ضبط متوقف می‌شود.

## 🛠️ برای توسعه‌دهنده‌ها

```bash
git clone https://github.com/mohammadrezaamani/moob
cd moob
uv venv && source .venv/bin/activate
uv pip install -e '.[dev]'
pytest            # ۵۵+ تست (پروتکل، doctor، keymap، سرور واقعی)
ruff check .      # لینت
python -m build   # بیلد wheel + sdist
```

ساختار پکیج:

```
src/moob/
├── cli.py        ← سرویس CLI، زیرفرمان‌ها، اعتبارسنجی فلگ‌ها
├── server.py     ← سرور WebSocket + auth + سرو HTTP (UI تعبیه‌شده)
├── inputs.py     ← بک‌اند‌ها: uinput / XTest(python-xlib) / pynput
├── keymap.py     ← جدول کدهای کلید (evdev / X11 / Win / Mac)
├── clipboard.py  ← ارسال متن یونیکد (wl-copy / xclip / pbcopy / PowerShell)
├── audio.py      ← PipeWire/Pulse (میکروفون مجازی، مانیتور سیستم) + sounddevice
├── doctor.py     ← بررسی سیستم + دستورات dnf/apt/pacman/zypper/apk/brew
├── pairing.py    ← کشف IP محلی، لینک جفت‌سازی، QR ترمینال
└── data/moob.html  ← رابط کاربری (همان Peripheral v3 به‌روزرسانی‌شده)
```

## 📦 انتشار (CI/CD از قبل تنظیم است)

هر push روی `main` → CI تست‌ها را روی پایتون 3.10–3.13 + کانتینر Fedora اجرا می‌کند.

انتشار نسخهٔ جدید فقط با ساخت Release (بدون توکن PyPI — OIDC Trusted Publishing):

1. **یک‌بار**: در [PyPI](https://pypi.org) حساب بسازید → Settings → *Publishing* → *Add Publisher* (بخش *Pending publishers*):
   - PyPI project name: `moob`
   - Owner: نام کاربری گیت‌هاب شما · Repository: نام دقیق ریپو — **باید دقیقاً با ریپویی که ورک‌فلو در آن اجرا می‌شود یکی باشد**
   - Workflow: `release.yml` · Environment: `pypi`
2. **یک‌بار** (اختیاری): در تنظیمات گیت‌هاب ریپو → *Environments* محیط `pypi` بسازید (می‌توانید protection بگذارید؛ در غیر این صورت در اولین اجرا خودش ساخته می‌شود).
3. انتشار: `git tag v1.0.1 && git push --tags` سپس در GitHub از آن tag یک **Release** بسازید (یا `gh release create v1.0.1`) — ورک‌فلو wheel/sdist را می‌سازد، به PyPI منتشر می‌کند و فایل‌ها را به همان Release ضمیمه می‌کند.
4. بلافاصله بعد از آن، `uvx moob` و `pip install moob` نسخهٔ جدید را می‌گیرند.

## 📄 مجوز

[MIT](LICENSE)

</div>

---

## English quick start

`moob` turns your phone into a wireless keyboard, touchpad, media remote and microphone for your computer. The Persian RTL web UI is embedded in the package and served on the same port as the WebSocket.

```bash
uvx moob serve --host 0.0.0.0 --virtual-mic --system-audio
# or: uv tool install moob && moob serve --host 0.0.0.0
# or: pipx install moob
```

Scan the QR code shown in the terminal with your phone (same Wi-Fi), or open the printed `http://<lan-ip>:8765/` URL. Wayland sessions automatically use the kernel `uinput` backend (one-time: `sudo modprobe uinput && sudo setfacl -m u:$USER:rw /dev/uinput`); X11 uses XTEST. `moob doctor` detects your distribution and prints the exact missing package install command (dnf/apt/pacman/zypper/apk/brew). Publish releases by creating a GitHub Release with a `vX.Y.Z` tag — the bundled workflow builds, tests, and publishes to PyPI via Trusted Publishing. MIT licensed.
