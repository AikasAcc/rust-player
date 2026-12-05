// Rust Player plugin API v2: a context menu entry, a command with a key,
// and lines for the track and playback state.
//
// "Mark as picked" adds the selected tracks to a playlist named "Picked"
// and writes "picked" into their comment tag. Rust Player applies these
// changes only after you tick "Allow it to change tags and playlists"
// under Plugins.

fn plugin_info() {
    #{
        api: 2,
        menu: ["Mark as picked"],
        commands: [#{ name: "Count tracks", key: "Ctrl+Alt+5" }],
        permissions: ["changes"],
    }
}

fn on_track_change(track) {
    let stars = if track.rating == () { "not rated" } else { track.rating + " stars" };
    track.artist + " / " + track.title + " / " + stars + ", played " + track.play_count + " times"
}

fn on_playback(state) {
    "Playback is " + state
}

fn on_menu(item, tracks, playlist) {
    let changes = [];
    for track in tracks {
        changes.push(add_to_playlist("Picked", track.path));
        changes.push(set_tag(track.path, "comment", "picked"));
    }
    #{ status: "Picked " + tracks.len() + " tracks", changes: changes }
}

fn on_command(name, tracks, playlist) {
    let minutes = 0;
    for track in playlist.tracks {
        if track.length != () {
            minutes += track.length;
        }
    }
    playlist.name + ": " + playlist.count + " tracks, " + minutes / 60 + " minutes"
}
