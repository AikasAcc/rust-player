# Rust Player privacy policy

Rust Player stores playlists, listening history, preferences, playback state and cached metadata on your device. Sharing a log or screenshot can reveal local paths, account names and listening history. Review it before posting publicly.

## Network access

- Update checks and automatic updates are enabled by default. Rust Player contacts GitHub for release metadata and downloads updates. Disable both in **Settings → General → Updates**. Network services receive connection information such as your IP address. See [GitHub's privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
- Automatic lyrics and artwork searches are off by default. When requested or enabled, they send track details such as title, artist, album and duration to providers including LRCLIB, NetEase, KuGou, YouTube Music, lyrics.ovh, [Apple](https://www.apple.com/legal/privacy/) and [Deezer](https://www.deezer.com/legal/personal-datas). See [lyrics and artwork settings](../README.md).
- Online searches, streaming and account actions send queries, media identifiers or playlist edits to the chosen service. Imported tracks that need a video match may send title and artist to online catalogs. See [Google and YouTube](https://policies.google.com/privacy), [Spotify](https://www.spotify.com/legal/privacy-policy/), [SoundCloud](https://soundcloud.com/pages/privacy) and the [music services guide](MUSIC-SERVICES.md). Video playback can use cookies or other site storage. Jellyfin and radio requests go to the server you select.
- [Discord](https://discord.com/privacy) activity sharing and [Last.fm](https://www.last.fm/legal/privacy) scrobbling are optional and off by default. They can share track metadata, artwork links and listening times. Last.fm submissions may be queued locally for retry. Optional local cover uploads to [Litterbox](https://litterbox.catbox.moe/) create a public link. Copies may outlast the upload.
- Other network features, including CD metadata lookup and network playback, contact the selected services or devices. Third-party plugins can have their own data practices. Only load plugins you trust.

## Control and removal

Disable online integrations in Settings and disconnect accounts before removing the player. Revoke account access at the provider if necessary. Credentials may be held in Windows Credential Manager or a local credentials file on Linux. Google Desktop account details used by the YouTube playlist connection stay in memory for the session.

To uninstall the portable player, remove file associations in Settings, close Rust Player and delete its application files. Back up your playlists before deleting the profile or portable data folder. Removing local data does not delete activity or playlists stored by third parties.

For questions, contact [the maintainer](https://github.com/AikasAcc) through the [project](https://github.com/AikasAcc/rust-player). Never post credentials or private logs in public issues.
