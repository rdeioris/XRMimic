// Helpers for the Chrome scripts (// app: chrome) on tests/chrome/probe.html.
// Import with:  import "lib/webprobe" as web;
//
// Each eye of the page is a 4 x 5 grid of cells, as fractions of the eye
// (column c: x in [c/4, (c+1)/4), row r: y in [r/5, (r+1)/5) from the top);
// the left eye shows the left hand's input source, the right eye the right
// hand's. The channels encode what the page read, as the probe app's do: a
// value 0..1 as 0..250, a yes as 250, a signed value -1..1 as 0..250 (see the
// table at the top of tests/chrome/probe.html).

// The session is focused, the page has drawn a frame since and the headset
// window (hidden; it takes the pictures) reports its state.
fn start() {
    require(wait_state("FOCUSED", 30000), "the session is focused");
    frames(3);
    let t = 0;
    while state().session.window == () && t < 3000 {
        sleep(10);
        t += 1;
    }
    require(state().session.window != (), "the window reports its state");
}

// [col, row] of a named cell.
fn at(name) {
    switch name {
        "trigger" => [0, 0], "squeeze" => [1, 0], "stick" => [2, 0], "buttons" => [3, 0],
        "touches" => [0, 1], "gamepad" => [1, 1], "select" => [2, 1], "squeezes" => [3, 1],
        "session" => [0, 2], "views" => [1, 2], "hand" => [2, 2], "profile" => [3, 2],
        "head" => [0, 3], "position" => [1, 3], "grip" => [2, 3], "events" => [3, 3],
        "ray" => [0, 4], "time" => [1, 4], "layers" => [2, 4], "haptics" => [3, 4],
        _ => throw "no cell " + name
    }
}

// [x, y] of the middle of a named cell in an eye's pixels.
fn centre(name) {
    let c = at(name);
    let size = eye_size();
    [((c[0].to_float() + 0.5) * size[0].to_float() / 4.0).to_int(), ((c[1].to_float() + 0.5) * size[1].to_float() / 5.0).to_int()]
}

// [r, g, b, a] in the middle of a named cell of an eye ("left" / "right").
fn cell(eye, name) {
    let p = centre(name);
    pixel(eye, p[0], p[1])
}

// [r, g, b] of a named cell.
fn rgb(eye, name) {
    let p = cell(eye, name);
    [p[0], p[1], p[2]]
}

// What a value 0..1 reads as in a channel.
fn unit(v) {
    (v * 250.0).round().to_int()
}

// What a signed value -1..1 reads as.
fn signed(v) {
    ((v + 1.0) * 125.0).round().to_int()
}

// A yes.
fn on(b) {
    if b { 250 } else { 0 }
}

// The [r, g, b] of a named cell is `want`, each channel within 2.
fn reads(eye, name, want) {
    near(rgb(eye, name), want, 2)
}

// profiles[0]'s value in the profile cell (the page's PROFILES list).
fn profile_code(name) {
    let list = ["oculus-touch-v3", "oculus-touch-v2", "oculus-touch", "meta-quest-touch-plus", "meta-quest-touch-pro",
        "valve-index", "htc-vive", "htc-vive-cosmos", "hp-mixed-reality", "samsung-odyssey",
        "microsoft-mixed-reality", "generic-hand-select-grasp", "generic-hand-select", "generic-trigger"];
    20 * (list.index_of(name) + 1)
}

// A pixel of the window's picture of the app, at (fx, fy) of its width and
// height (0..1; the left eye is the left half), from the window's state.
fn window_at(fx, fy) {
    let r = state().session.window.picture;
    window_pixel((r[0] + fx * r[2]).to_int(), (r[1] + fy * r[3]).to_int())
}
