# Kladd för Android

Hämta APK-filen från [GitHub Releases](https://github.com/felixarvid2/kladd-text-editor/releases/tag/v2.29.0)
och öppna den på en enhet med Android 8 eller senare. Tillåt installation från den källa du använder om Android frågar.

Öppna en UTF-8-fil på högst 2 MiB eller skriv direkt. Markdown och kod redigeras som ren text.
En punkt vid filnamnet betyder att det finns osparade ändringar. Välj **Mer → Spara som…** för en kopia.
Under **Mer → Sök** markerar **Nästa** en träff och **Ersätt** byter ut den markerade träffen.
Sökningen skiljer på stora och små bokstäver. Språk och ljust eller mörkt tema följer systemet.

Appen arbetar med en fil åt gången. När du lämnar appen sparas ändrad text lokalt som ett utkast.
Ett återställt utkast måste sparas med filväljaren. Spara alltid viktiga ändringar i en fil.
Appen begär inga nätverksbehörigheter eller generell åtkomst till lagringen.

## Bygg och testa

Använd Bash, zip, JDK 21, Android SDK Platform 35 och Build Tools 35.0.0.
Sätt ANDROID_HOME till SDK-katalogen. Använd en separat nyckel för lokala tester.

```sh
export KLADD_KEYSTORE="$HOME/kladd-test.p12"
read -rs -p "Testnyckelns lösenord: " KLADD_PASSWORD
export KLADD_PASSWORD
keytool -genkeypair -alias test -keystore "$KLADD_KEYSTORE" -storepass:env KLADD_PASSWORD \
  -keyalg RSA -keysize 3072 -dname CN=Test -validity 3650
android/build.sh
```

Byggskriptet kör texttesterna och verifierar signaturen. Installera med
`adb install -r target/Kladd-<version>.apk`. Testa att öppna, redigera, rotera, söka,
ångra, spara och öppna igen. Kontrollera även att avbruten filväljare bevarar texten.

Vid release används den befintliga privata releasenyckeln i stället för testnyckeln.
Versionsnumret hämtas ur Cargo.toml. Ladda upp APK-filen till motsvarande GitHub-release
med `gh release upload v<version> target/Kladd-<version>.apk` efter skrivbordsbygget.
