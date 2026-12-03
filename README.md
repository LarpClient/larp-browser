<div align="center">

<img src="assets/logo-white.png" alt="Larp Browser logo" width="96" />

# Larp Browser

**Lekka, szybka i bezpieczna przeglądarka na Windowsa napisana w Rust.**  
Natywny interfejs + silnik WebView2 (Chromium) + silnik blokowania reklam Brave + rozszerzenia z Chrome Web Store + menedżer haseł z szyfrowaniem DPAPI.

[![Release](https://img.shields.io/github/v/release/LarpClient/larp-browser?color=ff8700&style=flat-square&label=wersja)](https://github.com/LarpClient/larp-browser/releases/latest)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011-0078d4?style=flat-square)](https://github.com/LarpClient/larp-browser/releases/latest)
[![Rust](https://img.shields.io/badge/napisana%20w-Rust-ff5f00?style=flat-square)](https://www.rust-lang.org/)
[![Rozmiar](https://img.shields.io/badge/binarka-6.84%20MB-2ea44f?style=flat-square)](https://github.com/LarpClient/larp-browser/releases/latest)
[![Audyt](https://img.shields.io/badge/audyt%20bezpiecze%C5%84stwa-16%2F16%20naprawione-16a34a?style=flat-square)](SECURITY-AUDIT.md)

**[⬇️ Pobierz instalator (`LarpBrowserSetup.exe` — 7,9 MB)](https://github.com/LarpClient/larp-browser/releases/latest/download/LarpBrowserSetup.exe)** · **[🔒 Raport z audytu bezpieczeństwa](SECURITY-AUDIT.md)** · **[📦 Wszystkie wydania](https://github.com/LarpClient/larp-browser/releases)**

<br>

![Strona główna Larp Browser](docs/screenshot-home.png)

</div>

---

## Co oferuje Larp Browser

### ⚡ Wydajność i oszczędzanie pamięci
- **3-stopniowe usypianie kart w tle** — ukryta karta najpierw przechodzi w tryb niskiego zużycia pamięci WebView2 (`LOW`), po **30 sekundach** jest zamrażana (`TrySuspend` — zatrzymuje skrypty i timery, budzi się natychmiast), a po czasie z ustawień (domyślnie **10 min**) jest całkowicie zwalniana z RAM-u.
- **Twardy limit RAM** — możesz ustawić maksymalne zużycie pamięci w MB; po jego przekroczeniu Larp automatycznie zamraża i zamyka najstarsze karty w tle.
- **Wbudowany Menedżer zadań (`larp://tasks`)** — podgląd zużycia pamięci na każdą kartę i proces w czasie rzeczywistym, z możliwością zamknięcia pojedynczej karty.
- **Przełącznik akceleracji sprzętowej** — wyłączenie GPU pozwala zaoszczędzić dodatkowe ~300 MB przy wielu kartach.

### 🛡️ Wbudowany Adblock (silnik Brave)
- Natywny silnik **Brave `adblock-rust`** ładujący **143 051 reguł** w tle bez blokowania startu przeglądarki.
- Blokuje reklamy i trackery od razu po instalacji, bez potrzeby doinstalowywania wtyczek.

### 🧩 Rozszerzenia Chrome Web Store
- Bezpośrednia obsługa rozszerzeń `.crx` z **Chrome Web Store**.
- Każda instalacja weryfikuje podpis kryptograficzny **CRX3 (RSA)** i wyświetla okno potwierdzenia z listą uprawnień z manifestu.

### 🔑 Menedżer haseł i codzienne narzędzia
- **Bezpieczny sejf haseł** z wbudowanym sprawdzaniem wycieków (**Have I Been Pwned** przez anonimowe k-anonymity SHA-1).
- **Tryb ciemny stron** — wyłączony, automatyczny lub wymuszony (z listą wyjątków dla wybranych domen).
- **Import z innych przeglądarek** — historia i zakładki z **Firefox / LibreWolf** oraz import haseł z pliku **CSV** (Chrome, Edge, Brave, Firefox).
- **Obraz w obrazie (PiP)**, **zrzuty wybranego fragmentu ekranu do schowka**, zapamiętywanie powiększenia osobno dla każdej domeny oraz 6 wyszukiwarek do wyboru (Google, DuckDuckGo, Brave Search, Startpage, Bing, Ecosia).

---

## 📊 Benchmarki i liczby

Pomiary wykonane na **Windows 11 x64** (`Intel Core i7-8700K`, `Larp Browser v0.2.0`, czysty profil testowy, bez wyłączania akceleracji sprzętowej):

| Metryka | **Larp Browser v0.2.0** | Typowa przeglądarka Chromium (Chrome / Edge / Brave) |
|---|---:|---:|
| **Rozmiar pliku wykonywalnego** | **6,84 MB** (`LarpBrowser.exe`) | ~250 – 450 MB na dysku |
| **Rozmiar instalatora offline** | **7,93 MB** (`LarpBrowserSetup.exe`) | ~110 – 150 MB |
| **Czas otwarcia okna (cold start)** | **~67 ms** | ~400 – 1 200 ms |
| **RAM samego procesu interfejsu** | **12 MB** (Private Working Set) | ~120 – 250 MB |
| **RAM łącznie (1 karta + silnik WebView2)** | **~100 MB** (Private Working Set) | ~250 – 500 MB |
| **Wczytanie 143 051 reguł adblocka** | **~0,60 s** (w tle, nie blokuje UI) | wymaga zewnętrznej wtyczki / osobnego silnika |
| **Testy jednostkowe bezpieczeństwa** | **20 / 20 OK** (`0,06 s`) | — |

> [!NOTE]
> Larp Browser korzysta z systemowego **Microsoft Edge WebView2 Runtime** (już obecnego w Windows 10/11), dzięki czemu nie duplikuje setek megabajtów silnika Chromium na dysku, zachowując pełną kompatybilność z nowoczesnymi stronami i sandbox procesów Chromium.

![Menedżer zadań Larp Browser — 100 MB RAM łącznie, 12 MB interfejs Rust](docs/screenshot-tasks.png)

---

## 🔒 Bezpieczeństwo

Larp Browser przeszedł pełny audyt kodu źródłowego (~10 tys. linii Rust/JS) oraz testy na żywo. **Wszystkie 16 zidentyfikowanych problemów zostało naprawionych** i pokrytych testami automatycznymi — pełny raport znajdziesz w pliku **[SECURITY-AUDIT.md](SECURITY-AUDIT.md)**.

| Obszar | Jak chroni Cię Larp Browser |
|---|---|
| **Izolacja i pamięć** | Interfejs i logika napisane w **Rust** (bezpieczeństwo pamięciowe), strony renderowane w wieloprocesowym **sandboxie Chromium/WebView2**. |
| **Ochrona haseł** | Skrypty stron **nigdy nie otrzymują** listy kont ani haseł — autouzupełnianie działa wyłącznie po kliknięciu w zaufanym oknie Larp. Sejf szyfrowany przez **Windows DPAPI + losową sól (`LARPV2`)**; odsłonięcie hasła w ustawieniach wymaga osobnego potwierdzenia. |
| **HTTPS-First** | Brak cichego obniżania połączenia do HTTP — jeśli strona nie obsługuje HTTPS, Larp wyświetla ekran ostrzegawczy (ochrona przed atakami downgrade w publicznym Wi-Fi). |
| **Rozszerzenia CRX3** | Przechwytywanie `.crx` wyłącznie na `chromewebstore.google.com`, pełna kryptograficzna weryfikacja podpisu **RSA** klucza dewelopera i zgodności ID (CRX2 i zwykłe archiwa ZIP są odrzucane), zawsze okno zgody z listą uprawnień. |
| **Podpisane aktualizacje** | Manifest `latest.json` jest podpisywany kluczem **Ed25519** (`update-key.pub` wbudowany w binarkę). Niepodpisana lub zmodyfikowana aktualizacja jest odrzucana nawet w razie przejęcia serwera. |
| **Izolacja stron `larp://`** | Ścisłe nagłówki **CSP z jednorazowym nonce**, `frame-ancestors 'none'`, `X-Frame-Options: DENY` i `nosniff`. Zewnętrzne strony nie mogą otwierać ani osadzać `larp://` w ramkach. |
| **Ochrona przed fingerprintingiem** | Opcjonalny tryb w ustawieniach: ujednolicenie liczby rdzeni (4), pamięci (8 GB) i języka, ukrycie modelu GPU oraz losowy szum canvas dla każdej sesji. |
| **Karty prywatne** | Decyzje o uprawnieniach (kamera, mikrofon, lokalizacja) z kart prywatnych nigdy nie są zapisywane na dysku. |
| **Utwardzony instalator** | Ochrona przed podmienianiem bibliotek DLL (`SetDefaultDllDirectories(SYSTEM32 \| USER_DIRS)`, `/DEPENDENTLOADFLAG:0x800`) i uruchamianie z losowego podfolderu. |

---

## 🖼️ Zrzuty ekranu

<details open>
<summary><strong>Ustawienia i import danych (<code>larp://settings</code>)</strong></summary>
<br>

![Ustawienia Larp Browser](docs/screenshot-settings.png)

</details>

---

## 📦 Instalacja i aktualizacje

### Szybka instalacja (zalecana)
1. Pobierz **[`LarpBrowserSetup.exe`](https://github.com/LarpClient/larp-browser/releases/latest/download/LarpBrowserSetup.exe)** ze strony [Releases](https://github.com/LarpClient/larp-browser/releases/latest).
2. Uruchom instalator — uprawnienia administratora nie są potrzebne (instaluje się w `%LOCALAPPDATA%\Programs\Larp Browser`).
3. Jeśli Windows SmartScreen wyświetli ostrzeżenie (binarka bez płatnego certyfikatu EV), kliknij **Więcej informacji** → **Uruchom mimo to**. Cały kod źródłowy jest jawny w tym repozytorium.

### Automatyczne aktualizacje
W przeglądarce przejdź do **Ustawienia → Aktualizacje** i wklej adres podpisanego manifestu:

```text
https://github.com/LarpClient/larp-browser/releases/latest/download/latest.json
```

### Kompilacja ze źródeł (Rust)
Wymaga zainstalowanego [Rust / Cargo](https://rustup.rs/) na Windows:

```powershell
git clone https://github.com/LarpClient/larp-browser.git
cd larp-browser

# Uruchomienie testów (20 testów jednostkowych)
cargo test

# Zbudowanie przeglądarki i instalatora (dist\LarpBrowserSetup.exe)
powershell -ExecutionPolicy Bypass -File .\build-installer.ps1
```
