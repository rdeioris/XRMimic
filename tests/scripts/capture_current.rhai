// Checks: with the clock held, every picture is of the last frame the app
// ended: its eyes (the probe draws how many frames it has ended) and the window.
// app: probe
import "lib/probe" as probe;
probe::start();
let n = probe::cell("left", "session")[2];
for i in 1..=30 {
    let touch = i % 2 == 1;
    controller("left", #{thumbrest_touch: touch});
    frames(1);
    let now = probe::cell("left", "session")[2];
    expect(now == (n + i) % 250, "step " + i + ": the eyes of frame " + (n + i) + ", not " + now);
    // The left eye's thumbrest cell: red while touched.
    let p = probe::window_at(96.0 / 512.0, 96.0 / 256.0);
    expect((p[0] > 180) == touch, "step " + i + ": the window shows the touch as " + touch + ": " + p);
}
