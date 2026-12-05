// Rust Player script panel: cover, title, rating, time and a progress bar.
//
// Turn on the free layout (Settings → Appearance), click "+" in a panel
// stack, choose "Script panel" and pick this file. Click the bar to seek,
// anywhere else to play or pause. Right-click to reload after editing.

fn clock(seconds) {
    let s = seconds % 60;
    (seconds / 60) + ":" + if s < 10 { "0" + s } else { "" + s }
}

fn on_paint(width, height, now) {
    let shapes = [rect(0, 0, width, height, "background")];
    if now.track == () {
        shapes.push(text(width / 2, height / 2 - 8, "Nothing playing", #{ align: "center", color: "weak" }));
        return shapes;
    }
    let track = now.track;
    let side = if height - 24 < width / 3 { height - 24 } else { width / 3 };
    shapes.push(cover(8, 8, side, side));
    let left = side + 20;
    shapes.push(text(left, 10, track.title, #{ size: 20, color: "strong" }));
    shapes.push(text(left, 38, track.artist, #{ size: 15 }));
    shapes.push(text(left, 58, track.album, #{ size: 13, color: "weak" }));
    let stars = if track.rating == () { 0 } else { track.rating };
    for star in 0..5 {
        let color = if star < stars { "#f5b700" } else { [128, 128, 128, 90] };
        shapes.push(rect(left + star * 16, 84, 12, 12, color, 6));
    }
    let state = if now.state == "paused" { "Paused · " } else { "" };
    let time = if now.length == () {
        clock(now.position)
    } else {
        clock(now.position) + " / " + clock(now.length)
    };
    shapes.push(text(width - 8, 10, state + time, #{ align: "right", color: "weak" }));
    shapes.push(text(width - 8, 30, "played " + track.play_count + "×", #{ align: "right", size: 12, color: "weak" }));
    // The progress bar.
    shapes.push(rect(8, height - 10, width - 16, 4, [128, 128, 128, 60], 2));
    if now.length != () && now.length > 0 {
        shapes.push(rect(8, height - 10, (width - 16) * now.position / now.length, 4, "accent", 2));
    }
    this.width = width;
    this.height = height;
    shapes
}

fn on_click(x, y, now) {
    if this.height != () && y > this.height - 20 && now.length != () {
        let along = if x < 8 { 0 } else { x - 8 };
        return seek(now.length * along / (this.width - 16));
    }
    "play_pause"
}
