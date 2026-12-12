// Helpers for scripts on the probe app (crates/xrmimic-runtime/examples/probe_client.rs).
// Import with:  import "lib/probe" as probe;
//
// Each eye of the probe is a 4 x 4 grid of 64-pixel cells; the left eye shows
// the left hand, the right eye the right hand. A cell's channels encode what
// the app read: a value 0..1 as 0..250, a press as 250, a stick axis -1..1 as
// 0..250 (see the table at the top of probe_client.rs).

// (Any app:) the session is focused, the app has drawn a frame since and
// the window (or, headless, the frames' reader) reports its state.
fn start() {
    require(wait_state("FOCUSED", 20000), "the session is focused");
    frames(2);
    // The window (or, headless, the frames' reader) is up.
    let t = 0;
    while state().session.window == () && t < 1000 {
        sleep(10);
        t += 1;
    }
    require(state().session.window != (), "the window reports its state");
}

// [col, row] of a named cell.
fn at(name) {
    switch name {
        "trigger" => [0, 0], "squeeze" => [1, 0], "stick" => [2, 0], "buttons" => [3, 0],
        "touches" => [0, 1], "thumbrest" => [1, 1], "dpad" => [2, 1], "dpad2" => [3, 1],
        "session" => [0, 2], "device" => [1, 2], "hands" => [2, 2], "profile" => [3, 2],
        "gaze" => [0, 3], "palm" => [1, 3], "presence" => [2, 3], "menu" => [3, 3],
        _ => throw "no cell " + name
    }
}

// [r, g, b, a] in the middle of a named cell of an eye ("left" / "right").
fn cell(eye, name) {
    let c = at(name);
    pixel(eye, 32 + 64 * c[0], 32 + 64 * c[1])
}

// What a value 0..1 reads as in a channel.
fn unit(v) {
    (v * 250.0).round().to_int()
}

// What a stick axis -1..1 reads as.
fn axis(v) {
    ((v + 1.0) * 125.0).round().to_int()
}

// A press.
fn on(b) {
    if b { 250 } else { 0 }
}

// The [r, g, b] of a named cell is `want`, each channel within 2.
fn reads(eye, name, want) {
    let p = cell(eye, name);
    near([p[0], p[1], p[2]], want, 2)
}

// Where a colour is in an eye: [x, y] of the middle of the pixels that have it
// (scanned every 2 pixels), or () if none do.
fn find(eye, rgb) {
    let size = eye_size();
    let sx = 0; let sy = 0; let n = 0;
    for y in range(0, size[1], 2) {
        for x in range(0, size[0], 2) {
            let p = pixel(eye, x, y);
            if p[0] == rgb[0] && p[1] == rgb[1] && p[2] == rgb[2] {
                sx += x; sy += y; n += 1;
            }
        }
    }
    if n == 0 { return (); }
    [sx / n, sy / n]
}

// The grip markers' colours.
fn marker(hand) {
    if hand == "left" { [255, 0, 255] } else { [255, 255, 0] }
}

// A pixel of the window's picture of the app, at (fx, fy) of its width and
// height (0..1), from the window's state.
fn window_at(fx, fy) {
    let r = state().session.window.picture;
    if r[2] == 0.0 {
        // No window (headless): the window's picture is the eyes side by side.
        let s = window_size();
        r = [0.0, 0.0, s[0].to_float(), s[1].to_float()];
    }
    window_pixel((r[0] + fx * r[2]).to_int(), (r[1] + fy * r[3]).to_int())
}
