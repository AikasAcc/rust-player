# Music services · native playlists

Open **Add… → Music services…** and select Spotify, SoundCloud or YouTube Music. Use **Import playlists…** to choose a CSV, TSV or JSON export. No developer credentials are needed to import files. Imported lists appear under **Playlists** with names such as **Spotify · Night drive**. Spotify imports reuse matching local snapshots. Edits to that copy stay local.

## Saving the current song and tracking activity

Right-click the cover, title or artist in the bottom playback bar and choose a local playlist. In the track table, including Favorites, right-click a song or selection and use **Add to playlist**. Rust Player copies the entries, skips duplicates and leaves the original playlist intact. Streaming entries still need their provider for playback.

**Activity** records new Spotify, SoundCloud and YouTube Music plays once the playback clock advances. **History**, **Most played songs**, **Most played artists** and **Overview** share the same local tracking preference. Pausing and resuming a song does not add another play. **Overview → Pause local activity tracking** stops recording new plays.

## Artist view

Click an artist picture, name or the body of an artist card to see songs from that profile. Clicking the artist credit under a song opens the primary artist when the provider supplies a profile ID. **Back** returns to the previous search. The round **Play artist** button starts playback separately. YouTube Music uses the first credited channel and SoundCloud uses the uploader profile. A title matching the artist name does not qualify on its own.

## SoundCloud search

Type **sc: artist or title** in the top search field and press Enter to search SoundCloud directly. You can also choose **SoundCloud** above existing results. Choose **YouTube Music** or **SoundCloud** above the results to rerun the same search. New searches use **Settings → General → Default search**, initially YouTube Music. Use **yt:** or **sc:** for a one-time override. A SoundCloud handle such as **AikasAcc**, **@aikasacc** or its full profile URL opens the artist’s public uploads, even when the display name differs. Rust Player combines the profile, the public RSS feed and popular tracks, matching each song by SoundCloud ID. Tracks marked **SoundCloud only** open on SoundCloud and are excluded from automatic playback because embedding is restricted.

Play a result using its cover or add it to a local playlist with **+ Add**. Favorites and playlist edits stay local. Playback uses the SoundCloud widget, with the same WebKitGTK dependencies as YouTube on Linux. No SoundCloud account or API key is needed for this search. The provider receives the query and requests for individual track pages and artwork. Results depend on publicly listed links and RSS entries. Some profiles omit tracks from all of these sources. Site changes, region limits and embedding settings can affect availability.

## Spotify Free on Windows

### Experimental Web Player

Open **Add… → Music services… → Spotify → Sign in to Web Player**. This opens the regular Spotify site in a dedicated Windows WebView2 profile. Sign in directly with Spotify. Use the email option if third-party sign-in requires another window. Once the player detects your session, the site hides. After sign-in the player reads playlist names from the Spotify library and shows them in the **Spotify** sidebar section. Select a playlist to load its tracks into the regular table. Double-click a song to play it. Opening a playlist saves its track list and artwork references locally, including for private playlists. These copies remain after you sign out. No browser credentials are copied to the library.

Use **Refresh playlists** for the list of playlists, or right-click a saved playlist and choose **Refresh from Spotify** for its songs. Local edits are preserved. Lists that Spotify does not render, including some nested folders, unavailable tracks and empty playlists, may be missing or fail to refresh. You can still paste a link in **Music services… → Spotify**. Right-click a previously imported track with a Spotify ID and choose **Play in Spotify Web Player** to use the web player explicitly.

Choose **Spotify** in search results or enter `sp: The Weeknd` to search directly. Change **Settings → General → Default search** to make Spotify the default. **Songs**, **Artists** and **Albums** use the results rendered by the Spotify site. On a Spotify artist page, switch between **Songs** and **Albums**. The player searches both categories by artist name and checks the primary artist ID. Guest credits, releases with missing IDs and results Spotify does not return may be absent. General searches stop at 500 results. Use **+ Add** to save a song to a local playlist. A small Spotify icon identifies the source.

For songs started from a Rust Player playlist or search results, **Previous**, **Next** and **Shuffle** follow the Rust Player queue. The mini player, taskbar and media keys use the same order. The timeline uses the saved duration while Spotify loads. An early seek is sent once Spotify enables seeking. The Web Player handles volume, mute and play/pause. Spotify controls automatic playback at the end of a song, advertising and playback availability. When the Web Player starts an unrelated song, the display follows its metadata and the queue retains your place. Some actions may be unavailable. Recognized ads appear as **Advertisement**. Use **Show Spotify** if Spotify requests another click or to sign out. **Stop** closes the web player and keeps the browser profile under `%LOCALAPPDATA%/Rust Player/SpotifyWeb`. Starting a local song closes the web player as well. The site can change its buttons or refuse embedded playback. Full playback with a Free account remains unverified. No developer credentials are needed for this mode. Changes in Rust Player are local and do not write to Spotify.

### Playlist import

There are two ways to get playlist metadata into Rust Player.

1. Choose **Add… → Music services… → Spotify → Sign in with Spotify**. The official authorization page opens in your default browser. When access is granted, expand Spotify in the sidebar. Select **Liked Songs** or a playlist to load it into the normal table. Spotify may withhold playlist contents even when it returns the playlist name.
2. If the application has no access, request [Spotify Account Data](https://www.spotify.com/account/privacy/). Use **Add… → Music services… → Spotify → Import playlists…** and select the ZIP. Playlist JSON files and tracks in YourLibrary.json are imported. The importer ignores unrelated account files. This is a snapshot, not an ongoing account connection.

## Online search

Press **Ctrl+K**, enter a song, artist or **Artist - Title**, then press **Enter**. Submitted searches go to the public YouTube Music web search. No personal API key is required. This is an unofficial integration and can break if the site changes.

Choose **List** or **Grid** for songs and albums. The grid supports small, medium and large tiles. Songs start in a compact list and albums start in the grid.

When importing a connected YouTube playlist, Rust Player checks indexed local files by title and artist. A unique local match takes priority. If the file is missing at playback, the saved YouTube video ID is used instead. The next play checks the local path again. Unmatched songs are labeled **YouTube**. Older snapshots may lack video IDs and can use title and artist lookup for unmatched rows. Refresh or reimport after adding files to the library. Locally edited snapshots are protected from automatic replacement.

In **Settings → Integrations → YouTube Music**, choose **Songs** (default) or **Official music videos**. The video preference adds a lookup when starting a track. It requires a matching title and artist and YouTube Music’s official video designation. Otherwise the song remains the fallback. Manually assigned matches override this preference. Video edits can differ in length and lyrics timing.
- Choose **Settings → Integrations → YouTube Music → Audio only** to disable video. Rust Player starts a matching local file or Jellyfin track from the beginning and continues in its source playlist. If no unique match exists, playback stops with a notice. This mode does not stream YouTube audio.
- Lyrics now use the playing video's YouTube Music timestamps when available. For other timed lyrics, right-click a line as you hear it and choose **Sync this line to video position**. **Reset timing** clears the adjustment. Changing tracks resets it automatically.
- Window button hints stay in the title bar, clear of the video panel.

Song results load automatically while the search stays open. Use **Pause loading** or **Resume loading** to control subsequent requests. Matching video IDs appear once. Choose **Albums** to browse releases. For an exact artist name, the player merges the artist’s albums and singles/EPs with regular search results. Each YouTube Music release ID appears once. Availability varies by region and artist page. Click a release to see its track list. In Grid view, hover over the cover and click the round play button in its lower right corner to start the first available track without leaving the grid. **Back** returns to the album search.

The transport displays the playing cover. Discord Rich Presence follows playback when enabled. **Search lyrics** uses the configured online lyrics providers and timed lines support seeking. Enabling automatic online lyrics lookup also applies to these songs. Use the embedded player's own settings for quality where available.

On compatible Windows systems the spectrum uses WASAPI process loopback for the player’s WebView2 browser process and its child processes during video playback. It keeps a short sample window in memory. It never falls back to microphone or desktop-wide audio. If the playback process is outside this tree or audio is unavailable the visualizer may stay flat.

When the query matches a YouTube Music artist, click the round **Play artist** button on the artist card to play their top songs. Only tracks crediting the selected channel as the primary artist are included. Guest appearances on other artists’ songs are skipped. Click an artist for more songs. Each result already carries its YouTube Music song ID. Click a title to play it in the embedded YouTube player. On Windows, use the fullscreen control inside the YouTube video. Press **Esc** to return to the player without restarting the video. Switch between **Queue** and **Lyrics** below the video. Click an upcoming song to start it. Shuffle keeps the current track playing and mixes the remaining order. Previous follows the shuffled order. Turn Shuffle off to resume the original order from the current song. Queue thumbnails follow **Settings → Appearance → Player → Show album covers in the queue**. The floating mini player displays artwork and playback controls while the video stays in the main window. Playback depends on video availability and embedding permissions. Results appear in the main view. Press **Esc** or **Back** to return. Click the magnifying glass to reopen the last results or submit a new query. Album, duration and artwork depend on the song metadata. Visible cover thumbnails load in parallel from Google or YouTube. Use **+ Add** to save an entry to an ordinary local playlist without downloading audio.

Press **Ctrl+F** in the playlist view to filter its tracks locally. This field never sends search terms to music services.

### YouTube matching on Windows

Import your own Spotify playlist export as described above. Local and Jellyfin recordings matched during import take priority. Double-click an unmatched track. The player first searches YouTube Music for an exact title and artist match. If that fails, it tries the YouTube Data API when configured or TheAudioDB and MusicBrainz otherwise. These lookups send artist and title to the services used. You do not need a personal API key or Google login. Automatic matches are cached for this session.

To fix a missing or incorrect match, right-click the row, choose **Link YouTube video…**, paste a YouTube URL and select **Save and play**. Manual links survive restarts. Use **Forget match** to clear a selection. The video replaces the normal right inspector during playback. Rust Player sends playback commands to the visible official YouTube iframe. The video may require a click to start. Ads, regional restrictions and embedding permissions are controlled by YouTube. Minimizing Rust Player keeps the video attached to the main window. Rust Player does not request a pause or open a separate window. Playback while minimized depends on YouTube and WebView2. WebView2 handles audio separately from Rust Player DSP.

For local playback, right-click an unmatched row and choose **Link local audio file…**. Spotify Free does not supply audio through this integration. Local covers take priority. For eligible account imports, the player can display supplied Spotify thumbnails with links in the context menus. Artwork may be unavailable offline.

Windows Credential Manager stores the refresh token by application ID. **Disconnect** removes it. On restart Rust Player tries to renew the session and refreshes the catalog in the background. Opening a previously imported list checks its tracks once per session. Local changes are preserved. Previously imported snapshots remain on disk when disconnected, including on shared computers. Right-click a list to hide it or delete the local copy. Opening a Spotify link in a context menu is optional.

### Developer setup

Register an application with the exact loopback redirect below. Set RUST_PLAYER_SPOTIFY_CLIENT_ID at build time or in the process environment. Older installations can reuse a previously saved public client ID. No client secret is needed for Spotify PKCE. The player does not ask users to paste developer keys. No user-specific ID is bundled by this preview. A personal app needs a Premium owner and permitted users. Review approval, attribution and [Spotify developer policy](https://developer.spotify.com/personal/documentation/policy) before distribution, especially restrictions on cross-service integration. Use only permitted personal metadata transfers.

The [Web Playback SDK](https://developer.spotify.com/documentation/web-playback-sdk/reference) requires Premium. [Web API player commands](https://developer.spotify.com/personal/documentation/web-api/tutorials/control-playback) require Premium and an active device. An embedded browser with a compatible DRM module does not grant those permissions. The widget experiment did not confirm full-track playback. No Spotify streaming support is claimed.

## Sidebar groups

Empty service groups are hidden until you connect an account or import a playlist. Below local playlists, click a service name to collapse or expand its group. Click **...** for setup. Right-click a list and choose **Hide playlist**. Open **Hidden** in that group and click a name to show it again. Visibility choices are saved locally.

After a successful API connection the sidebar lists the playlists returned by the service across all pages. Open a playlist to fetch its tracks in the background. Rust Player keeps a local snapshot with normal playlist columns. Editing or deleting this copy does not change the account. Snapshots stay on disk after disconnect, including on shared computers. Spotify refreshes unedited account snapshots on first open after a new session. Remove a local copy and reopen the remote list to fetch a fresh copy. You can also import multiple exported files in one operation.

## File formats

Include a title and artist per row. Optional album names and duration in milliseconds help distinguish different recordings. CSV exports with only video or track IDs contain no track names and cannot be matched. Use UTF-8. Examples of supported headers are shown below.

```csv
Track Name,Artist Name(s),Album Name,Duration (ms)
Night Transit,Low Signal,Blue Hours,222000
Glass Houses,Low Signal,Blue Hours,249000
```

The importer also reads Spotify playlist JSON with playlists, items and track objects, JSON lists of tracks, or a tracks array. A multiple-playlist export creates a separate entry for each playlist, including empty Spotify playlists.

## Playback and matching

1. Load your local music and refresh your Jellyfin library before importing.
2. Rust Player matches title and artist against the files and Jellyfin items already in the library. It preserves playlist order and repeated songs. Matches use normal playback, artwork, queue, search, favorites and sorting.
3. **Unmatched** entries have no playable source in the library. Right-click a song and select **Link local audio file…** to associate a recording manually. You can also import the list again after adding new music.

File import does not stream or download audio from the three services. You can use the player and imported tracks without any web player.

## Optional account access

For SoundCloud and YouTube, expand **Connect account · show playlists in sidebar** to import playlists or favorites through a service API. Sign-in requires a registered client and opens the provider’s consent page in your system browser. Select a playlist name to copy its songs into the sidebar. Use **Edit** to manage the online playlist separately. Availability depends on your account and the provider’s permissions.


## Connect a personal app

Use an OAuth client you control. Never send anyone your password, token or client secret. Sign-in opens your browser and uses PKCE with a temporary callback on this computer. The callback address is `http://127.0.0.1:48973/` including the trailing slash. If the port is busy, cancel any other pending sign-in and retry.

- **Spotify** — Create a Web API application in the [developer dashboard](https://developer.spotify.com/dashboard), register the exact redirect URI above, and provision the public client ID as described above. Enable access for your Spotify account under the application's development restrictions. [PKCE guide](https://developer.spotify.com/documentation/web-api/tutorials/code-pkce-flow)
- **SoundCloud** — Register your app as described in the [API guide](https://developers.soundcloud.com/docs/api/guide). Set the callback above and enter your client ID and secret locally. API access requires an eligible account.
- **YouTube Music** — Enable YouTube Data API v3 in [Google Cloud](https://console.cloud.google.com/apis/credentials), configure OAuth consent, add yourself as a test user if needed, and create a Desktop client. Enter its ID and secret. Google handles the desktop loopback callback. This tab exposes the [YouTube playlists](https://developers.google.com/youtube/data/reference/rest/v3/playlists) and liked videos available to the authorized channel. Music-only collections and uploaded audio may be unavailable.

Select **Sign in with browser**, check the provider and permissions, then authorize your own app. Access tokens stay in memory. Windows stores the Spotify refresh credential as described above. Disconnect clears this player's local session. Reconnect after restart or token expiry. To revoke access, use your provider's account settings.

## Spotify access errors

A browser callback means the player received the OAuth response. The token exchange and the first playlist request may still fail. Never share the callback URL, authorization code, token or client secret.

- **Spotify · sign-in** — check the client ID and the exact loopback redirect URI shown by the player. Start again in Rust Player if a code expired.
- **Spotify · playlists (HTTP 403)** — check the [app access tier](https://developer.spotify.com/personal/documentation/web-api/concepts/access-tiers). Personal app owners need active Premium. Use the owner's account or add the email of the signing-in account under [User Management](https://developer.spotify.com/personal/documentation/web-api/concepts/user-management). After granting access, select **Refresh** in Rust Player. To switch accounts, disconnect and sign in again.
- **Spotify · playlist items** — check ownership or collaboration access for the specific playlist. A playlist may be visible even when Spotify restricts access to its tracks.
- **HTTP 429** — wait before retrying. This is a rate limit.


## Edit playlists and likes

1. Open a playlist, Liked tracks or Liked videos. Load additional pages with **More**. Filter searches loaded items.
2. Use **Copy ID** on a song. Open another playlist, paste the ID and select **Add track**. Spotify and YouTube also accept direct track links. SoundCloud uses numeric IDs.
3. Review the confirmation before applying a change. **Like** adds a favorite. **Unlike** removes the like. **Remove** edits the playlist. Spotify and SoundCloud can remove every occurrence of the chosen song.
4. Only edit playlists you have permission to change. Avoid simultaneous edits on other devices. SoundCloud replaces its track list, so the player checks the loaded list against the server first and refuses incomplete responses. If a request times out, refresh before retrying.

## Jellyfin

Right-click Jellyfin in the sidebar and select **Change local cover…** or drop an image on the row. The cover points to a file on this computer. Keep that file in place. **Reset local cover** restores the default. No image is uploaded to Jellyfin.

After an interrupted stream, restore the network connection and press Play. The player retries the same track at the saved playback position and quality without consuming the next queue entry. A normal track ending still advances automatically.


## SoundCloud on Windows

Select **Add… → Music services… → SoundCloud**. Paste a public, embeddable playlist URL of the form `https://soundcloud.com/artist/sets/playlist` and choose **Add to sidebar**. Use the full address, not a shortened share link. Rust Player creates a local snapshot named after the URL slug. You can rename the snapshot. Changes on SoundCloud do not update a copy automatically.

Double-click a track. A matching local or Jellyfin track uses the native audio engine. Other SoundCloud IDs use the SoundCloud Widget API in WebView2 with the main transport controls. Availability depends on the track, region and embedding permissions. The widget has its own audio output, separate from the local DSP pipeline. An OAuth sign-in does not sign the widget into private content.

**Account sign-in** requires a registered SoundCloud application. On a private developer machine, provision RUST_PLAYER_SOUNDCLOUD_CLIENT_ID and RUST_PLAYER_SOUNDCLOUD_CLIENT_SECRET in the process environment before launch. The Connect account section then offers a single sign-in button. The registered callback must be `http://127.0.0.1:48973/`. After browser consent, playlists appear in the sidebar. Select one to fetch its tracks. Tokens are session-only. Do not ship credentials with desktop binaries or use this developer configuration to distribute a shared secret. A public release with managed sign-in needs a confidential server-side token exchange.

### YouTube Music

Use the main search field to browse songs and albums directly in Rust Player. Windows uses WebView2. Linux uses WebKitGTK. Enable the waveform under **Settings → Appearance → Player** to store a small local peak file per video in the profile's waveforms folder. Skipped sections remain empty until you listen to them. If process audio is unavailable the regular seekbar still works.

#### Save songs to your YouTube account

Expand **YouTube Music** on the left and choose **Connect YouTube Music** or the three dots. For account access, enable YouTube Data API v3 for a Google Desktop OAuth client and select **Sign in with Google OAuth JSON…** to import the downloaded Desktop client file. Manual entry remains available. Sign in with the Google account that owns the playlist. Account credentials are session-only. Public search does not need these credentials.

The sidebar starts from playlists owned by your channel. For public playlists it checks which tracks YouTube Music lists. Private, unlisted and unavailable Music pages use the YouTube Music category (10) as an approximation. This can miss tracks with a different category. Lists without matching tracks are omitted after refresh. Existing local copies remain accessible in **Other local copies**. Refresh the playlist catalog to reflect external changes. Click one to load or refresh it. In song search, choose **+ Add → YouTube Music** and a playlist name to write the video to your account immediately. A success message appears after YouTube confirms the write. Local playlists remain local. Unmodified local snapshots update after confirmed additions and refresh when reopened. A locally modified snapshot is preserved. YouTube Music-only collections and saved playlists owned by other users may not appear in the channel API.

Last.fm uses the same account settings as local playback and excludes paused time and large jumps. The large lyrics view and the sidebar share the active video's lyrics.

#### Alternative browser session

Open **Add… → Music services… → YouTube Music**, select **Browser playback**, then **Open Web Player**. Sign in through the default browser, start playback and minimize the browser. Choose **Find playback** in Rust Player and select the correct Windows media session.

Only commands accepted by the selected session work. Audio and advertising remain in the browser. The browser stays open when you disconnect.

The browser manages sign-in. Rust Player does not inspect cookies or page contents. If Windows reports a known advertisement label such as Werbung or Spotify Ad, the player displays **Advertisement** and excludes it from Recently played. Ads without a recognizable label may appear as ordinary media. Recently played keeps at most 200 changes in memory for the chosen service. Switching browser services resets that list. Save it before switching if needed.

A web login does not authorize playlist API access. For the sidebar use a playlist export or connect a supported API account. A Spotify Personal application requires a Premium owner even when the browser can play music for free. YouTube Data API provides channel playlists, which may differ from the YouTube Music library.

## Linux video playback

The video opens in a separate GTK window. Leave that window open during playback. Rust Player controls playback, volume, seeking, lyrics and the queue. Closing the video window stops the video. The Windows loopback visualizer requires Windows.

On Debian 12, install the video runtime even when using the AppImage.

```sh
sudo apt install python3 python3-gi gir1.2-gtk-3.0 gir1.2-webkit2-4.1 gstreamer1.0-plugins-good gstreamer1.0-libav
```

Search and local playback work without these optional video dependencies. Playback depends on available codecs, YouTube embedding permissions and network access.

## Playback levels and transitions

**Settings > Playback > Match loudness automatically** is optional. The player estimates the average power of recent non-silent samples, then adjusts software volume gradually within 10 dB of the starting gain. The master control still mutes the output and gain cannot raise the player above 100%. Leave some headroom for quiet recordings. Windows web players require working process loopback. Bit-perfect output is left alone. This is an approximate live adjustment, separate from tagged ReplayGain.

**Crossfade** uses seconds. Shared output supports overlapping sources on skips and automatic changes, including mixed playlists. Exclusive output uses the decoder's crossfade for compatible local tracks. Buffering, provider controls and audio-device availability determine the actual overlap. Two consecutive Spotify tracks share one web session and fade sequentially. Automatic transitions need a known duration and a next track. Short tracks use a shorter overlap. Repeat-one does not advance to the next track.

## Moving a profile

Choose **Settings > General > Profile backup > Export profile**. Keep the unencrypted ZIP private. It contains paths, server addresses, metadata, history and plugin configuration. Referenced custom fonts, backgrounds, playlist covers, FIR impulses and Rhai scripts travel with the settings. Music, cached artwork, account credentials, pending scrobbles, external programs and native plugin binaries stay on the original device. Missing assets retain their paths. The archive has a 512 MiB uncompressed limit.

Choose **Import profile** and confirm only for a trusted backup. It replaces the profile, including enabled scripts, permissions and network settings. Close the player normally and reopen it. The previous JSON files are saved in a before-import- folder inside the data directory. Imported assets remain in the imported- folder. Account sign-in and local media paths may need updating on another PC.
