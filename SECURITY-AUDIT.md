# Audyt bezpieczeństwa – Larp Browser 0.2.0

Data: 2026-12-02 · Zakres: kod źródłowy (`src/`, `installer/`, ~10 tys. linii) + kontrolowane testy na żywo
na lokalnych stronach testowych (`http://127.0.0.1:8765`, wersja testowa `target\debug`).
Silnik: Microsoft Edge WebView2 Runtime **158.0.4370.45** (Chromium 158).

Zasady testów: tylko lokalne strony, żadnych ataków na zewnętrzne serwery, żadne dane nie wyszły z komputera,
nie zmieniono ustawień, nie usunięto danych użytkownika (usunięto wyłącznie jeden plik zrzutu utworzony przez test).
Wyjątek: test „.crx” spowodował jedno zapytanie do serwera aktualizacji Chrome Web Store o **nieistniejące** ID
rozszerzenia (nic nie zostało zainstalowane).

---

## Status napraw (2026-12-02)

Wszystkie punkty 1–16 zostały naprawione. Testy powtórzono na osobnym profilu testowym (podmieniony
`LOCALAPPDATA` w folderze tymczasowym), więc prawdziwe hasła, ustawienia i ciasteczka nie były dotykane.
`cargo test`: 20 testów OK, plus 1 test sieciowy (prawdziwy podpis CRX z Chrome Web Store) OK.

| # | Naprawa | Sprawdzone |
|---|---|---|
| 1 | Strona nie dostaje już listy kont ani hasła. Lista kont pokazuje się w oknie Larp (poza stroną), a hasło jest wpisywane dopiero po kliknięciu konta; sprawdzany jest aktualny adres karty. Polecenie `pw-fill` usunięte. | Test `/harvest2`: bez kliknięcia „no-fill”; po wyborze konta wypełnia |
| 2 | Pobranie `.crx` przechwytywane tylko na stronach Chrome Web Store. Przed każdą instalacją okno Larp z nazwą i uprawnieniami (z manifestu); zamknięcie okna = anulowanie, paczka jest usuwana. | Test `/crx`: zignorowane; test okna: Anuluj nic nie instaluje |
| 3 | Strony `larp://`: CSP z nonce (tylko skrypty Larp), osobny jednorazowy klucz strony w każdej wiadomości zmieniającej dane, odsłonięcie hasła tylko po potwierdzeniu w oknie Larp. Zostaje ograniczenie: rozszerzenie z uprawnieniem `scripting` nadal może wykonać skrypt w świecie strony (WebView2 nie pozwala wyłączyć rozszerzeń dla jednego adresu), ale nie dostanie hasła bez kliknięcia użytkownika. | Strona ustawień działa z CSP i kluczem |
| 4 | Brak cichego przejścia na HTTP: Larp pokazuje stronę ostrzeżenia z przyciskami „Wróć” i „Kontynuuj przez HTTP”. Naprawiony wyścig dwóch kart (dopasowanie po adresie zamiast klucza 0). | Strona ostrzeżenia renderuje się; sam spadek z HTTPS nie był testowany na żywo (wymagałby zewnętrznego serwera bez HTTPS) |
| 5 | Zrzut fragmentu działa tylko z jednorazowym tokenem, który powstaje po wybraniu opcji w menu Larp. | Test `/shot`: zignorowany |
| 6 | Aktualizacje podpisane Ed25519 (`larp-sign`, klucz publiczny w `update-key.pub`, sekretny w `%USERPROFILE%\.larp-signing`). Larp odrzuca niepodpisany lub zmieniony `latest.json`; instalator jest uruchamiany z losowego podfolderu. | Test jednostkowy podpisu; `build-installer.ps1` podpisał 0.2.0 |
| 7 | Strony z internetu nie mogą otworzyć `larp://` (nawigacja, `window.open`, ramki). Nagłówki `frame-ancestors 'none'`, `X-Frame-Options: DENY`, `nosniff`. | Testy `/nav`, `/popen`, `/frame`: zablokowane |
| 8 | Pytanie „Zapisać hasło?” pojawia się dopiero, gdy strona po wysłaniu formularza faktycznie przejdzie dalej (do 20 s). | Test `/harvest2` |
| 9 | DPAPI z dodatkową entropią (stała + losowa sól `vault.salt`), format `LARPV2`. Stary plik jest czytany i przy następnym zapisie przechodzi na nowy format; plik, którego nie da się odczytać, nigdy nie jest nadpisywany (zostaje też kopia). | Test jednostkowy; profil testowy zapisał `LARPV2` |
| 10 | `resize:` działa tylko przy faktycznie wciśniętym lewym przycisku myszy; PiP tylko z jednorazowym tokenem z menu. | Testy `/resize`, `/pip` |
| 11 | Nowe ustawienie „Ochrona przed fingerprintingiem” (**domyślnie wyłączone**): 4 rdzenie, 8 GB, jeden język, ukryty model GPU, szum canvas inny w każdej sesji. | Test `/fp` (włączone tylko w profilu testowym) |
| 12 | Decyzje o uprawnieniach z kart prywatnych nie są zapisywane (okno nie pokazuje opcji „Zapamiętaj”). | Kod |
| 13 | Sekret z `BCryptGenRandom`, limit 8 KB i 2 s na połączenie, porównanie w stałym czasie. | Kod |
| 14 | Instalator: `SetDefaultDllDirectories(SYSTEM32 \| USER_DIRS)` i `/DEPENDENTLOADFLAG:0x800`; deinstalator kopiowany do losowego podfolderu w `%TEMP%`. | Build |
| 15 | Pełna weryfikacja CRX3: podpis RSA klucza dewelopera i zgodność ID; CRX2 i zwykły zip są odrzucane. | Testy: prawdziwa paczka OK, zmieniony bajt odrzucony |
| 16 | Poprawny indeks aktywnej karty w sesji; pytania o uprawnienia z zamkniętej karty są odrzucane; pasek narzędzi i popup mają listy zakazanych poleceń. Przy okazji: `settings.json` z BOM nie jest już po cichu ignorowany. | Kod / testy |

---

## Podsumowanie (stan przed naprawami)

| # | Problem | Poziom | Status |
|---|---|---|---|
| 1 | Skrypt strony może po cichu odczytać zapisane hasło (bez kliknięcia) | **HIGH** | Potwierdzone (test) |
| 2 | Dowolna strona może zainstalować rozszerzenie bez zgody (pobranie `.crx`) | **HIGH** | Potwierdzone (test, fałszywe ID) |
| 3 | Rozszerzenia z dostępem do wszystkich stron działają też na `larp://` (np. hasła) | **MEDIUM** | Podejrzenie (analiza kodu + manifest) |
| 4 | Ciche przejście z HTTPS na HTTP po błędzie połączenia (możliwy downgrade) | **MEDIUM** | Potwierdzone w kodzie |
| 5 | Strona może sama zrobić zrzut ekranu (plik + nadpisanie schowka) | **MEDIUM** | Potwierdzone (test) |
| 6 | Aktualizacje bez podpisu cyfrowego (tylko SHA-256 z tego samego serwera) | **MEDIUM** | Potwierdzone w kodzie (funkcja nieaktywna) |
| 7 | Strony mogą otwierać `larp://…`; strony `larp://` można osadzić w ramce | **LOW** | Potwierdzone (test) |
| 8 | Strona może wyświetlić fałszywe pytanie „Zapisać hasło?” | **LOW** | Potwierdzone (test) |
| 9 | Hasła chronione tylko DPAPI konta użytkownika | **LOW** | Potwierdzone w kodzie |
| 10 | Strona może uruchomić zmianę rozmiaru okna / okno obrazu w obrazie | **LOW** | Potwierdzone (test / kod) |
| 11 | Brak ochrony przed fingerprintingiem | **LOW** | Potwierdzone (test) |
| 12 | Decyzje o uprawnieniach z kart prywatnych zapisywane na stałe | **LOW** | Potwierdzone w kodzie |
| 13 | Lokalny serwer „jednej instancji”: brak limitów, słaby generator sekretu | **LOW** | Potwierdzone w kodzie |
| 14 | Instalator/aktualizacja uruchamiane z `%TEMP%` (podmiana DLL) | **LOW** | Podejrzenie |
| 15 | Brak weryfikacji podpisu paczek `.crx` | **LOW** | Potwierdzone w kodzie |
| 16 | Drobne błędy logiki i stabilności | **INFO** | Potwierdzone w kodzie |
| 17 | Mocne strony (izolacja, XSS, WebRTC, stabilność) | **INFO** | Potwierdzone |

**Ocena ogólna:** silnik (WebView2/Chromium) zapewnia mocną izolację procesów i sandbox stron, a kod Larp
w Rust jest bezpieczny pamięciowo i poprawnie ucieka dane na stronach wewnętrznych. **Słabym punktem jest most
między stronami a przeglądarką (`window.ipc`)** – kilka poleceń dostępnych dla każdej strony nie wymaga
działania użytkownika. Dwa problemy (hasła, rozszerzenia) należy naprawić przed codziennym używaniem.

---

## Szczegóły

### 1. Ciche odczytanie zapisanego hasła przez skrypt strony — HIGH
- **Opis:** autouzupełnianie haseł działa przez wiadomości `pw-query` / `pw-fill:<id>` z `page.js`. Larp sprawdza
  tylko, czy hasło należy do tej samej domeny – **nie sprawdza, czy użytkownik kliknął**. Każdy skrypt działający
  na stronie (także skrypty reklam/analityki wczytane w głównej ramce tej strony, albo kod wstrzyknięty przez XSS)
  może podmienić `window.__larpPwList` / `window.__larpPwFill`, wysłać `pw-fill` i dostać hasło jawnym tekstem.
- **Wykrycie:** test `/harvest` – strona tworzy ukryty formularz, ustawia fokus programowo, przechwytuje odpowiedź.
- **Dowód:** tytuł okna: `HARVEST GOT user=jan.test pwlen=16 first=T` (konto testowe z wcześniejszych testów).
- **Konsekwencje:** wyciek haseł do dowolnej strony z błędem XSS lub do skryptów firm trzecich na tej stronie.
- **Naprawa:** wybór konta pokazywać w zaufanym oknie Larp (popup), a hasło wstrzykiwać dopiero po kliknięciu
  użytkownika w tym oknie; ignorować `pw-fill` z poziomu strony. Opcjonalnie: wymagać kliknięcia w pole (Chrome
  wypełnia hasło dopiero po interakcji użytkownika).
- **Priorytet:** 1 (natychmiast).

### 2. Instalacja rozszerzenia bez zgody przez pobranie `.crx` — HIGH
- **Opis:** `downloads::is_extension` przechwytuje każde pobranie kończące się na `.crx`, a Larp wyciąga z adresu
  32-literowe ID i **instaluje to rozszerzenie z Chrome Web Store bez pytania** – z dowolnej strony.
- **Wykrycie:** test `/crx` – strona klika ukryty link do `aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.crx`.
- **Dowód:** log `[larp] extension download intercepted: http://127.0.0.1:8765/dl/aaaa…aaa.crx` i rozpoczęte
  pobieranie ze sklepu (nieudane, bo ID nie istnieje).
- **Konsekwencje:** strona może wymusić instalację dowolnego rozszerzenia ze sklepu (np. złośliwego, które przeszło
  weryfikację), a rozszerzenia z dostępem do wszystkich stron widzą hasła, ciasteczka i treść stron.
- **Naprawa:** przechwytywać `.crx` tylko na stronach `chromewebstore.google.com`, zawsze pokazywać okno
  potwierdzenia Larp z nazwą i uprawnieniami rozszerzenia.
- **Priorytet:** 1.

### 3. Rozszerzenia działają na stronach `larp://` — MEDIUM (podejrzenie)
- **Opis:** strony wewnętrzne mają adres `http://larp.localhost/…`, który pasuje do wzorca `*://*/*`.
  Zainstalowane **Dark Reader 4.9.135** ma uprawnienia `scripting` + `*://*/*`. Rozszerzenie z takimi uprawnieniami
  może wstrzyknąć skrypt w świat strony `larp://passwords` i wysłać `pw-reveal:<id>`, czyli odczytać wszystkie
  hasła. Chrome blokuje rozszerzenia na `chrome://`.
- **Wykrycie:** analiza kodu (`from_larp_page` ufa każdemu skryptowi strony wewnętrznej) + manifest Dark Reader.
  **Nie testowano na żywo** (nie wstrzykiwano kodu do zainstalowanego rozszerzenia).
- **Naprawa:** strony wewnętrzne pod adresem, którego rozszerzenia nie obejmą (np. blokada w `WebResourceRequested`
  dla żądań z kontekstu rozszerzeń), ścisły nagłówek CSP z nonce (blokuje wstrzyknięte `<script>`), odsłanianie hasła
  dopiero po potwierdzeniu w oknie Larp / Windows Hello.
- **Priorytet:** 2.

### 4. Ciche obniżenie HTTPS → HTTP — MEDIUM
- **Opis:** „Zawsze HTTPS” przy nieudanym połączeniu https automatycznie wraca do http i zapamiętuje domenę jako
  „tylko http” na całą sesję – **bez ostrzeżenia**. Atakujący w tej samej sieci (np. publiczne Wi-Fi) może blokować
  port 443 i wymusić niezaszyfrowane połączenie.
- **Wykrycie:** analiza `security.rs` (`NavigationCompleted` → `remember_http_only` → `Navigate(http)`). Nie testowano
  na żywo (wymaga sieci z atakującym).
- **Dodatkowo:** zgubienie powiązania próby upgrade’u (klucz `0` w `UPGRADED`) przy równoległych nawigacjach.
- **Naprawa:** zamiast cichego powrotu – strona ostrzegawcza Larp („Ta strona nie obsługuje bezpiecznego połączenia.
  Kontynuować?”), jak HTTPS-First w Chrome.
- **Priorytet:** 2.

### 5. Strona może wywołać zrzut ekranu — MEDIUM
- **Opis:** wiadomość `shot-area:x,y,w,h` jest przyjmowana od każdej strony, bez sprawdzenia, czy użytkownik wybrał
  „Zrzut ekranu”. Skutek: plik w `Obrazy\Larp` i **nadpisanie schowka** (utrata skopiowanych danych), spam plikami.
- **Dowód:** test `/shot` → powstał plik `Larp 2026-12-02 03-43-55.png` bez żadnego kliknięcia (usunięty po teście).
- **Naprawa:** jednorazowy token wydawany przy rozpoczęciu zaznaczania; bez tokenu wiadomość ignorowana.
- **Priorytet:** 2.

### 6. Aktualizacje bez podpisu — MEDIUM
- **Opis:** `latest.json` podaje adres instalatora i SHA-256 – oba z tego samego serwera. Przejęcie serwera
  (lub konta GitHub) = złośliwy instalator, który Larp uruchomi po cichu.
- **Status:** funkcja jest nieaktywna, dopóki nie ustawisz adresu aktualizacji.
- **Naprawa:** podpis `latest.json` kluczem prywatnym (np. ed25519/minisign) z kluczem publicznym wbudowanym w Larp
  i/lub podpis Authenticode instalatora.
- **Priorytet:** 2 (przed włączeniem aktualizacji).

### 7. Nawigacja na `larp://` z internetu, osadzanie w ramkach — LOW
- **Dowód:** test `/nav` → karta zmieniła się na „Hasła - Larp Browser”; test `/frame` → `larp://passwords`
  wczytało się w ramce cudzej strony.
- **Łagodzenie:** ramki **nie mają** dostępu do `window.ipc` (test `/frame` – ramka nie zdołała wysłać polecenia),
  a strony wewnętrzne nic nie robią bez kliknięcia. Ryzyko: socjotechnika (np. podsunięcie strony ustawień).
- **Naprawa:** blokować nawigację stron internetowych na `larp://` (poza linkami wpisanymi przez użytkownika),
  nagłówki `Content-Security-Policy: frame-ancestors 'none'`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`.
- **Priorytet:** 3.

### 8. Fałszywe pytanie „Zapisać hasło?” — LOW
- **Dowód:** test `/savespam` – log `popup-size:390x244` (okno pytania pojawiło się bez formularza).
- **Konsekwencje:** zaśmiecanie zapisanych haseł, socjotechnika. **Naprawa:** przyjmować `pw-save` tylko po rzeczywistym
  wysłaniu formularza / nawigacji; limit częstotliwości.

### 9. Hasła chronione tylko DPAPI — LOW
- **Opis:** `passwords.dat` jest zaszyfrowany (test: brak jawnego tekstu ✓), ale DPAPI konta użytkownika odszyfruje
  **każdy program uruchomiony na tym koncie** (infostealery). Chrome od wersji 127 dodaje „app-bound encryption”.
- **Naprawa:** dodatkowa entropia DPAPI, opcjonalne hasło główne / Windows Hello przed pokazaniem haseł.

### 10. Zmiana rozmiaru okna / PiP z poziomu strony — LOW
- **Dowód:** test `/resize` – log `command: resize:se` (Larp wykonał `drag_resize_window` na żądanie strony).
  `pip-info` (kod) pozwala stronie otwierać okno obrazu w obrazie z filmem YouTube.
- **Naprawa:** przyjmować `resize:` tylko przy wciśniętym przycisku myszy (sprawdzić stan w Rust), `pip-info` tylko
  po wybraniu „Obraz w obrazie” w menu.

### 11. Fingerprinting — LOW
- **Dowód (test `/fp`):** UA `Chrome/158 … Edg/158`, 12 rdzeni, `deviceMemory=32`, `pl,en,en-GB,en-US`,
  `Europe/Warsaw`, GPU `NVIDIA GeForce GTX 1070`. Brak losowania/ograniczania tych wartości.
- **Naprawa (opcjonalnie):** tryb „ochrona przed fingerprintingiem” (ukrycie WEBGL_debug_renderer_info, zaokrąglenie
  `hardwareConcurrency`/`deviceMemory`, szum canvas) w `page.js`.

### 12. Uprawnienia z kart prywatnych zapisywane na stałe — LOW
- `security::remember` nie sprawdza, czy prośba przyszła z karty prywatnej → decyzja trafia do `permissions.json`.
- **Naprawa:** w kartach prywatnych pamiętać tylko do zamknięcia karty.

### 13. Lokalny serwer jednej instancji — LOW
- `system::listen` czyta linię bez limitu długości i bez limitu czasu (lokalny program może zablokować pętlę
  akceptowania lub zużyć pamięć); sekret generowany z czasu/PID (przewidywalny, chroniony głównie uprawnieniami pliku).
- **Naprawa:** limit 8 KB i timeout odczytu; sekret z `BCryptGenRandom`.

### 14. Uruchamianie z `%TEMP%` — LOW (podejrzenie)
- Deinstalator (`LarpBrowserUninstall.exe`) i pobrany instalator aktualizacji startują z `%TEMP%`; podrzucona tam
  biblioteka DLL mogłaby zostać wczytana. **Naprawa:** `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` na
  starcie instalatora, osobny podfolder o losowej nazwie.

### 15. Brak weryfikacji podpisu `.crx` — LOW
- Nagłówek CRX jest odcinany bez sprawdzenia podpisu (połączenie HTTPS z Google łagodzi ryzyko).

### 16. Drobne błędy (INFO)
- Import z innej przeglądarki trzyma blokadę historii na czas zapisu – w tym czasie otwieranie `larp://` blokuje
  wątek interfejsu (krótkie zawieszenie).
- `session.json`: indeks aktywnej karty liczony z kartami prywatnymi, które nie są zapisywane → po przywróceniu sesji
  może się aktywować zła karta.
- Pytanie o uprawnienie z karty, która zostanie zamknięta, zostaje w kolejce (wyciek odroczenia WebView2).
- Pasek narzędzi i popup przyjmują **każde** polecenie (obrona w głąb: lepiej lista dozwolonych).
- Pobrane pliki zapisują się bez pytania (zgodne z innymi przeglądarkami; SmartScreen nadal blokuje groźne pliki).
- Folder danych `%LOCALAPPDATA%\LarpBrowser` ma w ACL nietypowy SID możliwości AppContainer
  (`S-1-15-3-3557520199-…`) z pełną kontrolą – najpewniej odziedziczony; warto sprawdzić, skąd pochodzi.

### 17. Mocne strony (INFO, potwierdzone)
- **Izolacja procesów:** strony działają w osobnych, piaskownicowanych procesach rendererów WebView2.
- **Ramki bez dostępu do `window.ipc`** (test `/frame`).
- **XSS na stronach wewnętrznych:** dane wstawiane przez `textContent`/funkcję `esc()`, JSON z ucieczką `</`.
- **WebRTC:** brak wycieku lokalnego IP – tylko anonimowe kandydaty mDNS `….local` (test `/webrtc`).
- **Stabilność:** zalew 20 wiadomości po 1,1 MB nie zawiesił ani nie wyłączył przeglądarki (test `/flood`);
  żaden test nie spowodował awarii.
- **Hasła na dysku zaszyfrowane** (brak jawnego tekstu w `passwords.dat`).
- **Kod w Rust:** brak operacji `unsafe` na danych ze stron (poza wywołaniami COM WebView2), brak przepełnień bufora.

---

## Czego NIE sprawdzono (brak dostępu lub poza bezpiecznym zakresem)
- **Lista CVE** dla WebView2 158.0.4370.45 – nie sprawdzano w internecie. WebView2 Evergreen aktualizuje się
  automatycznie z Microsoft Edge; zalecane: nie wyłączać aktualizacji Edge.
- Fuzzing silnika JavaScript / błędów pamięci Chromium – poza zakresem (destrukcyjne, wymaga osobnego środowiska).
- WebRTC z serwerem STUN (publiczny IP) – wymagałby zewnętrznego serwera.
- Test HTTPS-downgrade na żywo – wymaga sieci z atakującym.
- Zachowanie Dark Reader w środku (tylko manifest i uprawnienia).
- Clickjacking z prawdziwymi kliknięciami użytkownika.

## Kolejność napraw (priorytety)
1. #1 hasła (wybór konta w oknie Larp), #2 instalacja rozszerzeń (potwierdzenie + tylko sklep Chrome).
2. #3 ochrona `larp://` przed rozszerzeniami (CSP z nonce), #4 ostrzeżenie zamiast cichego HTTP, #5 token zrzutu,
   #6 podpis aktualizacji.
3. #7–#15, potem #16.
