# Remote control API

Rust Player answers HTTP requests when **Settings → Integrations → Remote
control** is on. The web page at `/` uses the same API that scripts can use.

## Access

- **Address:** `http://127.0.0.1:8880/` by default. With **Allow other
  devices in the local network**, the computer's network address is used,
  for example `http://192.168.1.20:8880/`.
- **Who is answered:** this computer, and with that option, private
  addresses only: `10.x`, `172.16–31.x`, `192.168.x`, `169.254.x`, `fc00::/7`
  and `fe80::/10`. Other connections are closed without an answer.
- **Token:** every `/api/` request needs the access token from Settings.
  - Send it as `Authorization: Bearer <token>`.
  - Or send the `rp_token` cookie that the login page sets.
  - A wrong or missing token gets `401`.
- **Other sites:** a `POST` that carries an `Origin` header for another
  site gets `403`, so other web pages cannot send commands through your
  browser.
- **Other firewalls:** a firewall besides Windows' own (for example
  Portmaster) may block incoming connections before Windows sees them. If
  the page opens on this computer but not on a phone, allow incoming
  connections from the local network for `rust-player.exe` there.
- **Encryption:** there is none, so the token is readable in the local
  network. Use the option only in a network you trust.

## Answers

All answers are JSON.

- **Errors:** `{"error": "..."}` with status `400`, `401`, `403`, `404`,
  `405` or `503`. The player answers `503` if it is closing or did not
  answer within five seconds.
- **Commands:** they answer `{"ok": true}`.

## Requests

| Request | Body | Answer |
|---|---|---|
| `GET /api/state` | | `state` (`playing`, `paused`, `stopped`), `position` and `length` in seconds, `title`, `artist`, `album`, `volume` (0–1), `muted`, `shuffle`, `playlist` and `index` of the current track |
| `GET /api/playlists` | | `[{"index", "name", "tracks"}]` |
| `GET /api/playlists/{list}/tracks?offset=0&limit=100` | | `{"total", "tracks": [{"index", "title", "artist", "album", "length"}]}`, at most 500 tracks per page |
| `POST /api/playlists/{list}/tracks/{index}/play` | | plays that track |
| `POST /api/play`, `/api/pause`, `/api/toggle`, `/api/stop`, `/api/next`, `/api/previous` | | like the buttons in the window |
| `POST /api/volume` | `{"volume": 0.5}` or `{"muted": true}` | sets the volume or mutes |
| `POST /api/seek` | `{"position": 61.5}` | jumps to that second |

## Example

```powershell
$headers = @{ Authorization = "Bearer <token>" }
Invoke-RestMethod http://127.0.0.1:8880/api/state -Headers $headers
Invoke-RestMethod http://127.0.0.1:8880/api/next -Method Post -Headers $headers
```
