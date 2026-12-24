# AI-assistenten

Kladd innehåller ingen språkmodell och ingen nyckel till någon. Assistenten är systemagenten i Linuxbygget
[LFS](https://github.com/felixarvid2/LFS): `goose serve` på `127.0.0.1:3284`. Kladd är klient till den över ACP
(JSON-RPC på WebSocket) och erbjuder den sina egna verktyg över en MCP-server (HTTP på en ledig port på 127.0.0.1, med
en slumpad nyckel per samtal).

Så länge `Settings.ai` är av (standard) finns varken panel, anslutning, port eller verktyg, och `/etc/ai` läses inte.
Anslutningen öppnas först när användaren skickar något.

| Fil | Innehåll |
|---|---|
| `src/assistant/mod.rs` | samtalet (`Conversation`), motorns tråd (`Engine`) och händelserna mellan dem |
| `src/assistant/acp.rs` | ACP-klienten: ansluta, fråga, avbryta, ansluta igen |
| `src/assistant/mcp_http.rs`, `mcp.rs` | verktygsservern |
| `src/assistant/endpoint.rs` | `/etc/ai/agent.toml`: adress, nyckel och `[privacy]` |
| `src/assistant/redact.rs` | stryker hemligheter |
| `src/assistant/tools.rs` | verktygens namn, beskrivningar och argument, och instruktionen till agenten |
| `src/assistant/ui/mod.rs` | appens sida: ta emot anrop, fråga, svara, ångra |
| `src/assistant/ui/gate.rs` | vad som får göras utan att fråga |
| `src/assistant/ui/run.rs`, `media.rs` | det verktygen gör |
| `src/assistant/ui/panel.rs` | panelen |

`src/assistant/*.rs` kommer från Nätlabb och känner inte till appen. `ui/` är en undermodul till `app`, som
`commands.rs`.

## Ett anrop

1. Agenten anropar ett verktyg. `Tools::call` (på MCP-serverns tråd) kontrollerar argumentens typer och skickar anropet
   till gränssnittet. Tråden väntar på svaret.
2. `ai_tick` tar högst ett anrop per bild. `ai_plan` bestämmer fliken, gör sökvägen hel och verklig (länkar följda),
   nekar undantagna filer och det som ändå inte skulle gå, och beskriver åtgärden med en `Class`.
3. `verdict(läge, klass, ask)` säger kör, fråga eller neka. Frågan visas i panelen med det som ska hända. När
   användaren har sagt ja prövas anropet en gång till: har något ändrats sedan frågan görs ingenting.
4. `ai_do` utför det. Det som tar tid (läsa PDF:er, söka i mappen, git) körs på en egen tråd (`Done::Later`).
5. Svaret rensas från hemligheter i `Tools::call` och går tillbaka.

Släpps ett anrop utan svar (Stopp, tappad kontakt, assistenten slås av) får agenten veta att användaren avbröt.

## Säkerhet

Verktygen körs som användaren, utanför goose:s sandlåda, och agenten läser text som någon annan kan ha skrivit. Utgå
från att den kan luras. Därför:

* **Allt som skriver till disk, använder nätet eller inte går att ångra är `Class::Outside`** och frågar i alla lägen.
  Det finns inget "tillåt alltid".
* **Läsning utanför arbetsmappen och anteckningarna frågar.** Sökvägen jämförs efter `canonicalize`.
* **`never_read` och nyckelfiler läses aldrig**, inte heller i en flik som användaren själv har öppnat.
* **Går sekretessreglerna inte att läsa görs ingenting.**
* Agentens egna verktyg (skal, filer) godkänns var för sig i panelen. Bara verktyg som finns i `TOOLS`, från vår
  egen server, går förbi den frågan, eftersom Kladd ställer sin egen.
* Text rensas hel innan den delas i bitar, så att en nyckel över flera rader inte slinker igenom i två delar.

## Lägg till ett verktyg

Lägg en rad i `TOOLS`, en text i `label`, en plan i `ai_plan` och utförandet i `ai_do` (eller `ai_media`). Testet
`varje_verktyg_har_en_plan_och_ett_utforande` säger till om planen saknas. Går saken redan att göra med ett kommando
behövs oftast inget nytt verktyg: `kladd_run` når alla kommandon som har en klass i `command_class`.

## Prova

`cargo test assistant` kör allt mot en påhittad agent. Med den riktiga: installera agenten i LFS-bygget, kör
`kladd --ai-check` och ställ en fråga i panelen.
